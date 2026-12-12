//! Read side of a vault: a snapshot of every record with its effective status and resolved subject, the board tasks
//! and the free notes, plus filtered queries. Everything is computed from the files on each call, so there is no index
//! that can go stale.

use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use serde_json::{Map, Value as Json, json};

use crate::board::{self, Task};
use crate::clock::LocalTime;
use crate::error::{Result, VaultError};
use crate::frontmatter::{self, Value};
use crate::ranking::{self, Corpus, Fields, Terms, WEIGHTS};
use crate::records::{self, Record};
use crate::schema::{DECISION, DEFAULT_SCOPE, FACT, HANDOFF, LESSON, NOTES_FOLDER};
use crate::subjects::{self, Aliases};
use crate::text_rules;
use crate::vault::value_json;

/// Characters of body text shown with a query result (UTF-16 code units).
const SNIPPET: usize = 160;
/// Results returned when the caller gives no limit.
const DEFAULT_LIMIT: f64 = 20.0;
/// Most results one query returns.
const MAX_LIMIT: f64 = 200.0;
/// Characters of results returned unless the caller asks for fewer.
const DEFAULT_BUDGET: f64 = 24_000.0;
/// The most characters of results one query returns.
const MAX_BUDGET: f64 = 60_000.0;
/// Fields that name an item: they are searched as its title.
const NAME_FIELDS: [&str; 4] = ["id", "title", "subject", "key"];
/// Fields searched as an item's text, with its body.
const TEXT_FIELDS: [&str; 2] = ["value", "text"];

/// Seconds in a day, for ages.
const SECONDS_PER_DAY: f64 = 86_400.0;

/// The ranking multiplier of a matched item: its type, the feedback on it and, with a clock, its freshness.
fn signals(item: &Item, now: Option<LocalTime>) -> f64 {
    let kind = item.text("type");
    let review = item.get("review").and_then(Json::as_str);
    #[expect(
        clippy::cast_precision_loss,
        reason = "ages in seconds stay far below 2^52"
    )]
    let fresh = now
        .zip(LocalTime::parse(item.text("updated_at")))
        .map_or(1.0, |(now, then)| {
            let age = (now.wall_seconds() - then.wall_seconds()) as f64 / SECONDS_PER_DAY;
            ranking::freshness_weight(age, ranking::half_life_days(kind))
        });
    ranking::type_weight(kind) * ranking::review_weight(review) * fresh
}

/// The search terms of an item: its naming fields as the title, its value, text and body as the body.
fn item_terms(item: &Item) -> Terms {
    let joined = |keys: &[&str]| {
        keys.iter()
            .filter_map(|k| {
                item.get(k)
                    .filter(|v| !v.is_null())
                    .map(text_rules::json_string)
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut text = joined(&TEXT_FIELDS);
    if let Some(body) = &item.body {
        text.push(' ');
        text.push_str(body);
    }
    Terms::of(&Fields {
        title: &joined(&NAME_FIELDS),
        body: &text,
        ..Fields::default()
    })
}

/// A record, note or task summary: its reported fields and, apart from them, its body text.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// Fields in their reported order.
    pub fields: Map<String, Json>,
    /// Body text.
    pub body: Option<String>,
}

impl Item {
    /// A field.
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.fields.get(key)
    }

    /// A text field ("" when absent or not text).
    pub fn text(&self, key: &str) -> &str {
        self.get(key).and_then(Json::as_str).unwrap_or_default()
    }

    /// The record id.
    pub fn id(&self) -> &str {
        self.text("id")
    }

    /// The status as text.
    pub fn status(&self) -> &str {
        self.text("status")
    }

    /// The scope (the default scope when absent).
    pub fn scope(&self) -> &str {
        self.get("scope")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_SCOPE)
    }

    /// Fields plus `body` at the end.
    pub fn to_json(&self) -> Json {
        let mut map = self.fields.clone();
        if let Some(b) = &self.body {
            map.insert("body".into(), json!(b));
        }
        Json::Object(map)
    }
}

/// Everything in a vault, ready for status, health and queries.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Decisions with their effective status.
    pub decisions: Vec<Item>,
    /// Facts.
    pub facts: Vec<Item>,
    /// Lessons.
    pub lessons: Vec<Item>,
    /// Handoffs.
    pub handoffs: Vec<Item>,
    /// Tasks of every scope's board.
    pub tasks: Vec<Task>,
    /// Free notes.
    pub notes: Vec<Item>,
    /// Subject aliases.
    pub aliases: Aliases,
    /// Every item a query searches with its search terms, made on the first query and kept while the snapshot lives.
    searchable: OnceLock<Vec<(Item, Terms)>>,
}

