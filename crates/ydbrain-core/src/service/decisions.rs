//! Decision and fact verbs.

use serde_json::{Value as Json, json};

use super::args::{Args, fields, value_of};
use super::{Change, Ctx, Env, write};
use crate::error::{Result, VaultError};
use crate::frontmatter::{FrontMatter, Value};
use crate::health::json_truthy;
use crate::query::Snapshot;
use crate::records::{self, WriteOptions};
use crate::schema::{DECISION, DEFAULT_SCOPE, FACT, OWNER, VERDICTS};
use crate::subjects;
use crate::text_rules;

/// Decide actions.
const ACTIONS: &str = "record, propose, accept, reject, confirm, deprecate, pin, unpin";

/// The accepted decision on a subject in exactly this scope (the key that supersession works within).
fn current_in_scope<'a>(
    snap: &'a Snapshot,
    subject: &str,
    scope: &str,
) -> Option<&'a crate::query::Item> {
    snap.decisions
        .iter()
        .find(|d| d.text("subject") == subject && d.status() == "accepted" && d.scope() == scope)
}

fn text_value(s: Option<String>) -> Option<Value> {
    s.map(Value::Text)
}

fn scoped(scope: &str) -> Option<Value> {
    (scope != DEFAULT_SCOPE).then(|| Value::Text(scope.to_string()))
}

fn one(key: &str, value: Value) -> FrontMatter {
    let mut fm = FrontMatter::default();
    fm.set(key, value);
    fm
}

/// Decisions: record, propose, accept, reject, confirm, deprecate, pin, unpin.
pub fn decide(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let opts = ctx.opts()?;
    let owner = ctx.is_owner();
    let action = a.text_or_empty("action");
    write(
        env,
        &a.text_or_empty("vault"),
        ctx,
        a.text("scope").as_deref(),
        |info, st, scope| {
            let dir = &info.dir;
            let subject = a
                .text("subject")
                .map(|s| subjects::resolve(&s, &st.snap.aliases));
            let verdict = a.get("verdict").map(value_of);
            let class = a.get("class").map(value_of);
            if let Some(v) = verdict.as_ref().filter(|v| text_rules::truthy(Some(v)))
                && !VERDICTS.contains(&text_rules::string(v).as_str())
            {
                return Err(VaultError::new(
                    "bad_verdict",
                    format!("verdict must be one of {}", VERDICTS.join(", ")),
                ));
            }
            if class
                .as_ref()
                .is_some_and(|c| text_rules::truthy(Some(c)) && text_rules::string(c) != "rule")
            {
                return Err(VaultError::new("bad_field", "class can only be \"rule\""));
            }
            let decided_by = a
                .get("decided_by")
                .filter(|v| json_truthy(v))
                .map(value_of)
                .or_else(|| owner.then(|| Value::Text(OWNER.into())));
            let base = vec![
                ("title", a.get("title").map(value_of)),
                ("subject", text_value(subject.clone())),
                ("verdict", verdict),
                ("source_quote", a.get("source_quote").map(value_of)),
                ("decided_by", decided_by),
                ("review_after", a.get("review_after").map(value_of)),
                ("class", class),
                ("exception_of", a.get("exception_of").map(value_of)),
                ("scope", scoped(scope)),
            ];
            let body = a.text_or_empty("body");
            let title_of = |r: &records::Record| r.text("title");
            match action.as_str() {
                "record" => {
                    if !owner && !a.flag("source_quote") {
                        return Err(VaultError::with_hint(
                            "missing_field",
                            "an agent records only decisions the owner made: give source_quote (the owner's words)",
                            "if it is your own idea, use action propose",
                        ));
                    }
                    let current = subject
                        .as_deref()
                        .and_then(|s| current_in_scope(&st.snap, s, scope));
                    let mut pairs = base.clone();
                    pairs.push(("confirmed", Some(Value::Bool(owner))));
                    let supersedes = a.text("supersedes");
                    if supersedes.is_some() || current.is_some() {
                        if let (Some(c), Some(s)) = (current, supersedes.as_deref())
                            && s != c.id()
                        {
                            let subject = subject.clone().unwrap_or_default();
                            return Err(VaultError::with_hint(
                                "conflict",
                                format!("{subject} is currently decided by {}, not {s}", c.id()),
                                format!("supersede {}", c.id()),
                            )
                            .with_params(serde_json::json!({"id": c.id()})));
                        }
                        let Some(target) = supersedes else {
                            let c = current
                                .map(|c| {
                                    (
                                        c.id().to_string(),
                                        c.get("title")
                                            .map(text_rules::json_string)
                                            .unwrap_or_default(),
                                    )
                                })
                                .unwrap_or_default();
                            return Err(VaultError::with_hint(
                                "conflict",
                                format!(
                                    "{} already has a current decision in scope {scope}: {} \"{}\"",
                                    subject.clone().unwrap_or_default(),
                                    c.0,
                                    c.1
                                ),
                                format!(
                                    "if this replaces it, call decide again with supersedes: \"{}\"",
                                    c.0
                                ),
                            )
                            .with_params(serde_json::json!({"id": c.0})));
                        };
                        let next = records::supersede(dir, &target, &fields(&pairs), &body, &opts)?;
                        let confirmed = next
                            .data
                            .get("confirmed")
                            .map_or(Json::Null, crate::vault::value_json);
                        let log = format!(
                            "{} recorded (supersedes {target}): {}",
                            next.id,
                            title_of(&next)
                        );
                        return Ok(Change::logged(
                            json!({"id": next.id, "supersedes": target, "confirmed": confirmed, "scope": scope}),
                            log,
                        ));
                    }
                    pairs.push(("status", Some(Value::Text("accepted".into()))));
                    let r = records::create(dir, DECISION.name, &fields(&pairs), &body, &opts)?;
                    let confirmed = r
                        .data
                        .get("confirmed")
                        .map_or(Json::Null, crate::vault::value_json);
                    Ok(Change::logged(
                        json!({"id": r.id, "confirmed": confirmed, "scope": scope}),
                        format!("{} recorded: {}", r.id, title_of(&r)),
                    ))
                }
                "propose" => {
                    let mut pairs = base.clone();
                    pairs.push(("status", Some(Value::Text("proposed".into()))));
                    pairs.push(("confirmed", Some(Value::Bool(false))));
                    let r = records::create(dir, DECISION.name, &fields(&pairs), &body, &opts)?;
                    Ok(Change::logged(
                        json!({"id": r.id, "status": "proposed", "scope": scope}),
                        format!("{} proposed: {}", r.id, title_of(&r)),
                    ))
                }
                _ => decide_existing(dir, &a, &action, ctx, st, &opts),
            }
        },
    )
}

