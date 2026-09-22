// ── Learn an organizing style from an example folder ────────────
//
// The idea: a well-organized folder IS a rules table waiting to be read.
// Every file's parent (relative to the example root) is a (extension/name →
// target folder) vote. Aggregate the votes, keep the ones that agree with
// themselves, and the result is a plain `OrganizeRule` list the existing
// rules engine, editor, and preview → confirm → undo pipeline already
// understand — no AI, no network, nothing leaves the machine.

use crate::config::{privacy_excluded, AppError, AppResult};
use crate::indexer::skip_dir;
use crate::rules::OrganizeRule;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Component, Path};
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize)]
pub struct LearnedRules {
    pub rules: Vec<OrganizeRule>,
    pub files_scanned: usize,
    /// Files whose parent (relative to the example root) yields a usable
    /// target folder — the actual style evidence.
    pub files_with_target: usize,
    pub report: String,
}

/// Learning thresholds. An extension must land in one folder ≥70% of the
/// time to become a rule; a name token needs ≥2 occurrences and ≥80% purity
/// so generic words that show up everywhere ("hw", "notes") never win.
const EXT_MIN_PURITY: f64 = 0.7;
const NAME_MIN_SUPPORT: usize = 2;
const NAME_MIN_PURITY: f64 = 0.8;
/// Caps keep the learned rule set reviewable by a human in the editor.
const MAX_NAME_RULES: usize = 40;
const MAX_EXT_RULES: usize = 120;
const MAX_TARGET_DEPTH: usize = 4;
/// How deep into the example folder style evidence is collected.
const EXAMPLE_SCAN_DEPTH: usize = 6;

/// Generic words that carry no organizational signal.
const STOPWORDS: [&str; 12] = [
    "copy", "new", "old", "final", "backup", "untitled", "temp", "tmp", "draft", "version",
    "notes", "readme",
];

pub fn learn_rules(example_root: &Path, excludes: &[String]) -> AppResult<LearnedRules> {
    if !example_root.is_dir() {
        return Err(AppError::Message("示例路径不是文件夹".into()));
    }

    let mut ext_votes: HashMap<String, HashMap<String, u64>> = HashMap::new();
    let mut token_votes: HashMap<String, HashMap<String, u64>> = HashMap::new();
    let mut files_scanned = 0usize;
    let mut files_with_target = 0usize;

    for entry in WalkDir::new(example_root)
        .max_depth(EXAMPLE_SCAN_DEPTH)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            // Privacy exclusions never contribute style votes.
            if e.depth() > 0 && privacy_excluded(excludes, e.path()) {
                return false;
            }
            if e.file_type().is_dir() {
                let name = e.file_name().to_string_lossy();
                e.depth() == 0 || (!skip_dir(&name) && !name.starts_with('.'))
            } else {
                true
            }
        })
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        files_scanned += 1;
        let path = entry.path();
        // Target folder = parent relative to the example root. A file sitting
        // directly in the root carries no style signal.
        let Some(target) = path
            .parent()
            .and_then(|p| p.strip_prefix(example_root).ok())
            .and_then(sanitize_target_dir)
        else {
            continue;
        };
        files_with_target += 1;

        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !ext.is_empty() {
            *ext_votes
                .entry(ext)
                .or_default()
                .entry(target.clone())
                .or_default() += 1;
        }

        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        for token in tokenize(&stem) {
            *token_votes
                .entry(token)
                .or_default()
                .entry(target.clone())
                .or_default() += 1;
        }
    }

    // Name rules first: they are more specific and the engine is
    // first-match-wins.
    let mut rules = pick_rules(
        token_votes,
        NAME_MIN_SUPPORT,
        NAME_MIN_PURITY,
        MAX_NAME_RULES,
        true,
    );
    let name_count = rules.len();
    rules.extend(pick_rules(
        ext_votes,
        1,
        EXT_MIN_PURITY,
        MAX_EXT_RULES,
        false,
    ));
    let ext_count = rules.len() - name_count;

    let report = format!(
        "从示例文件夹的 {} 个文件（{} 个有归类信号）学到 {} 条规则：{} 条文件名规则 + {} 条扩展名规则；请审查后点「保存规则」，之后「预览规则整理」即按此风格整理",
        files_scanned, files_with_target, rules.len(), name_count, ext_count
    );
    Ok(LearnedRules {
        rules,
        files_scanned,
        files_with_target,
        report,
    })
}

