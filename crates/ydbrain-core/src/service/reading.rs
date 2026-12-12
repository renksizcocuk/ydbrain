//! Read verbs: check a subject, query, walk a lesson, the owner's inbox.

use serde_json::{Map, Value as Json, json};

use super::args::{Args, object};
use super::{Ctx, Env, state};
use crate::error::{Result, VaultError};
use crate::health::{json_truthy, latest_by_subject};
use crate::lessons;
use crate::query::{self, Filter, Item};
use crate::schema::{DEFAULT_SCOPE, NEGATIVE_VERDICTS};
use crate::shared::{self, Origin};
use crate::snapshot_cache;
use crate::subjects::{self, normalise};
use crate::text_rules;
use crate::vault;

/// Characters of body text in a record summary.
const SUMMARY_UNITS: usize = 200;
/// Shared lessons listed with a check.
const SHARED_LESSONS: usize = 3;

/// A record without its body, with a short summary of it.
fn slim(item: Option<&Item>) -> Json {
    let Some(d) = item else { return Json::Null };
    let flat = d
        .body
        .as_deref()
        .unwrap_or_default()
        .split(text_rules::is_whitespace)
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut used = 0;
    let summary: String = flat
        .chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= SUMMARY_UNITS
        })
        .collect();
    let mut map = d.fields.clone();
    map.insert("summary".into(), json!(summary));
    Json::Object(map)
}

fn subject_of(d: &Item) -> String {
    d.get("subject")
        .filter(|v| json_truthy(v))
        .map(text_rules::json_string)
        .unwrap_or_default()
}

fn verdict_text(d: &Item) -> String {
    d.get("verdict")
        .filter(|v| json_truthy(v))
        .map_or_else(|| "decided".into(), text_rules::json_string)
}

fn id_of(d: &Item) -> String {
    d.get("qid")
        .filter(|v| json_truthy(v))
        .map_or_else(|| d.id().to_string(), text_rules::json_string)
}

