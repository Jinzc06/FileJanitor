use crate::config::{data_dir, AppError, AppResult};
use crate::indexer::{file_hash, find_git_root};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotMeta {
    pub id: String,
    pub label: String,
    pub created_at: String,
    pub root_hint: String,
    pub files: Vec<SnapshotFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotFile {
    pub original_path: String,
    pub stored_name: String,
    pub hash: String,
    pub size: u64,
}

fn snapshots_index() -> AppResult<PathBuf> {
    Ok(data_dir()?.join("snapshots_index.json"))
}

/// Serializes all read-modify-write cycles on the snapshot index so parallel
/// callers (e.g. tests, rapid UI actions) can never corrupt the file.
static INDEX_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn load_index() -> AppResult<Vec<SnapshotMeta>> {
    let path = snapshots_index()?;
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(&path)?;
    match serde_json::from_str(&raw) {
        Ok(items) => Ok(items),
        Err(e) => {
            // Corrupt index (e.g. crash mid-write, legacy parallel write).
            // Back it up for manual recovery, then start fresh.
            let backup = path.with_extension("json.corrupt");
            let _ = fs::copy(&path, &backup);
            let _ = fs::write(&path, "[]");
            eprintln!(
                "[filejanitor] snapshot index was corrupted ({e}); backed up to {}",
                backup.display()
            );
            Ok(Vec::new())
        }
    }
}

fn save_index(items: &[SnapshotMeta]) -> AppResult<()> {
    let path = snapshots_index()?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(items)?)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

pub fn list_snapshots() -> AppResult<Vec<SnapshotMeta>> {
    let mut items = load_index()?;
    items.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(items)
}

pub fn create_snapshot(paths: &[String], label: &str) -> AppResult<SnapshotMeta> {
    if paths.is_empty() {
        return Err(AppError::Message("No files selected for snapshot".into()));
    }

    let id = Uuid::new_v4().to_string();
    let snap_dir = data_dir()?.join("snapshots").join(&id);
    fs::create_dir_all(&snap_dir)?;

    let mut files = Vec::new();
    for (i, p) in paths.iter().enumerate() {
        let path = PathBuf::from(p);
        if !path.is_file() {
            continue;
        }
        // Skip git-tracked paths by default (hybrid rule)
        if find_git_root(&path).is_some() {
            continue;
        }
        let hash = file_hash(&path)?;
        let stored_name = format!("{:04}_{}", i, path.file_name().unwrap().to_string_lossy());
        let dest = snap_dir.join(&stored_name);
        fs::copy(&path, &dest)?;
        let size = fs::metadata(&path)?.len();
        files.push(SnapshotFile {
            original_path: path.to_string_lossy().to_string(),
            stored_name,
            hash,
            size,
        });
    }

    if files.is_empty() {
        let _ = fs::remove_dir_all(&snap_dir);
        return Err(AppError::Message(
            "No snapshottable files (all skipped or missing; Git paths are excluded by default)"
                .into(),
        ));
    }

    let meta = SnapshotMeta {
        id: id.clone(),
        label: if label.trim().is_empty() {
            format!("snapshot-{}", &id[..8])
        } else {
            label.to_string()
        },
        created_at: Utc::now().to_rfc3339(),
        root_hint: files
            .first()
            .map(|f| f.original_path.clone())
            .unwrap_or_default(),
        files,
    };

    {
        let _guard = INDEX_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut index = load_index()?;
        index.push(meta.clone());
        save_index(&index)?;
    }
    Ok(meta)
}

pub fn restore_snapshot(id: &str) -> AppResult<usize> {
    let index = load_index()?;
    let meta = index
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(|| AppError::Message("Snapshot not found".into()))?;

    let snap_dir = data_dir()?.join("snapshots").join(id);
    let mut restored = 0usize;
    for f in &meta.files {
        let src = snap_dir.join(&f.stored_name);
        let dest = PathBuf::from(&f.original_path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        if dest.exists() {
            let ext = dest
                .extension()
                .map(|e| e.to_string_lossy().to_string())
                .unwrap_or_default();
            let bak = if ext.is_empty() {
                PathBuf::from(format!("{}.bak-before-restore", dest.display()))
            } else {
                dest.with_extension(format!("{ext}.bak-before-restore"))
            };
            let _ = fs::rename(&dest, bak);
        }
        fs::copy(&src, &dest)?;
        restored += 1;
    }
    Ok(restored)
}

pub fn delete_snapshot(id: &str) -> AppResult<()> {
    let _guard = INDEX_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let mut index = load_index()?;
    let before = index.len();
    index.retain(|s| s.id != id);
    if index.len() == before {
        return Err(AppError::Message("Snapshot not found".into()));
    }
    save_index(&index)?;
    let snap_dir = data_dir()?.join("snapshots").join(id);
    if snap_dir.is_dir() {
        fs::remove_dir_all(&snap_dir)?;
    }
    Ok(())
}

#[allow(dead_code)]
pub fn snapshot_workspace_files(root: &Path, label: &str) -> AppResult<SnapshotMeta> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_file() {
            paths.push(p.to_string_lossy().to_string());
        }
    }
    create_snapshot(&paths, label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::{Mutex, OnceLock};

    /// Serializes snapshot tests: they share a process-wide data dir env var,
    /// so they must not run concurrently with each other.
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    /// Leaked temp dir used as the isolated FILEJANITOR_DATA_DIR for this
    /// test binary. Tests never touch the real `~/.filejanitor`.
    fn isolated_data_dir() -> &'static PathBuf {
        static DIR: OnceLock<PathBuf> = OnceLock::new();
        DIR.get_or_init(|| {
            let tmp = tempfile::tempdir().expect("tempdir");
            let path = tmp.path().to_path_buf();
            Box::leak(Box::new(tmp));
            path
        })
    }

    fn setup() -> MutexGuard<'static, ()> {
        let guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        std::env::set_var("FILEJANITOR_DATA_DIR", isolated_data_dir());
        guard
    }

    use std::sync::MutexGuard;

    #[test]
    fn test_create_and_list_snapshot() {
        let _g = setup();
        // Create temp files
        let dir = tempfile::tempdir().expect("tempdir");
        let f1 = dir.path().join("a.txt");
        let f2 = dir.path().join("b.txt");
        fs::write(&f1, b"hello").ok();
        fs::write(&f2, b"world").ok();

        let paths = vec![f1.to_string_lossy().to_string(), f2.to_string_lossy().to_string()];
        let meta = create_snapshot(&paths, "test-snap").expect("create snapshot");

        assert_eq!(meta.label, "test-snap");
        assert_eq!(meta.files.len(), 2);

        // List and find it
        let list = list_snapshots().expect("list snapshots");
        let found = list.iter().find(|s| s.id == meta.id);
        assert!(found.is_some(), "created snapshot should appear in list");
    }

    #[test]
    fn test_create_snapshot_empty_paths() {
        let _g = setup();
        let result = create_snapshot(&[], "empty");
        assert!(result.is_err(), "empty paths should error");
    }

    #[test]
    fn test_restore_snapshot() {
        let _g = setup();
        let dir = tempfile::tempdir().expect("tempdir");
        let f1 = dir.path().join("restore_test.txt");
        fs::write(&f1, b"original content").ok();

        let paths = vec![f1.to_string_lossy().to_string()];
        let meta = create_snapshot(&paths, "restore-snap").expect("create");

        // Modify the file
        fs::write(&f1, b"modified content").ok();

        // Restore
        let count = restore_snapshot(&meta.id).expect("restore");
        assert!(count > 0, "should restore at least one file");

        // Verify content
        let restored = fs::read_to_string(&f1).expect("read restored");
        assert_eq!(restored, "original content", "content should match original");
    }

    #[test]
    fn test_delete_snapshot() {
        let _g = setup();
        let dir = tempfile::tempdir().expect("tempdir");
        let f1 = dir.path().join("to_delete.txt");
        fs::write(&f1, b"data").ok();

        let meta =
            create_snapshot(&[f1.to_string_lossy().to_string()], "to-delete").expect("create");
        delete_snapshot(&meta.id).expect("delete");

        let list = list_snapshots().expect("list");
        assert!(
            list.iter().all(|s| s.id != meta.id),
            "deleted snapshot should be gone"
        );
        let snap_dir = data_dir()
            .expect("data dir")
            .join("snapshots")
            .join(&meta.id);
        assert!(!snap_dir.exists(), "snapshot folder should be removed");

        // Deleting again errors
        assert!(
            delete_snapshot(&meta.id).is_err(),
            "double delete should error"
        );
    }

    #[test]
    fn test_corrupt_index_recovers() {
        let _g = setup();
        let index_path = snapshots_index().expect("index path");
        fs::write(&index_path, "{ this is not valid json ]").ok();

        let list = list_snapshots().expect("corrupt index should recover");
        assert!(list.is_empty(), "recovered index should be empty");

        let backup = index_path.with_extension("json.corrupt");
        assert!(
            backup.exists(),
            "corrupt file should be backed up before reset"
        );

        // And the app keeps working afterwards
        let dir = tempfile::tempdir().expect("tempdir");
        let f1 = dir.path().join("after_corrupt.txt");
        fs::write(&f1, b"x").ok();
        let meta =
            create_snapshot(&[f1.to_string_lossy().to_string()], "after-corrupt").expect("create");
        assert_eq!(meta.files.len(), 1);
    }
}
