//! The one verb table behind the app window: every call the window makes (engine verbs, notes, files, moves, boards,
//! language packs) runs here, through the same code the agents' MCP tools use. The Tauri shell forwards each request of
//! its `ydbrain` protocol to `call`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde_json::{Map, Value as Json, json};

use crate::backup;
use crate::board::{self, BoardPlace};
use crate::board_line::NewTask;
use crate::connect;
use crate::error::{Result, VaultError};
use crate::files;
use crate::guide;
use crate::health::Issue;
use crate::lessons;
use crate::moves::{self, VaultRef};
use crate::note_index::{self, NoteIndex};
use crate::notes::{self, SearchOptions};
use crate::paths;
use crate::preview::NotePreview;
use crate::query::Item;
use crate::schema::{DEFAULT_SCOPE, OWNER, STATUS_FILE};
use crate::service::{self, Clock, Ctx, Env, View};
use crate::status;
use crate::vault;

/// Default number of note search results.
const SEARCH_LIMIT: f64 = 30.0;
/// The file under the data folder in which the installer wizard leaves the language chosen there.
const INSTALL_LANGUAGE_FILE: &str = "language";

/// The note index of each data root, opened once per process and kept up to date before each search.
static NOTE_INDEXES: LazyLock<Mutex<HashMap<PathBuf, NoteIndex>>> = LazyLock::new(Mutex::default);

/// A note search served by the index of `data_root`, synced with the files first.
fn indexed_search(
    data_root: &Path,
    listed: &[vault::VaultInfo],
    query: &str,
    opts: &SearchOptions<'_>,
) -> Result<Json> {
    let mut open = NOTE_INDEXES.lock().map_err(|_| {
        VaultError::new(note_index::UNAVAILABLE, "the note index lock was poisoned")
    })?;
    let index = match open.entry(data_root.to_path_buf()) {
        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
        std::collections::hash_map::Entry::Vacant(e) => e.insert(NoteIndex::open(data_root)?),
    };
    index.sync(listed)?;
    index.search(query, opts)
}

/// Where this install keeps its files and what the window needs to know about it.
#[derive(Debug, Clone)]
pub struct Install {
    /// The install folder.
    pub root: PathBuf,
    /// The vaults root.
    pub vaults: PathBuf,
    /// The program data root.
    pub data: PathBuf,
    /// The bundled language packs.
    pub locales: PathBuf,
    /// The command-line program agents connect to.
    pub agent_program: PathBuf,
    /// Forced interface language (tests), if any.
    pub lang: Option<String>,
    /// The program version.
    pub version: String,
}

impl Install {
    fn env(&self) -> Env<'_> {
        Env {
            vaults_root: &self.vaults,
            data_root: &self.data,
        }
    }
}

/// A translator for the language the window asks for (`lang`), else the install's forced language.
fn translator(install: &Install, args: &Json) -> ydbrain_i18n::Translator {
    let packs = ydbrain_i18n::Packs::from_plain(
        &json!({"bundled": packs_in(&install.locales), "user": packs_in(&install.data.join("locales"))}),
    );
    let wanted = Some(text(args, "lang"))
        .filter(|l| !l.is_empty())
        .or_else(|| install.lang.clone())
        .unwrap_or_default();
    ydbrain_i18n::Translator::new(&packs, &packs.pick(&wanted))
}

/// The preview HTML of a note's current text, with tooltips in the window's language.
fn note_render(install: &Install, args: &Json) -> Result<Json> {
    let tips = translator(install, args);
    let (vault_dir, note_path, file_prefix) = (
        text(args, "vault_dir"),
        text(args, "path"),
        text(args, "file_prefix"),
    );
    let preview = NotePreview {
        vaults_root: &install.vaults,
        vault_dir: &vault_dir,
        note_path: &note_path,
        file_prefix: &file_prefix,
        tips: &tips,
    };
    preview.render(&text(args, "text")).map(Json::String)
}

fn text(args: &Json, key: &str) -> String {
    args.get(key)
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string()
}

fn opt_text<'a>(args: &'a Json, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
}

fn items(list: &[Item]) -> Json {
    Json::Array(list.iter().map(Item::to_json).collect())
}

