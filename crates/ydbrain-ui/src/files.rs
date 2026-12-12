//! File operations of the window: new note, new folder, rename and move with link updates (previewed, confirmed,
//! backed up outside the vault, undoable). Nothing is ever deleted.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use ydbrain_ui_model::paths;
use ydbrain_ui_model::switcher;
use ydbrain_ui_model::types::{Entry, MoveDone, MovePlan, MoveUndone, Vault};

use crate::engine;
use crate::storage;
use crate::store::{Answer, Choice, ChoiceAction, ItemKind, MenuAction, ModalKind, Store};

/// Most target folders offered when moving.
const MAX_TARGETS: usize = 80;

/// The context menu entries for a tree item.
pub fn menu_for(store: Store, abs: &str, kind: Option<ItemKind>) -> Vec<crate::store::MenuItem> {
    use crate::store::MenuItem;
    let parent = if kind == Some(ItemKind::File) {
        paths::dirname(abs).to_string()
    } else {
        abs.to_string()
    };
    let mut items = Vec::new();
    if kind == Some(ItemKind::File) {
        items.push(MenuItem {
            label: store.t("tree.open_side"),
            action: MenuAction::OpenSide(abs.to_string()),
        });
    }
    items.push(MenuItem {
        label: store.t("tree.new_note"),
        action: MenuAction::NewNote(parent.clone()),
    });
    items.push(MenuItem {
        label: store.t("tree.new_folder"),
        action: MenuAction::NewFolder(parent),
    });
    if let Some(k) = kind {
        items.push(MenuItem {
            label: store.t("tree.rename"),
            action: MenuAction::Rename(abs.to_string(), k),
        });
        items.push(MenuItem {
            label: store.t("tree.move"),
            action: MenuAction::Move(abs.to_string(), k),
        });
    }
    items
}

/// Carries out a context menu entry.
pub fn on_menu(store: Store, action: MenuAction) {
    store.menu.set(None);
    match action {
        MenuAction::OpenSide(abs) => store.open_side(abs),
        MenuAction::NewNote(dir) => ask_new_note(store, dir),
        MenuAction::NewFolder(dir) => ask_new_folder(store, dir),
        MenuAction::Rename(abs, kind) => ask_rename(store, &abs, kind),
        MenuAction::Move(abs, kind) => pick_target(store, abs, kind),
    }
}

/// Asks for a new note's name.
pub fn ask_new_note(store: Store, dir: String) {
    let prompt = store.tp("note.new_ask", &json!({"folder": paths::basename(&dir)}));
    store.modal.set(Some(ModalKind::Ask {
        prompt,
        initial: String::new(),
        then: Answer::NewNote(dir),
    }));
}

/// Asks for a new folder's name.
pub fn ask_new_folder(store: Store, parent: String) {
    let prompt = store.tp(
        "tree.new_folder_ask",
        &json!({"parent": paths::basename(&parent)}),
    );
    store.modal.set(Some(ModalKind::Ask {
        prompt,
        initial: String::new(),
        then: Answer::NewFolder(parent),
    }));
}

fn ask_rename(store: Store, abs: &str, kind: ItemKind) {
    let name = paths::basename(abs);
    let initial = if kind == ItemKind::File {
        paths::strip_md(name)
    } else {
        name
    }
    .to_string();
    store.modal.set(Some(ModalKind::Ask {
        prompt: store.t("tree.new_name"),
        initial,
        then: Answer::Rename(abs.to_string(), kind),
    }));
}

/// Carries out an answer from the question box.
pub fn on_answer(store: Store, then: Answer, text: &str) {
    if let Answer::Brain(ask) = then {
        crate::brain::on_answer(store, ask, text);
        return;
    }
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    match then {
        Answer::NewNote(dir) => create_note(store, &dir, text),
        Answer::NewFolder(parent) => create_folder(store, &parent, text),
        Answer::Brain(_) => {}
        Answer::NewVault => new_vault_answered(store, text.to_string()),
        Answer::Rename(abs, kind) => {
            let base = paths::basename(&abs);
            let base = if kind == ItemKind::File {
                paths::strip_md(base)
            } else {
                base
            };
            let name = paths::safe_name(paths::strip_md(text));
            if name.is_empty() || name == base {
                return;
            }
            let ending = if kind == ItemKind::File { ".md" } else { "" };
            plan_move(
                store,
                abs.clone(),
                format!("{}\\{name}{ending}", paths::dirname(&abs)),
            );
        }
    }
}

