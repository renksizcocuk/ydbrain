//! Vault verbs: open, list, settings, scopes, archive, and starting a session.

use serde_json::{Value as Json, json};

use super::args::{Args, object, value_of};
use super::{Change, Ctx, Env, View, regenerate, require_owner, require_writable, state, write};
use crate::error::{Result, VaultError};
use crate::frontmatter::{FrontMatter, Value};
use crate::health::Level;
use crate::lock::with_lock;
use crate::paths;
use crate::records;
use crate::schema::{ARCHIVED, DEFAULT_SCOPE, LESSON};
use crate::sessions;
use crate::vault::{self, MetaPatch, NewVault, VaultInfo};

/// Open task statuses.
const OPEN_TASK: [&str; 3] = ["todo", "doing", "waiting"];
/// Settings a caller may change, in the order they are reported.
const SETTABLE: [&str; 7] = [
    "type",
    "goal",
    "end_condition",
    "subjects",
    "shared_vaults",
    "default_scope",
    "project_folder",
];
/// Keys of the public description of a vault.
const PUBLIC_KEYS: [&str; 13] = [
    "name",
    "description",
    "type",
    "goal",
    "end_condition",
    "subjects",
    "shared_vaults",
    "scopes",
    "default_scope",
    "project_folder",
    "archived",
    "schema_version",
    "writable",
];

/// A vault as callers see it (no folder).
pub(super) fn public_vault(info: &VaultInfo) -> Json {
    let all = info.to_json();
    object(
        PUBLIC_KEYS
            .iter()
            .filter_map(|k| all.get(*k).map(|v| (*k, v.clone())))
            .collect(),
    )
}

/// Opens (creates if missing) a vault with the full skeleton. No session needed: it is the first step.
pub fn vault_open(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let opts = ctx.opts()?;
    let folder = a.text("folder");
    let settings = NewVault {
        vault_type: a.text("type"),
        goal: a.text("goal"),
        end_condition: a.text("end_condition"),
        subjects: a.list("subjects"),
    };
    let opened = vault::open_vault(
        env.vaults_root,
        &a.text_or_empty("name"),
        &a.text_or_empty("description"),
        &opts,
        folder.as_deref(),
        &settings,
    )?;
    let info = opened.vault;
    if info.vault_type() != ARCHIVED {
        with_lock(&vault::lock_dir(env.data_root), &info.name, || {
            let bound = info.to_json()["project_folder"]
                .as_str()
                .map(str::to_string);
            if let Some(f) = folder
                .as_deref()
                .filter(|f| !opened.created && Some(paths::resolve(f)) != bound)
            {
                if bound.is_some() && !ctx.is_owner() {
                    let message = format!(
                        "vault \"{}\" is already bound to {}",
                        info.name,
                        bound.unwrap_or_default()
                    );
                    return Err(VaultError::with_hint(
                        "owner_only",
                        message,
                        "the owner changes it in the app",
                    ));
                }
                let mut values = FrontMatter::default();
                values.set("project_folder", Value::Text(f.to_string()));
                vault::set_meta(
                    &info.dir,
                    &MetaPatch {
                        values,
                        scopes: None,
                    },
                )?;
                records::append_log(
                    &info.dir,
                    &format!("project folder: {}", paths::resolve(f)),
                    &opts,
                )?;
            }
            let fresh = vault::resolve_vault(env.vaults_root, &info.name)?;
            regenerate(
                &info,
                &state(&fresh, env.vaults_root, ctx.clock, &ctx.view())?,
            )
        })?;
    }
    let v = vault::resolve_vault(env.vaults_root, &info.name)?;
    let d = v.to_json();
    Ok(object(vec![
        ("created", json!(opened.created)),
        ("vault", json!(v.name)),
        ("type", d["type"].clone()),
        ("folder", d["dir"].clone()),
        ("project_folder", d["project_folder"].clone()),
        ("shared_vaults", d["shared_vaults"].clone()),
        ("schema_version", d["schema_version"].clone()),
        ("next", json!(format!("start {{vault: \"{}\"}}", v.name))),
    ]))
}

/// Every vault.
pub fn vault_list(env: Env<'_>) -> Json {
    Json::Array(
        vault::list_vaults(env.vaults_root)
            .iter()
            .map(public_vault)
            .collect(),
    )
}

