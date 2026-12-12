//! YAML front matter subset used by vault records: flat keys with scalar values (string, number, boolean, null) or
//! lists of strings. Strings that need it are written as JSON strings, so `parse(stringify(x))` round-trips exactly.
//!
//! The text rules are fixed by the vault format (see `text_rules`): its whitespace set (which includes U+FEFF and
//! excludes U+0085), ASCII-only `\d`, and its number formatting.

use std::sync::LazyLock;

use regex::Regex;

use crate::text_rules::{self, DOT, WHITESPACE as WS};

/// One value in the front matter.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// An empty value (`key:`), `~` or `null`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A number written with ASCII digits.
    Number(f64),
    /// Any other text.
    Text(String),
    /// A list of strings, inline (`[a, b]`) or as indented `- item` lines.
    List(Vec<String>),
}

/// Front matter keys in their written order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrontMatter {
    entries: Vec<(String, Value)>,
}

impl FrontMatter {
    /// The value of a key.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Sets a key: an existing key keeps its position, a new key goes last.
    pub fn set(&mut self, key: &str, value: Value) {
        match self.entries.iter_mut().find(|(k, _)| k == key) {
            Some(entry) => entry.1 = value,
            None => self.entries.push((key.to_string(), value)),
        }
    }

    /// All keys and values in order.
    pub fn entries(&self) -> &[(String, Value)] {
        &self.entries
    }

    fn list_mut(&mut self, key: &str) -> Option<&mut Vec<String>> {
        match self.entries.iter_mut().find(|(k, _)| k == key) {
            Some((_, Value::List(items))) => Some(items),
            _ => None,
        }
    }
}

/// A Markdown document split into front matter and body.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    /// The front matter (empty when the document has none).
    pub data: FrontMatter,
    /// Everything after the closing fence (the whole text when there is no front matter).
    pub body: String,
    /// Whether the document starts with a front matter block.
    pub has_front_matter: bool,
}

#[expect(
    clippy::expect_used,
    reason = "the patterns are constants; the golden tests compile every one of them"
)]
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid front matter pattern")
}

static FENCE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\x{FEFF}?---\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)"));
static PLAIN_SAFE: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^[\p{L}\p{N}][\p{L}\p{N} _.,/+()@'-]*$"));
static RESERVED: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(true|false|null|~|-?[0-9]+(\.[0-9]+)?)$"));
static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"^-?[0-9]+(\.[0-9]+)?$"));
static KEY_VALUE: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^([\p{{L}}_][\p{{L}}\p{{N}}_-]*):(?:{WS}+({DOT}*))?$"
    ))
});
static INDENTED_ITEM: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^{WS}+-{WS}+({DOT}*)$")));
static ITEM: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^-{WS}+({DOT}*)$")));
static EMPTY_BRACKETS: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"\[{WS}*\]")));

/// `String.prototype.slice(1, -1)` for the quoted forms (the quote characters are single code units).
fn strip_first_and_last(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() < 2 {
        String::new()
    } else {
        chars[1..chars.len() - 1].iter().collect()
    }
}

/// Reads one scalar written by `format_scalar` (also single-quoted and plain hand-written values).
fn parse_scalar(raw: &str) -> Value {
    let s = text_rules::trim(raw);
    match s {
        "" | "~" | "null" => return Value::Null,
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        _ => {}
    }
    if NUMBER.is_match(s)
        && let Ok(n) = s.parse::<f64>()
    {
        return Value::Number(n);
    }
    if s.starts_with('"') {
        return Value::Text(
            serde_json::from_str::<String>(s).unwrap_or_else(|_| strip_first_and_last(s)),
        );
    }
    if s.starts_with('\'') && s.ends_with('\'') {
        return Value::Text(strip_first_and_last(s).replace("''", "'"));
    }
    Value::Text(s.to_string())
}

