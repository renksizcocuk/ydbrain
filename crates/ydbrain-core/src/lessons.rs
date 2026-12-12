//! Lessons: one thing learned per lesson. A claim sentence as title, a short body in the writer's own words, 1-3
//! subjects, at least one source and typed links. The engine enforces the discipline (it refuses, it does not advise):
//! caps, paste and duplicate detection, merge-before-create, a register of entry lessons per subject, a small pushed
//! neighbourhood and a one-hop walk. Nothing is deleted.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value as Json, json};

use crate::clock::LocalTime;
use crate::error::{Result, VaultError};
use crate::frontmatter::{FrontMatter, Value};
use crate::health::{Issue, Level, age_days, json_truthy};
use crate::query::{Item, Snapshot};
use crate::records::{self, WriteOptions};
use crate::schema::{DECISION, FACT, LESSON};
use crate::subjects::{self, normalise};
use crate::text_rules::{self, DOT};

/// Longest title (UTF-16 code units).
pub const TITLE_MAX: usize = 120;
/// Fewest words in a title.
pub const TITLE_MIN_WORDS: usize = 4;
/// Longest body (UTF-16 code units).
pub const BODY_MAX: usize = 600;
/// Most subjects per lesson.
pub const SUBJECTS_MAX: usize = 3;
/// Link types between lessons and records.
pub const LINK_TYPES: [&str; 5] = [
    "supports",
    "contradicts",
    "continues",
    "example_of",
    "supersedes",
];
/// Title similarity that counts as a duplicate when a subject is shared.
const DUPLICATE_SIMILARITY: f64 = 0.6;
/// Title similarity that counts as a duplicate on its own.
const DUPLICATE_SIMILARITY_ALONE: f64 = 0.85;
/// Share of the body's word runs found in a source that counts as pasted.
const PASTE_SIMILARITY: f64 = 0.5;
/// Words per run for paste detection.
const SHINGLE_WORDS: usize = 6;
/// Entry lessons per subject in the register.
const REGISTER_ENTRIES: usize = 3;
/// Most lessons pushed into a status.
const PUSH_LESSONS: usize = 7;
/// Character budget of the pushed lessons.
const PUSH_CHARS: usize = 600;
/// Days before an unlinked lesson is reported as isolated.
const ORPHAN_DAYS: f64 = 14.0;
/// Days without confirmation before a lesson is reported as stale.
const STALE_DAYS: f64 = 120.0;
/// Active lessons on one subject before it is reported as overfull.
const SUBJECT_BOX_MAX: usize = 25;
/// Shortest name (UTF-16 code units) matched as a subject inside text.
const MIN_NAME_UNITS: usize = 3;

#[expect(
    clippy::expect_used,
    reason = "the patterns are constants; the golden tests compile every one of them"
)]
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid lesson pattern")
}

static RECORD_ID: LazyLock<Regex> = LazyLock::new(|| regex(r"^[DFLH]-[0-9]{4,}$"));
static LINK: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^([a-z_]+):([A-Z]-[0-9]{{4,}})(?:\|({DOT}+))?$")));

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

fn unique(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for i in items {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out
}

// ------------------------------------------------------------------------------------------------------- text ---

fn words(text: &str) -> HashSet<String> {
    normalise(text)
        .split('-')
        .filter(|w| units(w) > 2)
        .map(str::to_string)
        .collect()
}

/// Word overlap of two texts (Jaccard index of their normalised words longer than two units).
pub fn jaccard(a: &str, b: &str) -> f64 {
    let (x, y) = (words(a), words(b));
    if x.is_empty() || y.is_empty() {
        return 0.0;
    }
    let both = x.intersection(&y).count();
    #[expect(clippy::cast_precision_loss, reason = "word counts are small")]
    let share = both as f64 / (x.len() + y.len() - both) as f64;
    share
}

fn shingles(text: &str) -> HashSet<String> {
    let normalised = normalise(text);
    let w: Vec<&str> = normalised.split('-').filter(|s| !s.is_empty()).collect();
    w.windows(SHINGLE_WORDS).map(|run| run.join(" ")).collect()
}

/// Share of the body's word runs that also appear in the source: high means pasted, not written.
pub fn pasted_share(body: &str, source: &str) -> f64 {
    let b = shingles(body);
    if b.is_empty() {
        return 0.0;
    }
    let s = shingles(source);
    #[expect(clippy::cast_precision_loss, reason = "run counts are small")]
    let share = b.iter().filter(|x| s.contains(*x)).count() as f64 / b.len() as f64;
    share
}

// ------------------------------------------------------------------------------------------------------ links ---

/// A typed link: `type:ID` or `type:ID|reason`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Link type.
    pub link_type: String,
    /// Target record id.
    pub target: String,
    /// Why two records without a shared subject are related.
    pub reason: Option<String>,
}