/// A vault's settings.
pub fn vault_info(env: Env<'_>, args: &Json) -> Result<Json> {
    Ok(public_vault(&vault::resolve_vault(
        env.vaults_root,
        &Args(args).text_or_empty("vault"),
    )?))
}

fn setting_text(v: &Json) -> String {
    match v {
        Json::Array(items) => items
            .iter()
            .map(crate::text_rules::json_string)
            .collect::<Vec<_>>()
            .join(", "),
        other => crate::text_rules::json_string(other),
    }
}

/// Changes vault settings (any actor, logged); the type only by the owner.
pub fn vault_set(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let given: Vec<(&str, &Json)> = SETTABLE
        .iter()
        .filter_map(|k| a.get(k).map(|v| (*k, v)))
        .collect();
    if a.has("type") {
        require_owner(ctx, "changing the vault type")?;
    }
    write(env, &a.text_or_empty("vault"), ctx, None, |info, _, _| {
        let mut values = FrontMatter::default();
        for (k, v) in &given {
            values.set(k, value_of(v));
        }
        let meta = vault::set_meta(
            &info.dir,
            &MetaPatch {
                values,
                scopes: None,
            },
        )?;
        let updated = VaultInfo {
            name: info.name.clone(),
            dir: info.dir.clone(),
            meta,
        };
        let log = given
            .iter()
            .map(|(k, v)| format!("{k} = {}", setting_text(v)))
            .collect::<Vec<_>>()
            .join("; ");
        Ok(Change::logged(
            public_vault(&updated),
            format!("vault settings: {log}"),
        ))
    })
}

/// Adds a scope.
pub fn scope_add(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let (name, paths) = (a.text_or_empty("name"), a.list("paths"));
    write(env, &a.text_or_empty("vault"), ctx, None, |info, _, _| {
        vault::add_scope(&info.dir, &name, &paths)?;
        Ok(Change::logged(
            json!({"scope": name, "paths": paths}),
            format!("scope added: {name}"),
        ))
    })
}

/// Closes a scope: it takes no new work.
pub fn scope_close(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let name = a.text_or_empty("name");
    write(env, &a.text_or_empty("vault"), ctx, None, |info, _, _| {
        vault::close_scope(&info.dir, &name)?;
        Ok(Change::logged(
            json!({"scope": name, "state": "closed"}),
            format!("scope closed: {name}"),
        ))
    })
}

/// Moves a record (decision, fact, handoff) to another scope; nothing else about it changes.
pub fn record_move_scope(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let (id, wanted) = (a.text_or_empty("id"), a.text("scope"));
    write(env, &a.text_or_empty("vault"), ctx, None, |info, _, _| {
        let target = vault::resolve_scope(info, wanted.as_deref(), None)?.scope;
        let record = records::get(&info.dir, &id)?;
        if record.record_type.name == LESSON.name {
            return Err(VaultError::new(
                "bad_type",
                "cards belong to the whole vault, not to a scope",
            ));
        }
        let mut fields = FrontMatter::default();
        fields.set(
            "scope",
            if target == DEFAULT_SCOPE {
                Value::Null
            } else {
                Value::Text(target.clone())
            },
        );
        records::set_fields(&info.dir, &id, &fields, &ctx.opts()?)?;
        Ok(Change::logged(
            json!({"id": id, "scope": target}),
            format!("{id} moved to scope {target}"),
        ))
    })
}

