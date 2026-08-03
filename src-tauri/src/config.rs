use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

const KEYCHAIN_SERVICE: &str = "com.ustc.filejanitor";

#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

pub type AppResult<T> = Result<T, AppError>;

/// Resolve the FileJanitor data directory.
///
/// `FILEJANITOR_DATA_DIR` overrides the default `~/.filejanitor` (used by tests
/// to isolate from real user data).
pub fn data_dir() -> AppResult<PathBuf> {
    let dir = match std::env::var_os("FILEJANITOR_DATA_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => dirs_home()?.join(".filejanitor"),
    };
    fs::create_dir_all(&dir)?;
    fs::create_dir_all(dir.join("snapshots"))?;
    Ok(dir)
}

fn dirs_home() -> AppResult<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| AppError::Message("HOME not set".into()))
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppConfig {
    pub workspaces: Vec<Workspace>,
    pub auto_snapshot_before_organize: bool,
    pub ai_enabled: bool,
    #[serde(default)]
    pub ai_provider: crate::ai::AiProviderConfig,
    /// Custom organize rules. `None` = use the built-in category table.
    #[serde(default)]
    pub organize_rules: Option<Vec<crate::rules::OrganizeRule>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub path: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UndoLog {
    pub entries: Vec<UndoEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoEntry {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub created_at: String,
    pub moves: Vec<MoveRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveRecord {
    pub from: String,
    pub to: String,
}

pub fn config_path() -> AppResult<PathBuf> {
    Ok(data_dir()?.join("config.json"))
}

pub fn undo_path() -> AppResult<PathBuf> {
    Ok(data_dir()?.join("undo.json"))
}

pub fn load_config() -> AppResult<AppConfig> {
    let path = config_path()?;
    if !path.exists() {
        let cfg = AppConfig {
            auto_snapshot_before_organize: true,
            ai_enabled: false,
            ..Default::default()
        };
        save_config(&cfg)?;
        return Ok(cfg);
    }
    let raw = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

/// Atomically persist a file: write to a sibling temp file, then rename over.
fn atomic_write(path: &Path, raw: &str) -> AppResult<()> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, raw)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn save_config(cfg: &AppConfig) -> AppResult<()> {
    let path = config_path()?;
    atomic_write(&path, &serde_json::to_string_pretty(cfg)?)
}

pub fn load_undo() -> AppResult<UndoLog> {
    let path = undo_path()?;
    if !path.exists() {
        return Ok(UndoLog::default());
    }
    let raw = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

pub fn save_undo(log: &UndoLog) -> AppResult<()> {
    let path = undo_path()?;
    atomic_write(&path, &serde_json::to_string_pretty(log)?)
}

pub fn is_forbidden_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s == "/" || s == "/System" || s.starts_with("/System/") {
        return true;
    }
    if let Ok(home) = dirs_home() {
        if path == home {
            return true;
        }
    }
    false
}

pub fn ensure_inside_workspace(path: &Path, workspaces: &[Workspace]) -> AppResult<()> {
    let canonical = path
        .canonicalize()
        .unwrap_or_else(|_| path.to_path_buf());
    for ws in workspaces {
        let root = PathBuf::from(&ws.path);
        let root = root.canonicalize().unwrap_or(root);
        if canonical.starts_with(&root) {
            return Ok(());
        }
    }
    Err(AppError::Message(
        "Path is outside registered workspaces".into(),
    ))
}

/// Move a file, falling back to copy+remove when the rename crosses
/// filesystem boundaries (EXDEV) so cross-volume moves still work.
pub fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(18) => {
            fs::copy(from, to)?;
            fs::remove_file(from)?;
            Ok(())
        }
        Err(e) => Err(e),
    }
}

// ── System keychain (API key storage) ───────────────────────────
//
// The LLM API key is stored in the OS keychain when available; if the
// keychain is unavailable we fall back to keeping the key in config.json.

pub fn keychain_set(account: &str, value: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYCHAIN_SERVICE, account).map_err(|e| e.to_string())?;
    entry.set_password(value).map_err(|e| e.to_string())
}

pub fn keychain_get(account: &str) -> Option<String> {
    keyring::Entry::new(KEYCHAIN_SERVICE, account)
        .ok()
        .and_then(|e| e.get_password().ok())
}

pub fn keychain_delete(account: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYCHAIN_SERVICE, account).map_err(|e| e.to_string())?;
    entry.delete_credential().map_err(|e| e.to_string())
}

/// Serializes every test that mutates FILEJANITOR_DATA_DIR across all
/// modules (ai cache, snapshot, config roundtrip) — env vars are
/// process-global, so parallel tests would stomp each other.
#[cfg(test)]
pub(crate) static TEST_DATA_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_is_forbidden_root() {
        assert!(is_forbidden_path(Path::new("/")));
        assert!(is_forbidden_path(Path::new("/System")));
        assert!(is_forbidden_path(Path::new("/System/Library")));
    }

    #[test]
    fn test_is_forbidden_home() {
        let home = std::env::var_os("HOME").expect("HOME should be set");
        assert!(is_forbidden_path(Path::new(&home)));
    }

    #[test]
    fn test_normal_path_not_forbidden() {
        assert!(!is_forbidden_path(Path::new("/Users")));
        assert!(!is_forbidden_path(Path::new("/tmp")));
        assert!(!is_forbidden_path(Path::new("/opt")));
    }
}
