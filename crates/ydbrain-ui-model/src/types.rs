//! Engine replies the window reads, under the engine's JSON field names.

use serde::Deserialize;
use serde_json::{Map, Value as Json};

/// The `env` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Env {
    /// The vaults folder.
    #[serde(rename = "vaults_dir", default)]
    pub vaults: String,
    /// Forced interface language, if any.
    #[serde(default)]
    pub lang: Option<String>,
    /// The language chosen in the installer wizard, used until the owner picks one in the settings.
    #[serde(default)]
    pub install_lang: Option<String>,
    /// Program version.
    #[serde(rename = "version", default)]
    pub version: String,
    /// Name of the scope every vault has.
    #[serde(default)]
    pub default_scope: String,
    /// File name of a vault's status note.
    #[serde(default)]
    pub status_file: String,
}

/// A vault in the `vaults` reply.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Vault {
    /// Absolute folder.
    pub path: String,
    /// Display name.
    pub name: String,
}

/// A folder entry in the `files_list` reply.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Entry {
    /// File or folder name.
    pub name: String,
    /// Whether it is a folder.
    pub dir: bool,
    /// Absolute path.
    pub path: String,
}

/// A note in the `notes_index` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct IndexNote {
    /// Vault-relative path with `/`.
    #[serde(rename = "path")]
    pub rel: String,
    /// Name without `.md`.
    #[serde(rename = "name")]
    pub name: String,
    /// Front matter fields.
    #[serde(default)]
    pub fm: Map<String, Json>,
    /// Notes linking here (vault-relative).
    #[serde(rename = "backlinks", default)]
    pub backlinks: Vec<String>,
    /// Notes linked from here.
    #[serde(rename = "outlinks", default)]
    pub outlinks: Vec<String>,
    /// Link targets that resolve to no note.
    #[serde(rename = "broken", default)]
    pub broken: Vec<String>,
    /// Headings in order.
    #[serde(rename = "headings", default)]
    pub headings: Vec<String>,
}

/// The `notes_index` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct NotesIndex {
    /// The notes of the vault.
    #[serde(rename = "notes", default)]
    pub notes: Vec<IndexNote>,
}

/// The `notes_front_matter` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct FrontMatter {
    /// The parsed fields.
    #[serde(default)]
    pub fm: Map<String, Json>,
}

/// The `file_info` reply.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct FileInfo {
    /// Whether the path exists.
    pub exists: bool,
    /// Last change in milliseconds.
    #[serde(default)]
    pub mtime: f64,
}

/// A hit in the `notes_search` reply.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchHit {
    /// The vault name.
    pub vault: String,
    /// Vault-relative path.
    #[serde(rename = "path")]
    pub rel: String,
    /// The note title.
    #[serde(rename = "title", default)]
    pub title: String,
    /// The matching passage.
    #[serde(rename = "excerpt", default)]
    pub excerpt: String,
}

/// The `notes_search` reply.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct SearchReply {
    /// Number of matching notes.
    #[serde(rename = "total", default)]
    pub total: usize,
    /// The best hits.
    #[serde(rename = "results", default)]
    pub hits: Vec<SearchHit>,
}

/// The `files_move_plan` reply: what a rename or move would change.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct MovePlan {
    /// Notes that move.
    #[serde(rename = "moved_notes", default)]
    pub notes: usize,
    /// Links that are rewritten.
    #[serde(rename = "total_links", default)]
    pub links: usize,
    /// Notes whose text changes.
    #[serde(rename = "changed", default)]
    pub changed: Vec<Json>,
}

/// The `files_move_apply` reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct MoveDone {
    /// The manifest that undoes the move.
    pub manifest: String,
}

/// The `files_move_undo` reply.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct MoveUndone {
    /// Files moved back.
    #[serde(rename = "moved_back", default)]
    pub moved_back: usize,
    /// Texts restored.
    #[serde(rename = "texts", default)]
    pub texts: usize,
}

/// Display text of a front matter value: lists joined with commas.
#[must_use]
pub fn field_text(value: &Json) -> String {
    match value {
        Json::String(s) => s.clone(),
        Json::Array(items) => items.iter().map(field_text).collect::<Vec<_>>().join(", "),
        Json::Null => "null".into(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_engine_replies() {
        let index: NotesIndex = serde_json::from_value(json!({"vault": {}, "notes": [{"path": "a/b.md", "name": "b", "fm": {"durum": "aktif"}, "backlinks": ["c.md"], "outlinks": [], "broken": ["x"], "headings": ["B"]}]})).unwrap_or_default();
        assert_eq!(index.notes[0].rel, "a/b.md");
        assert_eq!(index.notes[0].backlinks, ["c.md"]);
        assert_eq!(field_text(&json!(["a", 1, true])), "a, 1, true");
    }
}
