use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

// ── AI Provider config ──────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AiProviderConfig {
    #[default]
    Heuristic,
    Off,
    Llm {
        endpoint: String,
        api_key: String,
        model: String,
        /// True when the key lives in the OS keychain instead of config.json.
        #[serde(default)]
        key_stored: bool,
    },
}

// ── AI Provider trait ───────────────────────────────────────────

pub trait AiProvider: Send + Sync {
    /// Human-readable provider name
    fn name(&self) -> &str;

    /// Generate a commit message suggestion from git diff content.
    fn suggest_commit_message(&self, branch: &str, changed_files: &[String]) -> String;

    /// Classify a single file into a category folder name, or None if uncertain.
    fn classify_file(&self, file_name: &str, extension: &str, size: u64) -> Option<String>;

    /// Classify many files in one call. The default implementation falls back
    /// to per-file `classify_file`; remote providers override with a batched
    /// request to save round-trips.
    fn classify_batch(&self, files: &[(String, String, u64)]) -> Vec<Option<String>> {
        files
            .iter()
            .map(|(n, e, s)| self.classify_file(n, e, *s))
            .collect()
    }

    /// Whether results are worth persisting on disk. Remote providers pay per
    /// call, so their answers are cached; local heuristics are free and
    /// deterministic so caching adds nothing.
    fn cacheable(&self) -> bool {
        false
    }

    /// Verify the provider is usable (e.g. endpoint reachable + key valid).
    /// Returns a human-readable confirmation or an error string.
    fn test_connection(&self) -> Result<String, String> {
        Ok(format!("{} ready", self.name()))
    }
}

// ── Heuristic provider (local, zero-dependency) ─────────────────

pub struct HeuristicProvider;

impl AiProvider for HeuristicProvider {
    fn name(&self) -> &str {
        "Heuristic (local)"
    }

    fn suggest_commit_message(&self, branch: &str, changed_files: &[String]) -> String {
        if changed_files.is_empty() {
            return "chore: update".into();
        }

        let mut by_ext: std::collections::HashMap<&str, usize> =
            std::collections::HashMap::new();
        for f in changed_files {
            let ext = std::path::Path::new(f)
                .extension()
                .map(|e| e.to_str().unwrap_or(""))
                .unwrap_or("");
            *by_ext.entry(ext).or_default() += 1;
        }

        let (top_ext, _) = by_ext
            .iter()
            .max_by_key(|(_, c)| *c)
            .unwrap_or((&"", &0));

        let scope = match *top_ext {
            "rs" => "rust",
            "ts" | "tsx" => "ui",
            "py" => "python",
            "md" => "docs",
            "json" | "toml" | "yaml" | "yml" => "config",
            "css" | "scss" => "style",
            "test" | "spec" => "test",
            "" => "misc",
            other => other,
        };

        let added = changed_files
            .iter()
            .filter(|f| !f.contains("->"))
            .count();

        let summary = if added == 1 {
            let name = changed_files[0].rsplit('/').next().unwrap_or(&changed_files[0]);
            format!("update {}", name)
        } else if changed_files.len() == added {
            format!("update {} files", changed_files.len())
        } else {
            format!("update {} files (some renamed)", changed_files.len())
        };

        format!("chore({scope}): {summary} [branch: {branch}]")
    }

    fn classify_file(&self, file_name: &str, extension: &str, size: u64) -> Option<String> {
        let cat = crate::categories::category_for(extension, file_name)?;
        Some(if size > 100 * 1024 * 1024 {
            format!("{cat}/_large")
        } else {
            cat.to_string()
        })
    }
}

// ── LLM provider (OpenAI-compatible API) ────────────────────────

pub struct LlmProvider {
    endpoint: String,
    api_key: String,
    model: String,
}

impl LlmProvider {
    pub fn new(endpoint: String, api_key: String, model: String) -> Self {
        Self {
            endpoint,
            api_key,
            model,
        }
    }
}

impl AiProvider for LlmProvider {
    fn name(&self) -> &str {
        "LLM (remote)"
    }

    fn suggest_commit_message(&self, branch: &str, changed_files: &[String]) -> String {
        let file_list = changed_files.join("\n");
        let prompt = format!(
            "You are an assistant that writes conventional commit messages.\n\
             Branch: {branch}\nChanged files:\n{file_list}\n\n\
             Write a single-line conventional commit message (e.g. feat(ui): add settings page). \
             Be concise. Output only the message, nothing else."
        );

        match self.chat(&prompt, 200) {
            Ok(msg) if !msg.trim().is_empty() => msg.trim().to_string(),
            _ => {
                // fallback to heuristic
                HeuristicProvider.suggest_commit_message(branch, changed_files)
            }
        }
    }

