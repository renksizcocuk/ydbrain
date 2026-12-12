//! Working practices: short method packs shipped with YDBrain. Each pack is one Markdown file with `name` and
//! `description` front matter; the description says when it applies. Agents fetch the current text through the
//! practices tool at that moment instead of keeping copies.

use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use crate::error::{Result, VaultError};
use crate::frontmatter;
use crate::text_rules;

/// The packs, by file name (sorted).
const PACKS: [(&str, &str); 4] = [
    (
        "done-checklist.md",
        include_str!("../practices/done-checklist.md"),
    ),
    (
        "effective-decisions.md",
        include_str!("../practices/effective-decisions.md"),
    ),
    (
        "learning-loops.md",
        include_str!("../practices/learning-loops.md"),
    ),
    (
        "shape-up-work.md",
        include_str!("../practices/shape-up-work.md"),
    ),
];
/// Hex digits of a pack version.
const VERSION_DIGITS: usize = 12;

/// One practice pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Practice {
    /// Name.
    pub name: String,
    /// When it applies.
    pub description: String,
    /// First hex digits of the file's SHA-256.
    pub version: String,
    /// The pack text without front matter.
    pub text: String,
}

fn read(text: &str) -> Practice {
    let doc = frontmatter::parse(text);
    let field = |k: &str| doc.data.get(k).map(text_rules::string).unwrap_or_default();
    let digest = Sha256::digest(text.as_bytes());
    let version = digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()[..VERSION_DIGITS]
        .to_string();
    Practice {
        name: field("name"),
        description: field("description"),
        version,
        text: text_rules::trim(&doc.body).to_string(),
    }
}

/// All packs, sorted by file name.
pub fn all() -> Vec<Practice> {
    PACKS.iter().map(|(_, text)| read(text)).collect()
}

/// The list (no name) or one pack (name).
pub fn get(name: Option<&str>) -> Result<Json> {
    let packs = all();
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        let list: Vec<Json> = packs
            .iter()
            .map(|p| json!({"name": p.name, "description": p.description, "version": p.version}))
            .collect();
        return Ok(json!({"practices": list}));
    };
    let pack = packs.iter().find(|p| p.name == name).ok_or_else(|| {
        let known = packs
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        VaultError::with_hint(
            "unknown_practice",
            format!("unknown practice: {name}"),
            format!("known: {known}"),
        )
    })?;
    Ok(
        json!({"name": pack.name, "description": pack.description, "version": pack.version, "text": pack.text}),
    )
}