impl Snapshot {
    /// The items a query searches (records, then tasks, then notes) with their search terms.
    fn searchable(&self) -> &[(Item, Terms)] {
        self.searchable.get_or_init(|| {
            self.records()
                .cloned()
                .chain(self.tasks.iter().map(task_item))
                .chain(self.notes.iter().cloned())
                .map(|item| {
                    let terms = item_terms(&item);
                    (item, terms)
                })
                .collect()
        })
    }

    /// A record by id.
    pub fn record(&self, id: &str) -> Option<&Item> {
        self.records().filter(|r| r.id() == id).last()
    }

    /// Every record: decisions, facts, lessons, handoffs.
    pub fn records(&self) -> impl Iterator<Item = &Item> {
        self.decisions
            .iter()
            .chain(&self.facts)
            .chain(&self.lessons)
            .chain(&self.handoffs)
    }
}

/// `x || null`.
fn or_null(data: &frontmatter::FrontMatter, key: &str) -> Json {
    let v = data.get(key);
    if text_rules::truthy(v) {
        v.map_or(Json::Null, value_json)
    } else {
        Json::Null
    }
}

/// `x === undefined ? null : x`.
fn defined_or_null(data: &frontmatter::FrontMatter, key: &str) -> Json {
    data.get(key).map_or(Json::Null, value_json)
}

/// A value as a number: booleans as 0 or 1, numeric text parsed, NaN for any other text.
fn js_number_of(value: Option<&Value>) -> f64 {
    let text = match value {
        None => return f64::NAN,
        Some(Value::Null) => return 0.0,
        Some(Value::Bool(b)) => return f64::from(u8::from(*b)),
        Some(Value::Number(n)) => return *n,
        Some(v) => text_rules::string(v),
    };
    let t = text_rules::trim(&text);
    if t.is_empty() {
        return 0.0;
    }
    let decimal = t
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E'));
    if decimal {
        t.parse().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

/// A value as a list: a list itself, one truthy value as one item, otherwise empty.
fn as_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::List(items)) => items.clone(),
        v if text_rules::truthy(v) => v.map(text_rules::string).into_iter().collect(),
        _ => Vec::new(),
    }
}