fn decide_existing(
    dir: &std::path::Path,
    a: &Args<'_>,
    action: &str,
    ctx: &Ctx<'_>,
    st: &super::State,
    opts: &WriteOptions<'_>,
) -> Result<Change> {
    let owner = ctx.is_owner();
    let owner_only = |what: &str| {
        if owner {
            Ok(())
        } else {
            Err(VaultError::with_hint(
                "owner_only",
                format!("{what} is for the owner"),
                "the owner does this in the app",
            ))
        }
    };
    let id = a.text("id");
    if !["accept", "reject", "confirm", "deprecate", "pin", "unpin"].contains(&action) {
        if id.is_none() {
            return Err(VaultError::new(
                "missing_field",
                format!("{action} needs id"),
            ));
        }
        return Err(VaultError::with_hint(
            "bad_action",
            format!("unknown decide action: {action}"),
            ACTIONS,
        ));
    }
    let id = id.ok_or_else(|| VaultError::new("missing_field", format!("{action} needs id")))?;
    let none = FrontMatter::default();
    match action {
        "accept" | "reject" => {
            owner_only(action)?;
            let target = records::get(dir, &id)?;
            if action == "accept" && text_rules::truthy(target.data.get("subject")) {
                let subject = subjects::resolve(&target.text("subject"), &st.snap.aliases);
                let scope = Some(target.text("scope"))
                    .filter(|s| text_rules::truthy(target.data.get("scope")) && !s.is_empty())
                    .unwrap_or_else(|| DEFAULT_SCOPE.into());
                if let Some(current) = current_in_scope(&st.snap, &subject, &scope) {
                    let current_id = current.id().to_string();
                    records::transition(
                        dir,
                        &current_id,
                        "superseded",
                        opts,
                        &one("superseded_by", Value::Text(id.clone())),
                    )?;
                    records::set_fields(
                        dir,
                        &id,
                        &one("supersedes", Value::Text(current_id)),
                        opts,
                    )?;
                }
            }
            let status = if action == "accept" {
                "accepted"
            } else {
                "rejected"
            };
            records::transition(dir, &id, status, opts, &none)?;
            let mut confirm = one("confirmed", Value::Bool(true));
            confirm.set("decided_by", Value::Text(OWNER.into()));
            records::set_fields(dir, &id, &confirm, opts)?;
            Ok(Change::logged(
                json!({"id": id, "status": status}),
                format!("{id} {status}"),
            ))
        }
        "confirm" => {
            owner_only("confirm")?;
            records::set_fields(dir, &id, &one("confirmed", Value::Bool(true)), opts)?;
            Ok(Change::logged(
                json!({"id": id, "confirmed": true}),
                format!("{id} confirmed"),
            ))
        }
        "deprecate" => {
            let quote = a.text("source_quote");
            if !owner && quote.is_none() {
                return Err(VaultError::new(
                    "missing_field",
                    "deprecating needs the owner's words in source_quote",
                ));
            }
            records::transition(dir, &id, "deprecated", opts, &none)?;
            if !owner {
                records::set_fields(dir, &id, &one("confirmed", Value::Bool(false)), opts)?;
            }
            let said = quote.map(|q| format!(": \"{q}\"")).unwrap_or_default();
            Ok(Change::logged(
                json!({"id": id, "status": "deprecated"}),
                format!("{id} retired{said}"),
            ))
        }
        _ => {
            owner_only(action)?;
            let pin = action == "pin";
            records::set_fields(dir, &id, &one("pinned", Value::Bool(pin)), opts)?;
            Ok(Change::silent(json!({"id": id, "pinned": pin})))
        }
    }
}