impl Link {
    /// Parses `type:ID` or `type:ID|reason`.
    pub fn parse(raw: &str) -> Option<Self> {
        let caps = LINK.captures(text_rules::trim(raw))?;
        Some(Self {
            link_type: caps.get(1)?.as_str().to_string(),
            target: caps.get(2)?.as_str().to_string(),
            reason: caps
                .get(3)
                .map(|m| text_rules::trim(m.as_str()).to_string()),
        })
    }

    /// The stored form.
    pub fn format(&self) -> String {
        match &self.reason {
            Some(r) if !r.is_empty() => format!("{}:{}|{r}", self.link_type, self.target),
            _ => format!("{}:{}", self.link_type, self.target),
        }
    }
}

fn strings_of(item: &Item, key: &str) -> Vec<String> {
    item.get(key)
        .and_then(Json::as_array)
        .map(|a| a.iter().map(text_rules::json_string).collect())
        .unwrap_or_default()
}

fn links_of(lesson: &Item) -> Vec<Link> {
    strings_of(lesson, "links")
        .iter()
        .filter_map(|l| Link::parse(l))
        .collect()
}

/// Items as trimmed non-empty strings.
pub fn clean_list(items: &[String]) -> Vec<String> {
    items
        .iter()
        .map(|x| text_rules::trim(x).to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

fn title_text(item: &Item) -> String {
    item.get("title")
        .map(text_rules::json_string)
        .unwrap_or_else(|| "undefined".into())
}

fn last_confirmed(item: &Item) -> String {
    item.get("last_confirmed")
        .map_or_else(|| "undefined".into(), text_rules::json_string)
}

fn active(snap: &Snapshot) -> impl Iterator<Item = &Item> {
    snap.lessons.iter().filter(|c| c.status() == "active")
}

// ------------------------------------------------------------------------------------------------- validation ---

/// A new lesson as the caller gives it.
#[derive(Debug, Clone, Default)]
pub struct LessonInput {
    /// One sentence stating what was learned.
    pub title: String,
    /// The idea in the writer's own words.
    pub body: String,
    /// 1-3 subjects (aliases resolve).
    pub subjects: Vec<String>,
    /// Typed links (`type:ID` or `type:ID|reason`).
    pub links: Vec<String>,
    /// Sources: record ids, tests, paths or URLs.
    pub sources: Vec<String>,
    /// Allows subjects nobody used yet.
    pub new_subject: bool,
    /// Confirms this existing lesson instead of writing a new one.
    pub merge: Option<String>,
    /// Keeps both when a near-duplicate exists.
    pub override_reason: Option<String>,
    /// Occasion of the write (handoff, test, decision).
    pub occasion: Option<String>,
}

/// A lesson that passed every rule.
#[derive(Debug, Clone)]
pub struct Validated {
    title: String,
    body: String,
    subjects: Vec<String>,
    links: Vec<Link>,
    sources: Vec<String>,
}

impl Validated {
    /// As the window and the agents read it.
    pub fn to_json(&self) -> Json {
        let links: Vec<Json> = self
            .links
            .iter()
            .map(|l| json!({"type": l.link_type, "target": l.target, "reason": l.reason}))
            .collect();
        json!({"title": self.title, "body": self.body, "subjects": self.subjects, "links": links, "sources": self.sources})
    }
}

/// Subjects already in use by decisions or active lessons, in first-use order.
pub fn known_subjects(snap: &Snapshot) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let decision_subjects = snap.decisions.iter().filter_map(|d| {
        d.get("subject")
            .filter(|v| json_truthy(v))
            .map(text_rules::json_string)
    });
    let lesson_subjects = active(snap).flat_map(|c| strings_of(c, "subjects"));
    for s in decision_subjects.chain(lesson_subjects) {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

fn shares_subject(target: &Item, subjects: &[String]) -> bool {
    let target_subjects: Vec<String> = match target.get("subjects").and_then(Json::as_array) {
        Some(list) => list.iter().map(text_rules::json_string).collect(),
        None => target
            .get("subject")
            .filter(|v| json_truthy(v))
            .map(text_rules::json_string)
            .into_iter()
            .collect(),
    };
    target_subjects
        .iter()
        .any(|s| !s.is_empty() && subjects.contains(s))
}

fn missing(message: &str) -> VaultError {
    VaultError::new("missing_field", message)
}

fn validate_text(input: &LessonInput) -> Result<(String, String)> {
    let title = text_rules::trim(&input.title)
        .split(text_rules::is_whitespace)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let body = text_rules::trim(&input.body).to_string();
    if title.is_empty() {
        return Err(missing(
            "a card needs a title: one sentence stating what was learned",
        ));
    }
    if units(&title) > TITLE_MAX {
        return Err(VaultError::with_hint(
            "too_long",
            format!("title is {} characters; at most {TITLE_MAX}", units(&title)),
            "state one claim in one sentence; split if you have two",
        ));
    }
    if title.split(' ').count() < TITLE_MIN_WORDS {
        return Err(VaultError::with_hint(
            "title_not_sentence",
            "the title must be a full sentence stating a claim, not a topic",
            "e.g. \"Chatterbox stutters on Turkish stress\" instead of \"Chatterbox\"",
        ));
    }
    if body.is_empty() {
        return Err(missing("a card needs a body: the idea in your own words"));
    }
    if units(&body) > BODY_MAX {
        return Err(VaultError::with_hint(
            "too_long",
            format!("body is {} characters; at most {BODY_MAX}", units(&body)),
            "one idea per card: split it into cards linked with continues",
        ));
    }
    Ok((title, body))
}

fn validate_links(input: &LessonInput, snap: &Snapshot, subjects: &[String]) -> Result<Vec<Link>> {
    let types = LINK_TYPES.join(", ");
    let mut links = Vec::new();
    for raw in clean_list(&input.links) {
        links.push(Link::parse(&raw).ok_or_else(|| {
            VaultError::new(
                "bad_link",
                format!("link \"{raw}\" must look like type:ID (types: {types})"),
            )
        })?);
    }
    for l in &links {
        if !LINK_TYPES.contains(&l.link_type.as_str()) {
            return Err(VaultError::with_hint(
                "bad_link",
                format!("unknown link type {}", l.link_type),
                format!("types: {types}"),
            ));
        }
        let target = snap.record(&l.target).ok_or_else(|| {
            VaultError::new(
                "link_not_found",
                format!("link target {} does not exist", l.target),
            )
        })?;
        if !shares_subject(target, subjects) && l.reason.is_none() {
            return Err(VaultError::with_hint(
                "bad_link",
                format!("{} shares no subject with this card", l.target),
                format!(
                    "add a reason: {}:{}|why they are related",
                    l.link_type, l.target
                ),
            ));
        }
    }
    if links.iter().filter(|l| l.link_type == "continues").count() > 1 {
        return Err(VaultError::new(
            "bad_link",
            "a card continues at most one card",
        ));
    }
    Ok(links)
}

/// Checks a new lesson against every rule; the error names what to fix. `paste_sources` are texts the body must not copy.
pub fn validate(
    input: &LessonInput,
    snap: &Snapshot,
    paste_sources: &[String],
) -> Result<Validated> {
    let (title, body) = validate_text(input)?;
    let subjects = unique(
        clean_list(&input.subjects)
            .iter()
            .map(|s| subjects::resolve(s, &snap.aliases))
            .filter(|s| !s.is_empty()),
    );
    if subjects.is_empty() {
        return Err(missing("a card needs 1 to 3 subjects"));
    }
    if subjects.len() > SUBJECTS_MAX {
        return Err(VaultError::new(
            "too_many_subjects",
            format!("at most {SUBJECTS_MAX} subjects"),
        ));
    }
    if subjects.contains(&normalise(&title)) {
        return Err(VaultError::new(
            "title_not_sentence",
            "the title only repeats the subject; state what was learned about it",
        ));
    }
    let sources = clean_list(&input.sources);
    if sources.is_empty() {
        return Err(VaultError::with_hint(
            "missing_source",
            "a card needs at least one source",
            "a record id (D-0003, H-0002), a test (test: <command> rc=0), a file path or a URL",
        ));
    }
    if let Some(s) = sources
        .iter()
        .find(|s| RECORD_ID.is_match(s) && snap.record(s).is_none())
    {
        return Err(VaultError::new(
            "link_not_found",
            format!("source {s} does not exist"),
        ));
    }
    let links = validate_links(input, snap, &subjects)?;
    let known = known_subjects(snap);
    let unknown: Vec<&String> = subjects.iter().filter(|s| !known.contains(s)).collect();
    let unknown_list = unknown
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if links.is_empty() && unknown.len() == subjects.len() && !input.new_subject {
        let message =
            "a card must link to an existing card, decision or fact, or sit under a known subject";
        return Err(VaultError::with_hint(
            "missing_link",
            message,
            format!(
                "\"{unknown_list}\" is new: link the card or pass new_subject: true (it is listed for the owner)"
            ),
        ));
    }
    if !unknown.is_empty() && !input.new_subject {
        let similar: Vec<String> = unknown
            .iter()
            .flat_map(|u| subjects::suggest(u, &known))
            .collect();
        let similar = if similar.is_empty() {
            "none".to_string()
        } else {
            similar.join(", ")
        };
        return Err(VaultError::with_hint(
            "new_subject",
            format!("new subject(s): {unknown_list}"),
            format!("check the spelling (similar: {similar}) or pass new_subject: true"),
        ));
    }
    if paste_sources
        .iter()
        .any(|src| pasted_share(&body, src) > PASTE_SIMILARITY)
    {
        return Err(VaultError::with_hint(
            "pasted",
            "the body copies its source; write the idea in your own words",
            "a card is what you learned, not a quote",
        ));
    }
    Ok(Validated {
        title,
        body,
        subjects,
        links,
        sources,
    })
}

/// A near-duplicate of a new lesson.
#[derive(Debug, Clone, PartialEq)]
pub struct Duplicate {
    /// Its id.
    pub id: String,
    /// Its title.
    pub title: Json,
    /// Title similarity, two decimals.
    pub similarity: f64,
}

/// Active lessons that look like a new one (a shared subject and a similar title, or a very similar title).
pub fn duplicates(snap: &Snapshot, title: &str, subjects: &[String]) -> Vec<Duplicate> {
    let mut found: Vec<(&Item, f64)> = active(snap)
        .map(|c| (c, jaccard(&title_text(c), title)))
        .filter(|(c, sim)| {
            (*sim >= DUPLICATE_SIMILARITY
                && strings_of(c, "subjects")
                    .iter()
                    .any(|s| subjects.contains(s)))
                || *sim >= DUPLICATE_SIMILARITY_ALONE
        })
        .collect();
    found.sort_by(|a, b| b.1.total_cmp(&a.1));
    found
        .into_iter()
        .map(|(c, sim)| Duplicate {
            id: c.id().to_string(),
            title: c.get("title").cloned().unwrap_or(Json::Null),
            similarity: (sim * 100.0).round() / 100.0,
        })
        .collect()
}

/// Refuses a new lesson that has near-duplicates unless the caller merges or gives a reason to keep both.
pub fn require_resolved(dups: &[Duplicate], input: &LessonInput) -> Result<()> {
    let resolved = input.merge.as_deref().is_some_and(|m| !m.is_empty())
        || input
            .override_reason
            .as_deref()
            .is_some_and(|r| !r.is_empty());
    if dups.is_empty() || resolved {
        return Ok(());
    }
    let listed = dups
        .iter()
        .map(|d| format!("{} \"{}\"", d.id, text_rules::json_string(&d.title)))
        .collect::<Vec<_>>()
        .join("; ");
    Err(VaultError::with_hint(
        "duplicate",
        format!("similar cards exist: {listed}"),
        "merge into one (merge: id), link to it (add a supports/continues/contradicts link and override_reason), or give override_reason",
    ))
}

// ----------------------------------------------------------------------------------------------------- writes ---

fn number_of(value: Option<&Value>) -> f64 {
    let n = match value {
        Some(Value::Number(n)) => *n,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Text(t)) => {
            let t = text_rules::trim(t);
            if t.is_empty() {
                0.0
            } else {
                t.parse().unwrap_or(f64::NAN)
            }
        }
        _ => 0.0,
    };
    if n.is_nan() { 0.0 } else { n }
}

fn value_list(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::List(items)) => clean_list(items),
        v if text_rules::truthy(v) => v
            .map(text_rules::string)
            .into_iter()
            .map(|s| text_rules::trim(&s).to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Adds sources to an existing lesson and confirms it (a known lesson met again: no new lesson).
pub fn confirm(
    vault: &Path,
    id: &str,
    sources: &[String],
    opts: &WriteOptions<'_>,
) -> Result<records::Record> {
    let r = records::get(vault, id)?;
    if r.record_type.name != LESSON.name {
        return Err(VaultError::new("bad_type", format!("{id} is not a card")));
    }
    if r.status() != "active" {
        return Err(VaultError::new(
            "bad_transition",
            format!("{id} is {}; confirm its successor instead", r.status()),
        ));
    }
    let merged = unique(
        value_list(r.data.get("sources"))
            .into_iter()
            .chain(clean_list(sources)),
    );
    let mut fields = FrontMatter::default();
    fields.set("sources", Value::List(merged));
    fields.set("last_confirmed", Value::Text(opts.now.stamp()));
    fields.set(
        "confirmations",
        Value::Number(number_of(r.data.get("confirmations")) + 1.0),
    );
    records::set_fields(vault, id, &fields, opts)
}

/// What a lesson write did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// A new lesson.
    Created(String),
    /// An existing lesson was confirmed instead.
    Merged(String),
}

/// Writes a validated lesson. A near-duplicate stops the write unless the caller merges (confirms the existing lesson
/// with the new sources) or gives `override_reason` (keeps both).
pub fn write(
    vault: &Path,
    input: &LessonInput,
    snap: &Snapshot,
    paste_sources: &[String],
    opts: &WriteOptions<'_>,
) -> Result<Written> {
    let v = validate(input, snap, paste_sources)?;
    let dups = duplicates(snap, &v.title, &v.subjects);
    if let Some(merge) = input.merge.as_deref().filter(|m| !m.is_empty()) {
        if !dups.iter().any(|d| d.id == merge) && snap.record(merge).is_none() {
            return Err(VaultError::new(
                "link_not_found",
                format!("no card {merge}"),
            ));
        }
        confirm(vault, merge, &v.sources, opts)?;
        return Ok(Written::Merged(merge.to_string()));
    }
    require_resolved(&dups, input)?;
    let mut fields = FrontMatter::default();
    fields.set("title", Value::Text(v.title.clone()));
    fields.set("subjects", Value::List(v.subjects.clone()));
    fields.set(
        "links",
        Value::List(v.links.iter().map(Link::format).collect()),
    );
    fields.set("sources", Value::List(v.sources.clone()));
    fields.set("last_confirmed", Value::Text(opts.now.stamp()));
    fields.set("confirmations", Value::Number(0.0));
    if let Some(o) = &input.occasion {
        fields.set("occasion", Value::Text(o.clone()));
    }
    let lesson = records::create(vault, LESSON.name, &fields, &v.body, opts)?;
    let lesson_prefix = format!("{}-", LESSON.prefix);
    for l in v
        .links
        .iter()
        .filter(|l| l.link_type == "supersedes" && l.target.starts_with(&lesson_prefix))
    {
        if snap
            .record(&l.target)
            .is_some_and(|old| old.status() == "active")
        {
            let mut extra = FrontMatter::default();
            extra.set("superseded_by", Value::Text(lesson.id.clone()));
            records::transition(vault, &l.target, "superseded", opts, &extra)?;
        }
    }
    Ok(Written::Created(lesson.id))
}

/// Retracts a lesson with a reason (it stays, marked retracted).
pub fn retract(
    vault: &Path,
    id: &str,
    reason: &str,
    opts: &WriteOptions<'_>,
) -> Result<records::Record> {
    let reason = text_rules::trim(reason);
    if reason.is_empty() {
        return Err(missing("retracting a card needs a reason"));
    }
    let mut extra = FrontMatter::default();
    extra.set("retract_reason", Value::Text(reason.to_string()));
    records::transition(vault, id, "retracted", opts, &extra)
}

// ---------------------------------------------------------------------------------------------------- reading ---

fn inbound<'a>(lessons: impl Iterator<Item = &'a Item>) -> BTreeMap<String, usize> {
    let mut count = BTreeMap::new();
    for c in lessons.filter(|c| c.status() == "active") {
        for l in links_of(c) {
            *count.entry(l.target).or_insert(0) += 1;
        }
    }
    count
}

/// An entry of the register.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Lesson id.
    pub id: String,
    /// Lesson title.
    pub title: Json,
}

