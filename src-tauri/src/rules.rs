use crate::config::{AppError, AppResult, MoveRecord};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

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

pub fn preview_organize(root: &Path, rules: &[OrganizeRule]) -> AppResult<OrganizePlan> {
    if !root.is_dir() {
        return Err(AppError::Message("Workspace root is not a directory".into()));
    }
    let mut items = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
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
            let reason = format!(
                "matched rule → {}",
                rule.target_dir
            );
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
