//! Shared memory: a project or ongoing vault reads the shared vaults it lists (by default "Shared") by reference, never
//! by copy. Current verdicts (rules included) and active lessons cross over with qualified ids (`Shared:D-0003`).
//! Precedence is scope > vault > shared, but a local verdict overrides a shared one only when it declares the exception
//! (`exception_of: Shared:D-0003`) and the owner confirmed it; otherwise it is a conflict and the shared verdict stays
//! in force. The pushed shared slice has a fixed budget and is byte-stable for the same input.

use std::path::Path;

use serde_json::{Value as Json, json};

use crate::error::Result;
use crate::health::{json_truthy, latest_by_subject};
use crate::query::{self, Item, Snapshot};
use crate::schema::{DEFAULT_SCOPE, SHARED};
use crate::subjects::{normalise, turkish_lowercase};
use crate::text_rules;
use crate::vault::{self, VaultInfo};

/// Most rules pinned at the top of the shared slice.
const SLICE_PINNED_RULES: usize = 2;
/// Most lines of the shared slice.
const SLICE_LINES: usize = 6;
/// Character budget of the shared slice (UTF-16 code units).
const SLICE_CHARS: usize = 900;
/// Shortest subject name (UTF-16 code units) matched inside task text.
const MIN_NAME_UNITS: usize = 3;
/// Open task statuses.
const OPEN_TASK: [&str; 3] = ["todo", "doing", "waiting"];

/// What crosses over from the shared vaults.
#[derive(Debug, Clone, Default)]
pub struct Shared {
    /// Current accepted decisions with a subject, with `qid`, `vault` and `aliases` added.
    pub verdicts: Vec<Item>,
    /// Active lessons, with `qid` and `vault` added.
    pub lessons: Vec<Item>,
    /// Names of the shared vaults read.
    pub sources: Vec<String>,
}

/// Shared vaults a vault reads: never itself, never an archived one, never from a shared vault.
pub fn shared_vaults(info: &VaultInfo, root: &Path) -> Vec<VaultInfo> {
    if info.vault_type() == SHARED {
        return Vec::new();
    }
    let wanted: Vec<String> = info
        .meta
        .list("shared_vaults")
        .iter()
        .map(|n| turkish_lowercase(n))
        .collect();
    vault::list_vaults(root)
        .into_iter()
        .filter(|v| {
            v.vault_type() == SHARED
                && v.dir != info.dir
                && wanted.contains(&turkish_lowercase(&v.name))
        })
        .collect()
}

fn qualified(item: &Item, vault: &str, extra: Option<Json>) -> Item {
    let mut fields = item.fields.clone();
    fields.insert("qid".into(), json!(format!("{vault}:{}", item.id())));
    fields.insert("vault".into(), json!(vault));
    if let Some(aliases) = extra {
        fields.insert("aliases".into(), aliases);
    }
    Item { fields, body: None }
}

/// Everything that crosses over from a vault's shared vaults.
pub fn load(info: &VaultInfo, root: &Path) -> Result<Shared> {
    let mut out = Shared::default();
    for rv in shared_vaults(info, root) {
        let snap = query::snapshot(&rv.dir)?;
        out.sources.push(rv.name.clone());
        for (subject, d) in latest_by_subject(&snap.decisions, None) {
            let aliases = snap
                .aliases
                .iter()
                .find(|(k, _)| *k == subject)
                .map_or_else(Vec::new, |(_, a)| a.clone());
            out.verdicts
                .push(qualified(d, &rv.name, Some(json!(aliases))));
        }
        for c in snap.lessons.iter().filter(|c| c.status() == "active") {
            out.lessons.push(qualified(c, &rv.name, None));
        }
    }
    Ok(out)
}

fn aliases(v: &Item) -> Vec<String> {
    v.get("aliases")
        .and_then(Json::as_array)
        .map(|a| a.iter().map(text_rules::json_string).collect())
        .unwrap_or_default()
}

/// The shared verdict on a subject (by canonical name or by one of the shared vault's aliases).
pub fn verdict_for<'a>(shared: &'a Shared, subject: &str) -> Option<&'a Item> {
    let key = normalise(subject);
    shared
        .verdicts
        .iter()
        .find(|v| v.text("subject") == key || aliases(v).contains(&key))
}

/// Where the verdict in force comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The active scope's own decision.
    Scope,
    /// The vault's decision.
    Vault,
    /// The shared vault's verdict.
    Shared,
    /// No verdict.
    None,
}

impl Origin {
    /// The origin's name in reports.
    pub fn name(self) -> &'static str {
        match self {
            Self::Scope => "scope",
            Self::Vault => "vault",
            Self::Shared => "shared",
            Self::None => "none",
        }
    }
}

/// The verdict in force after combining a local current verdict with the shared one.
#[derive(Debug, Clone, PartialEq)]
pub struct Combined<'a> {
    /// The verdict in force.
    pub effective: Option<&'a Item>,
    /// Where it comes from.
    pub origin: Origin,
    /// A local verdict differs from the shared one without a confirmed exception.
    pub conflict: bool,
}

