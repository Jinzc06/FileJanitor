use crate::config::{
    atomic_write, move_file, privacy_excluded, AppError, AppResult, MoveRecord, Workspace,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Directories that are never traversed / listed / organized.
pub(crate) const SKIP_DIRS: [&str; 7] = [
    ".git",
    "node_modules",
    "target",
    ".filejanitor",
    ".venv",
    "__pycache__",
    "_DuplicatesReview",
];

pub(crate) fn skip_dir(name: &str) -> bool {
    SKIP_DIRS.contains(&name)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub relative_path: String,
    pub name: String,
    pub extension: String,
    pub size: u64,
    pub modified_ms: u64,
    pub is_dir: bool,
    pub in_git: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LargeFileEntry {
    pub path: String,
    pub relative_path: String,
    pub name: String,
    pub size: u64,
    pub size_mb: f64,
    pub suggestion: String,
}

/// A set of files with identical content.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    /// All member paths (any one of them can be kept)
    pub paths: Vec<String>,
    /// Size of each member (they are all equal)
    pub bytes: u64,
    /// Recoverable space: bytes × (members − 1)
    pub wasted: u64,
}

pub fn list_files(
    workspace: &Workspace,
    query: Option<&str>,
    max: usize,
    offset: usize,
    excludes: &[String],
) -> AppResult<Vec<FileEntry>> {
    let root = PathBuf::from(&workspace.path);
    if !root.exists() {
        return Err(AppError::Message(format!(
            "Workspace path missing: {}",
            workspace.path
        )));
    }

    let q = query.map(|s| s.to_lowercase()).unwrap_or_default();
    let git_roots = collect_git_roots(&root);
    let mut out = Vec::new();

    for entry in WalkDir::new(&root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            // Privacy exclusions are invisible to the file listing too.
            if e.depth() > 0 && privacy_excluded(excludes, e.path()) {
                return false;
            }
            if e.file_type().is_dir() {
                !skip_dir(&e.file_name().to_string_lossy())
            } else {
                true
            }
        })
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path == root {
            continue;
        }

        let rel = path
            .strip_prefix(&root)
            .unwrap_or(path)
            .to_string_lossy()
            .to_string();
        if !q.is_empty() && !name.to_lowercase().contains(&q) && !rel.to_lowercase().contains(&q) {
            continue;
        }

        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_string())
            .unwrap_or_default();

        out.push(FileEntry {
            path: path.to_string_lossy().to_string(),
            relative_path: rel,
            name,
            extension: ext,
            size: if meta.is_file() { meta.len() } else { 0 },
            modified_ms,
            is_dir: meta.is_dir(),
            in_git: git_roots.iter().any(|r| path.starts_with(r)),
        });
    }

    // Sort first, then paginate — WalkDir order is not alphabetical, so
    // truncating before sorting would split pages on an unstable boundary.
    out.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(out.into_iter().skip(offset).take(max).collect())
}

/// Find all Git repository roots under `root` (including `root` itself) in a
/// single walk. Skips descending into repos so nested repos are not double-walked.
pub(crate) fn collect_git_roots(root: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut walk = WalkDir::new(root).follow_links(false).into_iter();
    while let Some(Ok(entry)) = walk.next() {
        if entry.file_type().is_dir() && entry.path().join(".git").exists() {
            roots.push(entry.path().to_path_buf());
            walk.skip_current_dir();
        }
    }
    roots
}

