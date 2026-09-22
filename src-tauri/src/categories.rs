/// Single source of truth for file → category mapping.
/// Used by `rules.rs` (default organize rules) and `ai.rs` (classify suggestions)
/// so the two can never drift apart.

pub struct CategoryRule {
    pub extensions: &'static [&'static str],
    pub target: &'static str,
}

pub(crate) const TABLE: [CategoryRule; 28] = [
    // Docs
    CategoryRule {
        extensions: &["pdf"],
        target: "Docs/PDF",
    },
    CategoryRule {
        extensions: &["doc", "docx"],
        target: "Docs/Word",
    },
    CategoryRule {
        extensions: &["xls", "xlsx", "csv"],
        target: "Docs/Sheets",
    },
    CategoryRule {
        extensions: &["ppt", "pptx"],
        target: "Docs/Slides",
    },
    CategoryRule {
        extensions: &["md"],
        target: "Docs/Markdown",
    },
    CategoryRule {
        extensions: &["txt", "rst"],
        target: "Docs/Text",
    },
    CategoryRule {
        extensions: &["tex", "bib"],
        target: "Docs/Latex",
    },
    // Code
    CategoryRule {
        extensions: &["py"],
        target: "Code/Python",
    },
    CategoryRule {
        extensions: &["rs"],
        target: "Code/Rust",
    },
    CategoryRule {
        extensions: &["ts", "tsx"],
        target: "Code/TypeScript",
    },
    CategoryRule {
        extensions: &["js", "jsx"],
        target: "Code/JavaScript",
    },
    CategoryRule {
        extensions: &["c", "h"],
        target: "Code/C",
    },
    CategoryRule {
        extensions: &["cpp", "hpp", "cc", "cxx"],
        target: "Code/Cpp",
    },
    CategoryRule {
        extensions: &["java"],
        target: "Code/Java",
    },
    CategoryRule {
        extensions: &["go"],
        target: "Code/Go",
    },
    CategoryRule {
        extensions: &["ipynb"],
        target: "Code/Notebooks",
    },
    CategoryRule {
        extensions: &["sh", "bash", "zsh"],
        target: "Code/Scripts",
    },
    CategoryRule {
        extensions: &["sql"],
        target: "Code/SQL",
    },
    CategoryRule {
        extensions: &["html", "htm"],
        target: "Code/Web",
    },
    CategoryRule {
        extensions: &["css", "scss", "less"],
        target: "Code/Styles",
    },
    CategoryRule {
        extensions: &["json", "yaml", "yml", "toml", "xml"],
        target: "Code/Config",
    },
    // Media
    CategoryRule {
        extensions: &["png", "jpg", "jpeg", "gif", "bmp", "webp", "svg"],
        target: "Media/Images",
    },
    CategoryRule {
        extensions: &["mp4", "mov", "avi", "mkv", "webm"],
        target: "Media/Videos",
    },
    CategoryRule {
        extensions: &["mp3", "wav", "flac", "ogg", "aac", "m4a"],
        target: "Media/Audio",
    },
    // Archives
    CategoryRule {
        extensions: &["zip", "tar", "gz", "bz2", "xz", "7z", "rar"],
        target: "Archives",
    },
    // Data
    CategoryRule {
        extensions: &["log"],
        target: "Data/Logs",
    },
    CategoryRule {
        extensions: &["pkl", "pickle", "pt", "onnx", "bin"],
        target: "Data/Models",
    },
    CategoryRule {
        extensions: &["npy", "npz", "h5", "hdf5"],
        target: "Data/Numeric",
    },
];

/// Map a file (by extension, with name-based fallbacks) to a category path.
/// Returns `None` when nothing matches.
pub fn category_for(extension: &str, file_name: &str) -> Option<&'static str> {
    let ext = extension.to_lowercase();
    for rule in TABLE.iter() {
        if rule.extensions.contains(&ext.as_str()) {
            return Some(rule.target);
        }
    }
    let name = file_name.to_lowercase();
    if name.contains("readme") || name.contains("changelog") || name.contains("license") {
        Some("Docs/Text")
    } else if name.starts_with("makefile") || name.starts_with("dockerfile") {
        Some("Code/Config")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extension_categories() {
        assert_eq!(category_for("PDF", "x"), Some("Docs/PDF"));
        assert_eq!(category_for("py", "x.py"), Some("Code/Python"));
        assert_eq!(category_for("MP4", "v.mp4"), Some("Media/Videos"));
        assert_eq!(category_for("unknown_ext", "x.zzz"), None);
    }

    #[test]
    fn test_name_based_categories() {
        assert_eq!(category_for("", "README"), Some("Docs/Text"));
        assert_eq!(category_for("", "License"), Some("Docs/Text"));
        assert_eq!(category_for("", "Dockerfile"), Some("Code/Config"));
        assert_eq!(category_for("", "notes"), None);
    }

    #[test]
    fn test_table_has_no_duplicate_extensions() {
        let mut all: Vec<&str> = Vec::new();
        for r in TABLE.iter() {
            all.extend(r.extensions.iter().copied());
        }
        let mut sorted = all.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(
            sorted.len(),
            all.len(),
            "extensions must be unique across rules"
        );
    }
}