fn relative(vault: &Path, file: &Path) -> String {
    file.strip_prefix(vault)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

/// Short summary of a record for lists and query results.
fn summary(r: &Record, status: Option<Json>, aliases: &Aliases, vault: &Path) -> Map<String, Json> {
    let d = &r.data;
    let mut m = Map::new();
    let mut put = |k: &str, v: Json| {
        m.insert(k.to_string(), v);
    };
    put("id", json!(r.id));
    put("type", json!(r.record_type.name));
    if let Some(t) = d.get("title") {
        put("title", value_json(t));
    }
    if let Some(s) = status {
        put("status", s);
    }
    if let Some(s) = d.get("status") {
        put("stored_status", value_json(s));
    }
    let subject = d.get("subject").filter(|v| text_rules::truthy(Some(v)));
    put(
        "subject",
        subject.map_or(Json::Null, |v| {
            json!(subjects::resolve(&text_rules::string(v), aliases))
        }),
    );
    put("verdict", or_null(d, "verdict"));
    put("key", or_null(d, "key"));
    put("value", defined_or_null(d, "value"));
    put("confirmed", defined_or_null(d, "confirmed"));
    for k in ["recorded_by", "updated_at", "supersedes", "superseded_by"] {
        put(k, or_null(d, k));
    }
    put("pinned", json!(text_rules::truthy(d.get("pinned"))));
    // feedback fields appear only on records that received feedback
    if d.get("review").is_some() {
        for k in ["review", "reviewed_by", "reviewed_on", "review_note"] {
            put(k, or_null(d, k));
        }
    }
    put("review_after", or_null(d, "review_after"));
    put(
        "scope",
        if text_rules::truthy(d.get("scope")) {
            or_null(d, "scope")
        } else {
            json!(DEFAULT_SCOPE)
        },
    );
    for k in ["class", "exception_of", "verified_at", "kind"] {
        put(k, or_null(d, k));
    }
    put("tampered", json!(records::tampered(r)));
    put("file", json!(relative(vault, &r.file)));
    if r.record_type.name == LESSON.name {
        let subjects: Vec<String> = as_list(d.get("subjects"))
            .iter()
            .map(|s| subjects::resolve(s, aliases))
            .collect();
        put("subjects", json!(subjects));
        put(
            "links",
            json!(match d.get("links") {
                Some(Value::List(items)) => items.clone(),
                _ => Vec::new(),
            }),
        );
        put("sources", json!(as_list(d.get("sources"))));
        put("last_confirmed", or_null(d, "last_confirmed"));
        let n = js_number_of(d.get("confirmations"));
        put(
            "confirmations",
            value_json(&Value::Number(if n.is_nan() || n == 0.0 { 0.0 } else { n })),
        );
        put("occasion", or_null(d, "occasion"));
        put("retract_reason", or_null(d, "retract_reason"));
    }
    m
}

/// Free notes: Markdown files in the notes folder.
pub fn notes(vault: &Path) -> Vec<Item> {
    fn walk(vault: &Path, dir: &Path, out: &mut Vec<Item>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.filter_map(std::result::Result::ok) {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let kind = e.file_type();
            if kind.as_ref().is_ok_and(fs::FileType::is_dir) && !name.starts_with('.') {
                walk(vault, &path, out);
            } else if kind.as_ref().is_ok_and(fs::FileType::is_file) && name.ends_with(".md") {
                let Ok(text) = fs::read_to_string(&path) else {
                    continue;
                };
                let doc = frontmatter::parse(&text);
                let title = doc
                    .data
                    .get("title")
                    .filter(|v| text_rules::truthy(Some(v)))
                    .map_or_else(
                        || json!(name.strip_suffix(".md").unwrap_or(&name)),
                        value_json,
                    );
                let mut fields = Map::new();
                fields.insert("type".into(), json!("note"));
                fields.insert("title".into(), title);
                fields.insert("file".into(), json!(relative(vault, &path)));
                out.push(Item {
                    fields,
                    body: Some(doc.body),
                });
            }
        }
    }
    let mut out = Vec::new();
    walk(vault, &vault.join(NOTES_FOLDER), &mut out);
    out
}

/// Reads everything in a vault.
pub fn snapshot(vault: &Path) -> Result<Snapshot> {
    let aliases = subjects::load_aliases(vault);
    let decisions = records::list(vault, DECISION.name)?;
    let effective = records::effective_status(&decisions);
    let items = |list: &[Record], effective: Option<&[(String, String)]>| -> Vec<Item> {
        list.iter()
            .map(|r| {
                let status = match effective {
                    Some(e) => e.iter().find(|(id, _)| *id == r.id).map(|(_, s)| json!(s)),
                    None => r.data.get("status").map(value_json),
                };
                Item {
                    fields: summary(r, status, &aliases, vault),
                    body: Some(r.body.clone()),
                }
            })
            .collect()
    };
    Ok(Snapshot {
        decisions: items(&decisions, Some(&effective)),
        facts: items(&records::list(vault, FACT.name)?, None),
        lessons: items(&records::list(vault, LESSON.name)?, None),
        handoffs: items(&records::list(vault, HANDOFF.name)?, None),
        tasks: board::all_tasks(vault),
        notes: notes(vault),
        aliases,
        searchable: OnceLock::new(),
    })
}

/// A query's filters; each is optional.
#[derive(Debug, Clone, Default)]
pub struct Filter<'a> {
    /// One record by id.
    pub id: Option<&'a str>,
    /// Item type: decision, fact, lesson, handoff, task, note.
    pub item_type: Option<&'a str>,
    /// Status.
    pub status: Option<&'a str>,
    /// Subject (an alias resolves to its canonical name).
    pub subject: Option<&'a str>,
    /// Verdict.
    pub verdict: Option<&'a str>,
    /// Scope: only the records and tasks of this sub-project.
    pub scope: Option<&'a str>,
    /// Words that must all appear.
    pub text: Option<&'a str>,
    /// Most results (1 to 200, default 20).
    pub limit: Option<f64>,
    /// Most characters of results (default and largest: see `DEFAULT_BUDGET`, `MAX_BUDGET`).
    pub budget: Option<f64>,
    /// The current time, for freshness; without it every item counts as new.
    pub now: Option<LocalTime>,
}

/// Query results: the number of matches and the first `limit` of them.
#[derive(Debug, Clone, PartialEq)]
pub struct QueryResult {
    /// Matches before the limit.
    pub total: usize,
    /// Results as JSON objects.
    pub results: Vec<Json>,
    /// Whether the character budget cut the results short (before the limit).
    pub truncated: bool,
}

