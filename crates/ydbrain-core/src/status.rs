//! Opening context and index: one function builds the status text an agent receives at start and the owner sees as
//! STATUS.md; the index (INDEX.md) is a projection of the decision in force per subject plus current facts. Both are
//! generated, never edited by hand, and fit a fixed budget.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use crate::health::{Issue, Level, current_by_key, json_truthy, latest_by_subject};
use crate::lessons;
use crate::query::{Item, Snapshot};
use crate::schema::{
    DEFAULT_SCOPE, DEFAULT_VAULT_TYPE, NEGATIVE_VERDICTS, SHARED_VAULT, STATUS_BUDGET_CHARS,
    VAULT_TYPES, VERDICTS,
};
use crate::text_rules::{self, DOT, WHITESPACE as WS};

/// Ready tasks listed.
const READY_TASKS: usize = 3;
/// Longest line (UTF-16 code units) before it is clipped.
const LINE_MAX: usize = 220;
/// Budget of the handoff digest.
const HANDOFF_MAX: usize = 1800;
/// Health warnings listed.
const HEALTH_LINES: usize = 6;
/// Room every section keeps for its own "… N more" line.
const OVERFLOW_RESERVE: usize = 48;
/// Most lines of the "do not redo" section.
const NEGATIVE_LINES: usize = 25;
/// Most lines of the approved section.
const POSITIVE_LINES: usize = 15;
/// Most lines of the decisions section.
const DECISION_LINES: usize = 10;
/// Most lines of the facts section.
const FACT_LINES: usize = 10;
/// Most lines of the latest verdicts and lessons of a shared vault.
const RESOURCE_LINES: usize = 12;
/// Handoff lines shown in an ongoing vault.
const AREA_HANDOFF_LINES: usize = 6;
/// Hex digits of the revision.
const REVISION_DIGITS: usize = 12;

#[expect(
    clippy::expect_used,
    reason = "the patterns are constants; the golden tests compile every one of them"
)]
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid status pattern")
}

static TITLE_LINE: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^#{WS}")));
static QUOTE_LINE: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^>{WS}")));
static HEADING: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^##+{WS}+({DOT}*)$")));
static KEY_SECTION: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i-u)^(now|next|waiting|attention|done|running|resume)\b"));

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Collapses whitespace and cuts to `n` UTF-16 code units, ending with an ellipsis when cut.
fn clip(s: &str, n: usize) -> String {
    let t = s
        .split(text_rules::is_whitespace)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if units(&t) <= n {
        return t;
    }
    let mut used = 0;
    let mut out: String = t
        .chars()
        .take_while(|c| {
            used += c.len_utf16();
            used < n
        })
        .collect();
    out.push('…');
    out
}

/// `clip(String(value || ""))` of a JSON field.
fn clip_field(v: Option<&Json>, n: usize) -> String {
    clip(
        &v.filter(|x| json_truthy(x))
            .map(text_rules::json_string)
            .unwrap_or_default(),
        n,
    )
}

fn text(v: Option<&Json>) -> String {
    v.map_or_else(|| "undefined".into(), text_rules::json_string)
}