/// Splits an inline list on commas outside double quotes.
fn split_inline(inner: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut previous = None;
    for c in inner.chars() {
        if c == '"' && previous != Some('\\') {
            quoted = !quoted;
        }
        previous = Some(c);
        if c == ',' && !quoted {
            out.push(std::mem::take(&mut current));
            continue;
        }
        current.push(c);
    }
    out.push(current);
    out.iter()
        .map(|x| text_rules::trim(x))
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

/// Splits a Markdown document into front matter and body.
pub fn parse(text: &str) -> Document {
    let Some(caps) = FENCE.captures(text) else {
        return Document {
            data: FrontMatter::default(),
            body: text.to_string(),
            has_front_matter: false,
        };
    };
    let block = caps.get(1).map_or("", |m| m.as_str());
    let end = caps.get(0).map_or(0, |m| m.end());
    let lines: Vec<&str> = block
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut data = FrontMatter::default();
    let mut list_key: Option<String> = None;
    for line in &lines {
        let trimmed = text_rules::trim(line);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let item = INDENTED_ITEM.captures(line).or_else(|| ITEM.captures(line));
        if let (Some(item), Some(key)) = (item, list_key.as_deref()) {
            let value = text_rules::string(&parse_scalar(item.get(1).map_or("", |m| m.as_str())));
            if let Some(items) = data.list_mut(key) {
                items.push(value);
            }
            continue;
        }
        let Some(kv) = KEY_VALUE.captures(line) else {
            continue;
        };
        let key = kv.get(1).map_or("", |m| m.as_str());
        let raw = kv.get(2).map_or("", |m| m.as_str());
        let raw_trimmed = text_rules::trim(raw);
        if raw_trimmed.starts_with('[') && raw_trimmed.ends_with(']') && raw_trimmed.len() >= 2 {
            let inner = text_rules::trim(&raw_trimmed[1..raw_trimmed.len() - 1]);
            let items = if inner.is_empty() {
                Vec::new()
            } else {
                split_inline(inner)
                    .iter()
                    .map(|x| text_rules::string(&parse_scalar(x)))
                    .collect()
            };
            data.set(key, Value::List(items));
            list_key = None;
        } else if raw_trimmed.is_empty() {
            data.set(key, Value::List(Vec::new()));
            list_key = Some(key.to_string());
        } else {
            data.set(key, parse_scalar(raw));
            list_key = None;
        }
    }
    // a key followed by no list items is an empty value, not an empty list
    let empty_keys: Vec<String> = data
        .entries
        .iter()
        .filter(|(_, v)| matches!(v, Value::List(items) if items.is_empty()))
        .map(|(k, _)| k.clone())
        .collect();
    for key in empty_keys {
        let prefix = format!("{key}:");
        let line = lines
            .iter()
            .find(|l| l.starts_with(&prefix))
            .copied()
            .unwrap_or("");
        if !EMPTY_BRACKETS.is_match(line) {
            data.set(&key, Value::Null);
        }
    }
    Document {
        data,
        body: text[end..].to_string(),
        has_front_matter: true,
    }
}

fn json_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\""))
}

/// Formats one scalar for YAML.
fn format_scalar(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => text_rules::number(*n),
        Value::Text(s) => {
            if PLAIN_SAFE.is_match(s) && !RESERVED.is_match(s) && s == text_rules::trim(s) {
                s.clone()
            } else {
                json_quote(s)
            }
        }
        Value::List(items) => items.join(", "),
    }
}

/// Formats one inline list item: like a scalar, but commas and brackets always force quotes.
fn format_list_item(item: &str) -> String {
    if item.contains([',', '[', ']']) {
        json_quote(item)
    } else {
        format_scalar(&Value::Text(item.to_string()))
    }
}

/// Writes front matter and body. Keys keep their order; null values are written as empty.
pub fn stringify(data: &FrontMatter, body: &str) -> String {
    let mut lines = vec!["---".to_string()];
    for (key, value) in &data.entries {
        let line = match value {
            Value::List(items) if items.is_empty() => format!("{key}: []"),
            Value::List(items) => {
                format!(
                    "{key}: [{}]",
                    items
                        .iter()
                        .map(|i| format_list_item(i))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
            other => format!("{key}: {}", format_scalar(other))
                .trim_end_matches(text_rules::is_whitespace)
                .to_string(),
        };
        lines.push(line);
    }
    lines.push("---".to_string());
    lines.push(String::new());
    lines.join("\n") + body
}
