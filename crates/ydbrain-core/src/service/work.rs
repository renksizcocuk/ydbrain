//! Work verbs: lessons, tasks, log lines, handoffs, health repair and aliases.

use std::fs;

use serde_json::{Value as Json, json};

use super::args::{Args, fields, lesson_input, object};
use super::{Change, Ctx, Env, state, write};
use crate::board::{self, TaskRef};
use crate::error::{Result, VaultError};
use crate::frontmatter::{FrontMatter, Value};
use crate::health::Issue;
use crate::lessons::{self, LessonInput, Written};
use crate::query::{self, Snapshot};
use crate::records::{self, atomic_write};
use crate::schema::{
    DECISION, DEFAULT_SCOPE, LOGS_FOLDER, NEW_LESSONS_PER_HANDOFF, NEW_LESSONS_PER_SESSION,
};
use crate::sessions;
use crate::subjects;
use crate::text_rules;
use crate::vault::{self, VaultInfo};

fn written_json(w: &Written) -> Json {
    match w {
        Written::Created(id) => json!({"created": id}),
        Written::Merged(id) => json!({"merged": id}),
    }
}

/// Refuses a lesson write when its occasion does not hold (owner writes are not gated).
fn occasion_gate(input: &LessonInput, snap: &Snapshot, ctx: &Ctx<'_>) -> Result<()> {
    if ctx.is_owner() {
        return Ok(());
    }
    match input.occasion.as_deref() {
        Some("test") => {
            let tested = input.sources.iter().any(|s| {
                s.strip_prefix("test:")
                    .is_some_and(|rest| rest.chars().any(|c| !text_rules::is_whitespace(c)))
            });
            if tested {
                Ok(())
            } else {
                Err(VaultError::with_hint(
                    "no_occasion",
                    "a test card needs the test as a source",
                    "add \"test: <command> rc=<exit code>\"",
                ))
            }
        }
        Some("decision") => {
            let today = ctx.clock.now.date();
            let fresh = input.sources.iter().any(|s| {
                snap.record(s).is_some_and(|d| {
                    d.text("type") == DECISION.name
                        && d.get("updated_at")
                            .map(text_rules::json_string)
                            .unwrap_or_default()
                            .starts_with(&today)
                })
            });
            if fresh {
                Ok(())
            } else {
                Err(VaultError::new(
                    "no_occasion",
                    "a decision card needs, as a source, a decision recorded or changed today",
                ))
            }
        }
        Some("handoff") => Ok(()),
        _ => Err(VaultError::with_hint(
            "no_occasion",
            "an agent writes cards only after a recorded test or check (occasion test), when a decision changes (occasion decision) or in the handover (handover cards)",
            "there is no free-standing card write",
        )),
    }
}

/// Texts a lesson body must not copy: the bodies of its record sources and today's log.
fn paste_sources(
    info: &VaultInfo,
    snap: &Snapshot,
    input: &LessonInput,
    ctx: &Ctx<'_>,
) -> Vec<String> {
    let mut texts: Vec<String> = input
        .sources
        .iter()
        .filter_map(|s| snap.record(s).and_then(|r| r.body.clone()))
        .filter(|b| !b.is_empty())
        .collect();
    if let Ok(log) = fs::read_to_string(
        info.dir
            .join(LOGS_FOLDER)
            .join(format!("{}.md", ctx.clock.now.date())),
    ) {
        texts.push(log);
    }
    texts
}

/// Refuses when the session would pass its new-lesson limit.
fn lesson_rate(env: Env<'_>, ctx: &Ctx<'_>, adding: usize, limit: Option<usize>) -> Result<()> {
    if ctx.is_owner() || adding == 0 {
        return Ok(());
    }
    #[expect(clippy::cast_precision_loss, reason = "lesson counts are small")]
    let total = sessions::lessons_written(env.data_root, ctx.token) + adding as f64;
    if total > NEW_LESSONS_PER_SESSION {
        return Err(VaultError::with_hint(
            "card_limit",
            format!("at most {NEW_LESSONS_PER_SESSION} new cards per session"),
            "confirm existing cards instead (card_confirm) or keep only what matters",
        ));
    }
    if limit.is_some_and(|l| adding > l) {
        return Err(VaultError::new(
            "card_limit",
            format!(
                "at most {} new cards in one handover",
                limit.unwrap_or_default()
            ),
        ));
    }
    Ok(())
}

