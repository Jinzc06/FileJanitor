use serde::{Deserialize, Serialize};

// ── AI Provider config ──────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum AiProviderConfig {
    Off,
    Heuristic,
    Llm {
        endpoint: String,
        api_key: String,
        model: String,
    },
}

impl Default for AiProviderConfig {
    fn default() -> Self {
        AiProviderConfig::Heuristic
    }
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
        let name_lower = file_name.to_lowercase();
        let ext_lower = extension.to_lowercase();

        // Map extension to category (extended from rules.rs)
        match ext_lower.as_str() {
            // Documents
            "pdf" => Some("Docs/PDF".into()),
            "doc" | "docx" => Some("Docs/Word".into()),
            "xls" | "xlsx" | "csv" => Some("Docs/Sheets".into()),
            "ppt" | "pptx" => Some("Docs/Slides".into()),
            "md" | "txt" | "rst" => Some("Docs/Text".into()),
            "tex" | "bib" => Some("Docs/Latex".into()),

            // Code
            "py" => Some("Code/Python".into()),
            "rs" => Some("Code/Rust".into()),
            "ts" | "tsx" => Some("Code/TypeScript".into()),
            "js" | "jsx" => Some("Code/JavaScript".into()),
            "c" | "h" => Some("Code/C".into()),
            "cpp" | "hpp" | "cc" | "cxx" => Some("Code/Cpp".into()),
            "java" => Some("Code/Java".into()),
            "go" => Some("Code/Go".into()),
            "ipynb" => Some("Code/Notebooks".into()),
            "sh" | "bash" | "zsh" => Some("Code/Scripts".into()),
            "sql" => Some("Code/SQL".into()),
            "html" | "htm" => Some("Code/Web".into()),
            "css" | "scss" | "less" => Some("Code/Styles".into()),
            "json" | "yaml" | "yml" | "toml" | "xml" => Some("Code/Config".into()),

            // Media
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" => Some("Media/Images".into()),
            "mp4" | "mov" | "avi" | "mkv" | "webm" => Some("Media/Videos".into()),
            "mp3" | "wav" | "flac" | "ogg" | "aac" | "m4a" => Some("Media/Audio".into()),

            // Archives
            "zip" | "tar" | "gz" | "bz2" | "xz" | "7z" | "rar" => Some("Archives".into()),

            // Data
            "log" => Some("Data/Logs".into()),
            "pkl" | "pickle" | "pt" | "onnx" | "bin" => Some("Data/Models".into()),
            "npy" | "npz" | "h5" | "hdf5" => Some("Data/Numeric".into()),

            _ => None,
        }
        // Override by name patterns when extension is unknown
        .or_else(|| {
            if name_lower.contains("readme") || name_lower.contains("changelog") {
                Some("Docs/Text".into())
            } else if name_lower.starts_with("makefile") || name_lower.starts_with("dockerfile") {
                Some("Code/Config".into())
            } else if name_lower.contains("license") {
                Some("Docs/Text".into())
            } else {
                None
            }
        })
        // Large files hint — mark for archive suggestion regardless of type
        .map(|cat| {
            if size > 100 * 1024 * 1024 {
                // > 100 MB
                format!("{}/_large", cat)
            } else {
                cat
            }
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
        AiProviderConfig::Off => Box::new(HeuristicProvider), // Off = use heuristic silently
        AiProviderConfig::Heuristic => Box::new(HeuristicProvider),
        AiProviderConfig::Llm {
            endpoint,
            api_key,
            model,
        } => Box::new(LlmProvider::new(endpoint.clone(), api_key.clone(), model.clone())),
    }
}