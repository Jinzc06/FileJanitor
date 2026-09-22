use crate::ai::{AiProvider, HeuristicProvider};
use crate::config::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitStatus {
    pub root: String,
    pub branch: String,
    pub porcelain: String,
    pub changed_files: Vec<String>,
    pub suggested_message: String,
}

fn check_output(output: &std::process::Output) -> AppResult<String> {
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(AppError::Message(if err.is_empty() {
            "git command failed".into()
        } else {
            err
        }));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn run_git(cwd: &Path, args: &[&str]) -> AppResult<String> {
    let output = Command::new("git")
        // Keep paths literal: with the default core.quotePath=true, non-ASCII
        // (and special-character) paths come back as quoted C-style escapes
        // that `git add` then cannot match as pathspecs.
        .args(["-c", "core.quotePath=false"])
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| AppError::Message(format!("Failed to run git: {e}")))?;
    check_output(&output)
}

fn run_git_args(cwd: &Path, base: &[&str], extra: &[String]) -> AppResult<String> {
    let mut cmd = Command::new("git");
    cmd.args(["-c", "core.quotePath=false"])
        .args(base)
        .args(extra)
        .current_dir(cwd);
    let output = cmd
        .output()
        .map_err(|e| AppError::Message(format!("Failed to run git: {e}")))?;
    check_output(&output)
}

/// Decode a git-quoted path. Even with `core.quotePath=false`, paths that
/// contain quotes or control characters are emitted as C-style quoted
/// strings (`"a\"b.txt"`, `"\t x"`); git's octal escapes are raw UTF-8
/// bytes, so decoding goes through a byte buffer.
fn unquote_git_path(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|r| r.strip_suffix('"')) else {
        return s.to_string();
    };
    if !inner.contains('\\') {
        return inner.to_string();
    }
    let mut bytes: Vec<u8> = Vec::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => bytes.push(b'\n'),
                Some('t') => bytes.push(b'\t'),
                Some('r') => bytes.push(b'\r'),
                Some('"') => bytes.push(b'"'),
                Some('\\') => bytes.push(b'\\'),
                Some('a') => bytes.push(0x07),
                Some('b') => bytes.push(0x08),
                Some('f') => bytes.push(0x0C),
                Some('v') => bytes.push(0x0B),
                Some(d @ '0'..='7') => {
                    let mut v = d.to_digit(8).unwrap_or(0);
                    for _ in 0..2 {
                        match chars.peek() {
                            Some(o @ '0'..='7') => {
                                v = v * 8 + o.to_digit(8).unwrap_or(0);
                                chars.next();
                            }
                            _ => break,
                        }
                    }
                    bytes.push(v as u8);
                }
                Some(other) => {
                    let mut buf = [0u8; 4];
                    bytes.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
                }
                None => bytes.push(b'\\'),
            },
            other => {
                let mut buf = [0u8; 4];
                bytes.extend_from_slice(other.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    String::from_utf8_lossy(&bytes).to_string()
}

/// Parse porcelain v1 lines into changed file paths.
///
/// The status columns occupy the first 3 bytes of each line (`XY `); the line
/// must NOT be trimmed before slicing, or unstaged changes (` M file`) lose
/// their first filename character. Rename/copy lines (`R  old -> new`) are
/// resolved to the new path. Quoted paths are decoded.
fn parse_changed_files(porcelain: &str) -> Vec<String> {
    porcelain
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            if l.len() < 3 {
                return l.trim().to_string();
            }
            let path = l[3..].trim().to_string();
            if path.contains(" -> ") && (l.starts_with('R') || l.starts_with('C')) {
                path.split_once(" -> ")
                    .map(|(_, new)| unquote_git_path(new.trim()))
                    .unwrap_or_else(|| unquote_git_path(&path))
            } else {
                unquote_git_path(&path)
            }
        })
        .collect()
}