/// Turn per-key target votes into rules: keep keys whose votes concentrate
/// on one target beyond the purity threshold, best-supported first (ties by
/// key so HashMap iteration order never leaks into the result).
fn pick_rules(
    votes: HashMap<String, HashMap<String, u64>>,
    min_support: usize,
    min_purity: f64,
    cap: usize,
    by_name: bool,
) -> Vec<OrganizeRule> {
    let mut candidates: Vec<(String, String, u64)> = Vec::new();
    for (key, by_target) in votes {
        let total: u64 = by_target.values().sum();
        if (total as usize) < min_support {
            continue;
        }
        let (best_target, best) = by_target
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| a.0.cmp(b.0)))
            .expect("vote maps are never empty here");
        let purity = *best as f64 / total as f64;
        if purity >= min_purity {
            candidates.push((key, best_target.clone(), total));
        }
    }
    candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    candidates
        .into_iter()
        .take(cap)
        .map(|(key, target_dir, _)| {
            let (extension, name_contains) = if by_name {
                (None, Some(key))
            } else {
                (Some(key), None)
            };
            OrganizeRule {
                extension,
                name_contains,
                target_dir,
            }
        })
        .collect()
}

/// Validate a learned target folder: relative, no traversal, no hidden or
/// oversized segments, bounded depth. Unlike the LLM sanitizer this allows
/// non-ASCII (CJK folder names), because the input is real directory names
/// from disk, not model output.
fn sanitize_target_dir(rel: &Path) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for comp in rel.components() {
        let Component::Normal(seg) = comp else {
            return None; // `..`, `.`, root — never a learnable target
        };
        let s = seg.to_string_lossy();
        if s.is_empty() || s.starts_with('.') || s.chars().count() > 64 {
            return None;
        }
        if s.chars()
            .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c))
        {
            return None;
        }
        parts.push(s.to_string());
    }
    if parts.is_empty() || parts.len() > MAX_TARGET_DEPTH {
        return None;
    }
    Some(parts.join("/"))
}

fn push_token(cur: &mut String, tokens: &mut Vec<String>) {
    let t = cur.to_lowercase();
    if t.chars().count() >= 2 && !STOPWORDS.contains(&t.as_str()) {
        tokens.push(t);
    }
    cur.clear();
}

