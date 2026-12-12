//! Reading verb arguments: absent, null and empty values, lists given as one value, numbers given as text.

use serde_json::{Map, Value as Json};

use crate::frontmatter::{FrontMatter, Value};
use crate::health::json_truthy;
use crate::lessons::LessonInput;
use crate::text_rules;

/// A verb's arguments (a JSON object; anything else reads as empty).
#[derive(Debug, Clone, Copy)]
pub struct Args<'a>(pub &'a Json);

impl<'a> Args<'a> {
    /// A raw argument.
    pub fn get(&self, key: &str) -> Option<&'a Json> {
        self.0.get(key)
    }

    /// Whether the argument is given (`!== undefined`).
    pub fn has(&self, key: &str) -> bool {
        self.0.get(key).is_some()
    }

    /// A truthy argument as text (`String(x)`), else `None`.
    pub fn text(&self, key: &str) -> Option<String> {
        self.0
            .get(key)
            .filter(|v| json_truthy(v))
            .map(text_rules::json_string)
    }

    /// `String(x || "")`.
    pub fn text_or_empty(&self, key: &str) -> String {
        self.text(key).unwrap_or_default()
    }

    /// Whether the argument is truthy.
    pub fn flag(&self, key: &str) -> bool {
        self.0.get(key).is_some_and(json_truthy)
    }

    /// `[].concat(x || [])` as strings.
    pub fn list(&self, key: &str) -> Vec<String> {
        list_of(self.0.get(key))
    }

    /// A line number given as a number or numeric text.
    pub fn line(&self, key: &str) -> Option<usize> {
        let v = self.0.get(key)?;
        let n = match v {
            Json::Number(n) => n.as_f64()?,
            Json::String(s) => text_rules::trim(s).parse::<f64>().ok()?,
            _ => return None,
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked to be a whole, non-negative number"
        )]
        let line = (n.fract() == 0.0 && n >= 0.0).then_some(n as usize);
        line
    }

    /// A number given as a number or numeric text (`Number(x)`).
    pub fn number(&self, key: &str) -> Option<f64> {
        match self.0.get(key)? {
            Json::Number(n) => n.as_f64(),
            Json::String(s) => text_rules::trim(s).parse().ok(),
            _ => None,
        }
    }
}

/// `[].concat(x || [])` as strings.
pub fn list_of(v: Option<&Json>) -> Vec<String> {
    match v {
        Some(Json::Array(items)) => items.iter().map(text_rules::json_string).collect(),
        Some(x) if json_truthy(x) => vec![text_rules::json_string(x)],
        _ => Vec::new(),
    }
}

/// A JSON argument as a front matter value.
pub fn value_of(v: &Json) -> Value {
    match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => Value::Number(n.as_f64().unwrap_or(f64::NAN)),
        Json::String(s) => Value::Text(s.clone()),
        Json::Array(items) => Value::List(items.iter().map(text_rules::json_string).collect()),
        Json::Object(_) => Value::Text("[object Object]".into()),
    }
}

/// Front matter from `(key, value)` pairs, skipping absent values (`undefined` keys are dropped).
pub fn fields(pairs: &[(&str, Option<Value>)]) -> FrontMatter {
    let mut fm = FrontMatter::default();
    for (k, v) in pairs {
        if let Some(v) = v {
            fm.set(k, v.clone());
        }
    }
    fm
}

/// A lesson as the caller gives it.
pub fn lesson_input(a: Args<'_>) -> LessonInput {
    LessonInput {
        title: a.text_or_empty("title"),
        body: a.text_or_empty("body"),
        subjects: a.list("subjects"),
        links: a.list("links"),
        sources: a.list("sources"),
        new_subject: a.flag("new_subject"),
        merge: a.text("merge"),
        override_reason: a.text("override_reason"),
        occasion: a.text("occasion"),
    }
}

/// An object with keys in order.
pub fn object(pairs: Vec<(&str, Json)>) -> Json {
    Json::Object(
        pairs
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect::<Map<String, Json>>(),
    )
}
