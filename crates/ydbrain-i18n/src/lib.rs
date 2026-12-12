//! Language packs of YDBrain. A pack is a flat JSON object of keys to texts (plus a `_meta` object); packs come
//! bundled with the program or from the user's own folder, and a user pack wins over a bundled one of the same
//! language. A missing key falls back to the base language (`pt` for `pt-BR`), then to English, then to the key
//! itself. Texts take `{name}` placeholders; a key with a `count` parameter also looks for `key.one` / `key.other`.
//!
//! This crate only works on packs already read (the engine reads the folders), so the window can use it as well.

use std::collections::BTreeMap;

use serde_json::{Map, Value as Json};

/// The language every pack is translated from, and the last fallback.
pub const SOURCE_LANGUAGE: &str = "en";
/// The key of a pack's description object.
pub const META_KEY: &str = "_meta";

/// One language pack.
pub type Pack = Map<String, Json>;

/// Whether a file name stem is a language tag (`en`, `tr`, `pt-BR`, `zh-Hant`).
#[must_use]
pub fn is_tag(tag: &str) -> bool {
    let mut parts = tag.split('-');
    let first = parts.next().unwrap_or_default();
    (2..=3).contains(&first.len())
        && first.bytes().all(|b| b.is_ascii_lowercase())
        && parts.all(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The packs of an install: bundled and user packs by tag.
#[derive(Debug, Default, Clone)]
pub struct Packs {
    /// Packs shipped with the program.
    pub bundled: BTreeMap<String, Pack>,
    /// Packs the user added.
    pub user: BTreeMap<String, Pack>,
}

fn packs_of(value: &Json) -> BTreeMap<String, Pack> {
    value
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(tag, pack)| Some((tag.clone(), pack.as_object()?.clone())))
                .collect()
        })
        .unwrap_or_default()
}

impl Packs {
    /// Packs from their plain form `{bundled: {tag: pack}, user: {tag: pack}}`, as the engine hands them over.
    #[must_use]
    pub fn from_plain(plain: &Json) -> Self {
        Self {
            bundled: packs_of(&plain["bundled"]),
            user: packs_of(&plain["user"]),
        }
    }

    fn has(&self, tag: &str) -> bool {
        self.bundled.contains_key(tag) || self.user.contains_key(tag)
    }

    /// The best available tag for a wanted one: exact, then its base language, then English.
    #[must_use]
    pub fn pick(&self, wanted: &str) -> String {
        if self.has(wanted) {
            return wanted.to_string();
        }
        let base = wanted
            .split('-')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if self.has(&base) {
            base
        } else {
            SOURCE_LANGUAGE.to_string()
        }
    }

    /// Languages to offer: every tag with a pack and its native name (the tag when the pack has none), sorted by tag.
    #[must_use]
    pub fn languages(&self) -> Vec<(String, String)> {
        let mut tags: Vec<&String> = self.bundled.keys().chain(self.user.keys()).collect();
        tags.sort();
        tags.dedup();
        tags.into_iter()
            .map(|tag| {
                let meta = |packs: &BTreeMap<String, Pack>| {
                    packs
                        .get(tag)
                        .and_then(|p| p.get(META_KEY)?["name"].as_str().map(str::to_string))
                };
                let name = meta(&self.user)
                    .or_else(|| meta(&self.bundled))
                    .unwrap_or_else(|| tag.clone());
                (tag.clone(), name)
            })
            .collect()
    }
}

/// Plural category of a whole count. Languages without plural forms always use `other`; the rest use `one` for 1.
fn plural_form(tag: &str, count: f64) -> &'static str {
    const NO_PLURALS: [&str; 7] = ["zh", "ja", "ko", "th", "vi", "id", "ms"];
    let base = tag.split('-').next().unwrap_or_default();
    if NO_PLURALS.contains(&base) || (count - 1.0).abs() > f64::EPSILON {
        "other"
    } else {
        "one"
    }
}