fn by_code_units(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

struct Part {
    title: String,
    lines: Vec<String>,
}

/// The part of a handoff worth reading first: its key sections (Done, Running, Next, Resume…) if it has them, otherwise
/// the whole text; title and quote lines dropped, line structure kept, cut at a line boundary.
pub fn handoff_digest(body: &str) -> Vec<String> {
    let normalised = body.replace("\r\n", "\n");
    let mut parts: Vec<Part> = Vec::new();
    let mut in_heading = false;
    for line in normalised
        .split('\n')
        .filter(|l| !TITLE_LINE.is_match(l) && !QUOTE_LINE.is_match(l))
    {
        if let Some(caps) = HEADING.captures(line) {
            parts.push(Part {
                title: text_rules::trim(caps.get(1).map_or("", |m| m.as_str())).to_string(),
                lines: Vec::new(),
            });
            in_heading = true;
        } else if in_heading {
            if let Some(p) = parts.last_mut() {
                p.lines.push(line.to_string());
            }
        } else {
            if parts.first().is_none_or(|p| !p.title.is_empty()) {
                parts.insert(
                    0,
                    Part {
                        title: String::new(),
                        lines: Vec::new(),
                    },
                );
            }
            parts[0].lines.push(line.to_string());
        }
    }
    let key: Vec<&Part> = parts
        .iter()
        .filter(|p| KEY_SECTION.is_match(&p.title))
        .collect();
    let chosen: Vec<&Part> = if key.is_empty() {
        parts.iter().collect()
    } else {
        key
    };
    let lines = chosen.iter().flat_map(|p| {
        let title = (!p.title.is_empty()).then(|| format!("**{}**", p.title));
        title.into_iter().chain(
            p.lines
                .iter()
                .filter(|l| !text_rules::trim(l).is_empty())
                .cloned(),
        )
    });
    let mut out = Vec::new();
    let mut used = 0;
    for line in lines {
        let c = clip(&line, LINE_MAX * 2);
        if used + units(&c) + 1 > HANDOFF_MAX {
            out.push("…".to_string());
            break;
        }
        used += units(&c) + 1;
        out.push(c);
    }
    out
}

/// Revision of the settled state: changes whenever a decision's status, verdict or confirmation changes.
pub fn revision(snap: &Snapshot) -> String {
    let parts: Vec<String> = snap
        .decisions
        .iter()
        .map(|d| {
            let verdict = d
                .get("verdict")
                .filter(|v| json_truthy(v))
                .map(text_rules::json_string)
                .unwrap_or_default();
            let confirmed = u8::from(d.get("confirmed") != Some(&Json::Bool(false)));
            format!("{}:{}:{verdict}:{confirmed}", d.id(), text(d.get("status")))
        })
        .collect();
    let digest = Sha256::digest(parts.join("|").as_bytes());
    digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()[..REVISION_DIGITS]
        .to_string()
}

/// An index row: the decision in force on a subject in a scope.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Subject.
    pub subject: String,
    /// Scope.
    pub scope: String,
    /// Verdict, if the decision gives one.
    pub verdict: Option<String>,
    /// Decision id.
    pub id: String,
    /// Decision title.
    pub title: Json,
    /// Whether the owner confirmed it.
    pub confirmed: bool,
    /// When it was last written.
    pub updated_at: Json,
}

impl Row {
    /// As the window and the agents read it.
    pub fn to_json(&self) -> Json {
        json!({"subject": self.subject, "scope": self.scope, "verdict": self.verdict, "id": self.id, "title": self.title, "confirmed": self.confirmed, "updated_at": self.updated_at})
    }
}

/// Index rows. With a scope: the verdicts that bind it (its own over the vault-wide ones). Without: every current
/// verdict keyed by (subject, scope), for INDEX.md.
pub fn registry_rows(snap: &Snapshot, scope: Option<&str>) -> Vec<Row> {
    let source: Vec<&Item> = match scope {
        Some(s) => latest_by_subject(&snap.decisions, Some(s))
            .into_iter()
            .map(|(_, d)| d)
            .collect(),
        None => current_by_key(&snap.decisions)
            .into_iter()
            .map(|(_, d)| d)
            .collect(),
    };
    let mut rows: Vec<Row> = source
        .into_iter()
        .map(|d| Row {
            subject: d.text("subject").to_string(),
            scope: d.scope().to_string(),
            verdict: d
                .get("verdict")
                .filter(|v| json_truthy(v))
                .map(text_rules::json_string),
            id: d.id().to_string(),
            title: d.get("title").cloned().unwrap_or(Json::Null),
            confirmed: d.get("confirmed") != Some(&Json::Bool(false)),
            updated_at: d.get("updated_at").cloned().unwrap_or(Json::Null),
        })
        .collect();
    rows.sort_by(|a, b| {
        by_code_units(&a.subject, &b.subject).then_with(|| by_code_units(&a.scope, &b.scope))
    });
    rows
}