/// Owner: archives a finished vault (no open tasks, a final handoff). It becomes read-only.
pub fn vault_archive(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    require_owner(ctx, "archiving a vault")?;
    let a = Args(args);
    let info = vault::resolve_vault(env.vaults_root, &a.text_or_empty("vault"))?;
    require_writable(&info)?;
    let reason = a.text("reason");
    with_lock(&vault::lock_dir(env.data_root), &info.name, || {
        let st = state(&info, env.vaults_root, ctx.clock, &ctx.view())?;
        let open = st
            .snap
            .tasks
            .iter()
            .filter(|t| OPEN_TASK.contains(&t.status))
            .count();
        if open > 0 {
            return Err(VaultError::with_hint(
                "open_tasks",
                format!("{open} open tasks remain"),
                "finish or drop them first",
            ));
        }
        if !st.snap.handoffs.iter().any(|h| h.status() == "current") {
            return Err(VaultError::new(
                "no_handover",
                "write a final handover before archiving",
            ));
        }
        let opts = ctx.opts()?;
        let line = format!(
            "vault archived{}",
            reason
                .as_deref()
                .map(|r| format!(": {r}"))
                .unwrap_or_default()
        );
        records::append_log(&info.dir, &line, &opts)?;
        vault::archive(
            &info.dir,
            reason.as_deref().unwrap_or_default(),
            ctx.clock.now,
        )?;
        let fresh = vault::resolve_vault(env.vaults_root, &info.name)?;
        regenerate(
            &info,
            &state(&fresh, env.vaults_root, ctx.clock, &ctx.view())?,
        )?;
        Ok(json!({"vault": info.name, "type": ARCHIVED}))
    })
}

/// Owner: takes a vault out of the archive, back to the type it had.
pub fn vault_unarchive(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    require_owner(ctx, "taking a vault out of the archive")?;
    let info = vault::resolve_vault(env.vaults_root, &Args(args).text_or_empty("vault"))?;
    with_lock(&vault::lock_dir(env.data_root), &info.name, || {
        vault::unarchive(&info.dir)?;
        records::append_log(&info.dir, "vault taken out of the archive", &ctx.opts()?)?;
        let v = vault::resolve_vault(env.vaults_root, &info.name)?;
        regenerate(&v, &state(&v, env.vaults_root, ctx.clock, &ctx.view())?)?;
        Ok(json!({"vault": v.name, "type": v.vault_type()}))
    })
}

/// Starts a session: picks the vault (by name, or the one bound to the working folder) and the scope (explicit, folder
/// pattern, default), and returns the opening context plus the token every write needs.
pub fn start(env: Env<'_>, args: &Json, ctx: &Ctx<'_>) -> Result<Json> {
    let a = Args(args);
    let cwd = a.text("cwd");
    let info = match a.text("vault") {
        Some(name) => Some(vault::resolve_vault(env.vaults_root, &name)?),
        None => cwd
            .as_deref()
            .and_then(|c| vault::vault_for_folder(env.vaults_root, c)),
    };
    let info = info.ok_or_else(|| {
        let place = cwd.clone().unwrap_or_else(|| "this folder".into());
        VaultError::with_hint(
            "vault_not_found",
            format!("no vault is bound to {place}"),
            "pass vault, or bind one with vault_open {name, folder}",
        )
    })?;
    let picked = vault::resolve_scope(&info, a.text("scope").as_deref(), cwd.as_deref())?;
    let view = View {
        scope: Some(&picked.scope),
        scope_reason: Some(&picked.reason),
        budget: ctx.budget,
    };
    let st = state(&info, env.vaults_root, ctx.clock, &view)?;
    let actor = ctx.opts()?.actor;
    let token = sessions::open(
        env.data_root,
        &info.name,
        actor,
        &st.status.revision,
        &st.snap,
        Some(&picked.scope),
        ctx.clock,
    )?;
    let d = info.to_json();
    let mut scopes = vec![json!(DEFAULT_SCOPE)];
    scopes.extend(info.scopes().iter().map(|s| json!(s.name)));
    let mut out = vec![("vault", json!(info.name)), ("type", d["type"].clone())];
    for k in ["goal", "end_condition"] {
        if !d[k].is_null() {
            out.push((k, d[k].clone()));
        }
    }
    let errors: Vec<&str> = st
        .health
        .iter()
        .filter(|x| x.level == Level::Error)
        .map(|x| x.message.as_str())
        .collect();
    out.extend([
        ("scope", json!(picked.scope)),
        ("scope_reason", json!(picked.reason)),
        ("scopes", Json::Array(scopes)),
        ("shared_vaults", json!(st.shared.sources)),
        ("writable", json!(info.writable())),
        ("token", json!(token)),
        ("revision", json!(st.status.revision)),
        ("context", json!(st.status.text)),
        ("counts", st.status.to_json()["counts"].clone()),
        ("health_errors", json!(errors)),
    ]);
    Ok(object(out))
}