/// Writes one lesson (occasion test or decision; the owner any time). A near-duplicate must be merged, linked or kept.
pub fn lesson(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let opts = ctx.opts()?;
    let mut input = lesson_input(a);
    if input.occasion.as_deref() == Some("handoff") && !ctx.is_owner() {
        return Err(VaultError::new(
            "no_occasion",
            "handoff lessons go with the handoff verb (lessons: [...])",
        ));
    }
    write(env, &a.text_or_empty("vault"), ctx, None, |info, st, _| {
        lessons::validate(&input, &st.snap, &[])?;
        occasion_gate(&input, &st.snap, ctx)?;
        if input.merge.is_none() {
            lesson_rate(env, ctx, 1, None)?;
        }
        let paste = paste_sources(info, &st.snap, &input, ctx);
        if input.occasion.is_none() && ctx.is_owner() {
            input.occasion = Some("owner".into());
        }
        let r = lessons::write(&info.dir, &input, &st.snap, &paste, &opts)?;
        let log = match &r {
            Written::Created(id) => {
                sessions::add_lessons_written(env.data_root, ctx.token, 1)?;
                format!("{id} lesson: {}", input.title)
            }
            Written::Merged(id) => format!("{id} confirmed (instead of a new lesson)"),
        };
        Ok(Change::logged(written_json(&r), log))
    })
}

/// A known lesson met again: adds sources and confirms it instead of a new lesson (no limit).
pub fn lesson_confirm(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let (id, sources) = (a.text_or_empty("id"), a.list("sources"));
    write(env, &a.text_or_empty("vault"), ctx, None, |info, _, _| {
        lessons::confirm(&info.dir, &id, &sources, &ctx.opts()?)?;
        Ok(Change::logged(
            json!({"id": id, "confirmed": true}),
            format!("{id} confirmed"),
        ))
    })
}

/// Retracts a lesson with a reason.
pub fn lesson_retract(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let (id, reason) = (a.text_or_empty("id"), a.text_or_empty("reason"));
    write(env, &a.text_or_empty("vault"), ctx, None, |info, _, _| {
        lessons::retract(&info.dir, &id, &reason, &ctx.opts()?)?;
        Ok(Change::logged(
            json!({"id": id, "status": "retracted"}),
            format!("{id} retracted: {reason}"),
        ))
    })
}

fn task_result(task: &str, line: String) -> Json {
    json!({"task": task, "line": line})
}

/// Board tasks of the session scope: add, claim (doing), status, done, drop (with a reason). A closed scope takes no
/// new work.
pub fn task(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let action = a.text_or_empty("action");
    let text = a.text("text");
    write(
        env,
        &a.text_or_empty("vault"),
        ctx,
        a.text("scope").as_deref(),
        |info, st, scope| {
            let reference = TaskRef {
                line: a.line("line"),
                text: text.as_deref(),
            };
            let closed = info.scopes().iter().any(|s| s.name == scope && s.closed);
            if closed && (action == "add" || action == "claim") {
                return Err(VaultError::with_hint(
                    "scope_closed",
                    format!("scope {scope} is closed"),
                    "reopen it in the app or work in another scope",
                ));
            }
            let (dir, now, data) = (&info.dir, ctx.clock.now, env.data_root);
            let scope_arg = Some(scope);
            match action.as_str() {
                "add" => {
                    let wanted = text.clone().unwrap_or_default();
                    board::add(
                        dir,
                        data,
                        &wanted,
                        a.text("group").as_deref(),
                        scope_arg,
                        now,
                    )?;
                    Ok(Change::logged(
                        json!({"added": text, "scope": scope}),
                        format!("task added: {wanted}"),
                    ))
                }
                "claim" => {
                    let found = board::find(dir, &reference, scope_arg)?;
                    let subjects = lessons::subjects_in(&found.text, &st.snap);
                    let pushed: Vec<Json> =
                    lessons::neighbourhood(&st.snap, &subjects).into_iter().map(|p| json!({"id": p.id, "title": p.title, "contradiction": p.contradiction})).collect();
                    let line = board::set_status(dir, data, &reference, "doing", scope_arg, now)?;
                    let result = object(vec![
                        ("task", json!(found.text)),
                        ("line", json!(line)),
                        ("cards", Json::Array(pushed)),
                        ("scope", json!(scope)),
                    ]);
                    Ok(Change::logged(
                        result,
                        format!("task claimed: {}", found.text),
                    ))
                }
                "done" => {
                    let found = board::find(dir, &reference, scope_arg)?;
                    let line = board::set_status(dir, data, &reference, "done", scope_arg, now)?;
                    Ok(Change::logged(
                        task_result(&found.text, line),
                        format!("task done: {}", found.text),
                    ))
                }
                "status" => {
                    let found = board::find(dir, &reference, scope_arg)?;
                    let line = board::set_status(
                        dir,
                        data,
                        &reference,
                        &a.text_or_empty("status"),
                        scope_arg,
                        now,
                    )?;
                    Ok(Change::silent(task_result(&found.text, line)))
                }
                "drop" => {
                    let reason = a.text_or_empty("reason");
                    let found = board::find(dir, &reference, scope_arg);
                    let line = board::drop(dir, data, &reference, &reason, scope_arg, now)?;
                    let named = text
                        .clone()
                        .or_else(|| a.get("line").map(text_rules::json_string))
                        .unwrap_or_else(|| "undefined".into());
                    Ok(Change::logged(
                        task_result(&found?.text, line),
                        format!("task dropped: {named} ({reason})"),
                    ))
                }
                other => Err(VaultError::with_hint(
                    "bad_action",
                    format!("unknown task action: {other}"),
                    "add, claim, status, done, drop",
                )),
            }
        },
    )
}