fn verdict_name(v: Option<&str>) -> String {
    v.filter(|x| VERDICTS.contains(x))
        .map_or_else(|| "undefined".into(), str::to_string)
}

/// A verdict of a shared vault pushed into the "do not redo" list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedNegative {
    /// Subject.
    pub subject: String,
    /// Verdict.
    pub verdict: String,
    /// Qualified id (`Shared:D-0003`).
    pub qid: String,
    /// Title.
    pub title: String,
}

/// Status options.
#[derive(Debug, Clone, Default)]
pub struct StatusOptions {
    /// Character budget (default 6,000).
    pub budget: Option<usize>,
    /// Active scope (default: the vault's default scope).
    pub scope: Option<String>,
    /// Why this scope was chosen.
    pub scope_reason: Option<String>,
    /// The shared slice lines.
    pub shared_slice: Vec<String>,
    /// Negative verdicts of the shared vaults.
    pub shared_negatives: Vec<SharedNegative>,
}

/// Counts shown at the end of the status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counts {
    /// All decisions.
    pub decisions: usize,
    /// Decisions in force that bind the scope.
    pub accepted: usize,
    /// Subjects not to redo.
    pub rejected_subjects: usize,
    /// Active facts that bind the scope.
    pub facts: usize,
    /// Ready tasks of the scope.
    pub tasks_ready: usize,
    /// Health errors.
    pub health_errors: usize,
    /// Active lessons.
    pub lessons: usize,
}

/// A built status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The status text.
    pub text: String,
    /// Revision of the settled state.
    pub revision: String,
    /// Counts.
    pub counts: Counts,
}

impl Status {
    /// As the window and the agents read it.
    pub fn to_json(&self) -> Json {
        let c = &self.counts;
        json!({"text": self.text, "revision": self.revision, "counts": {
            "decisions": c.decisions, "accepted": c.accepted, "rejected_subjects": c.rejected_subjects, "facts": c.facts,
            "tasks_ready": c.tasks_ready, "health_errors": c.health_errors, "cards": c.lessons,
        }})
    }
}

/// Lines within a character budget.
struct Writer {
    budget: usize,
    used: usize,
    out: Vec<String>,
}

impl Writer {
    fn push(&mut self, line: &str, reserve: usize) -> bool {
        if self.used + units(line) + 1 + reserve > self.budget {
            return false;
        }
        self.out.push(line.to_string());
        self.used += units(line) + 1;
        true
    }

    /// A section of at most `max_lines` lines that always keeps room for its own "… N more" line.
    fn section(
        &mut self,
        title: &str,
        lines: &[String],
        empty: Option<&str>,
        max_lines: Option<usize>,
    ) {
        if lines.is_empty() && empty.is_none() {
            return;
        }
        if !self.push(&format!("\n## {title}"), OVERFLOW_RESERVE) {
            return;
        }
        if lines.is_empty() {
            self.push(empty.unwrap_or_default(), 0);
            return;
        }
        let cap = lines.len().min(max_lines.unwrap_or(lines.len()));
        for (i, line) in lines.iter().take(cap).enumerate() {
            if !self.push(line, OVERFLOW_RESERVE) {
                self.push(&format!("… {} more (see query)", lines.len() - i), 0);
                return;
            }
        }
        if cap < lines.len() {
            self.push(&format!("… {} more (see query)", lines.len() - cap), 0);
        }
    }
}

fn newest_first(a: &Json, a_id: &str, b: &Json, b_id: &str) -> std::cmp::Ordering {
    let stamp = |v: &Json| {
        if json_truthy(v) {
            text_rules::json_string(v)
        } else {
            String::new()
        }
    };
    by_code_units(&stamp(b), &stamp(a)).then_with(|| by_code_units(b_id, a_id))
}