/// Language packs in a folder, by tag.
fn packs_in(dir: &Path) -> Map<String, Json> {
    let mut out = Map::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    let mut names: Vec<String> = entries
        .filter_map(std::result::Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        let Some(tag) = name
            .strip_suffix(".json")
            .or_else(|| name.strip_suffix(".JSON"))
        else {
            continue;
        };
        if !ydbrain_i18n::is_tag(tag) {
            continue;
        }
        if let Some(pack) = fs::read_to_string(dir.join(&name))
            .ok()
            .and_then(|t| serde_json::from_str::<Json>(&t).ok())
            .filter(Json::is_object)
        {
            out.insert(tag.to_string(), pack);
        }
    }
    out
}

fn ctx_of<'a>(ctx: &'a Json, clock: Clock) -> Ctx<'a> {
    Ctx {
        actor: ctx.get("actor").and_then(Json::as_str).unwrap_or(OWNER),
        token: ctx.get("token").and_then(Json::as_str),
        clock,
        budget: None,
    }
}

fn service_verb(install: &Install, verb: &str, args: &Json, ctx: &Ctx<'_>) -> Option<Result<Json>> {
    let env = install.env();
    Some(match verb {
        "vault_list" => Ok(service::vault_list(env)),
        "vault_info" => service::vault_info(env, args),
        "vault_open" => service::vault_open(env, args, ctx),
        "vault_set" => service::vault_set(env, args, ctx),
        "scope_add" => service::scope_add(env, args, ctx),
        "scope_close" => service::scope_close(env, args, ctx),
        "record_move_scope" => service::record_move_scope(env, args, ctx),
        "vault_archive" => service::vault_archive(env, args, ctx),
        "vault_unarchive" => service::vault_unarchive(env, args, ctx),
        "start" => service::start(env, args, ctx),
        "check" => service::check(env, args, ctx),
        "query" => service::query(env, args, ctx),
        "decide" => service::decide(env, args, ctx),
        "fact_set" => service::fact_set(env, args, ctx),
        "lesson" => service::lesson(env, args, ctx),
        "lesson_confirm" => service::lesson_confirm(env, args, ctx),
        "lesson_retract" => service::lesson_retract(env, args, ctx),
        "feedback" => service::feedback(env, args, ctx),
        "walk" => service::walk(env, args),
        "task" => service::task(env, args, ctx),
        "log" => service::log(env, args, ctx),
        "handoff" => service::handoff(env, args, ctx),
        "health" => service::health(env, args, ctx),
        "alias" => service::alias(env, args, ctx),
        "inbox" => service::inbox(env),
        _ => return None,
    })
}

/// The state of a vault as the brain view reads it.
fn state(install: &Install, args: &Json, clock: Clock) -> Result<Json> {
    let info = vault::resolve_vault(&install.vaults, &text(args, "vault"))?;
    let view = View {
        scope: opt_text(args, "scope"),
        scope_reason: None,
        budget: None,
    };
    let st = service::state(&info, &install.vaults, clock, &view)?;
    let snap = json!({
        "decisions": items(&st.snap.decisions), "facts": items(&st.snap.facts), "cards": items(&st.snap.lessons),
        "handovers": items(&st.snap.handoffs), "tasks": st.snap.tasks.iter().map(board::Task::to_json).collect::<Vec<_>>(),
    });
    let register: Vec<Json> = lessons::register(&st.snap.lessons)
        .into_iter()
        .map(|(subject, entries)| {
            json!([
                subject,
                entries
                    .iter()
                    .map(|e| json!({"id": e.id, "title": e.title}))
                    .collect::<Vec<_>>()
            ])
        })
        .collect();
    Ok(json!({
        "status": st.status.to_json(), "health": st.health.iter().map(Issue::to_json).collect::<Vec<_>>(), "scope": st.scope,
        "snap": snap, "registry": status::registry_rows(&st.snap, None).iter().map(status::Row::to_json).collect::<Vec<_>>(),
        "lesson_register": register,
    }))
}