/// Register: subject -> up to three entry lessons (active, most linked, most recently confirmed), subjects sorted.
pub fn register(lessons: &[Item]) -> Vec<(String, Vec<Entry>)> {
    let inb = inbound(lessons.iter());
    let mut by_subject: Vec<(String, Vec<&Item>)> = Vec::new();
    for c in lessons.iter().filter(|c| c.status() == "active") {
        for s in strings_of(c, "subjects") {
            match by_subject.iter_mut().find(|(k, _)| *k == s) {
                Some((_, list)) => list.push(c),
                None => by_subject.push((s, vec![c])),
            }
        }
    }
    by_subject.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
    by_subject
        .into_iter()
        .map(|(s, mut list)| {
            list.sort_by(|a, b| {
                let links = |c: &Item| inb.get(c.id()).copied().unwrap_or(0);
                links(b).cmp(&links(a)).then_with(|| {
                    last_confirmed(b)
                        .encode_utf16()
                        .cmp(last_confirmed(a).encode_utf16())
                })
            });
            let entries = list
                .into_iter()
                .take(REGISTER_ENTRIES)
                .map(|c| Entry {
                    id: c.id().into(),
                    title: c.get("title").cloned().unwrap_or(Json::Null),
                })
                .collect();
            (s, entries)
        })
        .collect()
}