fn sort_rows_newest(rows: &mut [&Row]) {
    rows.sort_by(|a, b| newest_first(&a.updated_at, &a.id, &b.updated_at, &b.id));
}

fn unconfirmed(d: &Item) -> &'static str {
    if d.get("confirmed") == Some(&Json::Bool(false)) {
        " (awaiting confirmation)"
    } else {
        ""
    }
}

fn row_line(r: &Row) -> String {
    let scope = if r.scope == DEFAULT_SCOPE {
        String::new()
    } else {
        format!(" [{}]", r.scope)
    };
    let pending = if r.confirmed {
        ""
    } else {
        " (awaiting confirmation)"
    };
    format!(
        "- {}{scope}: {} · {} · {}{pending}",
        r.subject,
        verdict_name(r.verdict.as_deref()),
        r.id,
        clip_field(Some(&r.title), LINE_MAX)
    )
}

/// Everything the sections are built from.
struct Parts<'a> {
    snap: &'a Snapshot,
    meta: &'a Json,
    scope: String,
    local_negative: Vec<&'a Row>,
    shared_negative: Vec<&'a SharedNegative>,
    positive: Vec<&'a Row>,
    accepted: Vec<&'a Item>,
    handoff: Option<&'a Item>,
    doing: Vec<&'a crate::board::Task>,
    ready: Vec<&'a crate::board::Task>,
    waiting: usize,
    proposed: Vec<&'a Item>,
    facts: Vec<&'a Item>,
    health: &'a [Issue],
    shared_slice: &'a [String],
}