fn board_task(args: &Json) -> (String, Vec<String>, Option<String>, Option<String>) {
    let tags = args
        .get("tags")
        .and_then(Json::as_array)
        .map(|a| a.iter().map(crate::text_rules::json_string).collect())
        .unwrap_or_default();
    (
        text(args, "text"),
        tags,
        opt_text(args, "size").map(str::to_string),
        opt_text(args, "due").map(str::to_string),
    )
}

fn line_of(args: &Json) -> Result<usize> {
    args.get("line")
        .and_then(Json::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| {
            VaultError::new(
                "board_changed",
                "the board file changed meanwhile: reload and try again",
            )
        })
}

fn board_verb(install: &Install, verb: &str, args: &Json, clock: Clock) -> Option<Result<Json>> {
    let place = BoardPlace {
        vaults_root: &install.vaults,
        data_root: &install.data,
        now: clock.now,
    };
    let file = PathBuf::from(crate::paths::resolve(&text(args, "file")));
    let done = |line: Result<String>| {
        line.map(|l| json!({"ok": true, "file": file.to_string_lossy(), "raw": l}))
    };
    Some(match verb {
        "board_scan" => Ok(
            json!({"ok": true, "boards": board::scan(&install.vaults).iter().map(|b| {
            let mut v = b.to_json(&install.vaults);
            v["file"] = json!(b.file.to_string_lossy());
            v
        }).collect::<Vec<_>>()}),
        ),
        "board_status" => {
            let status = text(args, "status").chars().next().unwrap_or('\u{0}');
            line_of(args).and_then(|no| {
                done(board::write_box(
                    &place,
                    &file,
                    no,
                    &text(args, "raw"),
                    status,
                ))
            })
        }
        "board_edit" => {
            let (t, tags, size, due) = board_task(args);
            let task = NewTask {
                text: &t,
                tags: &tags,
                size: size.as_deref(),
                due: due.as_deref(),
                indent: 0,
            };
            line_of(args).and_then(|no| {
                done(board::write_edit(
                    &place,
                    &file,
                    no,
                    &text(args, "raw"),
                    &task,
                ))
            })
        }
        "board_add" => {
            let (t, tags, size, due) = board_task(args);
            let task = NewTask {
                text: &t,
                tags: &tags,
                size: size.as_deref(),
                due: due.as_deref(),
                indent: 0,
            };
            done(board::write_add(
                &place,
                &file,
                &task,
                opt_text(args, "group"),
            ))
        }
        "board_drop" => line_of(args).and_then(|no| {
            done(board::write_drop(
                &place,
                &file,
                no,
                &text(args, "raw"),
                &text(args, "reason"),
            ))
        }),
        "board_undrop" => line_of(args)
            .and_then(|no| done(board::write_undrop(&place, &file, no, &text(args, "raw")))),
        _ => return None,
    })
}

/// The vault the window names, accepted only when it is one of the vaults of this install.
fn vault_ref(install: &Install, args: &Json) -> Result<VaultRef> {
    let wanted = paths::resolve(args["vault"]["path"].as_str().unwrap_or_default()).to_lowercase();
    vault::list_vaults(&install.vaults)
        .into_iter()
        .find(|v| paths::resolve(&v.dir.to_string_lossy()).to_lowercase() == wanted)
        .map(|v| VaultRef {
            path: v.dir.to_string_lossy().into_owned(),
            name: v.name,
        })
        .ok_or_else(|| VaultError::new("outside_root", "the folder is not a vault of this install"))
}

/// A move manifest to undo, accepted only inside this install's data folder, where moves write them.
fn manifest_path(install: &Install, manifest: &str) -> Result<String> {
    let outside = || {
        VaultError::new(
            "outside_root",
            "the move record is not one of this install's",
        )
    };
    let data = fs::canonicalize(&install.data).map_err(|_| outside())?;
    let file = fs::canonicalize(manifest).map_err(|_| outside())?;
    if file.starts_with(&data) {
        Ok(manifest.to_string())
    } else {
        Err(outside())
    }
}

/// A move's source and target, both inside the vaults root (links and junctions followed).
fn move_ends(install: &Install, args: &Json) -> Result<(String, String)> {
    Ok((
        files::in_root(&install.vaults, &text(args, "source"))?,
        files::in_root(&install.vaults, &text(args, "target"))?,
    ))
}