    fn classify_file(&self, file_name: &str, extension: &str, _size: u64) -> Option<String> {
        let prompt = format!(
            "Given a file named \"{file_name}\" with extension \"{extension}\", \
             suggest the best single category folder path for organizing it \
             (e.g. \"Docs/PDF\", \"Code/Python\", \"Media/Images\"). \
             Reply with ONLY the path, nothing else. If unsure, reply \"unknown\"."
        );

        match self.chat(&prompt, 100) {
            Ok(cat) if !cat.trim().is_empty() && cat.trim().to_lowercase() != "unknown" => {
                sanitize_category_path(&cat)
            }
            _ => {
                // fallback to heuristic
                HeuristicProvider.classify_file(file_name, extension, _size)
            }
        }
    }

    fn classify_batch(&self, files: &[(String, String, u64)]) -> Vec<Option<String>> {
        if files.is_empty() {
            return Vec::new();
        }

        // Ask for a JSON array of categories, one per file, in order.
        let known = crate::categories::TABLE
            .iter()
            .map(|c| c.target)
            .collect::<Vec<_>>()
            .join(", ");
        let mut list = String::new();
        for (i, (name, _ext, _size)) in files.iter().enumerate() {
            list.push_str(&format!("{}. {}\n", i + 1, name));
        }
        let prompt = format!(
            "You are a file-categorization assistant. Classify each file into one of these folders:\n\
             {known}\n\n\
             Files:\n{list}\n\
             Reply with ONLY a JSON array of category strings in the same order, \
             e.g. [\"Docs/PDF\",\"Docs/Word\"]. Use \"unknown\" if unsure."
        );

        let parsed = self.chat(&prompt, 800).ok().and_then(|raw| {
            // Tolerate code fences and prose around the JSON array.
            let start = raw.find('[')?;
            let end = raw.rfind(']')?;
            let slice = &raw[start..=end];
            serde_json::from_str::<Vec<String>>(slice).ok()
        });

        match parsed {
            Some(cats) => {
                let mut out = Vec::with_capacity(files.len());
                for (i, (name, ext, size)) in files.iter().enumerate() {
                    let cat = cats
                        .get(i)
                        .map(|c| c.trim().to_lowercase())
                        .filter(|c| c != "unknown")
                        .and_then(|c| sanitize_category_path(&c))
                        .or_else(|| HeuristicProvider.classify_file(name, ext, *size));
                    out.push(cat);
                }
                out
            }
            None => files
                .iter()
                .map(|(n, e, s)| HeuristicProvider.classify_file(n, e, *s))
                .collect(),
        }
    }

    fn cacheable(&self) -> bool {
        true
    }

    fn test_connection(&self) -> Result<String, String> {
        match self.chat("Reply with exactly: OK", 8) {
            Ok(msg) => Ok(format!(
                "Connected to {} (model: {}) — responded \"{}\"",
                self.endpoint, self.model, msg.trim()
            )),
            Err(e) => Err(e),
        }
    }
}

impl LlmProvider {
    fn chat(&self, prompt: &str, max_tokens: u32) -> Result<String, String> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("tokio: {e}"))?;

        rt.block_on(async {
            let client = reqwest::Client::new();
            let body = serde_json::json!({
                "model": self.model,
                "messages": [
                    {"role": "user", "content": prompt}
                ],
                "temperature": 0.3,
                "max_tokens": max_tokens
            });

            let resp = client
                .post(&self.endpoint)
                .header("Authorization", format!("Bearer {}", self.api_key))
                .header("Content-Type", "application/json")
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("LLM request failed: {e}"))?;

            if !resp.status().is_success() {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                return Err(format!("LLM HTTP {status}: {text}"));
            }

            let json: serde_json::Value =
                resp.json().await.map_err(|e| format!("LLM parse: {e}"))?;

            json["choices"][0]["message"]["content"]
                .as_str()
                .map(|s| s.to_string())
                .ok_or_else(|| "LLM response missing content".into())
        })
    }
}

/// Validate a category path returned by an LLM: relative, single-segment
/// style, no traversal, no weird characters. Anything suspicious → None.
pub fn sanitize_category_path(raw: &str) -> Option<String> {
    let s = raw.trim().trim_matches('/').trim().to_string();
    if s.is_empty() || s.len() > 80 {
        return None;
    }
    if s.starts_with('~') || s.starts_with('.') {
        return None;
    }
    if s.contains("..") || s.contains(':') || s.contains('\\') {
        return None;
    }
    if !s
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || " /_-.".contains(c))
    {
        return None;
    }
    Some(s)
}

