//! Subjects: the thing a decision or fact is about (a model, tool, engine, topic). Names are normalised and mapped
//! through the vault's alias table, so "Chatterbox TTS" and "chatterbox" land on one index row.

use std::fs;
use std::path::Path;

use unicode_normalization::UnicodeNormalization;

use crate::error::{Result, VaultError};
use crate::frontmatter::{self, Value};
use crate::text_rules;

/// File of the alias table at the vault root.
pub const ALIASES_FILE: &str = "aliases.yaml";
/// First line of the alias table.
pub const ALIASES_HEADER: &str = "# Subject aliases: canonical-name: [alias, alias]. Written by the program; may also be edited by hand.";
const MAX_EDIT_DISTANCE: usize = 2;
const MAX_SUGGESTIONS: usize = 5;

/// Lower case with Turkish rules (`I` -> `ı`, `İ` -> `i`).
pub fn turkish_lowercase(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'I' => 'ı',
            'İ' => 'i',
            other => other,
        })
        .collect::<String>()
        .to_lowercase()
}

/// Lower-case, Turkish-aware, diacritics removed, every other character run turned into one dash.
pub fn normalise(name: &str) -> String {
    let lowered = turkish_lowercase(name).replace('ı', "i");
    let ascii: String = lowered
        .nfkd()
        .filter(|c| !('\u{300}'..='\u{36F}').contains(c))
        .collect();
    let mut out = String::new();
    let mut dash = false;
    for c in ascii.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    out
}

/// Alias table: canonical subject -> aliases (all normalised), in file order. Missing or broken file = no aliases.
pub type Aliases = Vec<(String, Vec<String>)>;

fn strip_fences(text: &str) -> &str {
    let text = text
        .strip_prefix("---\r\n")
        .or_else(|| text.strip_prefix("---\n"))
        .unwrap_or(text);
    let trimmed = text_rules::trim_end(text);
    trimmed
        .strip_suffix("\r\n---")
        .or_else(|| trimmed.strip_suffix("\n---"))
        .unwrap_or(text)
}

/// Reads the alias table of a vault.
pub fn load_aliases(vault: &Path) -> Aliases {
    let Ok(text) = fs::read_to_string(vault.join(ALIASES_FILE)) else {
        return Vec::new();
    };
    let doc = frontmatter::parse(&format!("---\n{}\n---\n", strip_fences(&text)));
    let mut table: Aliases = Vec::new();
    for (canonical, value) in doc.data.entries() {
        let items: Vec<String> = match value {
            Value::List(items) => items
                .iter()
                .filter(|i| !i.is_empty())
                .map(|i| normalise(i))
                .collect(),
            Value::Null | Value::Bool(false) => Vec::new(),
            Value::Number(n) if *n == 0.0 => Vec::new(),
            Value::Text(s) if s.is_empty() => Vec::new(),
            other => vec![normalise(&text_rules::string(other))],
        };
        let key = normalise(canonical);
        match table.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = items,
            None => table.push((key, items)),
        }
    }
    table
}

/// Canonical subject key for a name: an alias resolves to its canonical name, anything else to its normal form.
pub fn resolve(name: &str, aliases: &Aliases) -> String {
    let key = normalise(name);
    aliases
        .iter()
        .find(|(canonical, list)| *canonical == key || list.contains(&key))
        .map_or(key, |(canonical, _)| canonical.clone())
}

/// The subject and alias an `add_alias` call recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasAdded {
    /// Canonical subject.
    pub subject: String,
    /// The alias, normalised.
    pub alias: String,
}

/// Adds an alias and rewrites the table; refuses to point one alias at two subjects. `write` stores the file.
pub fn add_alias(
    vault: &Path,
    canonical: &str,
    alias: &str,
    write: impl FnOnce(&Path, &str) -> Result<()>,
) -> Result<AliasAdded> {
    let mut table = load_aliases(vault);
    let (c, a) = (normalise(canonical), normalise(alias));
    if c.is_empty() || a.is_empty() || c == a {
        return Err(VaultError::new(
            "bad_alias",
            "alias and subject must be different, non-empty names",
        ));
    }
    if let Some((owner, _)) = table
        .iter()
        .find(|(k, list)| *k != c && (list.contains(&a) || *k == a))
    {
        return Err(VaultError::new(
            "alias_taken",
            format!("\"{alias}\" already belongs to {owner}"),
        ));
    }
    match table.iter_mut().find(|(k, _)| *k == c) {
        Some((_, list)) => {
            if !list.contains(&a) {
                list.push(a.clone());
            }
        }
        None => table.push((c.clone(), vec![a.clone()])),
    }
    table.sort_by(|x, y| x.0.cmp(&y.0));
    let mut lines = vec![ALIASES_HEADER.to_string()];
    lines.extend(
        table
            .iter()
            .map(|(k, list)| format!("{k}: [{}]", list.join(", "))),
    );
    write(&vault.join(ALIASES_FILE), &(lines.join("\n") + "\n"))?;
    Ok(AliasAdded {
        subject: c,
        alias: a,
    })
}

fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut previous = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let current = row[j];
            row[j] = (row[j] + 1)
                .min(row[j - 1] + 1)
                .min(previous + usize::from(a[i - 1] != b[j - 1]));
            previous = current;
        }
    }
    row[b.len()]
}

/// Known subjects that look like the given name (contains / contained in / small edit distance).
pub fn suggest(name: &str, known: &[String]) -> Vec<String> {
    let key = normalise(name);
    if key.is_empty() {
        return Vec::new();
    }
    let mut seen: Vec<&String> = Vec::new();
    for k in known {
        if !seen.contains(&k) {
            seen.push(k);
        }
    }
    seen.into_iter()
        .filter(|k| {
            **k != key
                && (k.contains(&key)
                    || key.contains(k.as_str())
                    || edit_distance(k, &key) <= MAX_EDIT_DISTANCE)
        })
        .take(MAX_SUGGESTIONS)
        .cloned()
        .collect()
}