fn notes_verb(install: &Install, verb: &str, args: &Json, clock: Clock) -> Option<Result<Json>> {
    let vaults = &install.vaults;
    Some(match verb {
        "notes_index" => files::in_root(&install.vaults, &text(args, "dir")).map(|dir| {
            let index = notes::scan(&text(args, "name"), Path::new(&dir));
            json!({"vault": {"name": text(args, "name"), "path": text(args, "dir")}, "notes": index.iter().map(notes::Note::to_json).collect::<Vec<_>>()})
        }),
        "starter_vaults" => crate::starter::create(
            &install.vaults,
            &install.data,
            &translator(install, args),
            clock,
        )
        .map(|welcome| {
            json!({"created": welcome.is_some(), "welcome": welcome.map(|p| p.to_string_lossy().into_owned())})
        }),
        "notes_search" => {
            let opts = SearchOptions {
                limit: Some(
                    args.get("limit")
                        .and_then(Json::as_f64)
                        .unwrap_or(SEARCH_LIMIT),
                ),
                include_private: true,
                now: Some(clock.now),
                ..SearchOptions::default()
            };
            let query = text(args, "query");
            let listed = vault::list_vaults(vaults);
            indexed_search(&install.data, &listed, &query, &opts).or_else(|e| {
                if e.code != note_index::UNAVAILABLE {
                    return Err(e);
                }
                // the index cannot be used (another program holds it, the disk refuses): scan the files instead
                let all: Vec<notes::Note> = listed
                    .iter()
                    .flat_map(|v| notes::scan(&v.name, &v.dir))
                    .collect();
                notes::search(&all, &query, &opts).map(|f| f.to_json())
            })
        }
        "notes_front_matter" => {
            let source = text(args, "text");
            let (fm, body) = notes::split_front(&source);
            let has = body.len() != source.len() || !fm.is_empty();
            Ok(json!({"fm": fm, "body": body, "exists": has}))
        }
        "notes_graph" => files::graph(vaults, &text(args, "dir")),
        "files_list" => files::list_folder(vaults, &text(args, "dir")),
        "files_find" => files::find_file(vaults, &text(args, "vault_dir"), &text(args, "name")),
        "file_info" => files::file_info(vaults, &text(args, "path")),
        "note_read" => files::read_note(vaults, &text(args, "path")).map(Json::String),
        "note_write" => {
            files::write_note(vaults, &text(args, "path"), &text(args, "text")).map(|()| Json::Null)
        }
        "note_create" => files::create_note(vaults, &text(args, "path"), &text(args, "text"))
            .map(|()| Json::Null),
        "folder_create" => files::create_folder(vaults, &text(args, "path")).map(|()| Json::Null),
        "files_move_plan" => (|| {
            let (source, target) = move_ends(install, args)?;
            moves::plan(&vault_ref(install, args)?, &source, &target).map(|p| p.to_json())
        })(),
        _ => return None,
    })
}

/// The backup settings, the last result, whether one is due or late, and the images in the chosen folder.
fn backup_state(install: &Install, clock: Clock) -> Json {
    let s = backup::settings(&install.data);
    let st = backup::status(&install.data);
    let images = if s.folder.is_empty() {
        Vec::new()
    } else {
        backup::images(Path::new(&s.folder))
    };
    json!({
        "settings": s, "status": st, "due": backup::due(&s, &st, clock.now),
        "overdue": backup::overdue(&s, &st, clock.now), "images": images,
    })
}

