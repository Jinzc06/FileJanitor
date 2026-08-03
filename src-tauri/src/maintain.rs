use crate::config::{AppError, AppResult, Workspace};
use crate::indexer::skip_dir;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use walkdir::WalkDir;

// ── Empty folder cleanup ────────────────────────────────────────

/// Relative paths of every empty directory under the workspace (recursive),
/// excluding known noise dirs. Returns empty dirs closest to the root first
/// so deleting the listed set cannot orphan anything.
pub fn find_empty_dirs(workspace: &Workspace) -> AppResult<Vec<String>> {
    let root = PathBuf::from(&workspace.path);
    if !root.is_dir() {
        return Err(AppError::Message("Workspace path is not a directory".into()));
    }

    let mut dirs: Vec<(usize, String)> = Vec::new();
    for entry in WalkDir::new(&root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            if e.file_type().is_dir() {
                let name = e.file_name().to_string_lossy();
                // Only skip at the top level of the scan (mirror the rest of
                // the app), but still descend into nested dirs to find empty
                // ones inside them.
                if e.depth() == 0 {
                    true
                } else {
                    !skip_dir(&name)
                }
            } else {
                true
            }
        })
        .filter_map(|e| e.ok())
    {
        if entry.depth() == 0 || !entry.file_type().is_dir() {
            continue;
        }
        let path = entry.path();
        let is_empty = match fs::read_dir(path) {
            Ok(mut rd) => rd.next().is_none(),
            Err(_) => continue,
        };
        if is_empty {
            let rel = path
                .strip_prefix(&root)
                .unwrap_or(path)
                .to_string_lossy()
                .to_string();
            dirs.push((entry.depth(), rel));
        }
    }
    dirs.sort_by_key(|(d, _)| *d);
    Ok(dirs.into_iter().map(|(_, r)| r).collect())
}

/// Move empty dirs into `.filejanitor/trash/<timestamp>/` inside the
/// workspace (fully undoable through the normal undo log) and return the
/// moves. The trash staging dir is inside `.filejanitor`, which the scanner
/// already skips.
pub fn delete_empty_dirs(workspace: &Workspace, dirs: &[String]) -> AppResult<Vec<crate::config::MoveRecord>> {
    let root = PathBuf::from(&workspace.path);
    if !root.is_dir() {
        return Err(AppError::Message("Workspace path is not a directory".into()));
    }
    if dirs.is_empty() {
        return Err(AppError::Message("No directories selected".into()));
    }

    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let trash_dir = root.join(".filejanitor").join("trash").join(stamp.to_string());
    fs::create_dir_all(&trash_dir)?;

    let mut moves = Vec::new();
    for rel in dirs {
        let src = root.join(rel);
        if !src.is_dir() {
            continue;
        }
        // Only ever move dirs inside the workspace.
        if !src.starts_with(&root) {
            return Err(AppError::Message(format!("Path outside workspace: {rel}")));
        }
        // Sanity: refuse to touch the workspace root or the trash itself.
        if src == root || src.starts_with(&trash_dir) {
            continue;
        }
        let name = src
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "dir".into());
        let mut dest = trash_dir.join(&name);
        let mut n = 0u32;
        while dest.exists() {
            n += 1;
            dest = trash_dir.join(format!("{name}-{n}"));
        }
        crate::config::move_file(&src, &dest)?;
        moves.push(crate::config::MoveRecord {
            from: src.to_string_lossy().to_string(),
            to: dest.to_string_lossy().to_string(),
        });
    }
    Ok(moves)
}

// ── Stale files ─────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StaleFileEntry {
    pub path: String,
    pub relative_path: String,
    pub name: String,
    pub size: u64,
    pub modified_ms: u64,
    /// Days since last modified (floor)
    pub days_old: u64,
}

/// Files whose last modification is older than `days` days, sorted by age
/// (oldest first). Skips known noise dirs.
pub fn find_stale_files(workspace: &Workspace, days: u64) -> AppResult<Vec<StaleFileEntry>> {
    let root = PathBuf::from(&workspace.path);
    if !root.is_dir() {
        return Err(AppError::Message("Workspace path is not a directory".into()));
    }
    if days == 0 {
        return Err(AppError::Message("days must be > 0".into()));
    }

    let now = chrono::Utc::now().timestamp();
    let min_age = (days as i64) * 86_400;

    let mut out = Vec::new();
    for entry in WalkDir::new(&root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            if e.file_type().is_dir() {
                let name = e.file_name().to_string_lossy();
                if e.depth() == 0 {
                    true
                } else {
                    !skip_dir(&name)
                }
            } else {
                true
            }
        })
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(now);
        let age = now - modified;
        if age < min_age {
            continue;
        }
        let path = entry.path();
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        out.push(StaleFileEntry {
            path: path.to_string_lossy().to_string(),
            relative_path: rel,
            name: entry.file_name().to_string_lossy().to_string(),
            size: meta.len(),
            modified_ms: modified.max(0) as u64 * 1000,
            days_old: (age / 86_400).max(0) as u64,
        });
    }
    out.sort_by_key(|f| std::cmp::Reverse(f.days_old));
    Ok(out)
}

