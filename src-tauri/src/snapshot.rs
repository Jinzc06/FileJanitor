use crate::config::{data_dir, ensure_inside_workspace, AppError, AppResult, Workspace};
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

/// Validate everything up front (every destination still inside a registered
/// workspace, every stored copy present), then restore. Backups get numbered
/// names so repeated restores never overwrite each other.
pub fn restore_snapshot(id: &str, workspaces: &[Workspace]) -> AppResult<usize> {
    let index = load_index()?;
    let meta = index
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(|| AppError::Message("Snapshot not found".into()))?;

    let snap_dir = data_dir()?.join("snapshots").join(id);

    for f in &meta.files {
        ensure_inside_workspace(PathBuf::from(&f.original_path).as_path(), workspaces)?;
        if !snap_dir.join(&f.stored_name).exists() {
            return Err(AppError::Message(format!(
                "Stored copy missing (snapshot damaged): {}",
                f.stored_name
            )));
        }
    }

    let mut restored = 0usize;
    for f in &meta.files {
        let src = snap_dir.join(&f.stored_name);
        let dest = PathBuf::from(&f.original_path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        if dest.exists() {
            let bak = unique_backup(&dest);
            fs::rename(&dest, bak)?;
        }
        fs::copy(&src, &dest)?;
        restored += 1;
    }
    Ok(restored)
}

/// `name.bak-before-restore.ext`, `name.bak-before-restore-2.ext`, …
fn unique_backup(dest: &Path) -> PathBuf {
    let stem = dest
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let ext = dest
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_string()))
        .unwrap_or_default();
    let mut n = 0u32;
    loop {
        let name = if n == 0 {
            format!("{stem}.bak-before-restore{ext}")
        } else {
            format!("{stem}.bak-before-restore-{n}{ext}")
        };
        let candidate = dest.with_file_name(&name);
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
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

    fn setup() -> (MutexGuard<'static, ()>, MutexGuard<'static, ()>) {
        // Hold the crate-wide data-dir lock for the WHOLE test (env var is
        // process-global), then the snapshot-internal lock for ordering.
        let crate_lock = crate::config::TEST_DATA_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        std::env::set_var("FILEJANITOR_DATA_DIR", isolated_data_dir());
        (crate_lock, guard)
    }

    use std::sync::MutexGuard;

    fn workspace_for(dir: &std::path::Path) -> Vec<Workspace> {
        vec![Workspace {
            id: "test-ws".into(),
            name: "test".into(),
            path: dir.to_string_lossy().to_string(),
            created_at: String::new(),
        }]
    }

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
        let count = restore_snapshot(&meta.id, &workspace_for(dir.path())).expect("restore");
        assert!(count > 0, "should restore at least one file");

        // Verify content
        let restored = fs::read_to_string(&f1).expect("read restored");
        assert_eq!(restored, "original content", "content should match original");
    }

    #[test]
    fn test_restore_rejects_outside_workspace() {
        let _g = setup();
        let dir = tempfile::tempdir().expect("tempdir");
        let outside = tempfile::tempdir().expect("tempdir");
        let f1 = dir.path().join("secret.txt");
        fs::write(&f1, b"data").ok();

        let meta =
            create_snapshot(&[f1.to_string_lossy().to_string()], "ws-test").expect("create");

        // Restoring with a workspace that does NOT contain the file must fail
        // and must NOT modify the file.
        let result = restore_snapshot(&meta.id, &workspace_for(outside.path()));
        assert!(result.is_err(), "restore outside workspace should error");
        assert_eq!(
            fs::read_to_string(&f1).unwrap(),
            "data",
            "file must be untouched on validation failure"
        );
    }

    #[test]
    fn test_repeated_restore_keeps_numbered_backups() {
        let _g = setup();
        let dir = tempfile::tempdir().expect("tempdir");
        let f1 = dir.path().join("a.txt");
        fs::write(&f1, b"v1").ok();

        let meta =
            create_snapshot(&[f1.to_string_lossy().to_string()], "bak-test").expect("create");

        // Restore once → v1 replaces v2, backup of v2 created
        fs::write(&f1, b"v2").ok();
        restore_snapshot(&meta.id, &workspace_for(dir.path())).expect("restore 1");
        // Restore again → must NOT overwrite the first backup
        fs::write(&f1, b"v3").ok();
        restore_snapshot(&meta.id, &workspace_for(dir.path())).expect("restore 2");

        let bak1 = dir.path().join("a.bak-before-restore.txt");
        let bak2 = dir.path().join("a.bak-before-restore-1.txt");
        assert!(bak1.exists(), "first backup should exist");
        assert!(bak2.exists(), "second backup should have a unique name");
        assert_eq!(fs::read_to_string(&bak1).unwrap(), "v2");
        assert_eq!(fs::read_to_string(&bak2).unwrap(), "v3");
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