fn create_note(store: Store, dir: &str, name: &str) {
    let title = paths::strip_md(name).to_string();
    let abs = format!("{dir}\\{}.md", paths::safe_name(&title));
    store.open.update(|m| {
        m.insert(dir.to_string(), true);
    });
    spawn_local(async move {
        match engine::call(
            "note_create",
            json!({"path": abs, "text": format!("# {title}\n\n")}),
        )
        .await
        {
            Ok(_) => {
                store.files_changed();
                store.open_note(abs);
            }
            Err(e) if e.code == "exists" => store.toast(store.t("note.exists")),
            Err(e) => {
                store.toast(store.tp("common.create_failed", &json!({"error": e.text(store)})))
            }
        }
    });
}

fn create_folder(store: Store, parent: &str, name: &str) {
    let name = paths::safe_name(name);
    if name.is_empty() || name.starts_with('.') || name.ends_with(['.', ' ']) {
        store.toast(store.t("tree.bad_folder_name"));
        return;
    }
    let dir = format!("{parent}\\{name}");
    let parent = parent.to_string();
    spawn_local(async move {
        match engine::call("folder_create", json!({"path": dir})).await {
            Ok(_) => {
                store.open.update(|m| {
                    m.insert(parent, true);
                    m.insert(dir, true);
                });
                store.files_changed();
                store.toast(store.tp("tree.folder_created", &json!({"name": name})));
            }
            Err(e) => {
                store.toast(store.tp("common.create_failed", &json!({"error": e.text(store)})))
            }
        }
    });
}

/// Every folder of a vault with its vault-relative label, depth first.
async fn folders(vault: &Vault) -> Vec<(String, String)> {
    let mut out = vec![(String::new(), vault.path.clone())];
    let mut pending = vec![(String::new(), vault.path.clone())];
    while let Some((rel, dir)) = pending.pop() {
        let entries = engine::call_as::<Vec<Entry>>("files_list", json!({"dir": dir}))
            .await
            .unwrap_or_default();
        for e in entries.into_iter().filter(|e| e.dir) {
            let label = if rel.is_empty() {
                e.name.clone()
            } else {
                format!("{rel}/{}", e.name)
            };
            out.push((label.clone(), e.path.clone()));
            pending.push((label, e.path));
        }
    }
    out
}

/// Offers the folders an item can move into.
fn pick_target(store: Store, abs: String, kind: ItemKind) {
    let Some(vault) = store
        .vaults
        .with_untracked(|v| paths::vault_of(v, &abs).cloned())
    else {
        return;
    };
    spawn_local(async move {
        let here = paths::dirname(&abs).to_lowercase();
        let inside = format!("{}\\", abs.to_lowercase());
        let root_label = store.t("tree.vault_root");
        let choices: Vec<Choice> = folders(&vault)
            .await
            .into_iter()
            .filter(|(_, dir)| {
                let d = dir.to_lowercase();
                d != here
                    && !(kind == ItemKind::Folder
                        && (d == abs.to_lowercase() || format!("{d}\\").starts_with(&inside)))
            })
            .take(MAX_TARGETS)
            .map(|(label, dir)| Choice {
                label: if label.is_empty() {
                    root_label.clone()
                } else {
                    label
                },
                sub: String::new(),
                action: ChoiceAction::PlanMove(
                    abs.clone(),
                    format!("{dir}\\{}", paths::basename(&abs)),
                ),
            })
            .collect();
        let prompt = store.tp("tree.move_target", &json!({"name": paths::basename(&abs)}));
        store.modal.set(Some(ModalKind::Choose { prompt, choices }));
    });
}

/// Carries out a fixed choice from the modal box.
pub fn on_choice(store: Store, action: ChoiceAction) {
    match action {
        ChoiceAction::PlanMove(source, target) => plan_move(store, source, target),
        ChoiceAction::ApplyMove(source, target) => apply_move(store, source, target),
        ChoiceAction::Cancel => {}
    }
}

/// Plans a rename or move and asks for confirmation with what it will change.
fn plan_move(store: Store, source: String, target: String) {
    let Some(vault) = store
        .vaults
        .with_untracked(|v| paths::vault_of(v, &source).cloned())
    else {
        return;
    };
    spawn_local(async move {
        let args = json!({"vault": {"name": vault.name, "path": vault.path}, "source": source, "target": target});
        let plan = match engine::call_as::<MovePlan>("files_move_plan", args).await {
            Ok(p) => p,
            Err(e) => {
                store.toast(e.text(store));
                return;
            }
        };
        let summary = store.tp(
            "move.summary",
            &json!({"notes": plan.notes, "links": plan.links, "changed": plan.changed.len()}),
        );
        let confirm = store.tp(
            "move.confirm",
            &json!({"from": paths::basename(&source), "to": paths::relative(&vault.path, &target)}),
        );
        let choices = vec![
            Choice {
                label: confirm,
                sub: summary.clone(),
                action: ChoiceAction::ApplyMove(source, target),
            },
            Choice {
                label: store.t("common.cancel"),
                sub: String::new(),
                action: ChoiceAction::Cancel,
            },
        ];
        store.modal.set(Some(ModalKind::Choose {
            prompt: summary,
            choices,
        }));
    });
}

