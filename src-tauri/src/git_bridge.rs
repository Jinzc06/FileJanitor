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

fn run_git(cwd: &Path, args: &[&str]) -> AppResult<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| AppError::Message(format!("Failed to run git: {e}")))?;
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

pub fn git_status(path: &Path) -> AppResult<GitStatus> {
    let root = crate::indexer::find_git_root(path).ok_or_else(|| {
        AppError::Message("Not inside a Git repository".into())
    })?;

    let branch = run_git(&root, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_string();
    let porcelain = run_git(&root, &["status", "--porcelain"])?;
    let changed_files: Vec<String> = porcelain
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let line = l.trim();
            if line.len() >= 3 {
                line[3..].trim().to_string()
            } else {
                line.to_string()
            }
        })
        .collect();

    let suggested_message = suggest_commit_message(&branch, &changed_files);

    Ok(GitStatus {
        root: root.to_string_lossy().to_string(),
        branch,
        porcelain,
        changed_files,
        suggested_message,
    })
}

fn suggest_commit_message(branch: &str, files: &[String]) -> String {
    if files.is_empty() {
        return "chore: update".into();
    }
    let has_rs = files.iter().any(|f| f.ends_with(".rs"));
    let has_ts = files.iter().any(|f| f.ends_with(".ts") || f.ends_with(".tsx"));
    let has_md = files.iter().any(|f| f.ends_with(".md"));
    let has_py = files.iter().any(|f| f.ends_with(".py"));

    let scope = if has_rs {
        "rust"
    } else if has_ts {
        "ui"
    } else if has_py {
        "python"
    } else if has_md {
        "docs"
    } else {
        "misc"
    };

    let summary = if files.len() == 1 {
        format!("update {}", files[0])
    } else {
        format!("update {} files", files.len())
    };

    format!("chore({scope}): {summary} [branch: {branch}]")
}

pub fn git_commit(path: &Path, message: &str) -> AppResult<String> {
    let root = crate::indexer::find_git_root(path).ok_or_else(|| {
        AppError::Message("Not inside a Git repository".into())
    })?;
    if message.trim().is_empty() {
        return Err(AppError::Message("Commit message is empty".into()));
    }
    run_git(&root, &["add", "-A"])?;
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
