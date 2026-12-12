//! Vault service: the one set of verbs behind both doors (the app UI and the agent MCP server).

use std::path::Path;

use serde_json::{Value as Json, json};

use crate::clock::LocalTime;
use crate::error::{Result, VaultError};
use crate::health::{self, CheckOptions, Issue};
use crate::lessons;
use crate::lock::with_lock;
use crate::query::{self, Snapshot};
use crate::records::{self, WriteOptions, atomic_write};
use crate::schema::{ARCHIVED, DEFAULT_SCOPE, INDEX_FILE, NEGATIVE_VERDICTS, OWNER, STATUS_FILE};
use crate::sessions;
use crate::shared::{self, Shared};
use crate::status::{self, SharedNegative, Status, StatusOptions};
use crate::text_rules;
use crate::vault::{self, VaultInfo};

/// The current time as the shells give it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    /// Local wall-clock time.
    pub now: LocalTime,
    /// Offset of local time from UTC in minutes.
    pub utc_offset_minutes: i32,
}

/// How a state is seen.
#[derive(Debug, Clone, Default)]
pub struct View<'a> {
    /// Active scope (default: the vault's default scope).
    pub scope: Option<&'a str>,
    /// Why that scope was chosen.
    pub scope_reason: Option<&'a str>,
    /// Status character budget.
    pub budget: Option<usize>,
}

/// Snapshot, shared memory, health and status of a vault as seen from one scope.
#[derive(Debug, Clone)]
pub struct State {
    /// Everything in the vault.
    pub snap: Snapshot,
    /// The vault's settings with its name.
    pub meta: Json,
    /// What crosses over from the shared vaults.
    pub shared: Shared,
    /// Health findings.
    pub health: Vec<Issue>,
    /// Subjects the vault is about.
    pub interest: Vec<String>,
    /// The shared slice of the status.
    pub slice: Vec<String>,
    /// The built status.
    pub status: Status,
    /// The scope it is seen from.
    pub scope: String,
}

/// The vault's settings with its name (`{...readMeta(dir), name}`).
pub fn meta_json(info: &VaultInfo) -> Json {
    let mut meta = vault::read_meta(&info.dir).to_json();
    if let Json::Object(map) = &mut meta {
        map.insert("name".into(), json!(info.name));
    }
    meta
}

/// Builds the state of a vault; `vaults_root` is where its shared vaults are found.
pub fn state(info: &VaultInfo, vaults_root: &Path, clock: Clock, view: &View<'_>) -> Result<State> {
    let snap = query::snapshot(&info.dir)?;
    let meta = meta_json(info);
    let shared = if info.vault_type() == ARCHIVED {
        Shared::default()
    } else {
        shared::load(info, vaults_root)?
    };
    let health = health::check(
        &info.dir,
        &snap,
        &CheckOptions {
            now: clock.now,
            utc_offset_minutes: clock.utc_offset_minutes,
            meta: Some(&meta),
            shared: Some(&shared),
        },
    );
    let scope = view
        .scope
        .filter(|s| !s.is_empty())
        .map_or_else(|| info.meta.default_scope(), str::to_string);
    let interest = shared::interest(
        info,
        &snap,
        Some(&scope),
        |text| lessons::subjects_in(text, &snap),
        Some(&shared),
    );
    let shared_negatives = shared
        .verdicts
        .iter()
        .filter(|v| NEGATIVE_VERDICTS.contains(&v.text("verdict")))
        .filter(|v| {
            let aliases = v
                .get("aliases")
                .and_then(Json::as_array)
                .map(|a| a.iter().map(text_rules::json_string).collect::<Vec<_>>())
                .unwrap_or_default();
            std::iter::once(v.text("subject").to_string())
                .chain(aliases)
                .any(|s| interest.contains(&s))
        })
        .map(|v| SharedNegative {
            subject: v.text("subject").to_string(),
            verdict: v.text("verdict").to_string(),
            qid: v.text("qid").to_string(),
            title: v
                .get("title")
                .map(text_rules::json_string)
                .unwrap_or_default(),
        })
        .collect();
    let slice = shared::slice(&shared, &interest);
    let options = StatusOptions {
        budget: view.budget,
        scope: Some(scope.clone()),
        scope_reason: view.scope_reason.map(str::to_string),
        shared_slice: slice.clone(),
        shared_negatives,
    };
    let status = status::build_status(&snap, &health, &meta, &options);
    Ok(State {
        snap,
        meta,
        shared,
        health,
        interest,
        slice,
        status,
        scope,
    })
}

mod args;
mod decisions;
mod reading;
mod vaults;
mod work;

