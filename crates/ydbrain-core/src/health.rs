//! Health: deterministic checks over a vault snapshot (no model involved).

use serde_json::{Value as Json, json};

use std::fs;
use std::path::Path;

use crate::clock::{LocalTime, SECONDS_PER_DAY};
use crate::lessons;
use crate::query::{Item, Snapshot};
use crate::schema::{
    DEFAULT_SCOPE, FACT_TTL_DAYS, FACT_TTL_DEFAULT_DAYS, LOGS_FOLDER, NEGATIVE_VERDICTS, PROJECT,
    SCHEMA_VERSION, STALE_TASK_DAYS,
};
use crate::shared::Shared;
use crate::subjects::normalise;
use crate::text_rules;

/// Severity of a health issue, most severe first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Must be fixed.
    Error,
    /// Should be looked at.
    Warn,
    /// For information.
    Info,
}

impl Level {
    /// The level's name in reports.
    pub fn name(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
        }
    }
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// Severity.
    pub level: Level,
    /// Machine code.
    pub code: &'static str,
    /// Plain message.
    pub message: String,
    /// Records it concerns.
    pub ids: Vec<String>,
}

impl Issue {
    /// A finding.
    pub fn new(
        level: Level,
        code: &'static str,
        message: impl Into<String>,
        ids: Vec<String>,
    ) -> Self {
        Self {
            level,
            code,
            message: message.into(),
            ids,
        }
    }

    /// As the window and the agents read it.
    pub fn to_json(&self) -> Json {
        json!({"level": self.level.name(), "code": self.code, "message": self.message, "ids": self.ids})
    }
}

/// Days from a stored stamp to `now`: infinite when there is none, NaN when it cannot be read.
pub(crate) fn age_days(stamp: Option<&Json>, now: LocalTime) -> f64 {
    let Some(value) = stamp.filter(|v| json_truthy(v)) else {
        return f64::INFINITY;
    };
    LocalTime::parse(&text_rules::json_string(value)).map_or(f64::NAN, |t| {
        #[expect(
            clippy::cast_precision_loss,
            reason = "second counts stay far below 2^52"
        )]
        let seconds = (now.wall_seconds() - t.wall_seconds()) as f64;
        #[expect(clippy::cast_precision_loss, reason = "a constant")]
        let day = SECONDS_PER_DAY as f64;
        seconds / day
    })
}

/// Whether a JSON value counts as set: not null, false, zero, NaN or empty text.
pub(crate) fn json_truthy(v: &Json) -> bool {
    match v {
        Json::Null => false,
        Json::Bool(b) => *b,
        Json::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Json::String(s) => !s.is_empty(),
        Json::Array(_) | Json::Object(_) => true,
    }
}

/// Open task statuses.
const OPEN_TASK: [&str; 3] = ["todo", "doing", "waiting"];

static ID_IN_TEXT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
    #[expect(
        clippy::expect_used,
        reason = "a constant pattern; the golden tests compile it"
    )]
    let re = regex::Regex::new(r"(?-u:\b)([DFLH]-[0-9]{4,})(?-u:\b)").expect("valid id pattern");
    re
});

/// Inserts or replaces a value, keeping the key's first position (insertion-ordered map semantics).
pub(crate) fn upsert<K: PartialEq, V>(map: &mut Vec<(K, V)>, key: K, value: V) {
    match map.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = value,
        None => map.push((key, value)),
    }
}

fn subject_of(d: &Item) -> Option<String> {
    d.get("subject")
        .filter(|v| json_truthy(v))
        .map(text_rules::json_string)
}

fn key_of(d: &Item) -> String {
    let subject = d
        .get("subject")
        .map(text_rules::json_string)
        .unwrap_or_else(|| "undefined".into());
    if d.scope() == DEFAULT_SCOPE {
        subject
    } else {
        format!("{subject}@{}", d.scope())
    }
}