/// Facts (key = value): `set` (default) writes a new value and closes the old one; `verify` stamps `verified_at`.
pub fn fact_set(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let opts = ctx.opts()?;
    write(
        env,
        &a.text_or_empty("vault"),
        ctx,
        a.text("scope").as_deref(),
        |info, _, scope| {
            if a.text("action").as_deref() == Some("verify") {
                let key = a.get("key").map(value_of);
                let fact = records::list(&info.dir, FACT.name)?
                    .into_iter()
                    .find(|f| f.status() == "active" && f.data.get("key") == key.as_ref());
                let fact = fact.ok_or_else(|| {
                    VaultError::new(
                        "not_found",
                        format!(
                            "no active fact {}",
                            a.get("key")
                                .map_or_else(|| "undefined".into(), text_rules::json_string)
                        ),
                    )
                })?;
                records::set_fields(
                    &info.dir,
                    &fact.id,
                    &one("verified_at", Value::Text(opts.now.stamp())),
                    &opts,
                )?;
                return Ok(Change::silent(json!({"id": fact.id, "verified": true})));
            }
            let title = a
                .get("title")
                .filter(|v| json_truthy(v))
                .or_else(|| a.get("key"))
                .map(value_of);
            let pairs = vec![
                ("title", title),
                ("key", a.get("key").map(value_of)),
                ("value", a.get("value").map(value_of)),
                ("kind", a.get("kind").map(value_of)),
                ("scope", scoped(scope)),
            ];
            let r = records::set_fact(&info.dir, &fields(&pairs), &a.text_or_empty("body"), &opts)?;
            let key = r
                .data
                .get("key")
                .map(crate::vault::value_json)
                .unwrap_or(Json::Null);
            let log = format!(
                "{} fact: {} = {}",
                r.id,
                r.text("key"),
                r.data
                    .get("value")
                    .map_or_else(|| "undefined".into(), text_rules::string)
            );
            Ok(Change::logged(
                json!({"id": r.id, "key": key, "scope": scope}),
                log,
            ))
        },
    )
}
