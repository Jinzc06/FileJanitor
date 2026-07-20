use crate::config::{AppError, AppResult, Workspace};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub relative_path: String,
    pub name: String,
    pub extension: String,
    pub size: u64,
    pub modified_ms: u64,
    pub is_dir: bool,
    pub content_hash: Option<String>,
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

pub fn list_files(workspace: &Workspace, query: Option<&str>, max: usize) -> AppResult<Vec<FileEntry>> {
    let root = PathBuf::from(&workspace.path);
    if !root.exists() {
        return Err(AppError::Message(format!(
            "Workspace path missing: {}",
            workspace.path
        )));
    }

    let q = query.map(|s| s.to_lowercase()).unwrap_or_default();
    let mut out = Vec::new();

    for entry in WalkDir::new(&root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !(e.file_type().is_dir()
                && matches!(
                    name.as_ref(),
                    ".git" | "node_modules" | "target" | ".filejanitor" | ".venv" | "__pycache__"
                ))
        })
        .filter_map(|e| e.ok())
    {
        if out.len() >= max {
            break;
        }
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
            content_hash: None,
            in_git: find_git_root(path).is_some(),
        });
    }

    out.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(out)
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
    let bytes = fs::read(path)?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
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
            let name = e.file_name().to_string_lossy();
            !(e.file_type().is_dir()
                && matches!(
                    name.as_ref(),
                    ".git" | "node_modules" | "target" | ".filejanitor" | ".venv" | "__pycache__"
                ))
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

    entries.sort_by(|a, b| b.size.cmp(&a.size));
    entries.truncate(top_n);
    Ok(entries)
}

/// Move all but the first file in a duplicate group to `_DuplicatesReview/` inside the workspace.
pub fn move_to_review(workspace_path: &str, group: &[String]) -> AppResult<usize> {
    let root = PathBuf::from(workspace_path);
    if !root.is_dir() {
        return Err(AppError::Message("Workspace path is not a directory".into()));
    }
    if group.len() < 2 {
        return Err(AppError::Message("Group has fewer than 2 files — nothing to move".into()));
    }

    let review_dir = root.join("_DuplicatesReview");
    fs::create_dir_all(&review_dir)?;

    let mut moved = 0usize;
    // Keep the first file, move the rest
    for path_str in &group[1..] {
        let src = PathBuf::from(path_str);
        if !src.exists() {
            continue;
        }
        let name = src
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| format!("dup_{}", moved));
        let dest = review_dir.join(&name);
        // If dest already exists, add a suffix
        let dest = if dest.exists() {
            let stem = src
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            let ext = src
                .extension()
                .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                .unwrap_or_default();
            let ts = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(0);
            review_dir.join(format!("{}_{}{}", stem, ts, ext))
        } else {
            dest
        };
        fs::rename(&src, &dest)?;
        moved += 1;
    }
    Ok(moved)
}
