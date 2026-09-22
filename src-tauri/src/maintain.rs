use crate::config::{privacy_excluded, AppError, AppResult, Workspace};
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
pub fn find_empty_dirs(workspace: &Workspace, excludes: &[String]) -> AppResult<Vec<String>> {
    let root = PathBuf::from(&workspace.path);
    if !root.is_dir() {
        return Err(AppError::Message(
            "Workspace path is not a directory".into(),
        ));
    }

    let mut dirs: Vec<(usize, String)> = Vec::new();
    for entry in WalkDir::new(&root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            // Excluded directories are invisible — never cleaned up.
            if e.depth() > 0 && privacy_excluded(excludes, e.path()) {
                return false;
            }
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
/// already skips. Directories that are no longer empty by the time we run
/// (files dropped in after the scan) are skipped, not swept up. Any failure
/// mid-way rolls back the dirs already moved: the caller only records an
/// undo entry on success, so a partial state would be orphaned.
pub fn delete_empty_dirs(
    workspace: &Workspace,
    dirs: &[String],
) -> AppResult<Vec<crate::config::MoveRecord>> {
    let root = PathBuf::from(&workspace.path);
    if !root.is_dir() {
        return Err(AppError::Message(
            "Workspace path is not a directory".into(),
        ));
    }
    if dirs.is_empty() {
        return Err(AppError::Message("No directories selected".into()));
    }
    // Resolve the root so containment checks below cannot be fooled by `..`
    // segments or symlinks inside a caller-supplied relative path.
    let root = root.canonicalize().unwrap_or(root);

    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S");
    let trash_dir = root
        .join(".filejanitor")
        .join("trash")
        .join(stamp.to_string());
    fs::create_dir_all(&trash_dir)?;

    let mut moves = Vec::new();
    let result = (|| -> AppResult<()> {
        for rel in dirs {
            let src = root.join(rel);
            if !src.is_dir() {
                continue;
            }
            // Canonicalize before the boundary check: `Path::starts_with` is
            // purely lexical, so `ws/../sibling` would pass it.
            let canonical = src.canonicalize().unwrap_or_else(|_| src.clone());
            if canonical != root && !canonical.starts_with(&root) {
                return Err(AppError::Message(format!("Path outside workspace: {rel}")));
            }
            // Sanity: refuse to touch the workspace root or the trash itself.
            if canonical == root || canonical.starts_with(&trash_dir) {
                continue;
            }
            // The scan result may be stale: re-check emptiness right before the
            // move so a directory that received files meanwhile is left alone.
            let still_empty = fs::read_dir(&src)
                .map(|mut rd| rd.next().is_none())
                .unwrap_or(false);
            if !still_empty {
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
        Ok(())
    })();

    if let Err(e) = result {
        if let Err(rollback) = crate::rules::undo_moves(&moves) {
            return Err(AppError::Message(format!(
                "{e}; rolling back already-moved dirs failed too: {rollback}"
            )));
        }
        return Err(e);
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
/// (oldest first). Skips known noise dirs and privacy exclusions.
pub fn find_stale_files(
    workspace: &Workspace,
    days: u64,
    excludes: &[String],
) -> AppResult<Vec<StaleFileEntry>> {
    let root = PathBuf::from(&workspace.path);
    if !root.is_dir() {
        return Err(AppError::Message(
            "Workspace path is not a directory".into(),
        ));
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
            // Excluded files are never offered for cleanup.
            if e.depth() > 0 && privacy_excluded(excludes, e.path()) {
                return false;
            }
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
/// largest top-level buckets. Privacy exclusions are not counted.
pub fn workspace_stats(workspace: &Workspace, excludes: &[String]) -> AppResult<WorkspaceStats> {
    let root = PathBuf::from(&workspace.path);
    if !root.is_dir() {
        return Err(AppError::Message(
            "Workspace path is not a directory".into(),
        ));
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
            if e.depth() > 0 && privacy_excluded(excludes, e.path()) {
                return false;
            }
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

// ── Batch rename ────────────────────────────────────────────────

/// Rules applied to a batch rename. All fields are optional; an empty spec
/// errors out.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RenameSpec {
    /// Text to find in the filename stem and replace (all occurrences)
    pub find: String,
    /// Replacement for `find`
    pub replace: String,
    /// Prefix prepended to the stem
    pub prefix: String,
    /// Suffix appended to the stem (before the extension)
    pub suffix: String,
    /// Append a zero-padded counter (e.g. -001) to the stem
    pub numbering: bool,
    /// First counter value when numbering is on
    pub start: u32,
}

/// Compute a preview plan for a batch rename. Paths must point at files
/// inside the workspace. Collisions (two files mapping to the same name, or
/// a target that already exists on disk) abort with a clear error rather
/// than silently overwriting or deduplicating.
pub fn preview_batch_rename(
    workspace: &Workspace,
    paths: &[String],
    spec: &RenameSpec,
) -> AppResult<crate::rules::OrganizePlan> {
    let root = PathBuf::from(&workspace.path);
    let root = root.canonicalize().unwrap_or(root);
    let git_roots = crate::indexer::collect_git_roots(&root);
    if paths.is_empty() {
        return Err(AppError::Message("No files selected".into()));
    }
    if spec.find.is_empty() && spec.prefix.is_empty() && spec.suffix.is_empty() && !spec.numbering {
        return Err(AppError::Message(
            "Rename spec is empty (set find/replace, prefix, suffix or numbering)".into(),
        ));
    }

    // Resolve the input set to canonical paths so on-disk collision checks
    // don't mistake the files being renamed for foreign occupiers.
    let mut entries: Vec<(PathBuf, String, String)> = Vec::new(); // (path, stem, ext)
    for p in paths {
        let path = PathBuf::from(p);
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !canonical.starts_with(&root) {
            return Err(AppError::Message(format!("Path outside workspace: {p}")));
        }
        if !canonical.is_file() {
            return Err(AppError::Message(format!("Not a file: {p}")));
        }
        let stem = canonical
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let ext = canonical
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy().to_string()))
            .unwrap_or_default();
        entries.push((canonical, stem, ext));
    }

    // Order matters for numbering: sort by current name so counters are
    // stable and predictable.
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    // Pass 1: compute every destination, skipping no-ops.
    let mut planned: Vec<(PathBuf, String, String, PathBuf)> = Vec::new(); // (path, stem, ext, dest)
    let mut moved_away: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut counter = spec.start;
    for (path, stem, ext) in &entries {
        let mut new_stem = stem.clone();
        if !spec.find.is_empty() {
            new_stem = new_stem.replace(&spec.find, &spec.replace);
        }
        new_stem = format!("{}{}{}", spec.prefix, new_stem, spec.suffix);
        if spec.numbering {
            new_stem = format!("{}-{:03}", new_stem, counter);
            counter += 1;
        }
        let dest = path.with_file_name(format!("{new_stem}{ext}"));
        if dest == *path {
            continue; // name unchanged
        }
        moved_away.insert(path.clone());
        planned.push((path.clone(), stem.clone(), ext.clone(), dest));
    }

    // Pass 2: validate collisions with the full picture in hand.
    let mut items = Vec::new();
    let mut claimed: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for (path, _stem, _ext, dest) in planned {
        if claimed.contains(&dest) {
            return Err(AppError::Message(format!(
                "两个文件会重命名为同一个名字: {}",
                dest.to_string_lossy()
            )));
        }
        // A target still occupied by a file that is NOT itself being renamed
        // away would clobber real data — refuse.
        if dest.exists() && !moved_away.contains(&dest) {
            return Err(AppError::Message(format!(
                "Target already exists: {}",
                dest.to_string_lossy()
            )));
        }
        claimed.insert(dest.clone());
        items.push(crate::rules::OrganizePlanItem {
            from: path.to_string_lossy().to_string(),
            to: dest.to_string_lossy().to_string(),
            reason: format!(
                "批量重命名: {} → {}",
                path.file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default(),
                dest.file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default()
            ),
            in_git: git_roots.iter().any(|r| path.starts_with(r)),
        });
    }

    if items.is_empty() {
        return Err(AppError::Message(
            "No files would change name (spec matches nothing)".into(),
        ));
    }
    Ok(crate::rules::OrganizePlan { items, note: None })
}

// ── Manual move ─────────────────────────────────────────────────

/// Build an OrganizePlan moving the given files into `target_dir`, so the
/// manual move flows through the same preview → confirm → apply → undo
/// pipeline (collision checks, rollback, history) as rule-based organizing.
/// Name clashes with on-disk files or within the plan get `-1/-2` suffixes,
/// never an overwrite.
pub fn preview_move_files(
    workspace: &Workspace,
    paths: &[String],
    target_dir: &str,
) -> AppResult<crate::rules::OrganizePlan> {
    let root = PathBuf::from(&workspace.path);
    let root = root.canonicalize().unwrap_or(root);
    let git_roots = crate::indexer::collect_git_roots(&root);
    if paths.is_empty() {
        return Err(AppError::Message("No files selected".into()));
    }

    // The target directory must stay inside the workspace. It may not exist
    // yet — apply_organize creates missing parents.
    let dest_dir = PathBuf::from(target_dir);
    let dest_dir = dest_dir.canonicalize().unwrap_or(dest_dir);
    crate::config::ensure_inside_root(&dest_dir, &root)
        .map_err(|_| AppError::Message("目标文件夹必须位于当前工作区内".into()))?;

    let mut items = Vec::new();
    let mut reserved: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for p in paths {
        let path = PathBuf::from(p);
        let canonical = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !canonical.starts_with(&root) {
            return Err(AppError::Message(format!("Path outside workspace: {p}")));
        }
        if !canonical.is_file() {
            return Err(AppError::Message(format!("Not a file: {p}")));
        }
        let name = canonical
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let dest = dest_dir.join(&name);
        if dest == canonical {
            continue; // already in the target folder
        }
        let dest = if dest.exists() || reserved.contains(&dest) {
            let stem = canonical
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            let ext = canonical
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy()))
                .unwrap_or_default();
            crate::rules::unique_dest(&dest_dir, &stem, &ext, &reserved)
        } else {
            dest
        };
        reserved.insert(dest.clone());
        let rel = dest_dir
            .strip_prefix(&root)
            .unwrap_or(&dest_dir)
            .to_string_lossy()
            .to_string();
        items.push(crate::rules::OrganizePlanItem {
            from: canonical.to_string_lossy().to_string(),
            to: dest.to_string_lossy().to_string(),
            reason: format!("手动移动 → {rel}"),
            in_git: git_roots.iter().any(|r| canonical.starts_with(r)),
        });
    }

    if items.is_empty() {
        return Err(AppError::Message("所选文件已经在目标文件夹中".into()));
    }
    Ok(crate::rules::OrganizePlan { items, note: None })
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

        let empties = find_empty_dirs(&ws, &[]).unwrap();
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
        // The staging path uses the canonicalized workspace root (symlinked
        // temp dirs resolve to /private/... on macOS), so compare likewise.
        let canonical_root = dir.path().canonicalize().unwrap();
        assert!(Path::new(&moves[0].to).starts_with(canonical_root.join(".filejanitor/trash")));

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
    fn test_delete_empty_dirs_refuses_dotdot_escape() {
        // `Path::starts_with` is lexical: `ws/../victim` passes it. The
        // cleanup must canonicalize before the boundary check.
        let dir = tempfile::tempdir().unwrap();
        let victim_parent = tempfile::tempdir().unwrap();
        let victim = victim_parent.path().join("victim-dir");
        fs::create_dir_all(&victim).unwrap();
        let ws = ws_for(dir.path());

        // Both tempdirs sit under the same temp root, so this relative path
        // resolves to a directory OUTSIDE the workspace.
        let escape = format!(
            "../{}/victim-dir",
            victim_parent.path().file_name().unwrap().to_string_lossy()
        );
        let result = delete_empty_dirs(&ws, &[escape]);
        assert!(result.is_err(), "lexical escape must be refused");
        assert!(
            victim.exists(),
            "directory outside the workspace must survive"
        );
    }

    #[test]
    fn test_delete_empty_dirs_skips_dir_that_gained_files() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        // The scan saw it empty, but a file lands inside before the user
        // confirms — the cleanup must not sweep the directory away.
        fs::create_dir_all(dir.path().join("stale-empty")).unwrap();
        fs::write(dir.path().join("stale-empty/late.txt"), b"precious").unwrap();

        let moves = delete_empty_dirs(&ws, &["stale-empty".to_string()]).unwrap();
        assert!(moves.is_empty(), "non-empty dir must not be swept up");
        assert!(
            dir.path().join("stale-empty/late.txt").exists(),
            "late arrival must survive untouched"
        );
    }

    #[test]
    fn test_find_stale_files() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        let old = touch(dir.path(), "old.txt");
        touch(dir.path(), "fresh.txt");

        // Make old.txt 400 days old
        let mtime = std::time::SystemTime::now() - std::time::Duration::from_secs(400 * 86_400);
        let _ = filetime_set(&old, mtime);

        let stale = find_stale_files(&ws, 180, &[]).unwrap();
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].name, "old.txt");
        assert!(stale[0].days_old >= 399);

        let none = find_stale_files(&ws, 1000, &[]).unwrap();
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

        let stats = workspace_stats(&ws, &[]).unwrap();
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

    // ── Manual move ─────────────────────────────────────────────

    #[test]
    fn test_preview_move_files_basic_and_collision() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        let a = touch(dir.path(), "a.txt");
        let b = touch(dir.path(), "sub/a.txt"); // same name, collides at target
        let dest_dir = dir.path().join("dest");
        fs::create_dir_all(&dest_dir).unwrap();

        let plan = preview_move_files(
            &ws,
            &[
                a.to_string_lossy().to_string(),
                b.to_string_lossy().to_string(),
            ],
            &dest_dir.to_string_lossy(),
        )
        .unwrap();
        assert_eq!(plan.items.len(), 2);
        let dests: Vec<&str> = plan.items.iter().map(|i| i.to.as_str()).collect();
        assert!(dests.iter().any(|d| d.ends_with("dest/a.txt")));
        assert!(
            dests.iter().any(|d| d.ends_with("dest/a-1.txt")),
            "name clash must get a suffix: {dests:?}"
        );

        // End-to-end: the plan applies and is undoable through the shared pipeline
        let moves = crate::rules::apply_organize(&plan).unwrap();
        assert_eq!(moves.len(), 2);
        assert!(dest_dir.join("a.txt").exists());
        assert!(dest_dir.join("a-1.txt").exists());
        crate::rules::undo_moves(&moves).unwrap();
        assert!(a.exists() && b.exists());
    }

    #[test]
    fn test_preview_move_files_rejects_outside_paths() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        let victim = touch(outside.path(), "x.txt");
        let dest_dir = dir.path().join("dest");
        fs::create_dir_all(&dest_dir).unwrap();

        // Source outside the workspace
        assert!(preview_move_files(
            &ws,
            &[victim.to_string_lossy().to_string()],
            &dest_dir.to_string_lossy(),
        )
        .is_err());
        // Target outside the workspace
        let inside = touch(dir.path(), "y.txt");
        assert!(preview_move_files(
            &ws,
            &[inside.to_string_lossy().to_string()],
            &outside.path().to_string_lossy(),
        )
        .is_err());
    }

    #[test]
    fn test_preview_move_files_skips_already_there() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        let f = touch(dir.path(), "dest/a.txt");

        let result = preview_move_files(
            &ws,
            &[f.to_string_lossy().to_string()],
            &dir.path().join("dest").to_string_lossy(),
        );
        assert!(result.is_err(), "nothing to move must error out");
    }

    #[test]
    fn test_preview_move_flags_git_worktree_files() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
        let f = touch(dir.path(), "repo/notes.md");
        let dest_dir = dir.path().join("dest");
        fs::create_dir_all(&dest_dir).unwrap();

        let plan = preview_move_files(
            &ws,
            &[f.to_string_lossy().to_string()],
            &dest_dir.to_string_lossy(),
        )
        .unwrap();
        assert_eq!(plan.items.len(), 1);
        assert!(plan.items[0].in_git, "file inside a repo must be flagged");
    }

    // ── Batch rename ────────────────────────────────────────────

    fn rename_paths(dir: &std::path::Path, names: &[&str]) -> Vec<String> {
        names
            .iter()
            .map(|n| dir.join(n).to_string_lossy().to_string())
            .collect()
    }

    #[test]
    fn test_rename_replace_and_prefix_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "homework_v1.pdf");
        touch(dir.path(), "homework_v2.pdf");
        touch(dir.path(), "notes.md");

        let spec = RenameSpec {
            find: "homework".into(),
            replace: "final".into(),
            prefix: "cs302_".into(),
            suffix: "_done".into(),
            numbering: false,
            start: 0,
        };
        let plan = preview_batch_rename(
            &ws,
            &rename_paths(dir.path(), &["homework_v1.pdf", "homework_v2.pdf"]),
            &spec,
        )
        .unwrap();
        assert_eq!(plan.items.len(), 2);
        for item in &plan.items {
            let name = std::path::Path::new(&item.to)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .to_string();
            assert!(name.starts_with("cs302_final_v"), "got {name}");
            assert!(name.ends_with("_done.pdf"), "got {name}");
        }
        // notes.md untouched
        assert!(
            plan.items.iter().all(|i| !i.from.contains("notes.md")),
            "unselected files must never appear in the plan"
        );
    }

    #[test]
    fn test_rename_numbering_is_stable() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "b.txt");
        touch(dir.path(), "a.txt");
        touch(dir.path(), "c.txt");

        let spec = RenameSpec {
            find: String::new(),
            replace: String::new(),
            prefix: "img_".into(),
            suffix: String::new(),
            numbering: true,
            start: 1,
        };
        let plan = preview_batch_rename(
            &ws,
            &rename_paths(dir.path(), &["a.txt", "b.txt", "c.txt"]),
            &spec,
        )
        .unwrap();
        let names: Vec<String> = plan
            .items
            .iter()
            .map(|i| {
                std::path::Path::new(&i.to)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        // Sorted by current name: a → 001, b → 002, c → 003
        assert_eq!(
            names,
            vec!["img_a-001.txt", "img_b-002.txt", "img_c-003.txt"]
        );
    }

    #[test]
    fn test_rename_collision_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "one.txt");
        touch(dir.path(), "two.txt");
        touch(dir.path(), "existing.txt"); // on-disk occupier of the target

        // two.txt → existing.txt collides with a real file
        let spec = RenameSpec {
            find: "two".into(),
            replace: "existing".into(),
            ..Default::default()
        };
        let result = preview_batch_rename(&ws, &rename_paths(dir.path(), &["two.txt"]), &spec);
        assert!(result.is_err(), "collision with existing file must error");
        assert!(result.unwrap_err().to_string().contains("already exists"));
    }

    #[test]
    fn test_rename_never_clobbers_selected_file() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "a.txt");
        touch(dir.path(), "b.txt");

        // a → b while b is also selected but b itself stays put: the rename
        // would clobber b, so the preview must refuse.
        let spec = RenameSpec {
            find: "a".into(),
            replace: "b".into(),
            ..Default::default()
        };
        let result =
            preview_batch_rename(&ws, &rename_paths(dir.path(), &["a.txt", "b.txt"]), &spec);
        assert!(
            result.is_err(),
            "rename onto an unmoved selected file must be refused"
        );
    }

    #[test]
    fn test_rename_blocked_by_unmoved_occupier() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "a.txt");
        touch(dir.path(), "b.txt");

        // a → b where b exists on disk and is NOT part of the selection:
        // must be refused at preview time.
        let spec = RenameSpec {
            find: "a".into(),
            replace: "b".into(),
            ..Default::default()
        };
        let result = preview_batch_rename(&ws, &rename_paths(dir.path(), &["a.txt"]), &spec);
        assert!(result.is_err(), "unmoved occupier must block the rename");
    }

    #[test]
    fn test_rename_chain_moves_occupier_away() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "a.txt");
        touch(dir.path(), "b.txt");

        // b.txt itself gets renamed (suffix "_old") so it vacates its name —
        // no collision, both files rename cleanly.
        let spec = RenameSpec {
            find: String::new(),
            replace: String::new(),
            prefix: String::new(),
            suffix: "_old".into(),
            numbering: false,
            start: 0,
        };
        let plan = preview_batch_rename(&ws, &rename_paths(dir.path(), &["b.txt", "a.txt"]), &spec)
            .unwrap();
        assert_eq!(plan.items.len(), 2);
        let names: Vec<String> = plan
            .items
            .iter()
            .map(|i| {
                std::path::Path::new(&i.to)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        assert!(names.contains(&"b_old.txt".to_string()));
        assert!(names.contains(&"a_old.txt".to_string()));
    }

    #[test]
    fn test_privacy_excludes_skip_stats_stale_and_empty_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "counted.txt");
        touch(dir.path(), "private/hidden.txt");
        touch(dir.path(), "bank.pem");
        // An excluded directory that is EMPTY on disk must not be offered
        // for cleanup either.
        fs::create_dir_all(dir.path().join("private/empty")).unwrap();

        let excludes = vec![
            dir.path().join("private").to_string_lossy().to_string(),
            "*.pem".to_string(),
        ];

        let stats = workspace_stats(&ws, &excludes).unwrap();
        assert_eq!(stats.total_files, 1, "only counted.txt may be counted");

        // make both visible files stale by mtime
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(400 * 86_400);
        for name in ["counted.txt", "private/hidden.txt", "bank.pem"] {
            let p = dir.path().join(name);
            let ft = std::fs::FileTimes::new()
                .set_accessed(old)
                .set_modified(old);
            std::fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_times(ft)
                .unwrap();
        }
        let stale = find_stale_files(&ws, 180, &excludes).unwrap();
        assert_eq!(stale.len(), 1);
        assert!(stale[0].name.ends_with("counted.txt"));

        let empties = find_empty_dirs(&ws, &excludes).unwrap();
        assert!(
            !empties.iter().any(|p| p.contains("private")),
            "excluded subtree must never be cleaned: {empties:?}"
        );
    }

    #[test]
    fn test_rename_empty_spec_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        touch(dir.path(), "a.txt");
        let result = preview_batch_rename(
            &ws,
            &rename_paths(dir.path(), &["a.txt"]),
            &RenameSpec::default(),
        );
        assert!(result.is_err());
    }

    #[test]
    fn test_rename_refuses_outside_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let ws = ws_for(dir.path());
        let victim = outside.path().join("x.txt");
        fs::write(&victim, b"x").unwrap();

        let spec = RenameSpec {
            prefix: "p_".into(),
            ..Default::default()
        };
        let result = preview_batch_rename(&ws, &[victim.to_string_lossy().to_string()], &spec);
        assert!(
            result.is_err(),
            "paths outside the workspace must be refused"
        );
    }
}
