use serde::{Deserialize, Serialize};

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

        match self.chat(&prompt) {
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

        match self.chat(&prompt) {
            Ok(cat) if !cat.trim().is_empty() && cat.trim().to_lowercase() != "unknown" => {
                Some(cat.trim().to_string())
            }
            _ => {
                // fallback to heuristic
                HeuristicProvider.classify_file(file_name, extension, _size)
            }
        }
    }
}

impl LlmProvider {
    fn chat(&self, prompt: &str) -> Result<String, String> {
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
                "max_tokens": 200
            });

            let resp = client
                .post(&self.endpoint)
                .header("Authorization", format!("Bearer {}", self.api_key))
                .header("Content-Type", "application/json")
                .json(&body)
                .send()
                .await
                .map_err(|e| format!("LLM request failed: {e}"))?;

            let json: serde_json::Value =
                resp.json().await.map_err(|e| format!("LLM parse: {e}"))?;

            json["choices"][0]["message"]["content"]
                .as_str()
                .map(|s| s.to_string())
                .ok_or_else(|| "LLM response missing content".into())
        })
    }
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
}