/// Lessons in an open contradiction (both ends active).
pub fn contradictions(lessons: &[Item]) -> Vec<(String, String)> {
    let active: Vec<&Item> = lessons.iter().filter(|c| c.status() == "active").collect();
    let mut pairs = Vec::new();
    for c in &active {
        for l in links_of(c) {
            if l.link_type == "contradicts" && active.iter().any(|a| a.id() == l.target) {
                pairs.push((c.id().to_string(), l.target));
            }
        }
    }
    pairs
}

/// A lesson pushed into a status.
#[derive(Debug, Clone, PartialEq)]
pub struct Pushed {
    /// Lesson id.
    pub id: String,
    /// Lesson title.
    pub title: Json,
    /// The status line.
    pub line: String,
    /// Whether it is in an open contradiction.
    pub contradiction: bool,
}

fn add_once<'a>(picked: &mut Vec<&'a Item>, item: &'a Item) {
    if !picked.iter().any(|p| p.id() == item.id()) {
        picked.push(item);
    }
}

/// The lessons worth pushing for some subjects: register entries plus their one-hop neighbours, titles only, within the
/// lesson and character budget. Open contradictions first, then lessons grounded in a decision in force, then recency.
pub fn neighbourhood(snap: &Snapshot, subjects: &[String]) -> Vec<Pushed> {
    let lessons: Vec<Item> = active(snap).cloned().collect();
    if lessons.is_empty() || subjects.is_empty() {
        return Vec::new();
    }
    let by_id = |id: &str| lessons.iter().find(|c| c.id() == id);
    let reg = register(&lessons);
    let mut picked: Vec<&Item> = Vec::new();
    for s in subjects {
        for e in reg
            .iter()
            .filter(|(k, _)| k == s)
            .flat_map(|(_, list)| list)
        {
            if let Some(c) = by_id(&e.id) {
                add_once(&mut picked, c);
            }
        }
    }
    for c in picked.clone() {
        for l in links_of(c) {
            if let Some(t) = by_id(&l.target) {
                add_once(&mut picked, t);
            }
        }
        for o in &lessons {
            if links_of(o).iter().any(|l| l.target == c.id()) {
                add_once(&mut picked, o);
            }
        }
    }
    let in_contradiction: Vec<String> = contradictions(&lessons)
        .into_iter()
        .flat_map(|(a, b)| [a, b])
        .collect();
    let current: Vec<&str> = snap
        .decisions
        .iter()
        .filter(|d| d.status() == "accepted")
        .map(Item::id)
        .collect();
    let grounded = |c: &Item| {
        links_of(c)
            .iter()
            .map(|l| l.target.clone())
            .chain(strings_of(c, "sources"))
            .any(|x| current.contains(&x.as_str()))
    };
    let flagged = |c: &Item| in_contradiction.iter().any(|x| x == c.id());
    picked.sort_by(|a, b| {
        flagged(b)
            .cmp(&flagged(a))
            .then_with(|| grounded(b).cmp(&grounded(a)))
            .then_with(|| {
                last_confirmed(b)
                    .encode_utf16()
                    .cmp(last_confirmed(a).encode_utf16())
            })
    });
    let mut out = Vec::new();
    let mut used = 0;
    for c in picked {
        let mark = if flagged(c) { " ⚠ contradiction" } else { "" };
        let line = format!("{}{mark} {}", c.id(), title_text(c));
        if out.len() >= PUSH_LESSONS || used + units(&line) > PUSH_CHARS {
            break;
        }
        used += units(&line) + 1;
        out.push(Pushed {
            id: c.id().into(),
            title: c.get("title").cloned().unwrap_or(Json::Null),
            line,
            contradiction: flagged(c),
        });
    }
    out
}

