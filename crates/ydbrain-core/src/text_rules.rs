//! Text rules of the vault format, used everywhere text is parsed or written:
//! its whitespace set (U+FEFF included, U+0085 excluded), its `.` (everything but line terminators), its number
//! formatting and its truthiness.

use serde_json::Value as Json;

use crate::frontmatter::Value;

/// Regex class of whitespace.
pub(crate) const WHITESPACE: &str = r"[\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]";
/// Regex class of non-whitespace.
pub(crate) const NOT_WHITESPACE: &str = r"[^\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]";
/// Regex class of any character except a line terminator.
pub(crate) const DOT: &str = r"[^\n\r\x{2028}\x{2029}]";

/// Whether a character is whitespace (the format's set: U+FEFF included, U+0085 not).
pub(crate) fn is_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `String.prototype.trim`.
pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(is_whitespace)
}

/// `String.prototype.trimEnd`.
pub(crate) fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_whitespace)
}

/// Shortest round-trip number text: no fraction for whole numbers, exponent beyond 1e21 or below 1e-6.
pub(crate) fn number(n: f64) -> String {
    if n == 0.0 {
        return "0".to_string();
    }
    let magnitude = n.abs();
    if (1e-6..1e21).contains(&magnitude) {
        return format!("{n}");
    }
    let exp = format!("{n:e}");
    match exp.split_once('e') {
        Some((mantissa, power)) if !power.starts_with('-') => format!("{mantissa}e+{power}"),
        _ => exp,
    }
}

/// `String(value)` for a front matter value.
pub(crate) fn string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => number(*n),
        Value::Text(s) => s.clone(),
        Value::List(items) => items.join(","),
    }
}

/// Whether an optional front matter value counts as set: present and not null, false, zero, NaN or empty text.
pub(crate) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(Value::Number(n)) => *n != 0.0 && !n.is_nan(),
        Some(Value::Text(s)) => !s.is_empty(),
        Some(Value::Bool(true) | Value::List(_)) => true,
    }
}

/// A JSON value as text (lists joined with commas, null as "null").
pub(crate) fn json_string(v: &Json) -> String {
    match v {
        Json::Null => "null".into(),
        Json::Bool(b) => b.to_string(),
        Json::Number(n) => n.as_f64().map_or_else(|| n.to_string(), number),
        Json::String(s) => s.clone(),
        Json::Array(items) => items
            .iter()
            .map(|i| {
                if i.is_null() {
                    String::new()
                } else {
                    json_string(i)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Json::Object(_) => "[object Object]".into(),
    }
}

/// `decodeURIComponent`: percent-escapes decoded as UTF-8; `None` for a broken escape or bytes
/// that are not UTF-8).
pub(crate) fn decode_uri_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `encodeURI`: percent-escapes everything except letters, digits and `;,/?:@&=+$-_.!~*'()#`.
pub(crate) fn encode_uri(s: &str) -> String {
    percent_encode(s, b";,/?:@&=+$-_.!~*'()#")
}

/// `encodeURIComponent`: percent-escapes everything except letters, digits and `-_.!~*'()`.
pub(crate) fn encode_uri_component(s: &str) -> String {
    percent_encode(s, b"-_.!~*'()")
}

/// Percent-escapes every byte except ASCII letters, digits and `keep`.
fn percent_encode(s: &str, keep: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || keep.contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