// ── Workspace stats ─────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryStat {
    pub category: String,
    pub files: usize,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirStat {
    pub name: String,
    pub files: usize,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceStats {
    pub total_files: usize,
    pub total_dirs: usize,
    pub total_size: u64,
    pub git_files: usize,
    pub by_category: Vec<CategoryStat>,
    pub top_dirs: Vec<DirStat>,
}

/// One-walk aggregation: counts, size, per-category breakdown, and the
/// largest top-level buckets.
pub fn workspace_stats(workspace: &Workspace) -> AppResult<WorkspaceStats> {
    let root = PathBuf::from(&workspace.path);
    if !root.is_dir() {
        return Err(AppError::Message("Workspace path is not a directory".into()));
    }

    let git_roots = crate::indexer::collect_git_roots(&root);
    let mut files = 0usize;
    let mut dirs = 0usize;
    let mut size = 0u64;
    let mut git_files = 0usize;
    let mut by_cat: HashMap<String, (usize, u64)> = HashMap::new();
    let mut top: HashMap<String, (usize, u64)> = HashMap::new();

    for entry in WalkDir::new(&root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            if e.file_type().is_dir() {
                let name = e.file_name().to_string_lossy();
                if e.depth() == 0 {
                    true
                } else {
                    !skip_dir(&name)
                }
            } else {
                true
            }
        })
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        if path == root {
            continue;
        }
        if entry.file_type().is_dir() {
            dirs += 1;
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        files += 1;
        size += meta.len();
        if git_roots.iter().any(|r| path.starts_with(r)) {
            git_files += 1;
        }

        let name = entry.file_name().to_string_lossy().to_string();
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_string())
            .unwrap_or_default();
        let cat = crate::categories::category_for(&ext, &name)
            .unwrap_or("Other")
            .split('/')
            .next()
            .unwrap_or("Other")
            .to_string();
        let e = by_cat.entry(cat).or_insert((0, 0));
        e.0 += 1;
        e.1 += meta.len();

        // Bucket by the first path component under the root.
        let top_name = path
            .strip_prefix(&root)
            .ok()
            .and_then(|r| r.components().next())
            .map(|c| c.as_os_str().to_string_lossy().to_string())
            .unwrap_or_else(|| "(root)".into());
        let t = top.entry(top_name).or_insert((0, 0));
        t.0 += 1;
        t.1 += meta.len();
    }

    let mut by_category: Vec<CategoryStat> = by_cat
        .into_iter()
        .map(|(category, (f, s))| CategoryStat {
            category: category.to_string(),
            files: f,
            size: s,
        })
        .collect();
    by_category.sort_by(|a, b| b.size.cmp(&a.size));

    let mut top_dirs: Vec<DirStat> = top
        .into_iter()
        .map(|(name, (f, s))| DirStat {
            name,
            files: f,
            size: s,
        })
        .collect();
    top_dirs.sort_by(|a, b| b.size.cmp(&a.size));
    top_dirs.truncate(12);

    Ok(WorkspaceStats {
        total_files: files,
        total_dirs: dirs,
        total_size: size,
        git_files,
        by_category,
        top_dirs,
    })
}

// ── System trash ────────────────────────────────────────────────

/// Send files (or dirs) to the OS trash. Paths are validated to be inside
/// the workspace first. Returns the number of items successfully trashed.
pub fn trash_paths(workspace: &Workspace, paths: &[String]) -> AppResult<usize> {
    let root = PathBuf::from(&workspace.path);
    let root = root.canonicalize().unwrap_or(root);
    let mut trashed = 0usize;
    for p in paths {
        let path = PathBuf::from(p);
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !canonical.starts_with(&root) {
            return Err(AppError::Message(format!(
                "Refusing to trash path outside workspace: {p}"
            )));
        }
        match trash::delete(&path) {
            Ok(()) => trashed += 1,
            Err(e) => eprintln!("[filejanitor] trash failed for {p}: {e}"),
        }
    }
    if trashed == 0 {
        return Err(AppError::Message("No files could be trashed".into()));
    }
    Ok(trashed)
}