impl Parts<'_> {
    fn handoff(&self, w: &mut Writer, max: Option<usize>) {
        let lines: Vec<String> = self
            .handoff
            .map(|h| {
                let when: String = text(h.get("updated_at"))
                    .replacen('T', " ", 1)
                    .encode_utf16()
                    .take(16)
                    .collect::<Vec<u16>>()
                    .iter()
                    .map(|u| char::from_u32(u32::from(*u)).unwrap_or('?'))
                    .collect();
                let head = format!(
                    "{} · {} · {when} · {}",
                    h.id(),
                    text(h.get("title")),
                    text(h.get("recorded_by"))
                );
                let digest = handoff_digest(h.body.as_deref().unwrap_or_default());
                std::iter::once(head)
                    .chain(digest.into_iter().take(max.unwrap_or(usize::MAX)))
                    .collect()
            })
            .unwrap_or_default();
        w.section("Last handoff", &lines, Some("No handoff yet."), None);
    }

    fn tasks(&self, w: &mut Writer, title: &str) {
        let mut lines: Vec<String> = self
            .doing
            .iter()
            .map(|t| format!("- [doing] {}", clip(&t.text, LINE_MAX)))
            .collect();
        lines.extend(
            self.ready
                .iter()
                .map(|t| format!("- {}", clip(&t.text, LINE_MAX))),
        );
        if self.waiting > 0 {
            lines.push(format!("- Waiting for the owner: {} tasks", self.waiting));
        }
        w.section(title, &lines, Some("No ready tasks on the board."), None);
    }

    fn negative(&self, w: &mut Writer) {
        let mut rows = self.local_negative.clone();
        sort_rows_newest(&mut rows);
        let mut lines: Vec<String> = rows.iter().map(|r| row_line(r)).collect();
        lines.extend(self.shared_negative.iter().map(|v| {
            format!(
                "- {}: {} · {} [{SHARED_VAULT}] · {}",
                v.subject,
                verdict_name(Some(&v.verdict)),
                v.qid,
                clip(&v.title, LINE_MAX)
            )
        }));
        w.section(
            "DO NOT REDO (rejected / retired)",
            &lines,
            None,
            Some(NEGATIVE_LINES),
        );
    }

    fn positive(&self, w: &mut Writer) {
        let mut rows = self.positive.clone();
        sort_rows_newest(&mut rows);
        let lines: Vec<String> = rows.iter().map(|r| row_line(r)).collect();
        w.section("Approved / chosen", &lines, None, Some(POSITIVE_LINES));
    }

    fn decisions(&self, w: &mut Writer, title: &str) {
        let lines: Vec<String> = self
            .accepted
            .iter()
            .map(|d| {
                let pin = if d.get("pinned") == Some(&Json::Bool(true)) {
                    " 📌"
                } else {
                    ""
                };
                format!(
                    "- {}{pin} {}{}",
                    d.id(),
                    clip_field(d.get("title"), LINE_MAX),
                    unconfirmed(d)
                )
            })
            .collect();
        w.section(
            title,
            &lines,
            Some("No decisions yet."),
            Some(DECISION_LINES),
        );
    }

    fn facts(&self, w: &mut Writer) {
        let lines: Vec<String> = self
            .facts
            .iter()
            .map(|f| {
                format!(
                    "- {} = {} · {}",
                    text(f.get("key")),
                    clip_field(f.get("value"), LINE_MAX),
                    f.id()
                )
            })
            .collect();
        w.section("Facts", &lines, None, Some(FACT_LINES));
    }

    fn lessons(&self, w: &mut Writer) {
        let work: Vec<&str> = self
            .doing
            .iter()
            .chain(&self.ready)
            .map(|t| t.text.as_str())
            .collect();
        let tail = self
            .handoff
            .map(|h| {
                format!(
                    "{} {}",
                    text(h.get("title")),
                    h.body.as_deref().unwrap_or_default()
                )
            })
            .unwrap_or_default();
        let joined = work.join(" ");
        let work_text = format!("{joined} {tail}");
        let subjects = lessons::subjects_in(&work_text, self.snap);
        let lines: Vec<String> = lessons::neighbourhood(self.snap, &subjects)
            .into_iter()
            .map(|p| format!("- {}", p.line))
            .collect();
        w.section("Related lessons (open with walk)", &lines, None, None);
    }

    fn shared(&self, w: &mut Writer) {
        w.section(
            &format!("{SHARED_VAULT} (shared vault; details with check)"),
            self.shared_slice,
            None,
            None,
        );
    }

    fn scopes(&self, w: &mut Writer) {
        let Some(scopes) = self.meta["scopes"].as_array().filter(|s| !s.is_empty()) else {
            return;
        };
        let all = std::iter::once(json!({"name": DEFAULT_SCOPE, "state": "open"}))
            .chain(scopes.iter().cloned());
        let lines: Vec<String> = all
            .map(|sc| {
                let name = text(sc.get("name"));
                let open = self
                    .snap
                    .tasks
                    .iter()
                    .filter(|t| t.scope == name && crate::board::OPEN.contains(&t.status))
                    .count();
                let mark = if name == self.scope { "● " } else { "" };
                let closed = if sc["state"] == "closed" {
                    " (closed)"
                } else {
                    ""
                };
                format!("- {mark}{name}{closed}: {open} open tasks")
            })
            .collect();
        w.section("Scopes", &lines, None, None);
    }

    fn proposals(&self, w: &mut Writer) {
        if self.proposed.is_empty() {
            return;
        }
        let ids = self
            .proposed
            .iter()
            .map(|d| d.id())
            .collect::<Vec<_>>()
            .join(", ");
        w.section(
            "Proposals",
            &[format!(
                "{} proposals wait for the owner ({ids}); they are not decisions.",
                self.proposed.len()
            )],
            None,
            None,
        );
    }

    fn warnings(&self, w: &mut Writer) {
        let lines: Vec<String> = self
            .health
            .iter()
            .filter(|x| x.level != Level::Info)
            .take(HEALTH_LINES)
            .map(|x| {
                format!(
                    "- [{}] {}",
                    if x.level == Level::Error {
                        "ERROR"
                    } else {
                        "warning"
                    },
                    clip(&x.message, LINE_MAX)
                )
            })
            .collect();
        w.section("Warnings", &lines, None, None);
    }

    fn shared_vault_sections(&self, w: &mut Writer) {
        let mut accepted = self.accepted.clone();
        accepted.sort_by(|a, b| {
            newest_first(
                a.get("updated_at").unwrap_or(&Json::Null),
                a.id(),
                b.get("updated_at").unwrap_or(&Json::Null),
                b.id(),
            )
        });
        let lines: Vec<String> = accepted
            .iter()
            .map(|d| {
                let rule = if d.text("class") == "rule" {
                    " [rule]"
                } else {
                    ""
                };
                let subject = d
                    .get("subject")
                    .filter(|v| json_truthy(v))
                    .map(|s| format!("{}: ", text_rules::json_string(s)))
                    .unwrap_or_default();
                let verdict = d
                    .get("verdict")
                    .and_then(Json::as_str)
                    .filter(|v| VERDICTS.contains(v))
                    .unwrap_or("decision");
                format!(
                    "- {}{rule} {subject}{verdict} · {}{}",
                    d.id(),
                    clip_field(d.get("title"), LINE_MAX),
                    unconfirmed(d)
                )
            })
            .collect();
        w.section(
            "Latest verdicts",
            &lines,
            Some("No verdicts yet."),
            Some(RESOURCE_LINES),
        );
        let mut active: Vec<&Item> = self
            .snap
            .lessons
            .iter()
            .filter(|c| c.status() == "active")
            .collect();
        active.sort_by(|a, b| {
            by_code_units(
                &text(b.get("last_confirmed")),
                &text(a.get("last_confirmed")),
            )
        });
        let lines: Vec<String> = active
            .iter()
            .map(|c| format!("- {} {}", c.id(), clip_field(c.get("title"), LINE_MAX)))
            .collect();
        w.section("Latest lessons", &lines, None, Some(RESOURCE_LINES));
    }
}