/// Current verdict per subject as seen from one scope: the scope's own accepted decision when it has one, otherwise
/// the vault-wide one. Decisions of other scopes do not bind it.
pub fn latest_by_subject<'a>(
    decisions: &'a [Item],
    scope: Option<&str>,
) -> Vec<(String, &'a Item)> {
    let scope = scope.filter(|s| !s.is_empty()).unwrap_or(DEFAULT_SCOPE);
    let (mut wide, mut own) = (Vec::new(), Vec::new());
    for d in decisions.iter().filter(|d| d.status() == "accepted") {
        let Some(subject) = subject_of(d) else {
            continue;
        };
        if d.scope() == DEFAULT_SCOPE {
            upsert(&mut wide, subject, d);
        } else if d.scope() == scope {
            upsert(&mut own, subject, d);
        }
    }
    for (s, d) in own {
        upsert(&mut wide, s, d);
    }
    wide
}

/// Every current verdict keyed by (subject, scope): the index rows.
pub fn current_by_key(decisions: &[Item]) -> Vec<(String, &Item)> {
    let mut map = Vec::new();
    for d in decisions
        .iter()
        .filter(|d| d.status() == "accepted" && subject_of(d).is_some())
    {
        upsert(&mut map, key_of(d), d);
    }
    map
}

fn is_false(v: Option<&Json>) -> bool {
    v == Some(&Json::Bool(false))
}

fn aliases_of<'a>(snap: &'a Snapshot, subject: &str) -> &'a [String] {
    snap.aliases
        .iter()
        .find(|(k, _)| k == subject)
        .map_or(&[], |(_, a)| a.as_slice())
}

/// What a health check needs besides the snapshot.
#[derive(Debug, Clone, Copy)]
pub struct CheckOptions<'a> {
    /// Current local time.
    pub now: LocalTime,
    /// Offset of local time from UTC in minutes, to age file times.
    pub utc_offset_minutes: i32,
    /// The vault's description (`type`, `schema_version`, `goal`…), when known.
    pub meta: Option<&'a Json>,
    /// What crosses over from the shared vaults, when any.
    pub shared: Option<&'a Shared>,
}

fn file_age_days(time: std::time::SystemTime, opts: &CheckOptions<'_>) -> f64 {
    let utc = match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_secs()).unwrap_or(i64::MAX),
    };
    let local = utc + i64::from(opts.utc_offset_minutes) * 60;
    #[expect(
        clippy::cast_precision_loss,
        reason = "second counts stay far below 2^52"
    )]
    let days = (opts.now.wall_seconds() - local) as f64 / SECONDS_PER_DAY as f64;
    days
}

fn latest_log_day(vault: &Path) -> Option<String> {
    let entries = fs::read_dir(vault.join(LOGS_FOLDER)).ok()?;
    let mut days: Vec<String> = entries
        .filter_map(std::result::Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|f| f.len() == 13 && f.ends_with(".md") && LocalTime::parse(&f[..10]).is_some())
        .collect();
    days.sort();
    days.pop().map(|f| f[..10].to_string())
}

fn ids(list: &[&Item]) -> Vec<String> {
    list.iter().map(|d| d.id().to_string()).collect()
}

/// Records in force that feedback marked wrong or stale: they stay flagged until marked correct or replaced.
fn flagged_records(snap: &Snapshot, out: &mut Vec<Issue>) {
    let in_force = |r: &&Item| matches!(r.status(), "accepted" | "active");
    for r in snap
        .decisions
        .iter()
        .chain(&snap.facts)
        .chain(&snap.lessons)
        .filter(in_force)
    {
        let review = r.text("review");
        if review != "wrong" && review != "stale" {
            continue;
        }
        let note = r.text("review_note");
        let said = if note.is_empty() {
            String::new()
        } else {
            format!(": {note}")
        };
        out.push(Issue::new(
            if review == "wrong" { Level::Error } else { Level::Warn },
            "flagged",
            format!("{} marked {review} by {} on {}{said}; check it, then give feedback correct or replace it", r.id(), r.text("reviewed_by"), r.text("reviewed_on")),
            vec![r.id().to_string()],
        ));
    }
}

