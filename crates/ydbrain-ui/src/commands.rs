//! Running the window's commands from the keyboard, the command palette and the ribbon: one path for all three.

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use ydbrain_ui_model::commands::{self, Command, Modifiers};

use crate::engine;
use crate::files;
use crate::store::{ModalKind, Mode, Pane, Side, Store, View};

/// The folder new notes and folders go to: the active note's folder, else the current vault.
fn target_folder(store: Store) -> Option<String> {
    store
        .current()
        .map(|d| ydbrain_ui_model::paths::dirname(&d.path).to_string())
        .or_else(|| Some(store.current_vault.get_untracked()).filter(|v| !v.is_empty()))
        .or_else(|| {
            store
                .vaults
                .with_untracked(|v| v.first().map(|x| x.path.clone()))
        })
}

/// Carries out a command.
pub fn run(store: Store, command: Command) {
    let has_note = store.active.get_untracked().is_some();
    match command {
        Command::Palette => store.modal.set(Some(ModalKind::Palette)),
        Command::QuickSwitch => store.modal.set(Some(ModalKind::Switcher(Pane::Main))),
        Command::OpenSide => store.modal.set(Some(ModalKind::Switcher(Pane::Side))),
        Command::CloseSide => store.close_side(),
        Command::NewNote | Command::NewFolder => match target_folder(store) {
            Some(dir) if command == Command::NewNote => files::ask_new_note(store, dir),
            Some(dir) => files::ask_new_folder(store, dir),
            None => store.toast(store.t("note.vault_first")),
        },
        Command::UndoMove => files::undo_move(store),
        Command::ViewSettings => store.show_view(View::Settings),
        Command::ViewBrain | Command::VaultsTreeGraph => store.show_view(View::Brain),
        Command::ViewBoard => store.show_view(View::Board),
        Command::ViewGraph => store.show_view(View::Graph),
        Command::NewVault => files::ask_new_vault(store),
        Command::SearchAll => {
            store.view.set(None);
            store.layout.update(|l| l.side.open = true);
            request_animation_frame(|| {
                if let Some(q) = document()
                    .get_element_by_id("q")
                    .and_then(|e| wasm_bindgen::JsCast::dyn_into::<web_sys::HtmlElement>(e).ok())
                {
                    let _ = q.focus();
                }
            });
        }
        Command::LocalGraph if has_note => store.show_view(View::LocalGraph),
        Command::Shortcuts => store.view.set(Some(View::Settings)),
        Command::ToggleSide => store.toggle_panel(Side::Left),
        Command::ToggleProps => store.toggle_panel(Side::Right),
        Command::Save => {
            if let Some(doc) = store.current() {
                store.save_now(doc);
            }
        }
        Command::CycleMode if has_note => store.set_mode(match store.mode.get_untracked() {
            Mode::Edit => Mode::View,
            Mode::View => Mode::Split,
            Mode::Split => Mode::Edit,
        }),
        Command::ModeEdit => store.set_mode(Mode::Edit),
        Command::ModeSplit => store.set_mode(Mode::Split),
        Command::ModeView => store.set_mode(Mode::View),
        Command::NextTab => store.next_tab(),
        Command::CloseTab => {
            if let Some(i) = store.active.get_untracked() {
                store.close_tab(i);
            }
        }
        Command::ToggleTheme => store.toggle_theme(),
        Command::Rescan => {
            store.files_changed();
            store.toast(store.t("common.refreshed"));
        }
        Command::OpenVaultsFolder => {
            spawn_local(async move {
                let _ = engine::call("open_folder", json!({})).await;
            });
        }
        _ => {}
    }
}

/// Global keys: the user's chords, then the defaults. While the modal is open its own input handles keys.
pub fn on_key(store: Store, e: &web_sys::KeyboardEvent) {
    if store.modal.get_untracked().is_some() || store.capturing_keys.get_untracked() {
        return;
    }
    let mut held = Modifiers::default();
    if e.ctrl_key() || e.meta_key() {
        held = held.with(Modifiers::CTRL);
    }
    if e.alt_key() {
        held = held.with(Modifiers::ALT);
    }
    if e.shift_key() {
        held = held.with(Modifiers::SHIFT);
    }
    let Some(pressed) = commands::chord(&e.key(), held) else {
        return;
    };
    let Some(command) = store.keymap.with_untracked(|k| k.command_for(&pressed)) else {
        return;
    };
    e.prevent_default();
    run(store, command);
}