pub fn find_duplicates(files: &[FileEntry]) -> Vec<DuplicateGroup> {
    use std::collections::HashMap;
    let mut by_size: HashMap<u64, Vec<&FileEntry>> = HashMap::new();
    for f in files.iter().filter(|f| !f.is_dir && f.size > 0) {
        by_size.entry(f.size).or_default().push(f);
    }
    let mut groups = Vec::new();
    for (size, group) in by_size {
        if group.len() < 2 {
            continue;
        }
        let mut by_hash: HashMap<String, Vec<String>> = HashMap::new();
        for f in group {
            if let Ok(h) = file_hash(Path::new(&f.path)) {
                by_hash.entry(h).or_default().push(f.path.clone());
            }
        }
        for (_h, paths) in by_hash {
            if paths.len() > 1 {
                // Sort members so "keep the first" is deterministic across runs
                // (HashMap iteration order is not).
                let mut paths = paths;
                paths.sort_unstable();
                groups.push(DuplicateGroup {
                    wasted: size * (paths.len() as u64 - 1),
                    bytes: size,
                    paths,
                });
            }
        }
    }
    // Biggest savings first; break ties by first path for a stable display.
    groups.sort_by(|a, b| b.wasted.cmp(&a.wasted).then_with(|| a.paths.cmp(&b.paths)));
    groups
}

pub fn file_hash(path: &Path) -> AppResult<String> {
    let file = fs::File::open(path)?;
    let mut reader = std::io::BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn find_git_root(path: &Path) -> Option<PathBuf> {
    let mut cur = if path.is_file() {
        path.parent()?.to_path_buf()
    } else {
        path.to_path_buf()
    };
    loop {
        if cur.join(".git").exists() {
            return Some(cur);
        }
        if !cur.pop() {
            return None;
        }
    }
}

// ── Content search ──────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchMatch {
    pub path: String,
    pub relative_path: String,
    pub line_number: usize,
    pub line: String,
}

/// Files larger than this are skipped: grepping a giant file stalls the
/// blocking pool and is almost never what the user wants.
const SEARCH_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// At most this many matching lines per file, so one hot file cannot crowd
/// out every other result.
const SEARCH_MAX_PER_FILE: usize = 5;

/// Grep-like search over text file contents. Binary files (NUL byte in the
/// first chunk) and oversize files are skipped. Results are ordered by path,
/// and the walk stops once `max_results` is reached.
pub fn search_content(
    workspace: &Workspace,
    query: &str,
    max_results: usize,
    excludes: &[String],
) -> AppResult<Vec<SearchMatch>> {
    let root = PathBuf::from(&workspace.path);
    if !root.is_dir() {
        return Err(AppError::Message(
            "Workspace path is not a directory".into(),
        ));
    }
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = Vec::new();
    for entry in WalkDir::new(&root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            // Content search never reads excluded files.
            if e.depth() > 0 && privacy_excluded(excludes, e.path()) {
                return false;
            }
            if e.file_type().is_dir() {
                !skip_dir(&e.file_name().to_string_lossy())
            } else {
                true
            }
        })
        .filter_map(|e| e.ok())
    {
        if out.len() >= max_results {
            break;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.len() == 0 || meta.len() > SEARCH_MAX_FILE_BYTES {
            continue;
        }
        let Ok(raw) = fs::read(entry.path()) else {
            continue;
        };
        // Binary heuristic: a NUL anywhere in the first 8KB.
        if raw[..raw.len().min(8192)].contains(&0) {
            continue;
        }
        let text = String::from_utf8_lossy(&raw);
        let rel = entry
            .path()
            .strip_prefix(&root)
            .unwrap_or(entry.path())
            .to_string_lossy()
            .to_string();
        let mut per_file = 0;
        for (i, line) in text.lines().enumerate() {
            if out.len() >= max_results || per_file >= SEARCH_MAX_PER_FILE {
                break;
            }
            if line.to_lowercase().contains(&q) {
                let trimmed = line.trim();
                let excerpt: String = trimmed.chars().take(200).collect();
                out.push(SearchMatch {
                    path: entry.path().to_string_lossy().to_string(),
                    relative_path: rel.clone(),
                    line_number: i + 1,
                    line: excerpt,
                });
                per_file += 1;
            }
        }
    }
    // Deterministic output: matches grouped by file, lines in order.
    out.sort_by(|a, b| {
        a.relative_path
            .cmp(&b.relative_path)
            .then(a.line_number.cmp(&b.line_number))
    });
    Ok(out)
}