pub use decisions::{decide, fact_set};
pub use reading::{check, inbox, query, walk};
pub use vaults::{
    record_move_scope, scope_add, scope_close, start, vault_archive, vault_info, vault_list,
    vault_open, vault_set, vault_unarchive,
};
pub use work::{
    alias, feedback, handoff, health, lesson, lesson_confirm, lesson_retract, log, task,
};

/// Where vaults and program data live.
#[derive(Debug, Clone, Copy)]
pub struct Env<'a> {
    /// The vaults root.
    pub vaults_root: &'a Path,
    /// The data root (sessions, locks, backups).
    pub data_root: &'a Path,
}

/// Who calls and when.
#[derive(Debug, Clone, Copy)]
pub struct Ctx<'a> {
    /// The actor: `owner` or an agent name.
    pub actor: &'a str,
    /// The session token, for writes.
    pub token: Option<&'a str>,
    /// The current time.
    pub clock: Clock,
    /// Status character budget.
    pub budget: Option<usize>,
}

impl Ctx<'_> {
    fn actor(&self) -> Result<&str> {
        let a = text_rules::trim(self.actor);
        if a.is_empty() {
            Err(VaultError::new("no_actor", "actor is required"))
        } else {
            Ok(a)
        }
    }

    fn is_owner(&self) -> bool {
        self.actor == OWNER
    }

    fn opts(&self) -> Result<WriteOptions<'_>> {
        Ok(WriteOptions {
            actor: self.actor()?,
            now: self.clock.now,
            scope: None,
        })
    }

    fn view(&self) -> View<'static> {
        View {
            scope: None,
            scope_reason: None,
            budget: self.budget,
        }
    }
}

fn require_owner(ctx: &Ctx<'_>, what: &str) -> Result<()> {
    if ctx.is_owner() {
        Ok(())
    } else {
        Err(VaultError::with_hint(
            "owner_only",
            format!("{what} is for the owner"),
            "the owner does this in the app",
        ))
    }
}

fn require_writable(info: &VaultInfo) -> Result<()> {
    if info.writable() {
        Ok(())
    } else {
        Err(VaultError::with_hint(
            "archived",
            format!("\"{}\" is archived: read-only", info.name),
            "the owner can take it out of the archive (vault_unarchive)",
        ))
    }
}

/// Rewrites the generated files of a vault.
fn regenerate(info: &VaultInfo, st: &State) -> Result<()> {
    atomic_write(&info.dir.join(STATUS_FILE), &st.status.text)?;
    atomic_write(
        &info.dir.join(INDEX_FILE),
        &status::render_registry(&st.snap, &st.meta),
    )
}

/// What a write did: its result and the log line to append.
struct Change {
    result: Json,
    log: Option<String>,
}

impl Change {
    fn logged(result: Json, log: impl Into<String>) -> Self {
        Self {
            result,
            log: Some(log.into()),
        }
    }

    fn silent(result: Json) -> Self {
        Self { result, log: None }
    }
}

/// Runs a write: lock, session check, the change, log line, regeneration, session advance.
fn write(
    env: Env<'_>,
    vault_name: &str,
    ctx: &Ctx<'_>,
    explicit_scope: Option<&str>,
    change: impl FnOnce(&VaultInfo, &State, &str) -> Result<Change>,
) -> Result<Json> {
    let info = vault::resolve_vault(env.vaults_root, vault_name)?;
    let opts = ctx.opts()?;
    require_writable(&info)?;
    with_lock(&vault::lock_dir(env.data_root), &info.name, || {
        let before = state(&info, env.vaults_root, ctx.clock, &ctx.view())?;
        let session = sessions::verify(
            env.data_root,
            ctx.token,
            &info.name,
            opts.actor,
            &before.status.revision,
            &before.snap,
            ctx.clock,
        )?;
        let scope = match explicit_scope.filter(|s| !s.is_empty()) {
            Some(s) => vault::resolve_scope(&info, Some(s), None)?.scope,
            None => session.scope.filter(|s| !s.is_empty()).unwrap_or_else(|| {
                let d = info.meta.default_scope();
                if d.is_empty() {
                    DEFAULT_SCOPE.to_string()
                } else {
                    d
                }
            }),
        };
        let done = change(&info, &before, &scope)?;
        if let Some(line) = done.log.filter(|l| !l.is_empty()) {
            records::append_log(
                &info.dir,
                &line,
                &WriteOptions {
                    scope: Some(&scope),
                    ..opts
                },
            )?;
        }
        let fresh = vault::resolve_vault(env.vaults_root, &info.name)?;
        let after = state(&fresh, env.vaults_root, ctx.clock, &ctx.view())?;
        regenerate(&info, &after)?;
        sessions::advance(
            env.data_root,
            ctx.token,
            &after.status.revision,
            &after.snap,
        )?;
        Ok(done.result)
    })
}
