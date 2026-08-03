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
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| AppError::Message(format!("Failed to run git: {e}")))?;
    check_output(&output)
}

fn run_git_args(cwd: &Path, base: &[&str], extra: &[String]) -> AppResult<String> {
    let mut cmd = Command::new("git");
    cmd.args(base).args(extra).current_dir(cwd);
    let output = cmd
        .output()
        .map_err(|e| AppError::Message(format!("Failed to run git: {e}")))?;
    check_output(&output)
}

/// Parse porcelain v1 lines into changed file paths.
///
/// The status columns occupy the first 3 bytes of each line (`XY `); the line
/// must NOT be trimmed before slicing, or unstaged changes (` M file`) lose
/// their first filename character. Rename/copy lines (`R  old -> new`) are
/// resolved to the new path.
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
                    .map(|(_, new)| new.trim().to_string())
                    .unwrap_or(path)
            } else {
                path
            }
        })
        .collect()
}

pub fn git_status(path: &Path) -> AppResult<GitStatus> {
    let root = crate::indexer::find_git_root(path).ok_or_else(|| {
        AppError::Message("Not inside a Git repository".into())
    })?;

    let branch = run_git(&root, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_string();
    let porcelain = run_git(&root, &["status", "--porcelain"])?;
    let changed_files = parse_changed_files(&porcelain);

    let suggested_message =
        HeuristicProvider.suggest_commit_message(&branch, &changed_files);

    Ok(GitStatus {
        root: root.to_string_lossy().to_string(),
        branch,
        porcelain,
        changed_files,
        suggested_message,
    })
}

pub fn git_commit(path: &Path, message: &str, files: Option<&[String]>) -> AppResult<String> {
    let root = crate::indexer::find_git_root(path).ok_or_else(|| {
        AppError::Message("Not inside a Git repository".into())
    })?;
    if message.trim().is_empty() {
        return Err(AppError::Message("Commit message is empty".into()));
    }
    match files {
        Some(files) if !files.is_empty() => {
            run_git_args(&root, &["add", "--"], files)?;
        }
        _ => {
            run_git(&root, &["add", "-A"])?;
        }
    }
    run_git(&root, &["commit", "-m", message])?;
    let hash = run_git(&root, &["rev-parse", "--short", "HEAD"])?
        .trim()
        .to_string();
    Ok(hash)
}

pub fn git_diff(path: &Path, file: Option<&str>) -> AppResult<String> {
    let root = crate::indexer::find_git_root(path).ok_or_else(|| {
        AppError::Message("Not inside a Git repository".into())
    })?;
    let mut args = vec!["diff", "--stat"];
    if let Some(f) = file {
        args.push(f);
    }
    let stat = run_git(&root, &args)?;

    // Get the actual diff for the first 500 lines
    let mut diff_args = vec!["diff", "--unified=3"];
    if let Some(f) = file {
        diff_args.push(f);
    }
    let diff = run_git(&root, &diff_args)?;
    let truncated: String = diff
        .lines()
        .take(500)
        .collect::<Vec<_>>()
        .join("\n");

    Ok(format!("=== Files changed ===\n{}\n\n=== Diff ===\n{}", stat, truncated))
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
}
