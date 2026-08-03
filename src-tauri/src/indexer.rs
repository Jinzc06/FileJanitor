use crate::config::{move_file, AppError, AppResult, MoveRecord, Workspace};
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

pub fn list_files(
    workspace: &Workspace,
    query: Option<&str>,
    max: usize,
    offset: usize,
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
        if !q.is_empty()
            && !name.to_lowercase().contains(&q)
            && !rel.to_lowercase().contains(&q)
        {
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
fn collect_git_roots(root: &Path) -> Vec<PathBuf> {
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

pub fn find_duplicates(files: &[FileEntry]) -> Vec<Vec<String>> {
    use std::collections::HashMap;
    let mut by_size: HashMap<u64, Vec<&FileEntry>> = HashMap::new();
    for f in files.iter().filter(|f| !f.is_dir && f.size > 0) {
        by_size.entry(f.size).or_default().push(f);
    }
    let mut groups = Vec::new();
    for (_size, group) in by_size {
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
                groups.push(paths);
            }
        }
    }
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

pub fn find_large_files(workspace: &Workspace, top_n: usize) -> AppResult<Vec<LargeFileEntry>> {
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
        return Err(AppError::Message("Workspace path is not a directory".into()));
    }
    // Resolve symlinks so the containment check below is reliable.
    let root = root.canonicalize().unwrap_or(root);
    if group.len() < 2 {
        return Err(AppError::Message("Group has fewer than 2 files — nothing to move".into()));
    }

    let review_dir = root.join("_DuplicatesReview");
    fs::create_dir_all(&review_dir)?;

    // Path protection: refuse to touch anything outside the workspace.
    for path_str in group {
        let p = PathBuf::from(path_str);
        let canonical = p
            .canonicalize()
            .unwrap_or_else(|_| p.clone());
        if !canonical.starts_with(&root) {
            return Err(AppError::Message(format!(
                "Refusing to move path outside workspace: {}",
                path_str
            )));
        }
    }

    let mut moves = Vec::new();
    let mut reserved: HashSet<PathBuf> = HashSet::new();
    // Keep the first file, move the rest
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
    Ok(moves)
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

        let page1 = list_files(&ws, None, 2, 0).unwrap();
        assert_eq!(page1.len(), 2);
        assert_eq!(page1[0].name, "a.txt");
        assert_eq!(page1[1].name, "b.txt");

        let page2 = list_files(&ws, None, 2, 2).unwrap();
        assert_eq!(page2.len(), 2);
        assert_eq!(page2[0].name, "c.txt");
        assert_eq!(page2[1].name, "d.pdf");

        let filtered = list_files(&ws, Some("pdf"), 10, 0).unwrap();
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

        let files = list_files(&ws, None, 100, 0).unwrap();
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

        let files = list_files(&ws, None, 100, 0).unwrap();
        let groups = find_duplicates(&files);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 2);
        assert!(groups[0].contains(&a.to_string_lossy().to_string()));
        assert!(groups[0].contains(&b.to_string_lossy().to_string()));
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
}