/// Subjects named in a piece of text (task text, handoff), by canonical name or alias.
pub fn subjects_in(text: &str, snap: &Snapshot) -> Vec<String> {
    let t = normalise(text);
    if t.is_empty() {
        return Vec::new();
    }
    let mut names: Vec<(String, String)> = known_subjects(snap)
        .into_iter()
        .map(|s| (s.clone(), s))
        .collect();
    for (canonical, aliases) in &snap.aliases {
        for a in aliases {
            match names.iter_mut().find(|(n, _)| n == a) {
                Some(entry) => entry.1 = canonical.clone(),
                None => names.push((a.clone(), canonical.clone())),
            }
        }
    }
    let haystack = format!("-{t}-");
    unique(
        names
            .into_iter()
            .filter(|(n, _)| units(n) >= MIN_NAME_UNITS && haystack.contains(&format!("-{n}-")))
            .map(|(_, c)| c),
    )
}

/// One lesson with its links and backlinks: one hop, no bulk dump.
pub fn walk(snap: &Snapshot, id: &str) -> Result<Json> {
    let lesson = snap.lessons.iter().find(|c| c.id() == id).ok_or_else(|| {
        VaultError::with_hint(
            "not_found",
            format!("no card {id}"),
            "start from the register (start, check) to find card ids",
        )
    })?;
    let describe = |target: &str| match snap.record(target) {
        Some(r) => (
            r.get("title").cloned().unwrap_or(Json::Null),
            r.get("status").cloned().unwrap_or(Json::Null),
        ),
        None => (json!("(missing)"), json!("missing")),
    };
    let out: Vec<Json> = links_of(lesson)
        .iter()
        .map(|l| {
            let (title, status) = describe(&l.target);
            json!({"type": l.link_type, "id": l.target, "title": title, "status": status, "reason": l.reason})
        })
        .collect();
    let back: Vec<Json> = snap
        .lessons
        .iter()
        .flat_map(|o| {
            links_of(o)
                .into_iter()
                .filter(|l| l.target == id)
                .map(|l| json!({"type": l.link_type, "id": o.id(), "title": o.get("title"), "status": o.get("status")}))
                .collect::<Vec<_>>()
        })
        .collect();
    let is_continues = |l: &&Json| l["type"] == "continues";
    let previous = out.iter().find(is_continues).cloned().unwrap_or(Json::Null);
    let next: Vec<Json> = back.iter().filter(is_continues).cloned().collect();
    let field = |k: &str| lesson.get(k).cloned();
    Ok(json!({
        "id": lesson.id(), "title": field("title"), "body": lesson.body, "status": field("status"), "subjects": field("subjects"),
        "sources": field("sources"), "confirmations": field("confirmations"), "last_confirmed": field("last_confirmed"),
        "links": out, "backlinks": back, "chain": {"previous": previous, "next": next},
    }))
}

