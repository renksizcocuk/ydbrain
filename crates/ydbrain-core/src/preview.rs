//! The preview of a note inside its vault: answers the Markdown renderer's questions from the vault on disk (which
//! notes exist, which note an embed shows, where an image is) and gives addresses the window can load.

use std::path::Path;

use ydbrain_i18n::Translator;

use crate::error::Result;
use crate::markdown::{self, Context, Embedded};
use crate::notes::{self, Note};
use crate::{files, paths, text_rules};

/// A note being previewed, with its vault.
#[derive(Debug)]
pub struct NotePreview<'a> {
    /// The vaults root (files outside it are never read).
    pub vaults_root: &'a Path,
    /// The note's vault folder.
    pub vault_dir: &'a str,
    /// The note's absolute path.
    pub note_path: &'a str,
    /// Prefix the window puts before an encoded absolute path to load a vault file.
    pub file_prefix: &'a str,
    /// Tooltip texts.
    pub tips: &'a Translator,
}

/// Link folding of the window: lower case, a trailing `.md` dropped, trimmed.
fn fold(s: &str) -> String {
    let lower = s.to_lowercase();
    let stripped = lower.strip_suffix(".md").unwrap_or(&lower);
    text_rules::trim(stripped).to_string()
}

fn dirname(rel: &str) -> &str {
    rel.rsplit_once('/').map_or(".", |(d, _)| d)
}

/// Previews with the vault's notes scanned once.
struct Scanned<'a> {
    preview: &'a NotePreview<'a>,
    notes: Vec<Note>,
    note_rel: String,
}

impl Scanned<'_> {
    /// The note a link names: a path suffix or a name; among several, one in the same folder, then the shortest path.
    fn resolve(&self, name: &str) -> Option<&Note> {
        let key = fold(name);
        let mut candidates: Vec<&Note> = if key.contains('/') {
            self.notes
                .iter()
                .filter(|n| {
                    let p = fold(&n.path);
                    p == key || p.ends_with(&format!("/{key}"))
                })
                .collect()
        } else {
            self.notes.iter().filter(|n| fold(&n.name) == key).collect()
        };
        let here = dirname(&self.note_rel);
        candidates.sort_by_key(|n| (dirname(&n.path) != here, n.path.encode_utf16().count()));
        candidates.first().copied()
    }

    fn url(&self, abs: &str) -> String {
        format!(
            "{}{}",
            self.preview.file_prefix,
            text_rules::encode_uri_component(abs)
        )
    }
}

impl Context for Scanned<'_> {
    fn link_exists(&self, name: &str) -> bool {
        self.resolve(name).is_some()
    }

    fn image_file(&self, name: &str) -> Option<String> {
        let found =
            files::find_file(self.preview.vaults_root, self.preview.vault_dir, name).ok()?;
        found.as_str().map(|p| self.url(p))
    }

    fn image_url(&self, src: &str) -> String {
        let Some(decoded) = text_rules::decode_uri_component(src) else {
            return String::new();
        };
        let note_dir = Path::new(self.preview.note_path)
            .parent()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        let abs = if paths::is_absolute(&decoded) {
            paths::resolve(&decoded)
        } else {
            paths::resolve(&paths::join(&note_dir, &decoded))
        };
        self.url(&abs)
    }

    fn embedded_note(&self, name: &str) -> Option<Embedded> {
        let note = self.resolve(name)?;
        let abs = Path::new(self.preview.vault_dir).join(&note.path);
        let text = files::read_note(self.preview.vaults_root, &abs.to_string_lossy()).ok()?;
        Some(Embedded {
            rel: note.path.clone(),
            text,
        })
    }

    fn tip(&self, key: &str) -> String {
        self.preview.tips.t(key, &serde_json::Value::Null)
    }
}

/// Text outside any vault (a status summary, the guide): no link resolves and nothing is embedded or loaded.
struct Detached<'a> {
    tips: &'a Translator,
}

impl Context for Detached<'_> {
    fn link_exists(&self, _: &str) -> bool {
        false
    }

    fn image_file(&self, _: &str) -> Option<String> {
        None
    }

    fn image_url(&self, src: &str) -> String {
        src.to_string()
    }

    fn embedded_note(&self, _: &str) -> Option<Embedded> {
        None
    }

    fn tip(&self, key: &str) -> String {
        self.tips.t(key, &serde_json::Value::Null)
    }
}

impl NotePreview<'_> {
    /// The preview HTML of `text` (the note's current, possibly unsaved, text); the vault and the note must lie in
    /// the vaults root. Without a vault the text is rendered on its own.
    pub fn render(&self, text: &str) -> Result<String> {
        if self.vault_dir.is_empty() {
            return Ok(markdown::render(text, None, &Detached { tips: self.tips }));
        }
        files::in_root(self.vaults_root, self.vault_dir)?;
        files::in_root(self.vaults_root, self.note_path)?;
        let vault = Path::new(self.vault_dir);
        let note_rel = Path::new(self.note_path)
            .strip_prefix(vault)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let name = vault
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let scanned = Scanned {
            preview: self,
            notes: notes::scan(&name, vault),
            note_rel,
        };
        let source = (!scanned.note_rel.is_empty()).then_some(scanned.note_rel.as_str());
        Ok(markdown::render(text, source, &scanned))
    }
}
