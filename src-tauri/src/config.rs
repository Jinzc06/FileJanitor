use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};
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
    // `HOME` is conventional on Unix and in shells, while a Windows app
    // launched from Explorer normally receives `USERPROFILE` instead.
    let keys: &[&str] = if cfg!(windows) {
        &["USERPROFILE", "HOME"]
    } else {
        &["HOME", "USERPROFILE"]
    };
    for key in keys {
        if let Some(value) = std::env::var_os(key).filter(|value| !value.is_empty()) {
            return Ok(PathBuf::from(value));
        }
    }

    #[cfg(windows)]
    if let (Some(drive), Some(path)) = (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH"))
    {
        return Ok(PathBuf::from(format!(
            "{}{}",
            drive.to_string_lossy(),
            path.to_string_lossy()
        )));
    }

    Err(AppError::Message(
        "HOME/USERPROFILE not set; cannot locate the FileJanitor data directory".into(),
    ))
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
    /// Privacy exclusions. Absolute paths hide the path (and its subtree for
    /// directories); anything else is a wildcard pattern matched against
    /// file/dir names. Excluded entries are invisible to every scan: they are
    /// never listed, read, hashed, snapshotted, or sent to an AI provider.
    #[serde(default)]
    pub privacy_excludes: Vec<String>,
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
    /// Workspace display name at record time (survives workspace removal).
    #[serde(default)]
    pub workspace_name: Option<String>,
    /// Workspace root at record time. When the workspace is later removed,
    /// undo falls back to containing paths within this recorded root.
    #[serde(default)]
    pub workspace_path: Option<String>,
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

/// Persist a file through a sibling temp file.
///
/// The temp name is unique per call: two concurrent writers must never share
/// one tmp file, or the second rename fails after the first one landed.
/// Unix `rename` replaces an existing file, but Windows does not. Remove the
/// old target first on Windows so config writes work after the initial config
/// has been created (for example, when adding the first workspace).
pub(crate) fn atomic_write(path: &Path, raw: &str) -> AppResult<()> {
    let base = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "state".into());
    let tmp = path.with_file_name(format!(".{base}.{}.tmp", uuid::Uuid::new_v4()));
    fs::write(&tmp, raw)?;
    // Owner-only: these files may carry sensitive data (the keychain-fallback
    // API key lives in config.json; undo paths reveal directory layouts).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    #[cfg(windows)]
    if path.exists() {
        fs::remove_file(path)?;
    }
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

/// Serialize read-modify-write cycles on the respective state files. Plain
/// loads can stay lock-free — `atomic_write` keeps every on-disk version
/// complete — but any load→mutate→save sequence must hold the matching lock,
/// or two concurrent commands silently drop each other's updates (commands
/// really do run concurrently: sync and async handlers share the runtime).
pub(crate) static CONFIG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
pub(crate) static UNDO_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// History cap for the undo log.
pub(crate) const UNDO_LIMIT: usize = 50;

/// Append an entry to the undo log under the undo lock, trimming history to
/// `UNDO_LIMIT`. Every mutating command funnels through here so both the cap
/// and the read-modify-write cycle live in exactly one place.
pub fn push_undo_entry(entry: UndoEntry) -> AppResult<()> {
    let _guard = UNDO_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut log = load_undo()?;
    log.entries.push(entry);
    if log.entries.len() > UNDO_LIMIT {
        let skip = log.entries.len() - UNDO_LIMIT;
        log.entries = log.entries.split_off(skip);
    }
    save_undo(&log)
}

pub fn is_forbidden_path(path: &Path) -> bool {
    // Filesystem roots ("/" on Unix, "C:\" on Windows) can never be registered as a workspace:
    // a root has no parent, so organizing it would sweep the entire volume.
    if path.parent().is_none() {
        return true;
    }
    let s = path.to_string_lossy();
    // macOS/Unix system locations. `/private/etc` is where `/etc` resolves.
    // `/private/var` is deliberately NOT listed: macOS tempdirs live under it.
    for prefix in [
        "/System",
        "/usr",
        "/bin",
        "/sbin",
        "/etc",
        "/private/etc",
        "/Library",
    ] {
        if s == prefix || s.starts_with(&format!("{prefix}/")) {
            return true;
        }
    }
    if let Ok(home) = dirs_home() {
        if path == home {
            return true;
        }
    }
    // Windows system directory (e.g. C:\Windows), when the env var is set.
    #[cfg(windows)]
    if let Some(sysroot) = std::env::var_os("SystemRoot") {
        let sysroot = PathBuf::from(sysroot);
        if path == sysroot || path.starts_with(&sysroot) {
            return true;
        }
    }
    false
}

/// Canonicalize a path even when its final components do not exist yet.
/// This keeps a canonical workspace root comparable with a planned target
/// and also resolves symlinks in the existing parent portion.
fn canonicalize_for_containment(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }

    let mut missing: Vec<OsString> = Vec::new();
    let mut existing = path;
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        missing.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            break;
        };
        if parent == existing {
            break;
        }
        existing = parent;
    }

    let mut canonical = existing
        .canonicalize()
        .unwrap_or_else(|_| existing.to_path_buf());
    for name in missing.iter().rev() {
        match Path::new(name).components().next() {
            Some(Component::ParentDir) => {
                canonical.pop();
            }
            Some(Component::CurDir) => {}
            Some(Component::Normal(component)) => canonical.push(component),
            _ => canonical.push(name),
        }
    }
    canonical
}