/// Combines a local current verdict with the shared one.
pub fn combine<'a>(local: Option<&'a Item>, shared: Option<&'a Item>) -> Combined<'a> {
    let local_origin = |l: &Item| {
        let scoped = l
            .get("scope")
            .filter(|v| json_truthy(v))
            .is_some_and(|s| s.as_str() != Some(DEFAULT_SCOPE));
        if scoped { Origin::Scope } else { Origin::Vault }
    };
    match (local, shared) {
        (l, None) => Combined {
            effective: l,
            origin: l.map_or(Origin::None, local_origin),
            conflict: false,
        },
        (None, Some(s)) => Combined {
            effective: Some(s),
            origin: Origin::Shared,
            conflict: false,
        },
        (Some(l), Some(s)) => {
            let same = l.get("verdict") == s.get("verdict");
            let declared = l.get("exception_of") == s.get("qid")
                && l.get("confirmed") != Some(&Json::Bool(false));
            if same || declared {
                Combined {
                    effective: Some(l),
                    origin: local_origin(l),
                    conflict: false,
                }
            } else {
                Combined {
                    effective: Some(s),
                    origin: Origin::Shared,
                    conflict: true,
                }
            }
        }
    }
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

fn add(set: &mut Vec<String>, s: String) {
    if !set.contains(&s) {
        set.push(s);
    }
}

/// Subjects a vault is about: its declared subjects, the active scope name and the subjects named in its open tasks,
/// both its own (`subjects_in`) and those of the shared vaults. First-seen order.
pub fn interest(
    info: &VaultInfo,
    snap: &Snapshot,
    scope: Option<&str>,
    subjects_in: impl Fn(&str) -> Vec<String>,
    shared: Option<&Shared>,
) -> Vec<String> {
    let mut out = Vec::new();
    for s in info.meta.list("subjects") {
        add(&mut out, normalise(&s));
    }
    if let Some(s) = scope.filter(|s| !s.is_empty() && *s != DEFAULT_SCOPE) {
        add(&mut out, normalise(s));
    }
    let text = snap
        .tasks
        .iter()
        .filter(|t| OPEN_TASK.contains(&t.status))
        .map(|t| t.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    for s in subjects_in(&text) {
        add(&mut out, s);
    }
    let words = format!("-{}-", normalise(&text));
    let named = |n: &str| units(n) >= MIN_NAME_UNITS && words.contains(&format!("-{n}-"));
    if let Some(shared) = shared {
        for v in &shared.verdicts {
            let subject = v.text("subject").to_string();
            if std::iter::once(subject.clone())
                .chain(aliases(v))
                .any(|n| !n.is_empty() && named(&n))
            {
                add(&mut out, subject);
            }
        }
        for c in &shared.lessons {
            let subjects = c
                .get("subjects")
                .and_then(Json::as_array)
                .map(|a| a.iter().map(text_rules::json_string).collect::<Vec<_>>())
                .unwrap_or_default();
            for s in subjects.into_iter().filter(|s| named(s)) {
                add(&mut out, s);
            }
        }
    }
    out
}

fn by_code_units(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn updated(item: &Item) -> String {
    item.get("updated_at")
        .map_or_else(|| "undefined".into(), text_rules::json_string)
}

fn verdict_label(item: &Item) -> String {
    let v = item.text("verdict");
    if crate::schema::VERDICTS.contains(&v) {
        v.to_string()
    } else {
        "decision".to_string()
    }
}

/// The shared slice for a vault's status: pinned rules first, then verdicts and lessons whose subjects overlap the
/// vault's interest (most overlap, then newest, then id), within the line and character budget.
pub fn slice(shared: &Shared, interest: &[String]) -> Vec<String> {
    let overlap = |subjects: Vec<String>| subjects.iter().filter(|s| interest.contains(s)).count();
    let pinned = |v: &Item| u8::from(v.get("pinned").is_some_and(json_truthy));
    let mut rules: Vec<&Item> = shared
        .verdicts
        .iter()
        .filter(|v| v.text("class") == "rule")
        .collect();
    rules.sort_by(|a, b| {
        pinned(b)
            .cmp(&pinned(a))
            .then_with(|| by_code_units(&updated(b), &updated(a)))
            .then_with(|| by_code_units(a.text("qid"), b.text("qid")))
    });
    rules.truncate(SLICE_PINNED_RULES);
    let lesson_subjects = |c: &Item| {
        c.get("subjects")
            .and_then(Json::as_array)
            .map(|a| a.iter().map(text_rules::json_string).collect())
            .unwrap_or_default()
    };
    let mut rest: Vec<(&str, &Item, usize)> = shared
        .verdicts
        .iter()
        .filter(|v| !rules.iter().any(|r| std::ptr::eq(*r, *v)))
        .map(|v| {
            (
                "verdict",
                v,
                overlap(
                    std::iter::once(v.text("subject").to_string())
                        .chain(aliases(v))
                        .collect(),
                ),
            )
        })
        .chain(
            shared
                .lessons
                .iter()
                .map(|c| ("lesson", c, overlap(lesson_subjects(c)))),
        )
        .filter(|(_, _, score)| *score > 0)
        .collect();
    rest.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| by_code_units(&updated(b.1), &updated(a.1)))
            .then_with(|| by_code_units(a.1.text("qid"), b.1.text("qid")))
    });
    let title = |i: &Item| {
        i.get("title")
            .map_or_else(|| "undefined".into(), text_rules::json_string)
    };
    let lines: Vec<String> = rules
        .iter()
        .map(|v| ("rule", *v))
        .chain(rest.iter().map(|(k, i, _)| (*k, *i)))
        .map(|(kind, item)| {
            if kind == "lesson" {
                format!("- {} {}", item.text("qid"), title(item))
            } else {
                let mark = if kind == "rule" { " [rule]" } else { "" };
                format!(
                    "- {}{mark} {}: {} · {}",
                    item.text("qid"),
                    item.text("subject"),
                    verdict_label(item),
                    title(item)
                )
            }
        })
        .collect();
    let mut out = Vec::new();
    let mut used = 0;
    for (i, line) in lines.iter().enumerate() {
        if out.len() >= SLICE_LINES || used + units(line) + 1 > SLICE_CHARS {
            out.push(format!("+{} more: see check", lines.len() - i));
            break;
        }
        out.push(line.clone());
        used += units(line) + 1;
    }
    out
}