pub fn find_large_files(
    workspace: &Workspace,
    top_n: usize,
    excludes: &[String],
) -> AppResult<Vec<LargeFileEntry>> {
    let root = PathBuf::from(&workspace.path);
    if !root.exists() {
        return Err(AppError::Message(format!(
            "Workspace path missing: {}",
            workspace.path
        )));
    }

    let mut entries: Vec<LargeFileEntry> = WalkDir::new(&root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            if e.depth() > 0 && privacy_excluded(excludes, e.path()) {
                return false;
            }
            if e.file_type().is_dir() {
                !skip_dir(&e.file_name().to_string_lossy())
            } else {
                true
            }
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| {
            let path = e.path();
            let rel = path
                .strip_prefix(&root)
                .unwrap_or(path)
                .to_string_lossy()
                .to_string();
            let name = e.file_name().to_string_lossy().to_string();
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            let size_mb = size as f64 / (1024.0 * 1024.0);
            let suggestion = if size > 500 * 1024 * 1024 {
                "归档或压缩（>500MB）"
            } else if size > 100 * 1024 * 1024 {
                "考虑归档（>100MB）"
            } else if size > 50 * 1024 * 1024 {
                "可关注（>50MB）"
            } else {
                ""
            };
            LargeFileEntry {
                path: path.to_string_lossy().to_string(),
                relative_path: rel,
                name,
                size,
                size_mb,
                suggestion: suggestion.to_string(),
            }
        })
        .collect();

    entries.sort_by_key(|a| std::cmp::Reverse(a.size));
    entries.truncate(top_n);
    Ok(entries)
}

/// Move all but the first file in a duplicate group to `_DuplicatesReview/` inside the workspace.
/// Returns the moves so the caller can record them in the undo log.
pub fn move_to_review(workspace_path: &str, group: &[String]) -> AppResult<Vec<MoveRecord>> {
    let root = PathBuf::from(workspace_path);
    if !root.is_dir() {
        return Err(AppError::Message(
            "Workspace path is not a directory".into(),
        ));
    }
    // Resolve symlinks so the containment check below is reliable.
    let root = root.canonicalize().unwrap_or(root);
    if group.len() < 2 {
        return Err(AppError::Message(
            "Group has fewer than 2 files — nothing to move".into(),
        ));
    }

    let review_dir = root.join("_DuplicatesReview");
    fs::create_dir_all(&review_dir)?;

    // Path protection: refuse to touch anything outside the workspace.
    for path_str in group {
        let p = PathBuf::from(path_str);
        let canonical = p.canonicalize().unwrap_or_else(|_| p.clone());
        if !canonical.starts_with(&root) {
            return Err(AppError::Message(format!(
                "Refusing to move path outside workspace: {}",
                path_str
            )));
        }
    }

    let mut moves = Vec::new();
    let mut reserved: HashSet<PathBuf> = HashSet::new();
    // Keep the first file, move the rest. On any failure mid-way, roll the
    // already-moved files back: the manifest is only written on success, so
    // files parked in the review area without a manifest entry could never
    // be restored to their origin.
    let move_result = (|| -> AppResult<()> {
        for path_str in &group[1..] {
            let src = PathBuf::from(path_str);
            if !src.exists() {
                continue;
            }
            let stem = src
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            let ext = src
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                .unwrap_or_default();

            // Uniquify with a counter suffix (a.pdf, a-1.pdf, a-2.pdf, …)
            let dest = {
                let mut n = 0u32;
                loop {
                    let name = if n == 0 {
                        format!("{stem}{ext}")
                    } else {
                        format!("{stem}-{n}{ext}")
                    };
                    let candidate = review_dir.join(&name);
                    if !candidate.exists() && !reserved.contains(&candidate) {
                        break candidate;
                    }
                    n += 1;
                }
            };
            reserved.insert(dest.clone());
            move_file(&src, &dest)?;
            moves.push(MoveRecord {
                from: src.to_string_lossy().to_string(),
                to: dest.to_string_lossy().to_string(),
            });
        }
        Ok(())
    })();

    if let Err(e) = move_result {
        if let Err(rollback) = crate::rules::undo_moves(&moves) {
            return Err(AppError::Message(format!(
                "{e}; rolling back already-moved files failed too: {rollback}"
            )));
        }
        return Err(e);
    }
    append_review_manifest(&review_dir, &moves)?;
    Ok(moves)
}