pub fn git_status(path: &Path) -> AppResult<GitStatus> {
    let root = crate::indexer::find_git_root(path)
        .ok_or_else(|| AppError::Message("Not inside a Git repository".into()))?;

    let branch = run_git(&root, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_string();
    let porcelain = run_git(&root, &["status", "--porcelain"])?;
    let changed_files = parse_changed_files(&porcelain);

    let suggested_message = HeuristicProvider.suggest_commit_message(&branch, &changed_files);

    Ok(GitStatus {
        root: root.to_string_lossy().to_string(),
        branch,
        porcelain,
        changed_files,
        suggested_message,
    })
}

pub fn git_commit(path: &Path, message: &str, files: Option<&[String]>) -> AppResult<String> {
    let root = crate::indexer::find_git_root(path)
        .ok_or_else(|| AppError::Message("Not inside a Git repository".into()))?;
    if message.trim().is_empty() {
        return Err(AppError::Message("Commit message is empty".into()));
    }
    // Only ever stage the explicitly selected files. A blanket `git add -A`
    // would sweep in changes the user never reviewed.
    match files {
        Some(files) if !files.is_empty() => {
            run_git_args(&root, &["add", "--"], files)?;
            // The pathspec keeps the commit scoped to the selected files:
            // without it, `git commit -m` would also commit whatever the user
            // happened to stage in a terminal beforehand.
            run_git_args(&root, &["commit", "-m", message, "--"], files)?;
        }
        _ => {
            return Err(AppError::Message("No files selected to commit".into()));
        }
    }
    let hash = run_git(&root, &["rev-parse", "--short", "HEAD"])?
        .trim()
        .to_string();
    Ok(hash)
}

pub fn git_diff(path: &Path, file: Option<&str>) -> AppResult<String> {
    let root = crate::indexer::find_git_root(path)
        .ok_or_else(|| AppError::Message("Not inside a Git repository".into()))?;
    // `--` terminates option parsing: a file literally named `--output=/x`
    // must be treated as a path, never as a git option (injection guard).
    let mut args = vec!["diff", "--stat", "--"];
    if let Some(f) = file {
        args.push(f);
    }
    let stat = run_git(&root, &args)?;

    // Get the actual diff for the first 500 lines
    let mut diff_args = vec!["diff", "--unified=3", "--"];
    if let Some(f) = file {
        diff_args.push(f);
    }
    let diff = run_git(&root, &diff_args)?;
    let truncated: String = diff.lines().take(500).collect::<Vec<_>>().join("\n");

    Ok(format!(
        "=== Files changed ===\n{}\n\n=== Diff ===\n{}",
        stat, truncated
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_changed_files_keeps_full_name_for_unstaged() {
        let files = parse_changed_files(" M file.txt\n?? newfile.md\nM  staged.txt\n D gone.txt\n");
        assert_eq!(
            files,
            vec!["file.txt", "newfile.md", "staged.txt", "gone.txt"]
        );
    }

    #[test]
    fn test_parse_changed_files_resolves_rename() {
        let files = parse_changed_files("R  old.txt -> new.txt\nR  docs/old.md -> docs/new.md");
        assert_eq!(files, vec!["new.txt", "docs/new.md"]);
    }

    #[test]
    fn test_parse_changed_files_empty() {
        assert!(parse_changed_files("").is_empty());
        assert!(parse_changed_files("  \n\n").is_empty());
    }

    #[test]
    fn test_parse_changed_files_decodes_quoted_paths() {
        // quotePath=true style output: C-quoted, non-ASCII as UTF-8 octal bytes.
        let files = parse_changed_files(
            "?? \"with space.txt\"\n?? \"\\344\\270\\255\\346\\226\\207\\346\\226\\207\\346\\241\\243.txt\"\n",
        );
        assert_eq!(files[0], "with space.txt");
        assert_eq!(files[1], "中文文档.txt");
        // Escaped quotes and control characters decode too.
        let quoted = parse_changed_files("?? \"a\\\"b.txt\"\n");
        assert_eq!(quoted, vec!["a\"b.txt"]);
        // Plain paths pass through untouched.
        let plain = parse_changed_files("?? plain.txt\n");
        assert_eq!(plain, vec!["plain.txt"]);
    }

    #[test]
    fn test_parse_changed_files_quoted_rename() {
        let files = parse_changed_files("R  \"old one.txt\" -> \"new 中.txt\"");
        assert_eq!(files, vec!["new 中.txt"]);
    }

    #[test]
    fn test_git_commit_only_commits_selected_paths() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&repo)
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
        };
        if !run(&["init", "-q", "-b", "main"]) {
            eprintln!("git unavailable; skipping commit-pathspec test");
            return;
        }
        let _ = run(&["config", "user.email", "t@t"]);
        let _ = run(&["config", "user.name", "t"]);

        // selected.txt is committed via FileJanitor; staged-elsewhere.txt was
        // staged by the user in a terminal beforehand and must NOT ride along.
        std::fs::write(repo.join("selected.txt"), b"1").unwrap();
        std::fs::write(repo.join("staged-elsewhere.txt"), b"2").unwrap();
        let _ = run(&["add", "--", "staged-elsewhere.txt"]);

        git_commit(
            &repo,
            "test: only selected",
            Some(&["selected.txt".to_string()]),
        )
        .expect("commit");

        let committed = std::process::Command::new("git")
            .args(["show", "--pretty=format:", "--name-only", "HEAD"])
            .current_dir(&repo)
            .output()
            .unwrap();
        let names = String::from_utf8_lossy(&committed.stdout).to_string();
        assert!(
            names.contains("selected.txt"),
            "selected file must be committed: {names}"
        );
        assert!(
            !names.contains("staged-elsewhere.txt"),
            "files staged outside the app must not ride along: {names}"
        );
    }

    #[test]
    fn test_git_diff_blocks_option_injection() {
        // A file whose name looks like a git option (no `/`, so it is a legal
        // single path component) must never be interpreted as an option:
        // `git diff --output=<file>` would write a file on disk.
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let init = std::process::Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(&repo)
            .status();
        if !init.map(|s| s.success()).unwrap_or(false) {
            eprintln!("git unavailable; skipping injection test");
            return;
        }
        // Configure a local identity so git add/commit don't fail.
        let _ = std::process::Command::new("git")
            .args(["config", "user.email", "t@t"])
            .current_dir(&repo)
            .status();
        let _ = std::process::Command::new("git")
            .args(["config", "user.name", "t"])
            .current_dir(&repo)
            .status();

        let evil_name = "--output=filejanitor_pwned";
        let evil = repo.join(evil_name);
        std::fs::write(&evil, b"x").unwrap();
        std::process::Command::new("git")
            .args(["add", "--", evil_name])
            .current_dir(&repo)
            .status()
            .unwrap();

        // If git treated the name as an option, it would write this file
        // inside the repo.
        let victim = repo.join("filejanitor_pwned");
        let _ = std::fs::remove_file(&victim);
        let _ = git_diff(&repo, Some(evil_name));
        assert!(
            !victim.exists(),
            "git option injection must not write files"
        );
    }
}