fn decision_issues(snap: &Snapshot, opts: &CheckOptions<'_>, out: &mut Vec<Issue>) {
    for d in &snap.decisions {
        let id = d.id().to_string();
        let accepted = d.status() == "accepted";
        if d.get("tampered") == Some(&Json::Bool(true)) {
            out.push(Issue::new(
                Level::Error,
                "tampered",
                format!(
                    "{id} was edited by hand after it was accepted; a change needs a new decision"
                ),
                vec![id.clone()],
            ));
        }
        if d.status() == "superseded" && d.text("stored_status") == "accepted" {
            out.push(Issue::new(Level::Warn, "half_superseded", format!("{id} is superseded but its file is not marked (a half-finished write); repair fixes it"), vec![id.clone()]));
        }
        let supersedes = d
            .get("supersedes")
            .filter(|v| json_truthy(v))
            .map(text_rules::json_string);
        if let Some(s) = supersedes.filter(|s| snap.record(s).is_none()) {
            out.push(Issue::new(
                Level::Warn,
                "dangling_link",
                format!("{id} supersedes {s}, which does not exist"),
                vec![id.clone()],
            ));
        }
        let review = d.get("review_after").filter(|v| json_truthy(v));
        if accepted && review.is_some() && age_days(review, opts.now) > 0.0 {
            let day = review.map(text_rules::json_string).unwrap_or_default();
            out.push(Issue::new(
                Level::Warn,
                "review_due",
                format!("{id} is past its review date ({day})"),
                vec![id.clone()],
            ));
        }
        if accepted && is_false(d.get("confirmed")) {
            out.push(Issue::new(
                Level::Info,
                "unconfirmed",
                format!("{id} was recorded by an agent and waits for the owner's confirmation"),
                vec![id],
            ));
        }
    }
}

fn reference_issues(snap: &Snapshot, out: &mut Vec<Issue>) {
    let dead: Vec<&str> = snap
        .decisions
        .iter()
        .filter(|d| ["superseded", "rejected", "deprecated"].contains(&d.status()))
        .map(Item::id)
        .collect();
    let mut texts: Vec<(String, String, Option<String>)> = Vec::new();
    for h in snap.handoffs.iter().filter(|h| h.status() == "current") {
        let title = h
            .get("title")
            .map(text_rules::json_string)
            .unwrap_or_default();
        texts.push((
            h.id().into(),
            format!("{title} {}", h.body.clone().unwrap_or_default()),
            None,
        ));
    }
    for t in snap.tasks.iter().filter(|t| OPEN_TASK.contains(&t.status)) {
        texts.push((format!("task \"{}\"", t.text), t.text.clone(), None));
    }
    for d in snap.decisions.iter().filter(|d| d.status() == "accepted") {
        let own = d
            .get("supersedes")
            .filter(|v| json_truthy(v))
            .map(text_rules::json_string);
        texts.push((d.id().into(), d.body.clone().unwrap_or_default(), own));
    }
    for (id, text, own) in texts {
        for m in ID_IN_TEXT.captures_iter(&text).filter_map(|c| c.get(1)) {
            let found = m.as_str();
            if dead.contains(&found) && own.as_deref() != Some(found) {
                out.push(Issue::new(
                    Level::Warn,
                    "stale_reference",
                    format!("{id} refers to {found}, which is no longer in force"),
                    vec![found.into()],
                ));
            }
        }
    }
}

