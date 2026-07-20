use crate::config::{AppError, AppResult, MoveRecord};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizeRule {
    /// Match by extension, e.g. "pdf"
    pub extension: Option<String>,
    /// Match filename contains (case-insensitive)
    pub name_contains: Option<String>,
    /// Relative destination folder under workspace root
    pub target_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizePlanItem {
    pub from: String,
    pub to: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizePlan {
    pub items: Vec<OrganizePlanItem>,
}

/// Preview organize by walking the workspace tree recursively.
/// `max_depth` limits how deep we scan (relative to workspace root); default 3.
pub fn preview_organize(root: &Path, rules: &[OrganizeRule]) -> AppResult<OrganizePlan> {
    preview_organize_with_depth(root, rules, 3)
}

pub fn preview_organize_with_depth(
    root: &Path,
    rules: &[OrganizeRule],
    max_depth: usize,
) -> AppResult<OrganizePlan> {
    if !root.is_dir() {
        return Err(AppError::Message("Workspace root is not a directory".into()));
    }

    // Build a set of target dir names so we skip files already inside them.
    let target_names: std::collections::HashSet<&str> =
        rules.iter().map(|r| r.target_dir.as_str()).collect();

    let mut items = Vec::new();

    for entry in WalkDir::new(root)
        .max_depth(max_depth)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            // Skip hidden dirs and known noise
            let name = e.file_name().to_string_lossy();
            if e.file_type().is_dir() {
                !matches!(
                    name.as_ref(),
                    ".git" | "node_modules" | "target" | ".filejanitor" | ".venv" | "__pycache__"
                        | "_DuplicatesReview"
                ) && !target_names.contains(name.as_ref())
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
        if !path.is_file() {
            continue;
        }

        let name = entry.file_name().to_string_lossy().to_string();
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();

        for rule in rules {
            let ext_ok = rule
                .extension
                .as_ref()
                .map(|e| e.eq_ignore_ascii_case(&ext))
                .unwrap_or(true);
            let name_ok = rule
                .name_contains
                .as_ref()
                .map(|s| name.to_lowercase().contains(&s.to_lowercase()))
                .unwrap_or(true);
            if !(ext_ok && name_ok) {
                continue;
            }
            if rule.extension.is_none() && rule.name_contains.is_none() {
                continue;
            }

            let dest_dir = root.join(&rule.target_dir);
            let dest = dest_dir.join(&name);
            if dest == path {
                break;
            }

            // Uniquify if target already exists somewhere else
            let dest = if dest.exists() {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file".into());
                let ext = path
                    .extension()
                    .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                    .unwrap_or_default();
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                dest_dir.join(format!("{}_{}{}", stem, ts, ext))
            } else {
                dest
            };

            let rel = path
                .strip_prefix(root)
                .unwrap_or(path)
                .to_string_lossy()
                .to_string();
            let reason = format!("matched rule → {}  (from {})", rule.target_dir, rel);
            items.push(OrganizePlanItem {
                from: path.to_string_lossy().to_string(),
                to: dest.to_string_lossy().to_string(),
                reason,
            });
            break;
        }
    }
    Ok(OrganizePlan { items })
}

pub fn apply_organize(plan: &OrganizePlan) -> AppResult<Vec<MoveRecord>> {
    let mut moves = Vec::new();
    for item in &plan.items {
        let from = PathBuf::from(&item.from);
        let to = PathBuf::from(&item.to);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if to.exists() {
            return Err(AppError::Message(format!(
                "Target already exists: {}",
                item.to
            )));
        }
        fs::rename(&from, &to)?;
        moves.push(MoveRecord {
            from: item.from.clone(),
            to: item.to.clone(),
        });
    }
    Ok(moves)
}

pub fn undo_moves(moves: &[MoveRecord]) -> AppResult<()> {
    for m in moves.iter().rev() {
        let from = PathBuf::from(&m.to);
        let to = PathBuf::from(&m.from);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        if to.exists() {
            return Err(AppError::Message(format!(
                "Cannot undo, path occupied: {}",
                m.from
            )));
        }
        fs::rename(&from, &to)?;
    }
    Ok(())
}

pub fn default_course_rules() -> Vec<OrganizeRule> {
    vec![
        OrganizeRule {
            extension: Some("pdf".into()),
            name_contains: None,
            target_dir: "Docs/PDF".into(),
        },
        OrganizeRule {
            extension: Some("md".into()),
            name_contains: None,
            target_dir: "Docs/Markdown".into(),
        },
        OrganizeRule {
            extension: Some("docx".into()),
            name_contains: None,
            target_dir: "Docs/Word".into(),
        },
        OrganizeRule {
            extension: Some("pptx".into()),
            name_contains: None,
            target_dir: "Docs/Slides".into(),
        },
        OrganizeRule {
            extension: Some("py".into()),
            name_contains: None,
            target_dir: "Code/Python".into(),
        },
        OrganizeRule {
            extension: Some("rs".into()),
            name_contains: None,
            target_dir: "Code/Rust".into(),
        },
        OrganizeRule {
            extension: Some("ipynb".into()),
            name_contains: None,
            target_dir: "Code/Notebooks".into(),
        },
        OrganizeRule {
            extension: Some("zip".into()),
            name_contains: None,
            target_dir: "Archives".into(),
        },
        OrganizeRule {
            extension: Some("png".into()),
            name_contains: None,
            target_dir: "Media/Images".into(),
        },
        OrganizeRule {
            extension: Some("jpg".into()),
            name_contains: None,
            target_dir: "Media/Images".into(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp_workspace() -> (PathBuf, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().to_path_buf();
        (root, dir)
    }

    fn touch(root: &PathBuf, rel: &str) -> PathBuf {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).ok();
        }
        fs::write(&p, b"test content").ok();
        p
    }

    #[test]
    fn test_preview_organize_pdfs() {
        let (root, _tmp) = temp_workspace();
        touch(&root, "lecture1.pdf");
        touch(&root, "notes.md");
        touch(&root, "data.csv");

        let rules = default_course_rules();
        let plan = preview_organize(&root, &rules).expect("preview succeed");

        let pdf = plan.items.iter().find(|i| i.from.ends_with("lecture1.pdf"));
        assert!(pdf.is_some(), "pdf should be in plan");
        let pdf = pdf.unwrap();
        assert!(pdf.to.contains("Docs/PDF"), "pdf should go to Docs/PDF");

        let md = plan.items.iter().find(|i| i.from.ends_with("notes.md"));
        assert!(md.is_some(), "md should be in plan");

        let csv = plan.items.iter().find(|i| i.from.ends_with("data.csv"));
        assert!(csv.is_none(), "csv should NOT be in default plan");
    }

    #[test]
    fn test_preview_organize_noop_on_empty() {
        let (root, _tmp) = temp_workspace();
        let rules = default_course_rules();
        let plan = preview_organize(&root, &rules).expect("preview succeed");
        assert!(plan.items.is_empty(), "empty dir should produce no plan items");
    }

    #[test]
    fn test_preview_organize_skips_already_sorted() {
        let (root, _tmp) = temp_workspace();
        let target = root.join("Docs/PDF");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("already_there.pdf"), b"content").ok();

        let rules = default_course_rules();
        let plan = preview_organize(&root, &rules).expect("preview succeed");

        let in_target = plan
            .items
            .iter()
            .find(|i| i.from.contains("already_there.pdf"));
        assert!(in_target.is_none(), "already-sorted file should be skipped");
    }

    #[test]
    fn test_apply_and_undo() {
        let (root, _tmp) = temp_workspace();
        let src = touch(&root, "slide.pptx");
        let src_str = src.to_string_lossy().to_string();

        let rules = default_course_rules();
        let plan = preview_organize(&root, &rules).expect("preview succeed");
        assert!(!plan.items.is_empty());

        let moves = apply_organize(&plan).expect("apply succeed");
        assert_eq!(moves.len(), plan.items.len(), "all planned items moved");

        assert!(!src.exists(), "original file should be gone after move");
        let dest = PathBuf::from(&plan.items[0].to);
        assert!(dest.exists(), "file should be at destination");

        undo_moves(&moves).expect("undo succeed");
        assert!(
            PathBuf::from(&src_str).exists(),
            "original file should be restored after undo"
        );
    }

    #[test]
    fn test_apply_target_exists_error() {
        let (root, _tmp) = temp_workspace();
        let src = touch(&root, "notes.md");

        let rules = default_course_rules();
        let plan = preview_organize(&root, &rules).expect("preview succeed");

        let dest = PathBuf::from(&plan.items[0].to);
        fs::create_dir_all(dest.parent().unwrap()).ok();
        fs::write(&dest, b"blocker").ok();

        let result = apply_organize(&plan);
        assert!(result.is_err(), "should fail when target exists");
        assert!(src.exists(), "source should still be there on failure");
    }

    #[test]
    fn test_recursive_organize_finds_nested() {
        let (root, _tmp) = temp_workspace();
        touch(&root, "subdir/lecture.pdf");
        touch(&root, "subdir/deep/notes.md");
        touch(&root, "subdir/deep/very/deep/slides.pptx");

        let rules = default_course_rules();
        let plan = preview_organize_with_depth(&root, &rules, 3).expect("preview succeed");

        // depth 3 should find subdir/lecture.pdf and subdir/deep/notes.md
        // but NOT subdir/deep/very/deep/slides.pptx
        let pdf = plan.items.iter().find(|i| i.from.contains("lecture.pdf"));
        assert!(pdf.is_some(), "nested pdf within depth should be found");

        let md = plan.items.iter().find(|i| i.from.contains("notes.md"));
        assert!(md.is_some(), "nested md within depth should be found");

        let pptx = plan.items.iter().find(|i| i.from.contains("slides.pptx"));
        assert!(pptx.is_none(), "too-deep file should be skipped");
    }
}