fn header(w: &mut Writer, meta: &Json, vault_type: &str, scope: &str, opts: &StatusOptions) {
    w.push(&format!("# {} · Status", text(meta.get("name"))), 0);
    w.push(
        "> Generated by the program; do not edit. Read this summary before starting work.",
        0,
    );
    let type_name = if VAULT_TYPES.contains(&vault_type) {
        vault_type
    } else {
        "undefined"
    };
    let goal = if json_truthy(&meta["goal"]) {
        format!(" · Goal: {}", clip_field(meta.get("goal"), LINE_MAX))
    } else {
        String::new()
    };
    let done = if json_truthy(&meta["end_condition"]) {
        format!(
            " · Done when: {}",
            clip_field(meta.get("end_condition"), LINE_MAX)
        )
    } else {
        String::new()
    };
    w.push(&format!("Type: {type_name}{goal}{done}"), 0);
    let has_scopes = meta["scopes"].as_array().is_some_and(|s| !s.is_empty());
    if has_scopes || scope != DEFAULT_SCOPE {
        let reason = opts
            .scope_reason
            .as_deref()
            .filter(|r| !r.is_empty())
            .map(|r| format!(" ({r})"))
            .unwrap_or_default();
        w.push(&format!("Scope: {scope}{reason}"), 0);
    }
    if json_truthy(&meta["description"]) {
        w.push(&clip_field(meta.get("description"), LINE_MAX * 2), 0);
    }
}