fn redo_issues(snap: &Snapshot, shared: Option<&Shared>, out: &mut Vec<Issue>) {
    let open: Vec<&crate::board::Task> = snap
        .tasks
        .iter()
        .filter(|t| OPEN_TASK.contains(&t.status))
        .collect();
    for t in &open {
        let text = normalise(&t.text);
        for (subject, d) in latest_by_subject(&snap.decisions, Some(&t.scope)) {
            let verdict = d.text("verdict");
            if !NEGATIVE_VERDICTS.contains(&verdict) {
                continue;
            }
            let names = std::iter::once(&subject).chain(aliases_of(snap, &subject));
            if names
                .into_iter()
                .any(|n| !n.is_empty() && text.contains(n.as_str()))
            {
                let kind = if verdict == "retired" {
                    "retired"
                } else {
                    "rejected"
                };
                out.push(Issue::new(
                    Level::Error,
                    "redo_rejected",
                    format!(
                        "open task \"{}\" is about a {kind} subject: {subject} ({})",
                        t.text,
                        d.id()
                    ),
                    vec![d.id().into()],
                ));
            }
        }
    }
    let Some(shared) = shared else { return };
    for t in &open {
        let text = normalise(&t.text);
        for sv in shared
            .verdicts
            .iter()
            .filter(|v| NEGATIVE_VERDICTS.contains(&v.text("verdict")))
        {
            let subject = sv.text("subject");
            let aliases = sv
                .get("aliases")
                .and_then(Json::as_array)
                .map(|a| a.iter().map(text_rules::json_string).collect::<Vec<_>>())
                .unwrap_or_default();
            if std::iter::once(subject.to_string())
                .chain(aliases)
                .any(|n| !n.is_empty() && text.contains(n.as_str()))
            {
                let kind = if sv.text("verdict") == "retired" {
                    "retired"
                } else {
                    "rejected"
                };
                let qid = sv.text("qid");
                out.push(Issue::new(
                    Level::Error,
                    "redo_rejected",
                    format!("open task \"{}\" is about a subject {kind} in the shared vault: {subject} ({qid})", t.text),
                    vec![qid.into()],
                ));
            }
        }
    }
}

fn shared_conflicts(snap: &Snapshot, shared: &Shared, out: &mut Vec<Issue>) {
    for (_, d) in current_by_key(&snap.decisions) {
        let subject = d.get("subject").cloned().unwrap_or(Json::Null);
        let sv = shared.verdicts.iter().find(|v| {
            v.get("subject") == Some(&subject)
                || v.get("aliases")
                    .and_then(Json::as_array)
                    .is_some_and(|a| a.contains(&subject))
        });
        let Some(sv) = sv else { continue };
        let (qid, verdict) = (
            sv.text("qid"),
            sv.get("verdict").cloned().unwrap_or(Json::Null),
        );
        let declared = d.get("exception_of") == Some(&Json::String(qid.into()))
            && !is_false(d.get("confirmed"));
        if verdict != d.get("verdict").cloned().unwrap_or(Json::Null) && !declared {
            let local = d
                .get("verdict")
                .filter(|v| json_truthy(v))
                .map_or_else(|| "decision".into(), text_rules::json_string);
            out.push(Issue::new(
                Level::Warn,
                "shared_conflict",
                format!(
                    "{} ({}: {local}) contradicts the shared {qid} ({}); the shared verdict stays in force. A deliberate exception is recorded with exception_of: {qid} and confirmed by the owner",
                    d.id(),
                    text_rules::json_string(&subject),
                    text_rules::json_string(&verdict)
                ),
                vec![d.id().into()],
            ));
        }
    }
}