/// Appends a log line.
pub fn log(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let text = a.text_or_empty("text");
    if text_rules::trim(&text).is_empty() {
        return Err(VaultError::new("missing_field", "log needs text"));
    }
    write(
        env,
        &a.text_or_empty("vault"),
        ctx,
        a.text("scope").as_deref(),
        |_, _, _| Ok(Change::logged(json!({"logged": true}), text.clone())),
    )
}

/// Session end: the new handoff becomes the current one of its scope; `cards` promotes what was learned (at most three
/// new lessons). Every lesson is checked before anything is written.
pub fn handoff(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let opts = ctx.opts()?;
    let cards: Vec<LessonInput> = match a.get("lessons") {
        Some(Json::Array(items)) => items
            .iter()
            .map(|c| LessonInput {
                occasion: Some("handoff".into()),
                ..lesson_input(Args(c))
            })
            .collect(),
        Some(c) if c.is_object() => vec![LessonInput {
            occasion: Some("handoff".into()),
            ..lesson_input(Args(c))
        }],
        _ => Vec::new(),
    };
    write(
        env,
        &a.text_or_empty("vault"),
        ctx,
        a.text("scope").as_deref(),
        |info, st, scope| {
            let paste = |c: &LessonInput| paste_sources(info, &st.snap, c, ctx);
            for c in &cards {
                let v = lessons::validate(c, &st.snap, &paste(c))?;
                let json = v.to_json();
                let subjects: Vec<String> = json["subjects"]
                    .as_array()
                    .map(|l| l.iter().map(text_rules::json_string).collect())
                    .unwrap_or_default();
                lessons::require_resolved(
                    &lessons::duplicates(
                        &st.snap,
                        json["title"].as_str().unwrap_or_default(),
                        &subjects,
                    ),
                    c,
                )?;
            }
            lesson_rate(
                env,
                ctx,
                cards.iter().filter(|c| c.merge.is_none()).count(),
                Some(NEW_LESSONS_PER_HANDOFF),
            )?;
            let mut written = Vec::new();
            for c in &cards {
                written.push(lessons::write(
                    &info.dir,
                    c,
                    &query::snapshot(&info.dir)?,
                    &paste(c),
                    &opts,
                )?);
            }
            sessions::add_lessons_written(
                env.data_root,
                ctx.token,
                written
                    .iter()
                    .filter(|w| matches!(w, Written::Created(_)))
                    .count(),
            )?;
            let title = a.text("title").unwrap_or_else(|| "Handoff".into());
            let pairs = vec![
                ("title", Some(Value::Text(title))),
                ("done", a.get("done").map(super::args::value_of)),
                ("running", a.get("running").map(super::args::value_of)),
                ("next", a.get("next").map(super::args::value_of)),
                ("resume", a.get("resume").map(super::args::value_of)),
                (
                    "scope",
                    (scope != DEFAULT_SCOPE).then(|| Value::Text(scope.to_string())),
                ),
            ];
            let mut parts: Vec<String> = Vec::new();
            parts.extend(a.text("body"));
            for (key, label) in [
                ("done", "Done"),
                ("running", "Running"),
                ("next", "Next"),
                ("resume", "Resume"),
            ] {
                if let Some(t) = a.text(key) {
                    parts.push(format!("**{label}:** {t}"));
                }
            }
            if !written.is_empty() {
                let listed = written
                    .iter()
                    .map(|w| match w {
                        Written::Created(id) => id.clone(),
                        Written::Merged(id) => format!("{id} (confirmed)"),
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                parts.push(format!("**Lessons:** {listed}"));
            }
            let outcome =
                records::write_handoff(&info.dir, &fields(&pairs), &parts.join("\n\n"), &opts)?;
            let unchanged = matches!(outcome, records::HandoffWrite::Unchanged(_));
            let r = outcome.record();
            let ids = written
                .iter()
                .map(|w| match w {
                    Written::Created(id) | Written::Merged(id) => id.as_str(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            let extra = if written.is_empty() {
                String::new()
            } else {
                format!(" (lessons: {ids})")
            };
            let mut result = json!({"id": r.id, "scope": scope, "cards": written.iter().map(written_json).collect::<Vec<_>>()});
            if unchanged {
                // said only when nothing was written, so the usual reply keeps its shape
                result["unchanged"] = Json::Bool(true);
            }
            let what = if unchanged {
                "handoff unchanged (already the current one)"
            } else {
                "handoff written"
            };
            Ok(Change::logged(result, format!("{} {what}{extra}", r.id)))
        },
    )
}

/// Health report; `repair` fixes half-finished supersessions (safe, no judgement involved).
pub fn health(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let name = a.text_or_empty("vault");
    let info = vault::resolve_vault(env.vaults_root, &name)?;
    if !a.flag("repair") {
        let st = state(&info, env.vaults_root, ctx.clock, &ctx.view())?;
        return Ok(
            json!({"vault": info.name, "issues": st.health.iter().map(Issue::to_json).collect::<Vec<_>>()}),
        );
    }
    write(env, &name, ctx, None, |v, st, _| {
        let mut fixed = Vec::new();
        for d in st
            .snap
            .decisions
            .iter()
            .filter(|x| x.status() == "superseded" && x.text("stored_status") == "accepted")
        {
            let by = st
                .snap
                .decisions
                .iter()
                .find(|x| x.text("supersedes") == d.id())
                .map(|x| x.id().to_string())
                .unwrap_or_default();
            let mut extra = FrontMatter::default();
            extra.set("superseded_by", Value::Text(by));
            records::transition(&v.dir, d.id(), "superseded", &ctx.opts()?, &extra)?;
            fixed.push(d.id().to_string());
        }
        let log = (!fixed.is_empty()).then(|| format!("repaired: {}", fixed.join(", ")));
        Ok(Change {
            result: json!({"repaired": fixed}),
            log,
        })
    })
}

/// Adds a subject alias so two names count as one subject.
pub fn alias(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let (subject, alias) = (a.text_or_empty("subject"), a.text_or_empty("alias"));
    write(env, &a.text_or_empty("vault"), ctx, None, |info, _, _| {
        let added = subjects::add_alias(&info.dir, &subject, &alias, atomic_write)?;
        Ok(Change::logged(
            json!({"subject": added.subject, "alias": added.alias}),
            format!("alias: {alias} → {subject}"),
        ))
    })
}

/// What a feedback verdict means.
const FEEDBACK: [&str; 3] = ["correct", "wrong", "stale"];
/// Record kinds that take feedback.
const FEEDBACK_KINDS: [&str; 3] = ["decision", "fact", "lesson"];

/// Feedback on a decision, fact or lesson: `correct` marks it checked; `wrong` or `stale` flags it for review, which
/// the health report and STATUS show until someone marks it correct again.
pub fn feedback(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let (id, verdict, note) = (
        a.text_or_empty("id"),
        a.text_or_empty("verdict"),
        a.text("note"),
    );
    if !FEEDBACK.contains(&verdict.as_str()) {
        return Err(VaultError::with_hint(
            "bad_field",
            format!("verdict must be one of {}", FEEDBACK.join(", ")),
            "give verdict: correct, wrong or stale",
        ));
    }
    write(env, &a.text_or_empty("vault"), ctx, None, |info, _, _| {
        let record = records::get(&info.dir, &id)?;
        if !FEEDBACK_KINDS.contains(&record.record_type.name) {
            return Err(VaultError::new(
                "bad_type",
                format!("{id} takes no feedback (decisions, facts and lessons do)"),
            ));
        }
        let opts = ctx.opts()?;
        let mut f = FrontMatter::default();
        f.set(
            "review",
            Value::Text(if verdict == "correct" {
                "ok".into()
            } else {
                verdict.clone()
            }),
        );
        f.set("reviewed_by", Value::Text(opts.actor.to_string()));
        f.set("reviewed_on", Value::Text(opts.now.date()));
        f.set("review_note", Value::Text(note.clone().unwrap_or_default()));
        records::set_fields(&info.dir, &id, &f, &opts)?;
        let said = note
            .as_deref()
            .map(|n| format!(": {n}"))
            .unwrap_or_default();
        Ok(Change::logged(
            json!({"id": id, "review": verdict}),
            format!("{id} marked {verdict}{said}"),
        ))
    })
}
