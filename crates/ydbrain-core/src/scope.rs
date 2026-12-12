//! Which folders of a vault the engine reads. One rule for every scanner (note index, search, graph, file lookup,
//! the folder tree, boards): hidden folders (a leading dot), the folders tools fill (dependencies, build output,
//! caches), and the folder names a vault lists under `exclude:` in its `.ydbrain/vault.yaml`. A listed name is
//! skipped wherever it occurs in the vault.

use std::path::Path;

use crate::schema::MARKER_DIR;
use crate::vault;

/// Folders tools create and fill; never notes.
const TOOL_FOLDERS: [&str; 6] = [
    "node_modules",
    "target",
    "dist",
    "build",
    "__pycache__",
    "venv",
];
/// The vault setting that lists further folders to skip.
const EXCLUDE_KEY: &str = "exclude";

/// The folder names skipped in one vault.
#[derive(Debug, Clone, Default)]
pub struct Exclusions {
    listed: Vec<String>,
}

impl Exclusions {
    /// The exclusions of a vault folder (its own list plus the fixed rule).
    #[must_use]
    pub fn of_vault(vault_dir: &Path) -> Self {
        let listed = vault::read_meta(vault_dir)
            .list(EXCLUDE_KEY)
            .iter()
            .map(|n| n.trim().to_lowercase())
            .filter(|n| !n.is_empty())
            .collect();
        Self { listed }
    }

    /// The exclusions for any folder: those of the vault it lies in (the nearest folder with vault settings), or
    /// the fixed rule alone outside a vault.
    #[must_use]
    pub fn around(dir: &Path) -> Self {
        dir.ancestors()
            .find(|d| d.join(MARKER_DIR).is_dir())
            .map_or_else(Self::default, Self::of_vault)
    }

    /// Whether a folder (or file) of this name is left out.
    #[must_use]
    pub fn skips(&self, name: &str) -> bool {
        if name.starts_with('.') {
            return true;
        }
        let lower = name.to_lowercase();
        TOOL_FOLDERS.contains(&lower.as_str()) || self.listed.contains(&lower)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_hidden_tool_and_listed_folders() {
        let none = Exclusions::default();
        assert!(none.skips(".git") && none.skips("node_modules") && none.skips("Target"));
        assert!(!none.skips("Notlar") && !none.skips("_Inbox"));
        let listed = Exclusions {
            listed: vec!["arsiv".into()],
        };
        assert!(listed.skips("Arsiv") && !listed.skips("Arsivler"));
    }
}