fn freshness_issues(vault: &Path, snap: &Snapshot, opts: &CheckOptions<'_>, out: &mut Vec<Issue>) {
    for f in snap.facts.iter().filter(|f| f.status() == "active") {
        let kind = f
            .get("kind")
            .filter(|v| json_truthy(v))
            .map(text_rules::json_string)
            .unwrap_or_default();
        let ttl = FACT_TTL_DAYS
            .iter()
            .find(|(k, _)| *k == kind)
            .map_or(FACT_TTL_DEFAULT_DAYS, |(_, d)| *d);
        if age_days(f.get("verified_at"), opts.now) > ttl {
            let key = f
                .get("key")
                .map(text_rules::json_string)
                .unwrap_or_default();
            out.push(Issue::new(
                Level::Warn,
                "fact_stale",
                format!(
                    "{} ({key}) has not been verified for more than {ttl} days",
                    f.id()
                ),
                vec![f.id().into()],
            ));
        }
    }
    let current: Vec<&Item> = snap
        .handoffs
        .iter()
        .filter(|h| h.status() == "current")
        .collect();
    let handoff = current
        .iter()
        .rev()
        .find(|h| h.scope() == DEFAULT_SCOPE)
        .or_else(|| current.last());
    let last_log = latest_log_day(vault);
    match (handoff, last_log) {
        (Some(h), Some(log)) => {
            let day: String = h
                .get("updated_at")
                .filter(|v| json_truthy(v))
                .map(text_rules::json_string)
                .unwrap_or_default()
                .chars()
                .take(10)
                .collect();
            if log > day {
                out.push(Issue::new(
                    Level::Warn,
                    "handover_stale",
                    format!("the handoff ({}, {day}) is older than the last log ({log}); it may be out of date: read the log and write a new handoff at the end of the session", h.id()),
                    vec![h.id().into()],
                ));
            }
        }
        (None, Some(_)) => out.push(Issue::new(
            Level::Info,
            "no_handover",
            "no handoff yet",
            Vec::new(),
        )),
        _ => {}
    }
    for t in snap.tasks.iter().filter(|t| t.status == "doing") {
        if t.file_mtime
            .is_some_and(|m| file_age_days(m, opts) > STALE_TASK_DAYS)
        {
            out.push(Issue::new(
                Level::Warn,
                "task_stalled",
                format!(
                    "\"{}\" has been in progress for more than {STALE_TASK_DAYS} days",
                    t.text
                ),
                Vec::new(),
            ));
        }
    }
}

/// Runs every check; issues come most severe first, in check order within a level.
pub fn check(vault: &Path, snap: &Snapshot, opts: &CheckOptions<'_>) -> Vec<Issue> {
    let mut out = Vec::new();
    let mut by_key: Vec<(String, Vec<&Item>)> = Vec::new();
    for d in snap
        .decisions
        .iter()
        .filter(|d| d.status() == "accepted" && subject_of(d).is_some())
    {
        match by_key.iter_mut().find(|(k, _)| *k == key_of(d)) {
            Some((_, list)) => list.push(d),
            None => by_key.push((key_of(d), vec![d])),
        }
    }
    for (key, list) in by_key.iter().filter(|(_, l)| l.len() > 1) {
        let listed = ids(list).join(", ");
        out.push(Issue::new(
            Level::Error,
            "conflict",
            format!(
                "{key}: {} decisions in force ({listed}); one must supersede the other",
                list.len()
            ),
            ids(list),
        ));
    }
    if let Some(shared) = opts.shared {
        shared_conflicts(snap, shared, &mut out);
    }
    if let Some(meta) = opts.meta {
        let version = meta["schema_version"].as_f64().unwrap_or(0.0);
        if meta["type"] == PROJECT
            && version >= f64::from(SCHEMA_VERSION)
            && !json_truthy(&meta["goal"])
        {
            out.push(Issue::new(
                Level::Info,
                "goal_missing",
                "the project vault has no goal and end condition (vault settings)",
                Vec::new(),
            ));
        }
    }
    decision_issues(snap, opts, &mut out);
    flagged_records(snap, &mut out);
    let proposed: Vec<&Item> = snap
        .decisions
        .iter()
        .filter(|d| d.status() == "proposed")
        .collect();
    if !proposed.is_empty() {
        out.push(Issue::new(
            Level::Info,
            "proposed",
            format!("{} proposals wait for the owner", proposed.len()),
            ids(&proposed),
        ));
    }
    reference_issues(snap, &mut out);
    redo_issues(snap, opts.shared, &mut out);
    freshness_issues(vault, snap, opts, &mut out);
    out.extend(lessons::health(snap, opts.now));
    out.sort_by_key(|i| i.level);
    out
}