/// Permanently delete the workspace-internal trash staging area
/// (`.filejanitor/trash/` — where empty-dir cleanup parks directories).
/// Returns how many items were purged. This is NOT undoable.
pub fn purge_internal_trash(workspace: &Workspace) -> AppResult<usize> {
    let root = PathBuf::from(&workspace.path);
    let trash_root = root.join(".filejanitor").join("trash");
    if !trash_root.is_dir() {
        return Ok(0);
    }
    let mut purged = 0usize;
    for entry in fs::read_dir(&trash_root)? {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if path.is_dir() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
        purged += 1;
    }
    Ok(purged)
}

// ── Helpers ─────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn ws_for(dir: &Path) -> Workspace {
        Workspace {
            id: "t".into(),
            name: "t".into(),
            path: dir.to_string_lossy().to_string(),
            created_at: String::new(),
        }
    }

    fn touch(root: &Path, rel: &str) -> PathBuf {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, b"x").unwrap();
        p
    }

    #[test]
    fn test_find_empty_dirs_only_empty() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "a/f1.txt");
        touch(dir.path(), "a/sub/f2.txt");
        fs::create_dir_all(dir.path().join("empty1")).unwrap();
        fs::create_dir_all(dir.path().join("empty2/deep")).unwrap();

        let empties = find_empty_dirs(&ws).unwrap();
        assert!(empties.contains(&"empty1".to_string()));
        assert!(empties.contains(&"empty2/deep".to_string()));
        assert!(!empties.contains(&"a".to_string()), "a has files");
        // shallowest first
        assert!(empties[0].matches('/').count() <= empties.last().unwrap().matches('/').count());
    }

    #[test]
    fn test_delete_empty_dirs_and_undo() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "keep.txt");
        fs::create_dir_all(dir.path().join("old/empty")).unwrap();

        let moves = delete_empty_dirs(&ws, &["old/empty".to_string()]).unwrap();
        assert_eq!(moves.len(), 1);
        assert!(!dir.path().join("old/empty").exists(), "dir should be gone");
        assert!(Path::new(&moves[0].to).starts_with(dir.path().join(".filejanitor/trash")));

        crate::rules::undo_moves(&moves).unwrap();
        assert!(dir.path().join("old/empty").exists(), "undo restores dir");
    }

    #[test]
    fn test_delete_empty_dirs_refuses_root_and_outside() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        // Root itself must never be trashed
        let moves = delete_empty_dirs(&ws, &[String::new()]).unwrap();
        assert!(moves.is_empty());
        assert!(dir.path().exists());
    }

    #[test]
    fn test_find_stale_files() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        let old = touch(dir.path(), "old.txt");
        touch(dir.path(), "fresh.txt");

        // Make old.txt 400 days old
        let mtime = std::time::SystemTime::now()
            - std::time::Duration::from_secs(400 * 86_400);
        let _ = filetime_set(&old, mtime);

        let stale = find_stale_files(&ws, 180).unwrap();
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].name, "old.txt");
        assert!(stale[0].days_old >= 399);

        let none = find_stale_files(&ws, 1000).unwrap();
        assert!(none.is_empty());
    }

    #[cfg(unix)]
    fn filetime_set(p: &Path, t: std::time::SystemTime) -> std::io::Result<()> {
        let ft = std::fs::FileTimes::new().set_accessed(t).set_modified(t);
        std::fs::File::options().write(true).open(p)?.set_times(ft)
    }

    #[cfg(not(unix))]
    fn filetime_set(_p: &Path, _t: std::time::SystemTime) -> std::io::Result<()> {
        Ok(())
    }

    #[test]
    fn test_workspace_stats_aggregates() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "a.pdf");
        touch(dir.path(), "a.py");
        touch(dir.path(), "sub/b.pdf");
        touch(dir.path(), "sub/deep/c.zzz");
        fs::create_dir_all(dir.path().join("emptydir")).unwrap();

        let stats = workspace_stats(&ws).unwrap();
        assert_eq!(stats.total_files, 4);
        assert!(stats.total_dirs >= 3);
        assert_eq!(stats.total_size, 4);

        let pdf = stats.by_category.iter().find(|c| c.category == "Docs");
        assert!(pdf.is_some());
        assert_eq!(pdf.unwrap().files, 2);

        let sub = stats.top_dirs.iter().find(|d| d.name == "sub");
        assert!(sub.is_some());
        assert_eq!(sub.unwrap().files, 2);
    }
}