// ----------------------------------------------------------------------------------------------------- health ---

fn is_dead_ground(r: &Item) -> bool {
    let kind = r.text("type");
    (kind == DECISION.name && ["superseded", "deprecated", "rejected"].contains(&r.status()))
        || (kind == FACT.name && r.status() == "invalidated")
}

/// Lesson health: isolated lessons, open contradictions, stale grounds, stale lessons, overfull subjects.
pub fn health(snap: &Snapshot, now: LocalTime) -> Vec<Issue> {
    let mut out = Vec::new();
    let inb = inbound(snap.lessons.iter());
    for c in active(snap) {
        let id = c.id().to_string();
        if !inb.contains_key(c.id())
            && links_of(c).is_empty()
            && age_days(c.get("updated_at"), now) > ORPHAN_DAYS
        {
            out.push(Issue::new(
                Level::Warn,
                "card_orphan",
                format!("{id} is linked to no other lesson (isolated): link it or retract it"),
                vec![id.clone()],
            ));
        }
        for g in links_of(c)
            .into_iter()
            .map(|l| l.target)
            .chain(strings_of(c, "sources"))
        {
            if snap.record(&g).is_some_and(is_dead_ground) {
                out.push(Issue::new(
                    Level::Warn,
                    "card_stale_ground",
                    format!("{id} rests on {g}, which is no longer in force: confirm it again or retract it"),
                    vec![id.clone(), g],
                ));
            }
        }
        if age_days(c.get("last_confirmed"), now) > STALE_DAYS {
            out.push(Issue::new(
                Level::Info,
                "card_stale",
                format!("{id} has not been confirmed for more than {STALE_DAYS} days"),
                vec![id],
            ));
        }
    }
    for (a, b) in contradictions(&snap.lessons) {
        let message = format!(
            "{a} and {b} contradict each other and both are active: supersede or retract one, or settle it with a decision"
        );
        out.push(Issue::new(
            Level::Warn,
            "card_contradiction",
            message,
            vec![a, b],
        ));
    }
    let mut per_subject: Vec<(String, usize)> = Vec::new();
    for s in active(snap).flat_map(|c| strings_of(c, "subjects")) {
        match per_subject.iter_mut().find(|(k, _)| *k == s) {
            Some((_, n)) => *n += 1,
            None => per_subject.push((s, 1)),
        }
    }
    for (s, n) in per_subject
        .into_iter()
        .filter(|(_, n)| *n > SUBJECT_BOX_MAX)
    {
        out.push(Issue::new(
            Level::Info,
            "card_box_full",
            format!("{n} lessons on {s}: merge the similar ones"),
            Vec::new(),
        ));
    }
    out
}