fn apply_move(store: Store, source: String, target: String) {
    let Some(vault) = store
        .vaults
        .with_untracked(|v| paths::vault_of(v, &source).cloned())
    else {
        return;
    };
    store.save_all();
    spawn_local(async move {
        let args = json!({"vault": {"name": vault.name, "path": vault.path}, "source": source, "target": target});
        let plan = engine::call_as::<MovePlan>("files_move_plan", args.clone())
            .await
            .unwrap_or_default();
        match engine::call_as::<MoveDone>("files_move_apply", args).await {
            Ok(done) => {
                storage::set_json(
                    storage::LAST_MOVE,
                    &json!({"manifest": done.manifest, "vault": vault.path, "source": source, "target": target}),
                );
                store.after_move(&source, &target);
                store.toast(store.tp(
                    "move.done",
                    &json!({"notes": plan.notes, "links": plan.links}),
                ));
            }
            Err(e) => store.toast(store.tp("move.failed", &json!({"error": e.text(store)}))),
        }
    });
}

/// Undoes the last rename or move.
pub fn undo_move(store: Store) {
    let last = storage::json(storage::LAST_MOVE);
    let (Some(manifest), Some(source), Some(target)) = (
        last["manifest"].as_str(),
        last["source"].as_str().or_else(|| last["kaynak"].as_str()),
        last["target"].as_str().or_else(|| last["hedef"].as_str()),
    ) else {
        store.toast(store.t("move.nothing_to_undo"));
        return;
    };
    let (manifest, source, target) = (manifest.to_string(), source.to_string(), target.to_string());
    spawn_local(async move {
        match engine::call_as::<MoveUndone>("files_move_undo", json!({"manifest": manifest})).await
        {
            Ok(r) => {
                storage::set_json(storage::LAST_MOVE, &serde_json::Value::Null);
                store.after_move(&target, &source);
                store.toast(store.tp(
                    "move.undone",
                    &json!({"notes": r.moved_back, "texts": r.texts}),
                ));
            }
            Err(e) => store.toast(store.tp("move.undo_failed", &json!({"error": e.text(store)}))),
        }
    });
}

/// Whether a choice matches the typed filter.
pub fn matches(choice: &Choice, query: &str) -> bool {
    switcher::fold(&choice.label).contains(&switcher::fold(query))
}

/// A vault the program set up (or found already there).
#[derive(Debug, Clone)]
pub struct OpenedVault {
    /// Its name.
    pub name: String,
    /// Its folder.
    pub folder: String,
}

/// Sets up a vault by name (folders and starting files, the same verb agents use) and reports it.
pub async fn open_vault(store: Store, name: &str) -> Option<OpenedVault> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    match engine::call_with(
        "vault_open",
        json!({"name": name}),
        json!({"actor": "owner"}),
    )
    .await
    {
        Ok(r) => {
            let opened = OpenedVault {
                name: r["vault"].as_str().unwrap_or(name).to_string(),
                folder: r["folder"].as_str().unwrap_or_default().to_string(),
            };
            let key = if r["created"] == serde_json::Value::Bool(true) {
                "vault.opened"
            } else {
                "vault.existed"
            };
            store.toast(store.tp(key, &json!({"name": opened.name})));
            store.files_changed();
            Some(opened)
        }
        Err(e) => {
            store.toast(store.tp("vault.open_failed", &json!({"error": e.text(store)})));
            None
        }
    }
}

/// Asks for a new vault's name; the new vault's status file opens.
pub fn ask_new_vault(store: Store) {
    store.modal.set(Some(ModalKind::Ask {
        prompt: store.t("vault.new_ask"),
        initial: String::new(),
        then: Answer::NewVault,
    }));
}

fn new_vault_answered(store: Store, name: String) {
    spawn_local(async move {
        if let Some(opened) = open_vault(store, &name).await {
            store.current_vault.set(opened.folder.clone());
            let status = paths::join(
                &opened.folder,
                &store.env.with_value(|e| e.status_file.clone()),
            );
            store.refresh_vaults_now().await;
            store.open_note(status);
        }
    });
}