fn backup_verb(
    install: &Install,
    verb: &str,
    args: &Json,
    caller: &Ctx<'_>,
) -> Option<Result<Json>> {
    let clock = caller.clock;
    let image = || {
        backup::create_image(
            &install.vaults,
            &install.data,
            clock.now,
            &backup::this_host(),
            &install.version,
        )
        .map(|i| json!(i))
    };
    Some(match verb {
        "update_points" => Ok(json!(
            crate::update::points(&install.root)
                .into_iter()
                .map(|p| json!({"version": p.version, "created": p.created}))
                .collect::<Vec<_>>()
        )),
        "backup_get" => Ok(backup_state(install, clock)),
        "backup_set" => {
            let number = |k: &str, d: u32| {
                args.get(k)
                    .and_then(Json::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .unwrap_or(d)
            };
            let old = backup::settings(&install.data);
            let s = backup::Settings {
                folder: args
                    .get("folder")
                    .and_then(Json::as_str)
                    .map_or(old.folder.clone(), |f| f.trim().to_string()),
                every_hours: number("every_hours", old.every_hours),
                keep: number("keep", old.keep),
            };
            backup::check_folder(&install.root, &s.folder)
                .and_then(|()| backup::save_settings(&install.data, s))
                .map(|_| backup_state(install, clock))
        }
        "backup_now" => image(),
        "backup_if_due" => {
            let s = backup::settings(&install.data);
            if backup::due(&s, &backup::status(&install.data), clock.now) {
                image()
            } else {
                Ok(Json::Null)
            }
        }
        "backup_restore" => {
            if caller.actor != OWNER {
                return Some(Err(VaultError::new(
                    "owner_only",
                    "only the owner restores a backup",
                )));
            }
            let clash_name = translator(install, args).t("backup.restored_name", &Json::Null);
            backup::restore(
                Path::new(&text(args, "image")),
                &install.vaults,
                &install.data,
                clock.now,
                &clash_name,
            )
            .map(|names| json!({"restored": names}))
        }
        _ => return None,
    })
}

/// Runs one verb of the window. `ctx` names the actor and session token (the owner when absent).
pub fn call(install: &Install, verb: &str, args: &Json, ctx: &Json, clock: Clock) -> Result<Json> {
    let caller = ctx_of(ctx, clock);
    if let Some(r) = service_verb(install, verb, args, &caller) {
        return r;
    }
    if let Some(r) = backup_verb(install, verb, args, &caller) {
        return r;
    }
    if let Some(r) = board_verb(install, verb, args, clock) {
        return r;
    }
    if let Some(r) = notes_verb(install, verb, args, clock) {
        return r;
    }
    match verb {
        "env" => Ok(json!({
            "root": install.root.to_string_lossy(), "vaults_dir": install.vaults.to_string_lossy(), "data": install.data.to_string_lossy(),
            "lang": install.lang, "version": install.version, "status_file": STATUS_FILE, "default_scope": DEFAULT_SCOPE,
            "install_lang": fs::read_to_string(install.data.join(INSTALL_LANGUAGE_FILE)).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()),
        })),
        "vaults" => Ok(Json::Array(
            vault::list_vaults(&install.vaults)
                .iter()
                .map(|v| json!({"path": v.dir.to_string_lossy(), "name": v.name}))
                .collect(),
        )),
        "i18n_packs" => Ok(
            json!({"bundled": packs_in(&install.locales), "user": packs_in(&install.data.join("locales"))}),
        ),
        "note_render" => note_render(install, args),
        "guide" => Ok(json!(guide::text())),
        "connect_recipes" => Ok(json!(connect::markdown(&install.agent_program))),
        "state" => state(install, args, clock),
        "files_move_apply" => {
            let (source, target) = move_ends(install, args)?;
            let plan = moves::plan(&vault_ref(install, args)?, &source, &target)?;
            let applied = moves::apply(
                &plan,
                &install.data.join("backups"),
                clock.now,
                clock.utc_offset_minutes,
            )?;
            Ok(
                json!({"manifest": applied.manifest.to_string_lossy(), "backup_dir": applied.backup_dir.to_string_lossy()}),
            )
        }
        "files_move_undo" => manifest_path(install, &text(args, "manifest"))
            .and_then(|m| moves::undo(Path::new(&m)))
            .map(|u| json!({"moved_back": u.moved_back, "texts": u.texts})),
        other => Err(VaultError::new(
            "unknown_verb",
            format!("unknown verb: {other}"),
        )),
    }
}

/// An error as the window's adapter reads it.
pub fn error_json(e: &VaultError) -> Json {
    json!({"code": e.code, "message": e.message, "hint": e.hint, "token": e.token, "params": e.params})
}