impl QueryResult {
    /// As the window and the agents read it. `omitted` (matches left out) and `truncated` appear only when results
    /// were left out; `abstain` with a hint appears when nothing matches, so the agent says so instead of guessing.
    pub fn to_json(&self) -> Json {
        let mut out = json!({"total": self.total, "results": self.results});
        let omitted = self.total - self.results.len();
        if omitted > 0 {
            out["omitted"] = json!(omitted);
        }
        if self.truncated {
            out["truncated"] = json!(true);
        }
        if self.total == 0 {
            out["abstain"] = json!(true);
            out["hint"] = json!(
                "nothing in this vault matches: say you do not know, or search with fewer or other words"
            );
        }
        out
    }
}

fn task_item(t: &Task) -> Item {
    let mut fields = match t.to_json() {
        Json::Object(m) => m,
        _ => Map::new(),
    };
    fields.insert("type".into(), json!("task"));
    Item { fields, body: None }
}

/// Collapses whitespace and cuts to `SNIPPET` UTF-16 code units at a character boundary.
fn snippet(body: &str) -> String {
    let flat = body
        .split(text_rules::is_whitespace)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut units = 0;
    flat.chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= SNIPPET
        })
        .collect()
}

/// Filtered search over records, tasks and notes.
pub fn query(snap: &Snapshot, filter: &Filter<'_>) -> Result<QueryResult> {
    if let Some(id) = filter.id.filter(|s| !s.is_empty()) {
        let record = snap.record(id).ok_or_else(|| {
            VaultError::with_hint(
                "not_found",
                format!("no record {id}"),
                "use query with text or subject",
            )
        })?;
        return Ok(QueryResult {
            total: 1,
            results: vec![record.to_json()],
            truncated: false,
        });
    }
    let mut items: Vec<&(Item, Terms)> = snap.searchable().iter().collect();
    let equals = |item: &Item, key: &str, want: &str| item.get(key) == Some(&json!(want));
    if let Some(t) = filter.item_type.filter(|s| !s.is_empty()) {
        items.retain(|x| equals(&x.0, "type", t));
    }
    if let Some(s) = filter.status.filter(|s| !s.is_empty()) {
        items.retain(|x| equals(&x.0, "status", s));
    }
    if let Some(v) = filter.verdict.filter(|s| !s.is_empty()) {
        items.retain(|x| equals(&x.0, "verdict", v));
    }
    if let Some(s) = filter.scope.filter(|s| !s.is_empty()) {
        items.retain(|x| equals(&x.0, "scope", s));
    }
    if let Some(s) = filter.subject.filter(|s| !s.is_empty()) {
        let key = json!(subjects::resolve(s, &snap.aliases));
        items.retain(|x| {
            x.0.get("subject") == Some(&key)
                || x.0
                    .get("subjects")
                    .and_then(Json::as_array)
                    .is_some_and(|l| l.contains(&key))
        });
    }
    if let Some(text) = filter.text.filter(|s| !s.is_empty()) {
        let wanted = ranking::query_tokens(text);
        let corpus = Corpus::of(items.iter().map(|x| &x.1), &wanted);
        // every searched word must be found; the most relevant come first, equal scores keep the vault's order
        let mut scored: Vec<(f64, &(Item, Terms))> = items
            .into_iter()
            .filter_map(|x| {
                let s = ranking::bm25(&x.1, &wanted, &corpus, &WEIGHTS);
                (!wanted.is_empty() && s.matched == wanted.len())
                    .then(|| (s.value * signals(&x.0, filter.now), x))
            })
            .collect();
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        items = scored.into_iter().map(|(_, x)| x).collect();
    }
    let requested = filter
        .limit
        .filter(|n| *n != 0.0 && !n.is_nan())
        .unwrap_or(DEFAULT_LIMIT);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 1..=200 first"
    )]
    let limit = requested.clamp(1.0, MAX_LIMIT).floor() as usize;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to a small positive range first"
    )]
    let budget = filter
        .budget
        .filter(|n| *n > 0.0 && !n.is_nan())
        .unwrap_or(DEFAULT_BUDGET)
        .min(MAX_BUDGET) as usize;
    let total = items.len();
    let mut results = Vec::new();
    let mut used = 0;
    let mut truncated = false;
    for (x, _) in items.into_iter().take(limit) {
        let mut map = x.fields.clone();
        if let Some(b) = x.body.as_ref().filter(|b| !b.is_empty()) {
            map.insert("snippet".into(), json!(snippet(b)));
        }
        let item = Json::Object(map);
        let size = item.to_string().chars().count();
        if used + size > budget {
            truncated = true;
            break;
        }
        used += size;
        results.push(item);
    }
    Ok(QueryResult {
        total,
        results,
        truncated,
    })
}