/// Builds the opening context in a fixed order within a character budget; sections that do not fit are cut to a count.
/// The order follows the vault type: a project leads with its handoff and next tasks, an ongoing vault with its rules
/// and facts, a shared vault with its newest verdicts and lessons; an archived one shows only its settled history.
pub fn build_status(
    snap: &Snapshot,
    health: &[Issue],
    meta: &Json,
    opts: &StatusOptions,
) -> Status {
    let budget = opts
        .budget
        .filter(|b| *b > 0)
        .unwrap_or(STATUS_BUDGET_CHARS);
    let scope = opts
        .scope
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            meta["default_scope"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| DEFAULT_SCOPE.to_string());
    let vault_type = meta["type"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_VAULT_TYPE)
        .to_string();
    let binds = |x: &Item| x.scope() == scope || x.scope() == DEFAULT_SCOPE;
    let rows = registry_rows(snap, Some(&scope));
    let local_negative: Vec<&Row> = rows
        .iter()
        .filter(|r| {
            r.verdict
                .as_deref()
                .is_some_and(|v| NEGATIVE_VERDICTS.contains(&v))
        })
        .collect();
    let shared_negative: Vec<&SharedNegative> = opts
        .shared_negatives
        .iter()
        .filter(|v| !rows.iter().any(|r| r.subject == v.subject))
        .collect();
    let positive: Vec<&Row> = rows
        .iter()
        .filter(|r| matches!(r.verdict.as_deref(), Some("approved" | "chosen")))
        .collect();
    let mut accepted: Vec<&Item> = snap
        .decisions
        .iter()
        .filter(|d| d.status() == "accepted" && binds(d))
        .collect();
    let pinned = |d: &Item| u8::from(d.get("pinned") == Some(&Json::Bool(true)));
    accepted.sort_by(|a, b| {
        pinned(b)
            .cmp(&pinned(a))
            .then_with(|| by_code_units(&text(b.get("updated_at")), &text(a.get("updated_at"))))
    });
    let current: Vec<&Item> = snap
        .handoffs
        .iter()
        .filter(|h| h.status() == "current")
        .collect();
    let handoff = current
        .iter()
        .rev()
        .find(|h| h.scope() == scope)
        .or_else(|| current.iter().rev().find(|h| h.scope() == DEFAULT_SCOPE))
        .copied();
    let tasks: Vec<&crate::board::Task> = snap.tasks.iter().filter(|t| t.scope == scope).collect();
    let facts: Vec<&Item> = snap
        .facts
        .iter()
        .filter(|f| f.status() == "active" && binds(f))
        .collect();
    let parts = Parts {
        snap,
        meta,
        scope: scope.clone(),
        local_negative,
        shared_negative,
        positive,
        handoff,
        doing: tasks
            .iter()
            .copied()
            .filter(|t| t.status == "doing")
            .collect(),
        ready: tasks
            .iter()
            .copied()
            .filter(|t| t.ready)
            .take(READY_TASKS)
            .collect(),
        waiting: tasks.iter().filter(|t| t.status == "waiting").count(),
        proposed: snap
            .decisions
            .iter()
            .filter(|d| d.status() == "proposed")
            .collect(),
        facts,
        accepted,
        health,
        shared_slice: &opts.shared_slice,
    };
    let mut w = Writer {
        budget,
        used: 0,
        out: Vec::new(),
    };
    header(&mut w, meta, &vault_type, &scope, opts);
    match vault_type.as_str() {
        "archived" => {
            let a = &meta["archived"];
            let at: String = a
                .get("at")
                .filter(|v| json_truthy(v))
                .map(text_rules::json_string)
                .unwrap_or_default()
                .chars()
                .take(10)
                .collect();
            let reason = if a.get("reason").is_some_and(json_truthy) {
                format!(", {}", clip_field(a.get("reason"), LINE_MAX))
            } else {
                String::new()
            };
            w.push(&format!("\n**ARCHIVED** ({at}{reason}): read-only; its decisions are history and bind nothing."), 0);
            parts.negative(&mut w);
            parts.decisions(&mut w, "Decisions (history)");
        }
        "shared" => {
            parts.shared_vault_sections(&mut w);
            parts.proposals(&mut w);
            parts.warnings(&mut w);
        }
        "ongoing" => {
            parts.negative(&mut w);
            parts.positive(&mut w);
            parts.decisions(&mut w, "Rules and decisions in force");
            parts.facts(&mut w);
            parts.tasks(&mut w, "Open tasks");
            parts.handoff(&mut w, Some(AREA_HANDOFF_LINES));
            parts.lessons(&mut w);
            parts.shared(&mut w);
            parts.scopes(&mut w);
            parts.proposals(&mut w);
            parts.warnings(&mut w);
        }
        _ => {
            parts.handoff(&mut w, None);
            parts.tasks(&mut w, "Next tasks");
            parts.negative(&mut w);
            parts.positive(&mut w);
            parts.decisions(&mut w, "Decisions in force");
            parts.lessons(&mut w);
            parts.shared(&mut w);
            parts.scopes(&mut w);
            parts.proposals(&mut w);
            parts.warnings(&mut w);
        }
    }
    let counts = Counts {
        decisions: snap.decisions.len(),
        accepted: parts.accepted.len(),
        rejected_subjects: parts.local_negative.len() + parts.shared_negative.len(),
        facts: parts.facts.len(),
        tasks_ready: tasks.iter().filter(|t| t.ready).count(),
        health_errors: health.iter().filter(|x| x.level == Level::Error).count(),
        lessons: snap
            .lessons
            .iter()
            .filter(|c| c.status() == "active")
            .count(),
    };
    w.push(
        &format!(
            "\n_{} decisions in force · {} facts · {} lessons · {} ready tasks · details: query / check / walk_",
            counts.accepted, counts.facts, counts.lessons, counts.tasks_ready
        ),
        0,
    );
    Status {
        text: format!("{}\n", w.out.join("\n")),
        revision: revision(snap),
        counts,
    }
}

