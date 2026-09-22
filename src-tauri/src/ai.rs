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
    ///
    /// Answer encoding for caching (see `classify_with_cache`):
    /// - `Some(category)` — a real answer worth persisting;
    /// - `Some("unknown")` — the provider really answered but could not
    ///   classify (safe to negative-cache);
    /// - `None` — the provider could not answer at all (transport failure);
    ///   callers must NOT persist this.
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

/// Append the `/_large` hint when a file is huge. Applied uniformly to every
/// provider's result so the persisted cache (which stores base categories
/// only) can never go stale on size, and heuristic/LLM behave identically.
fn with_size_hint(category: String, size: u64) -> String {
    if size > 100 * 1024 * 1024 && !category.ends_with("/_large") {
        format!("{category}/_large")
    } else {
        category
    }
}

pub struct HeuristicProvider;

impl AiProvider for HeuristicProvider {
    fn name(&self) -> &str {
        "Heuristic (local)"
    }

    fn suggest_commit_message(&self, branch: &str, changed_files: &[String]) -> String {
        if changed_files.is_empty() {
            return "chore: update".into();
        }

        let mut by_ext: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for f in changed_files {
            let ext = std::path::Path::new(f)
                .extension()
                .map(|e| e.to_str().unwrap_or(""))
                .unwrap_or("");
            *by_ext.entry(ext).or_default() += 1;
        }

        let (top_ext, _) = by_ext.iter().max_by_key(|(_, c)| *c).unwrap_or((&"", &0));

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

        let added = changed_files.iter().filter(|f| !f.contains("->")).count();

        let summary = if added == 1 {
            let name = changed_files[0]
                .rsplit('/')
                .next()
                .unwrap_or(&changed_files[0]);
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
        Some(with_size_hint(cat.to_string(), size))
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
                sanitize_category_path(&cat).map(|c| canonical_category(&c))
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

        // A single fixed token cap truncated any batch larger than ~100
        // files mid-JSON, silently degrading the WHOLE batch to heuristics.
        // Ask in chunks instead, with a reply budget sized to the chunk.
        const CHUNK_SIZE: usize = 60;
        let known = crate::categories::TABLE
            .iter()
            .map(|c| c.target)
            .collect::<Vec<_>>()
            .join(", ");

        let mut out = Vec::with_capacity(files.len());
        for chunk in files.chunks(CHUNK_SIZE) {
            let mut list = String::new();
            for (i, (name, _ext, _size)) in chunk.iter().enumerate() {
                list.push_str(&format!("{}. {}\n", i + 1, name));
            }
            let prompt = format!(
                "You are a file-categorization assistant. Classify each file into one of these folders:\n\
                 {known}\n\n\
                 Files:\n{list}\n\
                 Reply with ONLY a JSON array of category strings in the same order, \
                 e.g. [\"Docs/PDF\",\"Docs/Word\"]. Use \"unknown\" if unsure."
            );
            // ~1 category string ≈ 8 reply tokens; the budget scales with the
            // chunk so the JSON array can never be cut off mid-element.
            let max_tokens = (200 + chunk.len() * 16).min(4000) as u32;

            let parsed = self.chat(&prompt, max_tokens).ok().and_then(|raw| {
                // Tolerate code fences and prose around the JSON array.
                let start = raw.find('[')?;
                let end = raw.rfind(']')?;
                let slice = &raw[start..=end];
                serde_json::from_str::<Vec<String>>(slice).ok()
            });

            match parsed {
                Some(cats) => {
                    for (i, (_name, _ext, _size)) in chunk.iter().enumerate() {
                        // Keep the model's casing: known categories are
                        // normalized to the canonical table entry
                        // ("docs/pdf" → "Docs/PDF") so LLM and rule channels
                        // file into the same folders.
                        let cat = cats
                            .get(i)
                            .map(|c| c.trim())
                            .filter(|c| !c.eq_ignore_ascii_case("unknown"))
                            .and_then(sanitize_category_path)
                            .map(|c| canonical_category(&c));
                        // "unknown" or an unusable reply is a REAL negative
                        // answer (the model saw the file): sentinel it so the
                        // cache layer can negative-cache it, as opposed to
                        // None below which means transport failure.
                        out.push(cat.or_else(|| Some("unknown".into())));
                    }
                }
                None => {
                    // This chunk failed (network, parse, …). Report "no
                    // answer" per file: the cache layer falls back to local
                    // heuristics for this call only and persists nothing,
                    // so a transient outage can never pin wrong categories.
                    out.extend((0..chunk.len()).map(|_| None));
                }
            }
        }
        out
    }

    fn cacheable(&self) -> bool {
        true
    }

    fn test_connection(&self) -> Result<String, String> {
        match self.chat("Reply with exactly: OK", 8) {
            Ok(msg) => Ok(format!(
                "Connected to {} (model: {}) — responded \"{}\"",
                self.endpoint,
                self.model,
                msg.trim()
            )),
            Err(e) => Err(e),
        }
    }
}

impl LlmProvider {
    fn chat(&self, prompt: &str, max_tokens: u32) -> Result<String, String> {
        // One shared runtime for all LLM calls. Building a fresh runtime per
        // request costs thread spawns on every classification batch.
        static RUNTIME: OnceLock<Result<tokio::runtime::Runtime, String>> = OnceLock::new();
        let rt = RUNTIME
            .get_or_init(|| {
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .map_err(|e| format!("tokio: {e}"))
            })
            .as_ref()
            .map_err(|e| e.clone())?;

        rt.block_on(async {
            // Bounded timeouts: a hung endpoint must not occupy the blocking
            // worker indefinitely (there is no retry — failures fall back).
            let client = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .connect_timeout(std::time::Duration::from_secs(10))
                .build()
                .map_err(|e| format!("reqwest client: {e}"))?;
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

/// Map a sanitized category onto the canonical `categories::TABLE` entry
/// when it matches case-insensitively ("docs/pdf" → "Docs/PDF"), so the
/// LLM channel and the rule channel organize into the same folders.
/// Unknown-but-valid categories keep their original casing.
fn canonical_category(sanitized: &str) -> String {
    for rule in crate::categories::TABLE.iter() {
        if rule.target.eq_ignore_ascii_case(sanitized) {
            return rule.target.to_string();
        }
    }
    sanitized.to_string()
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
    let Ok(raw) = serde_json::to_string_pretty(&cache.map) else {
        return;
    };
    let _ = crate::config::atomic_write(&path, &raw);
}

fn cache_key(name: &str, ext: &str) -> String {
    format!("{}|{}", ext.to_lowercase(), name.to_lowercase())
}

/// Classify files through the persistent cache: hits are returned instantly,
/// misses go to the provider in one batch, and new answers are persisted.
///
/// Only real provider answers are persisted (including the "unknown"
/// negative); `None` answers (transport failures) get a local heuristic
/// bail-out for the current call and are never written to disk.
///
/// The global cache lock is only held for map reads/writes — never across
/// the provider call, so a slow network request cannot stall other callers.
pub fn classify_with_cache(
    provider: &dyn AiProvider,
    files: &[(String, String, u64)],
) -> Vec<Option<String>> {
    if !provider.cacheable() {
        return provider.classify_batch(files);
    }

    let heuristic_answer =
        |f: &(String, String, u64)| HeuristicProvider.classify_file(&f.0, &f.1, f.2);

    let mut out = Vec::with_capacity(files.len());
    let mut misses: Vec<(String, String, u64)> = Vec::new();
    let mut miss_idx: Vec<usize> = Vec::new();

    {
        let cache = ai_cache();
        for (i, file) in files.iter().enumerate() {
            let key = cache_key(&file.0, &file.1);
            if let Some(cat) = cache.map.get(&key) {
                if cat == "unknown" {
                    out.push(heuristic_answer(file));
                } else {
                    out.push(Some(with_size_hint(cat.clone(), file.2)));
                }
            } else {
                out.push(None);
                misses.push(file.clone());
                miss_idx.push(i);
            }
        }
    }

    if misses.is_empty() {
        return out;
    }

    // Ask the provider once for all misses (lock released), then fill the
    // cache (base categories only; the size hint is re-applied per call).
    let results = provider.classify_batch(&misses);

    let mut cache = ai_cache();
    let mut changed = false;
    for (res, idx) in results.into_iter().zip(miss_idx.into_iter()) {
        let file = &files[idx];
        let key = cache_key(&file.0, &file.1);
        match res {
            Some(cat) if cat == "unknown" => {
                if !cache.map.contains_key(&key) {
                    cache.map.insert(key.clone(), "unknown".into());
                    cache.order.push_back(key);
                    changed = true;
                }
                out[idx] = heuristic_answer(file);
            }
            Some(cat) => {
                if !cache.map.contains_key(&key) {
                    cache.map.insert(key.clone(), cat.clone());
                    cache.order.push_back(key);
                    changed = true;
                }
                out[idx] = Some(with_size_hint(cat, file.2));
            }
            None => {
                // Provider could not answer (network, …). Never persist —
                // otherwise one transient outage would pin the heuristic
                // answer for these names forever.
                out[idx] = heuristic_answer(file);
            }
        }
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
        assert_eq!(
            p.classify_file("a.csv", "csv", 10),
            Some("Docs/Sheets".into())
        );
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
        assert_eq!(
            out,
            vec![Some("Docs/PDF".into()), Some("Code/Python".into()), None]
        );
    }

    #[test]
    fn test_sanitize_category_path() {
        assert_eq!(
            sanitize_category_path(" Docs/PDF "),
            Some("Docs/PDF".into())
        );
        assert_eq!(
            sanitize_category_path("/Docs/PDF/"),
            Some("Docs/PDF".into())
        );
        assert_eq!(
            sanitize_category_path("Docs/My Notes"),
            Some("Docs/My Notes".into())
        );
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
    fn test_canonical_category_normalizes_case() {
        assert_eq!(canonical_category("docs/pdf"), "Docs/PDF");
        assert_eq!(canonical_category("DOCS/PDF"), "Docs/PDF");
        assert_eq!(canonical_category("Code/Python"), "Code/Python");
        // Unknown-but-valid categories keep their casing
        assert_eq!(canonical_category("Custom/XYZ"), "Custom/XYZ");
    }

    #[test]
    fn test_cache_roundtrip_with_fake_provider() {
        // Isolated data dir so the real user cache is never touched.
        let _g = crate::config::TEST_DATA_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("FILEJANITOR_DATA_DIR", tmp.path());
        AI_CACHE.get_or_init(|| {
            Mutex::new(AiCache {
                map: HashMap::new(),
                order: VecDeque::new(),
            })
        });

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
                files
                    .iter()
                    .map(|(n, e, _)| self.classify_file(n, e, 0))
                    .collect()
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
        assert_eq!(
            first,
            vec![Some("Docs/PDF".into()), Some("Docs/PDF".into())]
        );

        // Cache file should now exist on disk
        let path = cache_path().unwrap();
        assert!(path.exists(), "cache should be flushed to disk");

        // Second call must hit the cache (same answers, no provider round-trip)
        let second = classify_with_cache(&provider, &files);
        assert_eq!(second, first);
    }
}