/// Split a filename stem into lowercase tokens. Separators and digits break
/// tokens (digit runs are dropped), a camelCase hump splits
/// ("OsNotes" → "os", "notes"), and CJK runs are kept whole
/// ("实验报告-1" → "实验报告"). Single characters carry too little signal
/// and are dropped along with stopwords.
fn tokenize(stem: &str) -> Vec<String> {
    fn class(ch: char) -> u8 {
        if ch.is_ascii_uppercase() {
            1
        } else if ch.is_ascii_lowercase() {
            2
        } else if ch.is_ascii_digit() {
            9
        } else if ch.is_alphabetic() {
            3 // CJK and other non-ASCII scripts
        } else {
            0 // separator
        }
    }

    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut prev_class = 0u8;
    for ch in stem.chars() {
        let k = class(ch);
        if k == 0 || k == 9 {
            push_token(&mut cur, &mut tokens);
            prev_class = 0;
            continue;
        }
        let starts_new_token = if cur.is_empty() {
            false
        } else if matches!((prev_class, k), (1 | 2, 1 | 2)) {
            prev_class == 2 && k == 1 // lower → upper is the camelCase hump
        } else {
            prev_class != k // ASCII ↔ CJK boundary
        };
        if starts_new_token {
            push_token(&mut cur, &mut tokens);
        }
        cur.push(ch);
        prev_class = k;
    }
    push_token(&mut cur, &mut tokens);
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn touch(root: &Path, rel: &str) -> PathBuf {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().expect("parent")).unwrap();
        fs::write(&p, b"x").unwrap();
        p
    }

    fn name_rule<'a>(rules: &'a [OrganizeRule], token: &str) -> Option<&'a OrganizeRule> {
        rules
            .iter()
            .find(|r| r.name_contains.as_deref() == Some(token))
    }

    fn ext_rule<'a>(rules: &'a [OrganizeRule], ext: &str) -> Option<&'a OrganizeRule> {
        rules.iter().find(|r| r.extension.as_deref() == Some(ext))
    }

    #[test]
    fn test_learns_extension_majority() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "课程/OS/a.pdf");
        touch(dir.path(), "课程/OS/b.pdf");
        touch(dir.path(), "课程/OS/c.pdf");
        touch(dir.path(), "课程/DB/d.pdf"); // 1/4 votes → majority still OS
        touch(dir.path(), "课程/OS/lab.py");

        let learned = learn_rules(dir.path(), &[]).unwrap();
        let pdf = ext_rule(&learned.rules, "pdf").expect("pdf rule learned");
        assert_eq!(pdf.target_dir, "课程/OS");
        assert_eq!(
            ext_rule(&learned.rules, "py").unwrap().target_dir,
            "课程/OS"
        );
        assert_eq!(learned.files_with_target, 5);
    }

    #[test]
    fn test_pure_extension_minority_is_not_learned() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "Docs/a.txt");
        touch(dir.path(), "Docs/b.txt");
        touch(dir.path(), "Docs/c.txt");
        touch(dir.path(), "Code/d.txt"); // txt purity 0.75 → OK
        touch(dir.path(), "Docs/e.txt");
        touch(dir.path(), "Code/f.txt");
        touch(dir.path(), "Code/g.txt");
        // txt: Docs 4, Code 3 → purity 0.57 < 0.7 → no rule
        let learned = learn_rules(dir.path(), &[]).unwrap();
        assert!(
            ext_rule(&learned.rules, "txt").is_none(),
            "split extension must not become a rule"
        );
    }

    #[test]
    fn test_name_token_rules_with_purity_and_support() {
        let dir = tempfile::tempdir().unwrap();
        // "os" appears twice, always in OS → learnable.
        touch(dir.path(), "课程/OS/os-hw1.pdf");
        touch(dir.path(), "课程/OS/os-hw2.pdf");
        // "hw" appears three times but splits 2:1 → below purity.
        touch(dir.path(), "课程/DB/db-hw1.pdf");
        // "db" is pure but support 1 → below support threshold.
        // camelCase: "os" again via the hump, plus "notes"/"slides" once each.
        touch(dir.path(), "课程/OS/OsNotes.pdf");
        touch(dir.path(), "课程/OS/OsSlides.pdf");

        let learned = learn_rules(dir.path(), &[]).unwrap();
        let os = name_rule(&learned.rules, "os").expect("os token is learnable");
        assert_eq!(os.target_dir, "课程/OS");
        assert!(
            name_rule(&learned.rules, "hw").is_none(),
            "impure token must be rejected"
        );
        assert!(
            name_rule(&learned.rules, "db").is_none(),
            "support-1 token must be rejected"
        );
        assert!(name_rule(&learned.rules, "notes").is_none());
        assert!(name_rule(&learned.rules, "slides").is_none());
    }

    #[test]
    fn test_root_files_and_noise_dirs_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "loose.pdf"); // in the example root: no signal
        touch(dir.path(), "node_modules/pkg/a.pdf"); // noise: not even scanned
        touch(dir.path(), ".hidden/b.pdf"); // hidden dir: no signal
        touch(dir.path(), "课程/OS/ok.pdf");

        let learned = learn_rules(dir.path(), &[]).unwrap();
        assert_eq!(learned.files_scanned, 2, "loose.pdf + ok.pdf");
        assert_eq!(learned.files_with_target, 1);
        assert!(learned.rules.iter().all(|r| r.target_dir == "课程/OS"));
    }

    #[test]
    fn test_cjk_tokens_and_targets_preserved() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "实验/报告/实验报告-1.pdf");
        touch(dir.path(), "实验/报告/实验报告-2.pdf");
        touch(dir.path(), "实验/报告/实验报告-3.pdf");

        let learned = learn_rules(dir.path(), &[]).unwrap();
        let rule = name_rule(&learned.rules, "实验报告").expect("CJK token learned");
        assert_eq!(rule.target_dir, "实验/报告");
    }

    #[test]
    fn test_name_rules_precede_extension_rules() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "A/os-1.pdf");
        touch(dir.path(), "A/os-2.pdf");
        touch(dir.path(), "A/x.md");

        let learned = learn_rules(dir.path(), &[]).unwrap();
        let first_name = learned
            .rules
            .iter()
            .position(|r| r.name_contains.is_some())
            .expect("a name rule exists");
        let first_ext = learned
            .rules
            .iter()
            .position(|r| r.extension.is_some())
            .expect("an extension rule exists");
        assert!(
            first_name < first_ext,
            "specific name rules must win under first-match-wins"
        );
    }

    #[test]
    fn test_sanitize_target_dir() {
        assert_eq!(
            sanitize_target_dir(Path::new("课程/OS")),
            Some("课程/OS".into())
        );
        assert_eq!(sanitize_target_dir(Path::new("a/b")), Some("a/b".into()));
        assert_eq!(sanitize_target_dir(Path::new("a/../b")), None);
        assert_eq!(sanitize_target_dir(Path::new(".hidden/x")), None);
        assert_eq!(sanitize_target_dir(Path::new("a/b/c/d/e")), None);
    }

    #[test]
    fn test_learned_rules_work_with_the_rules_engine() {
        // End to end: rules learned from an example folder organize a
        // different folder through the normal preview pipeline.
        let example = tempfile::tempdir().unwrap();
        touch(example.path(), "课程/OS/os-midterm.pdf");
        touch(example.path(), "课程/OS/os-final.pdf");
        touch(example.path(), "课程/OS/lab1.py");
        touch(example.path(), "论文/db-survey.pdf");
        touch(example.path(), "论文/db-notes.pdf");

        let learned = learn_rules(example.path(), &[]).unwrap();
        // pdf votes split 2:2 → below purity, dropped; py → 课程/OS.
        // tokens: os(2→课程/OS), db(2→论文), lab(1 → support), midterm/final/survey/notes → stopwords/support.
        assert!(ext_rule(&learned.rules, "pdf").is_none());
        assert!(name_rule(&learned.rules, "os").is_some());
        assert!(name_rule(&learned.rules, "db").is_some());

        let target = tempfile::tempdir().unwrap();
        touch(target.path(), "os-homework.pdf");
        touch(target.path(), "db-draft.pdf");
        touch(target.path(), "unrelated.xyz");

        let plan = crate::rules::preview_organize(target.path(), &learned.rules).unwrap();
        let to_os = plan
            .items
            .iter()
            .find(|i| i.from.ends_with("os-homework.pdf"))
            .expect("os-named file routed by learned style");
        assert!(to_os.to.ends_with("课程/OS/os-homework.pdf"));
        assert!(plan
            .items
            .iter()
            .any(|i| i.to.ends_with("论文/db-draft.pdf")));
        assert!(!plan.items.iter().any(|i| i.from.ends_with("unrelated.xyz")));
    }
}