/// INDEX.md: the index table, current facts and the lesson register.
pub fn render_registry(snap: &Snapshot, meta: &Json) -> String {
    let rows = registry_rows(snap, None);
    let mut lines = vec![
        format!("# {} · Index", text(meta.get("name"))),
        "> Generated by the program; do not edit. The decision in force for every subject, and current facts.".to_string(),
        String::new(),
        "## Subjects".to_string(),
        String::new(),
    ];
    if rows.is_empty() {
        lines.push("No subject decisions yet.".into());
    } else {
        lines.push("| Subject | Scope | Verdict | Decision | Title | Confirmed |".into());
        lines.push("|---|---|---|---|---|---|".into());
        for r in &rows {
            let verdict = r
                .verdict
                .as_deref()
                .filter(|v| VERDICTS.contains(v))
                .unwrap_or("—");
            let confirmed = if r.confirmed { "✓" } else { "waiting" };
            lines.push(format!(
                "| {} | {} | {verdict} | {} | {} | {confirmed} |",
                r.subject,
                r.scope,
                r.id,
                text_rules::json_string(&r.title).replace('|', "/")
            ));
        }
    }
    let facts: Vec<&Item> = snap
        .facts
        .iter()
        .filter(|f| f.status() == "active")
        .collect();
    lines.extend([String::new(), "## Facts".into(), String::new()]);
    if facts.is_empty() {
        lines.push("No facts yet.".into());
    } else {
        lines.push("| Key | Value | Record | Verified |".into());
        lines.push("|---|---|---|---|".into());
        for f in facts {
            let verified: String = f
                .get("verified_at")
                .filter(|v| json_truthy(v))
                .map(text_rules::json_string)
                .unwrap_or_default()
                .chars()
                .take(10)
                .collect();
            lines.push(format!(
                "| {} | {} | {} | {verified} |",
                text(f.get("key")),
                text(f.get("value")).replace('|', "/"),
                f.id()
            ));
        }
    }
    let register = lessons::register(&snap.lessons);
    lines.extend([
        String::new(),
        "## Lesson register (entry lessons)".into(),
        String::new(),
    ]);
    if register.is_empty() {
        lines.push("No lessons yet.".into());
    } else {
        for (s, entries) in register {
            let listed = entries
                .iter()
                .map(|e| format!("{} {}", e.id, text_rules::json_string(&e.title)))
                .collect::<Vec<_>>()
                .join(" · ");
            lines.push(format!("- **{s}**: {listed}"));
        }
    }
    format!("{}\n", lines.join("\n"))
}