// ── Persistent classification cache ─────────────────────────────
//
// Remote providers cost money and latency per call. Classifications are
// deterministic for a given (name, extension), so we persist them in
// `~/.filejanitor/ai_cache.json` and only ask the API for misses.

const AI_CACHE_MAX: usize = 4000;

struct AiCache {
    map: HashMap<String, String>,
    order: VecDeque<String>,
}

static AI_CACHE: OnceLock<Mutex<AiCache>> = OnceLock::new();

fn cache_path() -> AppResultCompat<PathBuf> {
    crate::config::data_dir().map(|d| d.join("ai_cache.json"))
}

/// Small alias so the cache helpers don't need the full error enum.
type AppResultCompat<T> = Result<T, crate::config::AppError>;

fn ai_cache() -> MutexGuard<'static, AiCache> {
    AI_CACHE
        .get_or_init(|| {
            let cache = load_cache_from_disk();
            Mutex::new(cache)
        })
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

fn load_cache_from_disk() -> AiCache {
    let mut cache = AiCache {
        map: HashMap::new(),
        order: VecDeque::new(),
    };
    if let Ok(path) = cache_path() {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(map) = serde_json::from_str::<HashMap<String, String>>(&raw) {
                cache.map = map;
                cache.order = cache.map.keys().cloned().collect();
            }
        }
    }
    cache
}

