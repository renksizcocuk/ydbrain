//! Following the program when its folder moves. Agents start `ydbrain-cli.exe` by its full path, written into their
//! own settings files when they were connected (the MCP server and the session hooks). The install remembers the
//! folder it last ran from; when it runs from another one, every agent settings file that names the old program path
//! is rewritten to the new one, after a copy of the file is kept. Nothing else in those files changes: only the exact
//! old path, in the forms the files store it in, is replaced.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::clock::LocalTime;
use crate::error::{Result, VaultError};
use crate::records::atomic_write;

/// The record of the folder the program last ran from, under the data folder.
const PLACE_FILE: &str = "place.json";
/// Where copies of rewritten agent settings files are kept, under the data folder.
const BACKUP_DIR: &str = "backups/agent-settings";
/// The program agents start.
pub const AGENT_PROGRAM: &str = "ydbrain-cli.exe";
/// The agent settings files that may name the program, relative to the user's home.
const AGENT_FILES: [&str; 5] = [
    ".claude.json",
    ".claude/settings.json",
    ".codex/config.toml",
    ".gemini/settings.json",
    ".gemini/config/mcp_config.json",
];

/// What the install remembers about its place; its absence means the program never ran here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    /// The folder the program last ran from.
    pub folder: String,
}

/// The remembered place, if any.
#[must_use]
pub fn remembered(data_root: &Path) -> Option<Place> {
    fs::read_to_string(data_root.join(PLACE_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

/// Records the place.
///
/// # Errors
/// When the record cannot be written.
pub fn remember(data_root: &Path, place: &Place) -> Result<()> {
    fs::create_dir_all(data_root).map_err(|e| VaultError::new("io", e.to_string()))?;
    let text =
        serde_json::to_string_pretty(place).map_err(|e| VaultError::new("io", e.to_string()))?;
    atomic_write(&data_root.join(PLACE_FILE), &text)
}

/// Whether two folders are the same place (Windows paths: letter case and the slash kind do not matter).
#[must_use]
pub fn same_folder(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// The agent settings files under `home` that exist.
#[must_use]
pub fn agent_files(home: &Path) -> Vec<PathBuf> {
    AGENT_FILES
        .iter()
        .map(|rel| {
            rel.split('/')
                .fold(home.to_path_buf(), |p, part| p.join(part))
        })
        .filter(|p| p.is_file())
        .collect()
}

/// The forms a program path takes in settings files: as written, with doubled backslashes (JSON and TOML strings),
/// and with forward slashes.
fn forms(path: &str) -> [String; 3] {
    [
        path.to_string(),
        path.replace('\\', "\\\\"),
        path.replace('\\', "/"),
    ]
}

/// Replaces every occurrence of `old` in `text` with `new`, ignoring ASCII letter case in the match; returns the new
/// text and whether anything changed.
fn replace_ignoring_case(text: &str, old: &str, new: &str) -> (String, bool) {
    let lower_text = text.to_ascii_lowercase();
    let lower_old = old.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut rest = 0;
    let mut changed = false;
    while let Some(found) = lower_text[rest..].find(&lower_old) {
        let at = rest + found;
        out.push_str(&text[rest..at]);
        out.push_str(new);
        rest = at + old.len();
        changed = true;
    }
    out.push_str(&text[rest..]);
    (out, changed)
}

/// Rewrites the program path from `old_folder` to `new_folder` in each of `files` that names it, keeping a copy of
/// each changed file under the data folder first. Returns the files changed; a file that cannot be read or written
/// is left as it was.
#[must_use]
pub fn rewrite_agent_files(
    files: &[PathBuf],
    old_folder: &Path,
    new_folder: &Path,
    data_root: &Path,
    now: LocalTime,
) -> Vec<PathBuf> {
    let old = old_folder
        .join(AGENT_PROGRAM)
        .to_string_lossy()
        .into_owned();
    let new = new_folder
        .join(AGENT_PROGRAM)
        .to_string_lossy()
        .into_owned();
    let stamp = now.stamp().replace(':', "-");
    let backup_dir = BACKUP_DIR
        .split('/')
        .fold(data_root.to_path_buf(), |p, part| p.join(part))
        .join(stamp);
    let mut changed = Vec::new();
    for (i, file) in files.iter().enumerate() {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        let mut updated = text.clone();
        for (from, to) in forms(&old).iter().zip(forms(&new).iter()) {
            updated = replace_ignoring_case(&updated, from, to).0;
        }
        if updated == text {
            continue;
        }
        let name = file
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let copy = backup_dir.join(format!("{i}-{name}"));
        let kept = fs::create_dir_all(&backup_dir).and_then(|()| fs::write(&copy, &text));
        if kept.is_ok() && atomic_write(file, &updated).is_ok() {
            changed.push(file.clone());
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_ignores_letter_case_and_keeps_the_rest() {
        let (out, changed) = replace_ignoring_case(
            "a C:\\YDBrain\\x b c:\\ydbrain\\x",
            "C:\\YDBrain\\x",
            "D:\\N\\x",
        );
        assert!(changed);
        assert_eq!(out, "a D:\\N\\x b D:\\N\\x");
        assert_eq!(
            replace_ignoring_case("none", "C:\\a", "b"),
            ("none".to_string(), false)
        );
    }

    #[test]
    fn a_folder_is_the_same_whatever_its_case_and_slashes() {
        assert!(same_folder(
            Path::new("C:\\YDBrain\\"),
            Path::new("c:/ydbrain")
        ));
        assert!(!same_folder(
            Path::new("C:\\YDBrain"),
            Path::new("C:\\YDBrain2")
        ));
    }
}