/// Replaces `{name}` placeholders with parameters; unknown names stay as written.
fn fill(text: &str, params: &Json) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .count();
        let value = (name_len > 0 && after.as_bytes().get(name_len) == Some(&b'}'))
            .then(|| &params[&after[..name_len]])
            .filter(|v| !v.is_null());
        match value {
            Some(v) => {
                out.push_str(&v.as_str().map_or_else(|| v.to_string(), str::to_string));
                rest = &after[name_len + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Escapes text for HTML (text and quoted attributes).
#[must_use]
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Translates keys for one language.
#[derive(Debug, Clone)]
pub struct Translator {
    tag: String,
    order: Vec<Pack>,
}

impl Translator {
    /// A translator for `tag`, searching the user and bundled packs of the tag, its base language and English.
    #[must_use]
    pub fn new(packs: &Packs, tag: &str) -> Self {
        let mut tags = vec![
            tag.to_string(),
            tag.split('-').next().unwrap_or_default().to_string(),
            SOURCE_LANGUAGE.to_string(),
        ];
        let mut seen = Vec::new();
        tags.retain(|t| {
            let fresh = !seen.contains(t);
            seen.push(t.clone());
            fresh
        });
        let order = tags
            .iter()
            .flat_map(|t| [packs.user.get(t), packs.bundled.get(t)])
            .flatten()
            .cloned()
            .collect();
        Self {
            tag: tag.to_string(),
            order,
        }
    }

    /// The language this translator writes.
    #[must_use]
    pub fn tag(&self) -> &str {
        &self.tag
    }

    fn lookup(&self, key: &str) -> Option<&str> {
        self.order
            .iter()
            .find_map(|p| p.get(key).and_then(Json::as_str).filter(|s| !s.is_empty()))
    }

    /// A plural key is resolved pack by pack, so a language's own `other` form wins over another language's exact form.
    fn lookup_plural(&self, key: &str, form: &str) -> Option<&str> {
        let (exact, other) = (format!("{key}.{form}"), format!("{key}.other"));
        self.order.iter().find_map(|p| {
            [&exact, &other].into_iter().find_map(|k| {
                p.get(k.as_str())
                    .and_then(Json::as_str)
                    .filter(|s| !s.is_empty())
            })
        })
    }

    /// The text of `key` with its placeholders filled from `params` (an object, or null); the key itself when no pack has it.
    #[must_use]
    pub fn t(&self, key: &str, params: &Json) -> String {
        let plural = params["count"]
            .as_f64()
            .and_then(|n| self.lookup_plural(key, plural_form(&self.tag, n)));
        plural
            .or_else(|| self.lookup(key))
            .map_or_else(|| key.to_string(), |text| fill(text, params))
    }

    /// [`Translator::t`] escaped for HTML.
    #[must_use]
    pub fn h(&self, key: &str, params: &Json) -> String {
        escape_html(&self.t(key, params))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn packs() -> Packs {
        Packs::from_plain(&json!({
            "bundled": {
                "en": {"_meta": {"name": "English"}, "hi": "Hello {name}", "notes.one": "{count} note", "notes.other": "{count} notes", "only.en": "english"},
                "tr": {"_meta": {"name": "Türkçe"}, "hi": "Merhaba {name}", "notes.other": "{count} not", "empty": ""},
                "zh": {"notes.other": "{count} 条"}
            },
            "user": {"tr": {"hi": "Selam {name}"}}
        }))
    }

    #[test]
    fn picks_exact_base_or_english() {
        let p = packs();
        assert_eq!(p.pick("tr"), "tr");
        assert_eq!(p.pick("tr-TR"), "tr");
        assert_eq!(p.pick("de"), "en");
    }

    #[test]
    fn user_pack_wins_and_missing_keys_fall_back() {
        let t = Translator::new(&packs(), "tr");
        assert_eq!(t.t("hi", &json!({"name": "Ada"})), "Selam Ada");
        assert_eq!(t.t("only.en", &Json::Null), "english");
        assert_eq!(t.t("empty", &Json::Null), "empty");
        assert_eq!(t.t("no.such.key", &Json::Null), "no.such.key");
    }

    #[test]
    fn plurals_follow_the_language() {
        let p = packs();
        assert_eq!(
            Translator::new(&p, "en").t("notes", &json!({"count": 1})),
            "1 note"
        );
        assert_eq!(
            Translator::new(&p, "en").t("notes", &json!({"count": 3})),
            "3 notes"
        );
        assert_eq!(
            Translator::new(&p, "tr").t("notes", &json!({"count": 1})),
            "1 not"
        );
        assert_eq!(
            Translator::new(&p, "zh").t("notes", &json!({"count": 1})),
            "1 条"
        );
    }

    #[test]
    fn unknown_placeholders_stay_and_html_is_escaped() {
        let t = Translator::new(&packs(), "en");
        assert_eq!(t.t("hi", &json!({})), "Hello {name}");
        assert_eq!(
            t.h("hi", &json!({"name": "<b>\"x\"</b>"})),
            "Hello &lt;b&gt;&quot;x&quot;&lt;/b&gt;"
        );
    }

    #[test]
    fn tags_and_languages() {
        assert!(is_tag("en") && is_tag("pt-BR") && is_tag("zh-Hant"));
        assert!(!is_tag("EN") && !is_tag("english") && !is_tag("x"));
        let names: Vec<String> = packs().languages().into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["English", "Türkçe", "zh"]);
    }
}
