use crate::config::{move_file, AppError, AppResult, MoveRecord};
use crate::indexer::skip_dir;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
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
    let mut reserved: HashSet<PathBuf> = HashSet::new();
    let mut items = Vec::new();

    for entry in WalkDir::new(root)
        .max_depth(max_depth)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            // Skip hidden dirs and known noise
            if e.file_type().is_dir() {
                let name = e.file_name().to_string_lossy();
                !skip_dir(&name) && !target_names.contains(name.as_ref())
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
            let dest_path = dest_dir.join(&name);
            if dest_path == path {
                break;
            }

            // Uniquify if the target already exists or is claimed by an
            // earlier plan item (a-1, a-2, … instead of opaque timestamps).
            let dest = if dest_path.exists() || reserved.contains(&dest_path) {
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file".into());
                let ext = path
                    .extension()
                    .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
                    .unwrap_or_default();
                unique_dest(&dest_dir, &stem, &ext, &reserved)
            } else {
                dest_path
            };
            reserved.insert(dest.clone());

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

/// Pick `stem.ext`, `stem-1.ext`, `stem-2.ext`, … skipping existing paths
/// and paths already reserved by other plan items.
fn unique_dest(dest_dir: &Path, stem: &str, ext: &str, reserved: &HashSet<PathBuf>) -> PathBuf {
    let mut n = 0u32;
    loop {
        let name = if n == 0 {
            format!("{stem}{ext}")
        } else {
            format!("{stem}-{n}{ext}")
        };
        let candidate = dest_dir.join(&name);
        if !candidate.exists() && !reserved.contains(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Validate the plan up front (all sources exist, no target collisions),
/// then move each item; if any move fails, roll back the ones already done
/// so a failure never leaves a half-applied, un-undoable state.
pub fn apply_organize(plan: &OrganizePlan) -> AppResult<Vec<MoveRecord>> {
    let mut tos: HashSet<PathBuf> = HashSet::new();
    for item in &plan.items {
        let from = PathBuf::from(&item.from);
        let to = PathBuf::from(&item.to);
        if from == to {
            return Err(AppError::Message(format!("Source equals target: {}", item.from)));
        }
        if !from.exists() {
            return Err(AppError::Message(format!(
                "Source no longer exists (moved or deleted): {}",
                item.from
            )));
        }
        if to.exists() {
            return Err(AppError::Message(format!("Target already exists: {}", item.to)));
        }
        if !tos.insert(to) {
            return Err(AppError::Message(format!(
                "Duplicate target in plan: {}",
                item.to
            )));
        }
    }

    let mut moves = Vec::new();
    for item in &plan.items {
        let from = PathBuf::from(&item.from);
        let to = PathBuf::from(&item.to);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        match move_file(&from, &to) {
            Ok(()) => moves.push(MoveRecord {
                from: item.from.clone(),
                to: item.to.clone(),
            }),
            Err(e) => {
                for m in moves.iter().rev() {
                    let _ = move_file(Path::new(&m.to), Path::new(&m.from));
                }
                return Err(AppError::Message(format!(
                    "Move failed ({e}); rolled back {} already-applied move(s)",
                    moves.len()
                )));
            }
        }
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
        move_file(&from, &to)?;
    }
    Ok(())
}

/// Default rules built from the shared category table so organize and
/// AI classification always agree on destinations. One rule per extension.
pub fn default_course_rules() -> Vec<OrganizeRule> {
    crate::categories::TABLE
        .iter()
        .flat_map(|c| {
            c.extensions.iter().map(|ext| OrganizeRule {
                extension: Some((*ext).into()),
                name_contains: None,
                target_dir: c.target.into(),
            })
        })
        .collect()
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
        touch(&root, "data.xyz");

        let rules = default_course_rules();
        let plan = preview_organize(&root, &rules).expect("preview succeed");

        let pdf = plan.items.iter().find(|i| i.from.ends_with("lecture1.pdf"));
        assert!(pdf.is_some(), "pdf should be in plan");
        let pdf = pdf.unwrap();
        assert!(pdf.to.contains("Docs/PDF"), "pdf should go to Docs/PDF");

        let md = plan.items.iter().find(|i| i.from.ends_with("notes.md"));
        assert!(md.is_some(), "md should be in plan");

        let xyz = plan.items.iter().find(|i| i.from.ends_with("data.xyz"));
        assert!(xyz.is_none(), "unknown extension should NOT be in plan");
    }

    #[test]
    fn test_preview_organize_csv_matches_sheets() {
        let (root, _tmp) = temp_workspace();
        touch(&root, "grades.csv");
        let plan = preview_organize(&root, &default_course_rules()).expect("preview");
        let csv = plan.items.iter().find(|i| i.from.ends_with("grades.csv"));
        assert!(csv.is_some(), "csv should be matched by default rules");
        assert!(csv.unwrap().to.contains("Docs/Sheets"));
    }

    #[test]
    fn test_preview_same_name_collision_unique_dests() {
        let (root, _tmp) = temp_workspace();
        touch(&root, "a/lecture.pdf");
        touch(&root, "b/lecture.pdf");

        let plan = preview_organize(&root, &default_course_rules()).expect("preview");
        let mut dests: Vec<&str> = plan.items.iter().map(|i| i.to.as_str()).collect();
        dests.sort_unstable();
        dests.dedup();
        assert_eq!(dests.len(), plan.items.len(), "plan targets must be unique");
        assert!(dests.iter().any(|d| d.contains("Docs/PDF")));
    }

    #[test]
    fn test_apply_validate_fails_before_any_move() {
        let (root, _tmp) = temp_workspace();
        let src = touch(&root, "notes.md");
        let rules = default_course_rules();
        let plan = preview_organize(&root, &rules).expect("preview succeed");
        assert!(!plan.items.is_empty());

        // Claim the first target so pre-validation must reject the plan
        let dest = PathBuf::from(&plan.items[0].to);
        fs::create_dir_all(dest.parent().unwrap()).ok();
        fs::write(&dest, b"blocker").ok();

        let result = apply_organize(&plan);
        assert!(result.is_err(), "should fail when target exists");
        assert!(src.exists(), "source should NOT be touched on validation failure");
    }

    #[test]
    fn test_apply_validate_missing_source() {
        let (root, _tmp) = temp_workspace();
        touch(&root, "notes.md");
        let rules = default_course_rules();
        let plan = preview_organize(&root, &rules).expect("preview succeed");
        assert!(!plan.items.is_empty());

        // Delete the source after preview
        fs::remove_file(&plan.items[0].from).ok();

        let result = apply_organize(&plan);
        assert!(result.is_err(), "should fail when source is missing");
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