pub fn ensure_inside_workspace(path: &Path, workspaces: &[Workspace]) -> AppResult<()> {
    let canonical = canonicalize_for_containment(path);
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

/// Contain `path` within one specific root. Used to undo operations whose
/// workspace has since been removed: the recorded workspace root is then the
/// only trustworthy boundary.
pub fn ensure_inside_root(path: &Path, root: &Path) -> AppResult<()> {
    let canonical = canonicalize_for_containment(path);
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    if canonical.starts_with(&root) {
        Ok(())
    } else {
        Err(AppError::Message(format!(
            "Path escapes the recorded workspace root: {}",
            path.display()
        )))
    }
}

// ── Privacy exclusions ──────────────────────────────────────────

/// Case-insensitive wildcard match with `*` (any run) and `?` (exactly one
/// character). No `**` or character classes — privacy patterns must stay
/// predictable. CJK characters match per character.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (usize::MAX, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = pi;
            mark = ti;
            pi += 1;
        } else if star != usize::MAX {
            pi = star + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Does `path` fall under a privacy exclusion? Two entry kinds:
/// - absolute path: the path itself plus everything inside it (a directory
///   entry excludes the whole subtree);
/// - otherwise: a wildcard pattern matched against the entry's own name,
///   so `*.pem` or `*密码*` hit in any directory, files and dirs alike.
pub fn privacy_excluded(excludes: &[String], path: &Path) -> bool {
    for ex in excludes {
        let ex = ex.trim();
        if ex.is_empty() {
            continue;
        }
        if Path::new(ex).is_absolute() {
            let base = Path::new(ex);
            if path == base || path.starts_with(base) {
                return true;
            }
        } else if let Some(name) = path.file_name() {
            if wildcard_match(ex, &name.to_string_lossy()) {
                return true;
            }
        }
    }
    false
}

/// Canonicalize absolute-path exclusion entries at write time. File dialogs
/// resolve symlinks (e.g. `/private/tmp` on macOS) while scans walk the
/// workspace root's resolved paths; storing the resolved form keeps both
/// sides comparable. Wildcard entries and non-existent paths are left as-is.
pub fn canonicalize_excludes(list: &[String]) -> Vec<String> {
    list.iter()
        .map(|e| {
            let p = Path::new(e);
            if p.is_absolute() {
                if let Ok(resolved) = p.canonicalize() {
                    return resolved.to_string_lossy().to_string();
                }
            }
            e.clone()
        })
        .collect()
}

/// Privacy check for a caller-supplied path (command entry points): resolve
/// the path first so an entry stored in canonical form also catches a lexical
/// spelling of the same location (`/var/...` vs `/private/var/...` on macOS).
/// The hot scan filters keep using `privacy_excluded` directly — their walk
/// paths already share the (canonicalized) workspace root's spelling.
pub fn privacy_excluded_path(excludes: &[String], path: &Path) -> bool {
    if privacy_excluded(excludes, path) {
        return true;
    }
    let canonical = canonicalize_for_containment(path);
    canonical != path && privacy_excluded(excludes, &canonical)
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
    fn test_is_forbidden_system_dirs() {
        for p in [
            "/usr",
            "/usr/bin",
            "/bin",
            "/sbin",
            "/etc",
            "/private/etc",
            "/Library",
        ] {
            assert!(is_forbidden_path(Path::new(p)), "{p} must be forbidden");
        }
        // Home subtrees stay allowed — that is where workspaces live.
        assert!(!is_forbidden_path(Path::new("/private/var/folders/xyz")));
    }

    #[test]
    fn test_is_forbidden_home() {
        let home = dirs_home().expect("a home directory should be set");
        assert!(is_forbidden_path(&home));
    }

    #[test]
    fn test_normal_path_not_forbidden() {
        assert!(!is_forbidden_path(Path::new("/Users")));
        assert!(!is_forbidden_path(Path::new("/tmp")));
        assert!(!is_forbidden_path(Path::new("/opt")));
    }

    #[test]
    fn test_atomic_write_replaces_existing_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("state.json");
        fs::write(&path, "old").expect("write initial file");

        atomic_write(&path, "new").expect("replace existing file");

        assert_eq!(fs::read_to_string(path).expect("read replaced file"), "new");
        // No temp siblings may linger after a successful write.
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .expect("read dir")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "tmp files must be renamed away");
    }

    #[test]
    fn test_canonicalize_excludes_resolves_symlinks() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("private");
        fs::create_dir_all(&target).expect("mkdir");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, dir.path().join("alias")).expect("symlink");

        let list = vec![
            dir.path().join("alias").to_string_lossy().to_string(),
            "*.pem".to_string(),
            "/nonexistent/absolute/path".to_string(),
        ];
        let out = canonicalize_excludes(&list);
        // The symlink entry resolves to its target…
        #[cfg(unix)]
        assert_eq!(
            out[0],
            target.canonicalize().unwrap().to_string_lossy().to_string()
        );
        // …while wildcards and missing paths pass through untouched.
        assert_eq!(out[1], "*.pem");
        assert_eq!(out[2], "/nonexistent/absolute/path");
    }

    #[test]
    fn test_push_undo_entry_trims_to_limit() {
        let _g = TEST_DATA_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let tmp = tempfile::tempdir().expect("tempdir");
        std::env::set_var("FILEJANITOR_DATA_DIR", tmp.path());

        for i in 0..(UNDO_LIMIT + 10) {
            push_undo_entry(UndoEntry {
                id: format!("e{i}"),
                kind: "organize".into(),
                workspace_id: None,
                workspace_name: None,
                workspace_path: None,
                created_at: String::new(),
                moves: vec![],
            })
            .expect("push");
        }
        let log = load_undo().expect("load");
        assert_eq!(log.entries.len(), UNDO_LIMIT);
        assert_eq!(
            log.entries.last().unwrap().id,
            format!("e{}", UNDO_LIMIT + 9)
        );
        assert_eq!(log.entries.first().unwrap().id, "e10", "oldest trimmed");
    }

    #[test]
    fn test_containment_handles_missing_children() {
        let inside = tempfile::tempdir().expect("inside tempdir");
        let outside = tempfile::tempdir().expect("outside tempdir");
        let workspace = Workspace {
            id: "test".into(),
            name: "test".into(),
            path: inside.path().to_string_lossy().to_string(),
            created_at: String::new(),
        };

        ensure_inside_workspace(&inside.path().join("not-created"), &[workspace.clone()])
            .expect("missing child inside workspace should be accepted");
        assert!(
            ensure_inside_workspace(&outside.path().join("not-created"), &[workspace]).is_err()
        );
    }

    #[test]
    fn test_ensure_inside_root() {
        let root = tempfile::tempdir().expect("tempdir");
        let inside = root.path().join("sub/file.txt");
        ensure_inside_root(&inside, root.path()).expect("inside path accepted");
        let outside = tempfile::tempdir().expect("tempdir");
        assert!(ensure_inside_root(&outside.path().join("x.txt"), root.path()).is_err());
        // Traversal must not escape the recorded root
        let escape = root.path().join("..").join("escape.txt");
        assert!(ensure_inside_root(&escape, root.path()).is_err());
    }

    #[test]
    fn test_wildcard_match() {
        assert!(wildcard_match("*.pem", "key.pem"));
        assert!(wildcard_match("*.PEM", "KEY.pem"), "case-insensitive");
        assert!(!wildcard_match("*.pem", "key.pem.bak"));
        assert!(wildcard_match("a?c", "abc"));
        assert!(!wildcard_match("a?c", "abbc"));
        assert!(wildcard_match("*密码*", "期末密码学笔记.pdf"));
        assert!(wildcard_match("密码*", "密码表.xlsx"));
        assert!(!wildcard_match("密码*", "我的密码")); // prefix pattern needs the star
        assert!(wildcard_match("exact.txt", "exact.txt"));
        assert!(!wildcard_match("exact.txt", "other.txt"));
        assert!(wildcard_match("*", "anything"));
        assert!(wildcard_match("", ""));
        assert!(!wildcard_match("", "x"));
    }

    #[test]
    fn test_privacy_excluded_paths_and_patterns() {
        let ex = vec![
            "/data/private".to_string(),
            "/data/keys/id_rsa".to_string(),
            "*.pem".to_string(),
            "*密码*".to_string(),
        ];
        // Path entries: the dir itself, its subtree, the exact file…
        assert!(privacy_excluded(&ex, Path::new("/data/private")));
        assert!(privacy_excluded(
            &ex,
            Path::new("/data/private/deep/secret.pdf")
        ));
        assert!(privacy_excluded(&ex, Path::new("/data/keys/id_rsa")));
        // …but not sibling names that merely share a prefix component.
        assert!(!privacy_excluded(&ex, Path::new("/data/private-x/ok.pdf")));
        assert!(!privacy_excluded(&ex, Path::new("/data/keys/id_rsa.pub")));
        // Name patterns hit in any directory.
        assert!(privacy_excluded(&ex, Path::new("/anywhere/cert.pem")));
        assert!(privacy_excluded(&ex, Path::new("/a/b/数据库密码.xlsx")));
        assert!(!privacy_excluded(&ex, Path::new("/a/b/notes.txt")));
        assert!(!privacy_excluded(&[], Path::new("/data/private/x")));
    }
}