// ── Duplicate review area (复核区) ──────────────────────────────
//
// `_DuplicatesReview/` holds files pulled out of the tree. A small manifest
// next to them records where each file came from, so the review area can
// offer "restore to original location" long after the undo log has rotated.

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewEntry {
    pub moved_from: String,
    pub moved_to: String,
    pub moved_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewItem {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub modified_ms: u64,
    pub original_path: Option<String>,
}

fn review_manifest_path(root: &Path) -> PathBuf {
    root.join("_DuplicatesReview").join("_manifest.json")
}

fn load_review_manifest(root: &Path) -> Vec<ReviewEntry> {
    let path = review_manifest_path(root);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_review_manifest(root: &Path, entries: &[ReviewEntry]) -> AppResult<()> {
    let path = review_manifest_path(root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    atomic_write(&path, &serde_json::to_string_pretty(entries)?)
}

fn append_review_manifest(review_dir: &Path, moves: &[MoveRecord]) -> AppResult<()> {
    if moves.is_empty() {
        return Ok(());
    }
    let root = review_dir.parent().unwrap_or(review_dir).to_path_buf();
    let mut entries = load_review_manifest(&root);
    let now = chrono::Utc::now().to_rfc3339();
    for m in moves {
        entries.push(ReviewEntry {
            moved_from: m.from.clone(),
            moved_to: m.to.clone(),
            moved_at: now.clone(),
        });
    }
    save_review_manifest(&root, &entries)
}

/// List everything currently in the review area, joined with manifest
/// origin info. Stale manifest entries (file already gone) are pruned.
pub fn list_review_items(workspace: &Workspace) -> AppResult<Vec<ReviewItem>> {
    let root = PathBuf::from(&workspace.path);
    if !root.is_dir() {
        return Err(AppError::Message(
            "Workspace path is not a directory".into(),
        ));
    }
    // Same canonical spelling the manifest is written with (move/restore/
    // delete all canonicalize), so the join below matches on symlinked roots.
    let root = root.canonicalize().unwrap_or(root);
    let review_dir = root.join("_DuplicatesReview");
    if !review_dir.is_dir() {
        return Ok(Vec::new());
    }

    let mut entries = load_review_manifest(&root);
    let manifest: std::collections::HashMap<String, String> = entries
        .iter()
        .map(|e| (e.moved_to.clone(), e.moved_from.clone()))
        .collect();

    let mut items = Vec::new();
    let mut keep_entries: Vec<ReviewEntry> = Vec::new();
    for entry in WalkDir::new(&review_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if entry.depth() == 0 || !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        // The manifest is bookkeeping, never a review item (deleting it
        // would orphan every origin record in the area).
        if path
            .file_name()
            .map(|n| n == "_manifest.json")
            .unwrap_or(false)
        {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let abs = path.to_string_lossy().to_string();
        let original_path = manifest.get(&abs).cloned();
        items.push(ReviewItem {
            original_path,
            path: abs.clone(),
            name: entry.file_name().to_string_lossy().to_string(),
            size: meta.len(),
            modified_ms: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        });
        // Keep manifest entries whose target still exists
        if let Some(e) = entries.iter().find(|e| e.moved_to == abs) {
            keep_entries.push(e.clone());
        }
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));

    // Prune stale manifest entries
    if keep_entries.len() != entries.len() {
        entries = keep_entries;
        let _ = save_review_manifest(&root, &entries);
    }
    Ok(items)
}

/// Move a review-area file back to its original location (when known).
/// If the original spot is occupied, the file gets a `-1` suffix so nothing
/// is ever overwritten. Returns the move for the undo log.
pub fn restore_review_item(workspace: &Workspace, path: &str) -> AppResult<MoveRecord> {
    let root = PathBuf::from(&workspace.path);
    let root = root.canonicalize().unwrap_or(root);
    let src = PathBuf::from(path);
    let canonical = src.canonicalize().unwrap_or_else(|_| src.clone());
    if !canonical.starts_with(&root.join("_DuplicatesReview")) {
        return Err(AppError::Message(format!(
            "Refusing to restore path outside review area: {path}"
        )));
    }

    let mut entries = load_review_manifest(&root);
    let idx = entries.iter().position(|e| {
        PathBuf::from(&e.moved_to)
            .canonicalize()
            .map(|c| c == canonical)
            .unwrap_or(false)
            || e.moved_to == path
    });
    let entry = idx
        .map(|i| entries.remove(i))
        .ok_or_else(|| AppError::Message("No origin recorded for this file".into()))?;

    let dest = {
        let original = PathBuf::from(&entry.moved_from);
        if !original.exists() {
            original
        } else {
            // Original occupied: restore alongside with a counter suffix.
            let stem = original
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            let ext = original
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_string()))
                .unwrap_or_default();
            let mut n = 0u32;
            loop {
                n += 1;
                let name = format!("{stem}-restored-{n}{ext}");
                let candidate = original.with_file_name(&name);
                if !candidate.exists() {
                    break candidate;
                }
            }
        }
    };
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    move_file(&src, &dest)?;
    save_review_manifest(&root, &entries)?;

    Ok(MoveRecord {
        from: entry.moved_to,
        to: dest.to_string_lossy().to_string(),
    })
}

/// Send a review-area file to the OS trash and forget its manifest entry.
pub fn delete_review_item(workspace: &Workspace, path: &str) -> AppResult<()> {
    let root = PathBuf::from(&workspace.path);
    let root = root.canonicalize().unwrap_or(root);
    let src = PathBuf::from(path);
    let canonical = src.canonicalize().unwrap_or_else(|_| src.clone());
    if !canonical.starts_with(&root.join("_DuplicatesReview")) {
        return Err(AppError::Message(format!(
            "Refusing to delete path outside review area: {path}"
        )));
    }
    // Defense in depth: the manifest must never be trashed from the UI.
    if canonical
        .file_name()
        .map(|n| n == "_manifest.json")
        .unwrap_or(false)
    {
        return Err(AppError::Message(
            "The review manifest is bookkeeping and cannot be deleted".into(),
        ));
    }
    trash::delete(&src).map_err(|e| AppError::Message(format!("Trash failed: {e}")))?;

    // Match like `restore_review_item` does (canonical OR exact string), so a
    // lexically-different-but-equal path spelling still drops its entry.
    let mut entries = load_review_manifest(&root);
    let before = entries.len();
    entries.retain(|e| {
        let matched = e.moved_to == path
            || PathBuf::from(&e.moved_to)
                .canonicalize()
                .map(|c| c == canonical)
                .unwrap_or(false);
        !matched
    });
    if entries.len() != before {
        save_review_manifest(&root, &entries)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn workspace_for(dir: &Path) -> Workspace {
        Workspace {
            id: "test-ws".into(),
            name: "test".into(),
            path: dir.to_string_lossy().to_string(),
            created_at: String::new(),
        }
    }

    fn touch(root: &Path, rel: &str, content: &[u8]) -> PathBuf {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, content).unwrap();
        p
    }

    #[test]
    fn test_list_files_pagination_and_filter() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace_for(dir.path());
        touch(dir.path(), "a.txt", b"1");
        touch(dir.path(), "b.txt", b"2");
        touch(dir.path(), "c.txt", b"3");
        touch(dir.path(), "d.pdf", b"4");

        let page1 = list_files(&ws, None, 2, 0, &[]).unwrap();
        assert_eq!(page1.len(), 2);
        assert_eq!(page1[0].name, "a.txt");
        assert_eq!(page1[1].name, "b.txt");

        let page2 = list_files(&ws, None, 2, 2, &[]).unwrap();
        assert_eq!(page2.len(), 2);
        assert_eq!(page2[0].name, "c.txt");
        assert_eq!(page2[1].name, "d.pdf");

        let filtered = list_files(&ws, Some("pdf"), 10, 0, &[]).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].name, "d.pdf");
    }

    #[test]
    fn test_list_files_skips_review_and_noise_dirs() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace_for(dir.path());
        touch(dir.path(), "keep.txt", b"x");
        touch(dir.path(), "_DuplicatesReview/dup.txt", b"x");
        touch(dir.path(), "node_modules/pkg/index.js", b"x");
        touch(dir.path(), ".venv/lib/x.py", b"x");

        let files = list_files(&ws, None, 100, 0, &[]).unwrap();
        assert_eq!(files.len(), 1, "only keep.txt should be listed");
        assert_eq!(files[0].name, "keep.txt");
    }

    #[test]
    fn test_find_duplicates_groups_same_content() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace_for(dir.path());
        let a = touch(dir.path(), "a.txt", b"same");
        let b = touch(dir.path(), "b.txt", b"same");
        touch(dir.path(), "c.txt", b"different");

        let files = list_files(&ws, None, 100, 0, &[]).unwrap();
        let groups = find_duplicates(&files);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].paths.len(), 2);
        assert!(groups[0].paths.contains(&a.to_string_lossy().to_string()));
        assert!(groups[0].paths.contains(&b.to_string_lossy().to_string()));
        assert_eq!(groups[0].bytes, 4);
        assert_eq!(groups[0].wasted, 4, "one redundant copy of 4 bytes");
    }

    #[test]
    fn test_move_to_review_moves_all_but_first_and_undoable() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace_for(dir.path());
        let a = touch(dir.path(), "a.txt", b"same");
        let b = touch(dir.path(), "b.txt", b"same");
        let group = vec![
            a.to_string_lossy().to_string(),
            b.to_string_lossy().to_string(),
        ];

        let moves = move_to_review(&ws.path, &group).unwrap();
        assert_eq!(moves.len(), 1, "first file kept, rest moved");
        assert!(a.exists(), "first file stays in place");
        assert!(!b.exists(), "second file moved to review");

        // Destination must be inside _DuplicatesReview and the move recorded
        let dest = PathBuf::from(&moves[0].to);
        assert!(dest.exists());
        let canonical_review = dir.path().canonicalize().unwrap().join("_DuplicatesReview");
        assert!(
            dest.starts_with(canonical_review),
            "dest must live in the review dir"
        );

        // Undo puts it back
        crate::rules::undo_moves(&moves).unwrap();
        assert!(b.exists(), "undo should restore the file");
    }

    #[test]
    fn test_move_to_review_same_name_collision_gets_counter() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace_for(dir.path());
        let a = touch(dir.path(), "a.txt", b"same");
        let b = touch(dir.path(), "b.txt", b"same");
        let c = touch(dir.path(), "sub/b.txt", b"same");
        let group = vec![
            a.to_string_lossy().to_string(),
            b.to_string_lossy().to_string(),
            c.to_string_lossy().to_string(),
        ];

        let moves = move_to_review(&ws.path, &group).unwrap();
        assert_eq!(moves.len(), 2);
        let names: Vec<String> = moves
            .iter()
            .map(|m| {
                PathBuf::from(&m.to)
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .to_string()
            })
            .collect();
        assert!(names.contains(&"b.txt".to_string()));
        assert!(names.contains(&"b-1.txt".to_string()));
    }

    #[test]
    fn test_list_review_items_hides_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace_for(dir.path());
        let a = touch(dir.path(), "a.txt", b"same");
        let b = touch(dir.path(), "b.txt", b"same");
        move_to_review(
            &ws.path,
            &[
                a.to_string_lossy().to_string(),
                b.to_string_lossy().to_string(),
            ],
        )
        .unwrap();

        let items = list_review_items(&ws).unwrap();
        assert!(
            items.iter().all(|i| i.name != "_manifest.json"),
            "the manifest is bookkeeping and must never be listed"
        );
        // The real review file is still there, with its origin recorded.
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "b.txt");
        assert!(items[0].original_path.is_some());

        // Deleting the manifest through the delete path is refused too.
        let manifest = dir.path().join("_DuplicatesReview/_manifest.json");
        assert!(delete_review_item(&ws, &manifest.to_string_lossy()).is_err());
        assert!(manifest.exists(), "manifest must survive");
    }

    #[test]
    fn test_search_content_finds_matching_lines() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace_for(dir.path());
        touch(dir.path(), "notes.md", b"hello world\nrust is great\nbye");
        touch(dir.path(), "sub/deep.txt", b"RUST again");
        touch(dir.path(), "skip.bin", b"ru\0st");

        let hits = search_content(&ws, "rust", 100, &[]).unwrap();
        assert_eq!(hits.len(), 2, "binary file skipped, case-insensitive");
        assert_eq!(hits[0].relative_path, "notes.md");
        assert_eq!(hits[0].line_number, 2);
        assert!(hits[0].line.contains("rust is great"));

        assert!(search_content(&ws, "", 100, &[]).unwrap().is_empty());
        assert!(search_content(&ws, "absent", 100, &[]).unwrap().is_empty());
    }

    #[test]
    fn test_search_content_respects_caps() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace_for(dir.path());
        // 10 matching lines in one file → capped per file
        let many = (0..10).map(|i| format!("hit {i}\n")).collect::<String>();
        touch(dir.path(), "hot.txt", many.as_bytes());
        let hits = search_content(&ws, "hit", 100, &[]).unwrap();
        assert_eq!(hits.len(), SEARCH_MAX_PER_FILE);

        // Global cap wins over per-file cap
        touch(dir.path(), "other.txt", b"hit too");
        let hits = search_content(&ws, "hit", 2, &[]).unwrap();
        assert_eq!(hits.len(), 2);
    }

    #[test]
    fn test_privacy_excludes_hide_files_from_listing_search_and_dupes() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace_for(dir.path());
        touch(dir.path(), "normal.txt", b"secret-token");
        touch(dir.path(), "private/diary.txt", b"secret-token");
        touch(dir.path(), "bank.pem", b"secret-token");

        let excludes = vec![
            dir.path().join("private").to_string_lossy().to_string(),
            "*.pem".to_string(),
        ];

        // Listing: excluded entries are invisible.
        let files = list_files(&ws, None, 100, 0, &excludes).unwrap();
        let names: Vec<&str> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["normal.txt"]);

        // Content search must not read excluded files (the token only
        // survives inside them plus one control copy).
        let hits = search_content(&ws, "secret-token", 100, &excludes).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].relative_path.ends_with("normal.txt"));

        // Duplicate detection: a hidden .pem copy of normal.txt cannot form
        // a group — excluded files are never hashed.
        touch(dir.path(), "normal.txt", b"same-content");
        touch(dir.path(), "copy2.pem", b"same-content");
        let files = list_files(&ws, None, 100, 0, &excludes).unwrap();
        let groups = find_duplicates(&files);
        assert!(
            groups.is_empty(),
            "hidden copy must not group with normal.txt"
        );
    }
}