/// What is settled about a subject, as seen from a scope: the local verdict, verdicts in other scopes, the shared
/// verdict and which one is in force, history, facts, near-name suggestions and the lessons learned about it.
pub fn check(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let info = vault::resolve_vault(env.vaults_root, &a.text_or_empty("vault"))?;
    let st = state(&info, env.vaults_root, ctx.clock, &ctx.view())?;
    let (snap, shared) = (&st.snap, &st.shared);
    let scope = match a.text("scope") {
        Some(s) => vault::resolve_scope(&info, Some(&s), None)?.scope,
        None => info.meta.default_scope(),
    };
    let subject = subjects::resolve(&a.text_or_empty("subject"), &snap.aliases);
    if subject.is_empty() {
        return Err(VaultError::new("missing_field", "check needs a subject"));
    }
    let history: Vec<&Item> = snap
        .decisions
        .iter()
        .filter(|d| subject_of(d) == subject)
        .collect();
    let latest = latest_by_subject(&snap.decisions, Some(&scope));
    let local = latest.iter().find(|(s, _)| *s == subject).map(|(_, d)| *d);
    let other_scopes: Vec<&Item> = snap
        .decisions
        .iter()
        .filter(|d| {
            subject_of(d) == subject
                && d.status() == "accepted"
                && d.scope() != scope
                && d.scope() != DEFAULT_SCOPE
        })
        .collect();
    let shared_verdict = shared::verdict_for(shared, &subject);
    let combined = shared::combine(local, shared_verdict);
    let effective = combined.effective;
    let facts: Vec<Json> = snap
        .facts
        .iter()
        .filter(|f| f.status() == "active")
        .filter(|f| {
            let key = f
                .get("key")
                .filter(|v| json_truthy(v))
                .map(text_rules::json_string)
                .unwrap_or_default();
            normalise(&key).contains(&subject) || subject_of(f) == subject
        })
        .map(Item::to_json)
        .collect();
    let mut known: Vec<String> = Vec::new();
    let candidates = snap
        .decisions
        .iter()
        .map(subject_of)
        .chain(snap.lessons.iter().flat_map(|c| {
            c.get("subjects")
                .and_then(Json::as_array)
                .map(|l| l.iter().map(text_rules::json_string).collect::<Vec<_>>())
                .unwrap_or_default()
        }))
        .chain(shared.verdicts.iter().map(subject_of));
    for s in candidates.filter(|s| !s.is_empty()) {
        if !known.contains(&s) {
            known.push(s);
        }
    }
    let verdict_of = |s: &str| {
        latest
            .iter()
            .find(|(k, _)| k == s)
            .map(|(_, d)| *d)
            .or_else(|| shared::verdict_for(shared, s))
    };
    let near: Vec<(String, String, Option<String>)> = if effective.is_some() {
        Vec::new()
    } else {
        subjects::suggest(&subject, &known)
            .into_iter()
            .map(|s| {
                let d = verdict_of(&s);
                (
                    s,
                    d.map_or_else(|| "open".into(), verdict_text),
                    d.map(id_of),
                )
            })
            .collect()
    };
    let near_negative: Vec<&(String, String, Option<String>)> = near
        .iter()
        .filter(|n| NEGATIVE_VERDICTS.contains(&n.1.as_str()))
        .collect();
    let negative = effective.is_some_and(|e| NEGATIVE_VERDICTS.contains(&e.text("verdict")));
    let reference = effective.map(id_of).unwrap_or_default();
    let from_shared = if combined.origin == Origin::Shared {
        " (shared)"
    } else {
        ""
    };
    let advice = if combined.conflict {
        let (l, s) = (
            local.map(Item::id).unwrap_or_default(),
            shared_verdict.map(|v| v.text("qid")).unwrap_or_default(),
        );
        let (lv, sv) = (
            local.map(|x| x.text("verdict")).unwrap_or_default(),
            shared_verdict
                .map(|x| x.text("verdict"))
                .unwrap_or_default(),
        );
        format!(
            "the local verdict {l} ({lv}) conflicts with the shared {s} ({sv}); the shared one is in force until the owner records an exception"
        )
    } else if negative {
        format!(
            "do not redo: {reference} {}{from_shared}",
            effective.map(|e| e.text("verdict")).unwrap_or_default()
        )
    } else if effective.is_some() {
        format!("settled by {reference}{from_shared}")
    } else if !near_negative.is_empty() {
        let listed = near_negative
            .iter()
            .map(|n| {
                format!(
                    "{} ({}, {})",
                    n.0,
                    n.1,
                    n.2.clone().unwrap_or_else(|| "null".into())
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "probably the same subject as {listed}: do not redo it; if it really is different, ask the owner and add an alias or a decision"
        )
    } else if !other_scopes.is_empty() {
        let listed = other_scopes
            .iter()
            .map(|d| format!("{}: {}", d.text("scope"), d.id()))
            .collect::<Vec<_>>()
            .join(", ");
        format!("decided only in other scopes ({listed}); not binding here, ask the owner")
    } else if !history.is_empty() {
        "only proposals or closed decisions exist; ask the owner before acting".to_string()
    } else if near.is_empty() {
        "nothing recorded; ask the owner, then record the decision with decide".to_string()
    } else {
        format!(
            "nothing under this name; similar subjects: {}",
            near.iter()
                .map(|n| n.0.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let current = match effective {
        None => Json::Null,
        Some(e) if e.get("qid").is_some_and(json_truthy) => Json::Object(e.fields.clone()),
        Some(e) => slim(snap.record(e.id())),
    };
    let mut wanted = vec![subject.clone()];
    wanted.extend(near.iter().map(|n| n.0.clone()));
    let mut lessons_json: Vec<Json> = lessons::neighbourhood(snap, &wanted)
        .into_iter()
        .map(|p| json!({"id": p.id, "title": p.title, "contradiction": p.contradiction}))
        .collect();
    lessons_json.extend(
        shared
            .lessons
            .iter()
            .filter(|c| {
                c.get("subjects")
                    .and_then(Json::as_array)
                    .is_some_and(|l| l.contains(&json!(subject)))
            })
            .take(SHARED_LESSONS)
            .map(|c| json!({"id": c.get("qid"), "title": c.get("title"), "contradiction": false})),
    );
    let verdict = effective.map_or_else(|| "unknown".into(), verdict_text);
    Ok(object(vec![
        ("subject", json!(subject)),
        ("scope", json!(scope)),
        ("verdict", json!(verdict)),
        ("origin", json!(combined.origin.name())),
        ("conflict", json!(combined.conflict)),
        ("current", current),
        ("local", slim(local)),
        (
            "shared",
            shared_verdict.map_or(Json::Null, |v| Json::Object(v.fields.clone())),
        ),
        (
            "other_scopes",
            Json::Array(other_scopes.iter().map(|d| slim(Some(d))).collect()),
        ),
        (
            "history",
            Json::Array(history.iter().map(|d| slim(Some(d))).collect()),
        ),
        ("facts", Json::Array(facts)),
        ("do_not_redo", json!(negative || !near_negative.is_empty())),
        (
            "proposals",
            json!(
                history
                    .iter()
                    .filter(|d| d.status() == "proposed")
                    .map(|d| d.id())
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "suggestions",
            json!(near.iter().map(|n| n.0.as_str()).collect::<Vec<_>>()),
        ),
        (
            "near",
            Json::Array(
                near.iter()
                    .map(|n| json!({"subject": n.0, "verdict": n.1, "id": n.2}))
                    .collect(),
            ),
        ),
        ("advice", json!(advice)),
        ("cards", Json::Array(lessons_json)),
    ]))
}

/// Filtered search over records, tasks and notes.
pub fn query(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let info = vault::resolve_vault(env.vaults_root, &a.text_or_empty("vault"))?;
    let snap = snapshot_cache::snapshot(&info.dir)?;
    let (id, item_type, status, subject, verdict, text) = (
        a.text("id"),
        a.text("type"),
        a.text("status"),
        a.text("subject"),
        a.text("verdict"),
        a.text("text"),
    );
    let scope = a.text("scope");
    let filter = Filter {
        id: id.as_deref(),
        item_type: item_type.as_deref(),
        status: status.as_deref(),
        subject: subject.as_deref(),
        verdict: verdict.as_deref(),
        scope: scope.as_deref(),
        text: text.as_deref(),
        limit: a.number("limit"),
        budget: a.number("budget"),
        now: Some(ctx.clock.now),
    };
    Ok(query::query(&snap, &filter)?.to_json())
}

/// One lesson with its links and backlinks (one hop).
pub fn walk(env: Env<'_>, args: &Json) -> Result<Json> {
    let a = Args(args);
    let info = vault::resolve_vault(env.vaults_root, &a.text_or_empty("vault"))?;
    lessons::walk(
        &*snapshot_cache::snapshot(&info.dir)?,
        &a.text_or_empty("id"),
    )
}

/// Owner inbox: decisions agents recorded (unconfirmed) and proposals, across all vaults.
pub fn inbox(env: Env<'_>) -> Result<Json> {
    let mut out = Vec::new();
    for v in vault::list_vaults(env.vaults_root) {
        for d in query::snapshot(&v.dir)?.decisions {
            let unconfirmed = d.get("confirmed") == Some(&Json::Bool(false));
            let status = d.status();
            if status == "proposed"
                || (unconfirmed && (status == "accepted" || status == "deprecated"))
            {
                let mut map = Map::new();
                map.insert("vault".into(), json!(v.name));
                map.extend(d.fields.clone());
                map.insert(
                    "kind".into(),
                    json!(if status == "proposed" {
                        "proposal"
                    } else {
                        "unconfirmed"
                    }),
                );
                out.push(Json::Object(map));
            }
        }
    }
    Ok(Json::Array(out))
}