fn flush_cache(cache: &AiCache) {
    let Ok(path) = cache_path() else { return };
    let tmp = path.with_extension("json.tmp");
    if serde_json::to_string_pretty(&cache.map)
        .ok()
        .and_then(|raw| std::fs::write(&tmp, raw).ok())
        .is_some()
    {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn cache_key(name: &str, ext: &str) -> String {
    format!("{}|{}", ext.to_lowercase(), name.to_lowercase())
}

/// Classify files through the persistent cache: hits are returned instantly,
/// misses go to the provider in one batch, and new answers are persisted.
pub fn classify_with_cache(
    provider: &dyn AiProvider,
    files: &[(String, String, u64)],
) -> Vec<Option<String>> {
    if !provider.cacheable() {
        return provider.classify_batch(files);
    }

    let mut cache = ai_cache();
    let mut out = Vec::with_capacity(files.len());
    let mut misses: Vec<(String, String, u64)> = Vec::new();
    let mut miss_idx: Vec<usize> = Vec::new();

    for (i, (name, ext, size)) in files.iter().enumerate() {
        let key = cache_key(name, ext);
        if let Some(cat) = cache.map.get(&key) {
            out.push(if cat == "unknown" { None } else { Some(cat.clone()) });
        } else {
            out.push(None);
            misses.push((name.clone(), ext.clone(), *size));
            miss_idx.push(i);
        }
    }

    if misses.is_empty() {
        return out;
    }

    // Ask the provider once for all misses, then fill the cache.
    let results = provider.classify_batch(&misses);
    let mut changed = false;
    for (res, idx) in results.into_iter().zip(miss_idx.into_iter()) {
        let key = cache_key(&files[idx].0, &files[idx].1);
        let stored = res.clone().unwrap_or_else(|| "unknown".into());
        if !cache.map.contains_key(&key) {
            cache.map.insert(key.clone(), stored);
            cache.order.push_back(key);
            changed = true;
        }
        out[idx] = res;
    }
    // Trim the oldest entries when the cache grows too large.
    while cache.order.len() > AI_CACHE_MAX {
        if let Some(old) = cache.order.pop_front() {
            cache.map.remove(&old);
        }
    }
    if changed {
        flush_cache(&cache);
    }
    out
}

// ── Factory ─────────────────────────────────────────────────────

pub fn create_provider(config: &AiProviderConfig) -> Box<dyn AiProvider> {
    match config {
        AiProviderConfig::Off => Box::new(NoopProvider), // user asked for no AI
        AiProviderConfig::Heuristic => Box::new(HeuristicProvider),
        AiProviderConfig::Llm {
            endpoint,
            api_key,
            model,
            key_stored,
        } => {
            let key = if *key_stored && api_key.is_empty() {
                // Key lives in the OS keychain
                crate::config::keychain_get("llm_api_key").unwrap_or_default()
            } else {
                api_key.clone()
            };
            Box::new(LlmProvider::new(endpoint.clone(), key, model.clone()))
        }
    }
}

/// Provider that does nothing — used when the user explicitly picks "off".
struct NoopProvider;

impl AiProvider for NoopProvider {
    fn name(&self) -> &str {
        "Off"
    }

    fn suggest_commit_message(&self, _branch: &str, _changed_files: &[String]) -> String {
        String::new()
    }

    fn classify_file(&self, _file_name: &str, _extension: &str, _size: u64) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_heuristic_classify_matches_categories() {
        let p = HeuristicProvider;
        assert_eq!(p.classify_file("a.pdf", "pdf", 10), Some("Docs/PDF".into()));
        assert_eq!(p.classify_file("a.csv", "csv", 10), Some("Docs/Sheets".into()));
        assert_eq!(
            p.classify_file("main.py", "py", 10),
            Some("Code/Python".into())
        );
        assert_eq!(p.classify_file("x.zzz", "zzz", 10), None);
        assert_eq!(p.classify_file("README", "", 10), Some("Docs/Text".into()));
    }

    #[test]
    fn test_heuristic_large_file_hint() {
        let p = HeuristicProvider;
        let huge = 100 * 1024 * 1024 + 1;
        assert_eq!(
            p.classify_file("a.pdf", "pdf", huge),
            Some("Docs/PDF/_large".into())
        );
    }

    #[test]
    fn test_off_provider_does_nothing() {
        let p = create_provider(&AiProviderConfig::Off);
        assert_eq!(p.name(), "Off");
        assert_eq!(p.suggest_commit_message("main", &["a.rs".into()]), "");
        assert_eq!(p.classify_file("a.pdf", "pdf", 10), None);
    }

    #[test]
    fn test_heuristic_commit_message_nonempty() {
        let p = HeuristicProvider;
        let msg = p.suggest_commit_message("main", &["src/a.rs".into()]);
        assert!(msg.contains("rust"), "msg should scope by extension: {msg}");
        assert!(!msg.is_empty());
    }

    #[test]
    fn test_heuristic_batch_matches_per_file() {
        let p = HeuristicProvider;
        let files = vec![
            ("a.pdf".to_string(), "pdf".to_string(), 10u64),
            ("b.py".to_string(), "py".to_string(), 20u64),
            ("c.zzz".to_string(), "zzz".to_string(), 5u64),
        ];
        let out = p.classify_batch(&files);
        assert_eq!(out, vec![Some("Docs/PDF".into()), Some("Code/Python".into()), None]);
    }

    #[test]
    fn test_sanitize_category_path() {
        assert_eq!(sanitize_category_path(" Docs/PDF "), Some("Docs/PDF".into()));
        assert_eq!(sanitize_category_path("/Docs/PDF/"), Some("Docs/PDF".into()));
        assert_eq!(sanitize_category_path("Docs/My Notes"), Some("Docs/My Notes".into()));
        // malicious / broken inputs are rejected
        assert_eq!(sanitize_category_path("../etc/passwd"), None);
        assert_eq!(sanitize_category_path("~/home"), None);
        assert_eq!(sanitize_category_path("/etc"), Some("etc".into()));
        assert_eq!(sanitize_category_path(""), None);
        assert_eq!(sanitize_category_path("C:\\Windows"), None);
        assert_eq!(sanitize_category_path("a/b:c"), None);
        assert_eq!(sanitize_category_path(&"x".repeat(100)), None);
    }

    #[test]
    fn test_cache_roundtrip_with_fake_provider() {
        // Isolated data dir so the real user cache is never touched.
        let _g = crate::config::TEST_DATA_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("FILEJANITOR_DATA_DIR", tmp.path());
        AI_CACHE.get_or_init(|| Mutex::new(AiCache { map: HashMap::new(), order: VecDeque::new() }));

        struct FakeLlm;
        impl AiProvider for FakeLlm {
            fn name(&self) -> &str {
                "LLM (remote)"
            }
            fn suggest_commit_message(&self, _b: &str, _f: &[String]) -> String {
                String::new()
            }
            fn classify_file(&self, n: &str, e: &str, _s: u64) -> Option<String> {
                if e == "pdf" {
                    Some("Docs/PDF".into())
                } else {
                    Some(format!("Custom/{n}"))
                }
            }
            fn classify_batch(&self, files: &[(String, String, u64)]) -> Vec<Option<String>> {
                files.iter().map(|(n, e, _)| self.classify_file(n, e, 0)).collect()
            }
            fn cacheable(&self) -> bool {
                true
            }
        }

        let provider = FakeLlm;
        let files = vec![
            ("a.pdf".to_string(), "pdf".to_string(), 1u64),
            ("b.pdf".to_string(), "pdf".to_string(), 2u64),
        ];
        let first = classify_with_cache(&provider, &files);
        assert_eq!(first, vec![Some("Docs/PDF".into()), Some("Docs/PDF".into())]);

        // Cache file should now exist on disk
        let path = cache_path().unwrap();
        assert!(path.exists(), "cache should be flushed to disk");

        // Second call must hit the cache (same answers, no provider round-trip)
        let second = classify_with_cache(&provider, &files);
        assert_eq!(second, first);
    }
}
