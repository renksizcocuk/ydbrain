//! The settings view (`#ayarview`): interface language, a desktop shortcut, every key binding in one place, and the
//! backup tab.
//! General commands take the user's own chord; the keys inside views are fixed and only listed.

use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use ydbrain_ui_model::commands::{self, Command, Modifiers, Refusal};

use crate::engine;
use crate::storage;
use crate::store::{Store, use_store};

/// Fixed keys inside the board, as (label key, keys); a key that is a language pack key is translated.
const BOARD_KEYS: [(&str, &str); 8] = [
    ("board.new_task", "C"),
    ("board.search", "/"),
    ("keys.board_status", "1 · 2 · 3 · 4"),
    ("board.drop_with_note", "5"),
    ("keys.peek", "keys.peek_keys"),
    ("keys.move_between", "keys.move_keys"),
    ("keys.save_peek", "Ctrl+Enter"),
    ("keys.close_cancel", "Esc"),
];

/// A text that may be a language pack key (`keys.peek_keys`) or a literal key name (`Ctrl+Enter`).
fn key_text(store: Store, text: &str) -> String {
    let is_key = text.contains('.')
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '.' || c == '_');
    if is_key {
        store.t(text)
    } else {
        text.to_string()
    }
}

/// The message for a refused chord.
fn refusal_text(store: Store, chord: &str, refusal: &Refusal) -> String {
    match refusal {
        Refusal::NeedsModifier => store.t("shortcut.needs_modifier"),
        Refusal::Taken(other) => store.tp(
            "shortcut.taken",
            &json!({"keys": chord, "command": store.t(&format!("cmd.{}", other.id()))}),
        ),
    }
}

#[component]
pub fn Settings() -> impl IntoView {
    let store = use_store();
    let filter = RwSignal::new(String::new());
    let message = RwSignal::new(None::<String>);
    let waiting = RwSignal::new(None::<Command>);
    let backup_tab = RwSignal::new(false);
    let assign = move |command: Command, chord: &str| {
        let mut keymap = store.keymap.get_untracked();
        match keymap.assign(command, chord) {
            Ok(()) => {
                storage::set_json(storage::KEYS, &keymap.to_json());
                store.keymap.set(keymap);
                message.set(None);
            }
            Err(refusal) => message.set(Some(refusal_text(store, chord, &refusal))),
        }
    };
    // while a button waits for a chord, the next key press is taken here and global keys pause
    let capture = window_event_listener(ev::keydown, move |e| {
        let Some(command) = waiting.get_untracked() else {
            return;
        };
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
        let Some(chord) = commands::chord(&e.key(), held) else {
            return;
        };
        e.prevent_default();
        e.stop_propagation();
        waiting.set(None);
        store.capturing_keys.set(false);
        match chord.as_str() {
            "Escape" => {}
            "Backspace" => assign(command, ""),
            _ => assign(command, &chord),
        }
    });
    on_cleanup(move || {
        capture.remove();
        store.capturing_keys.set(false);
    });
    let rows = move || {
        let wanted = filter.get().to_lowercase();
        let keymap = store.keymap.get();
        let listed: Vec<(usize, Command, String)> = commands::ALL
            .into_iter()
            .enumerate()
            .map(|(i, c)| (i, c, store.t(&format!("cmd.{}", c.id()))))
            .filter(|(_, c, label)| {
                let haystack = format!(
                    "{label} {} {}",
                    c.default_chord().unwrap_or_default(),
                    keymap.user_chord(*c).unwrap_or_default()
                );
                wanted.is_empty() || haystack.to_lowercase().contains(&wanted)
            })
            .collect();
        let count = listed.len();
        let items = listed
            .into_iter()
            .map(|(i, command, label)| {
                let user = keymap.user_chord(command).map(str::to_string);
                let shown = user.clone().or_else(|| command.default_chord().map(str::to_string));
                let default_note = user.as_ref().and(command.default_chord()).map(|d| view! { <div class="settings-desc">{store.tp("keys.default", &json!({"keys": d}))}</div> });
                let chord = shown.map(|c| view! { <kbd class="shortcut-key">{c}</kbd>" " });
                let button_text = move || {
                    if waiting.get() == Some(command) {
                        store.t("keys.press")
                    } else if store.keymap.with(|k| k.user_chord(command).is_some()) {
                        store.t("keys.change")
                    } else {
                        store.t("keys.assign")
                    }
                };
                let clear = user.is_some().then(|| view! { " "<button class="shortcut-remove" data-i=i title=store.t("keys.reset") aria-label=store.t("keys.reset") on:click=move |_| assign(command, "")>"✕"</button> });
                view! {
                    <div class="settings-item">
                        <div class="settings-info"><div class="settings-name">{label}</div>{default_note}</div>
                        <div class="settings-control">
                            {chord}
                            <button class="shortcut-run" data-i=i on:click=move |_| crate::commands::run(store, command)>{store.t("keys.run")}</button>" "
                            <button class="shortcut-keycap" data-i=i on:click=move |_| { waiting.set(Some(command)); store.capturing_keys.set(true); }>{button_text}</button>
                            {clear}
                        </div>
                    </div>
                }
            })
            .collect_view();
        let board_rows = BOARD_KEYS
            .iter()
            .filter(|(label, keys)| {
                let haystack = format!("{} {} {}", store.t("nav.board"), key_text(store, label), key_text(store, keys));
                wanted.is_empty() || haystack.to_lowercase().contains(&wanted)
            })
            .map(|(label, keys)| view! { <div class="settings-item"><div class="settings-info"><div class="settings-name">{key_text(store, label)}</div></div><div class="settings-control"><kbd class="shortcut-key">{key_text(store, keys)}</kbd></div></div> })
            .collect_view();
        view! {
            <div class="settings-group">
                <div class="settings-item settings-heading"><div class="settings-name">{store.t("keys.general")}" "<span class="settings-count">{store.tp("keys.commands", &json!({"count": count}))}</span></div></div>
                <div class="settings-items">{items}</div>
            </div>
            <div class="settings-group">
                <div class="settings-item settings-heading"><div class="settings-name">{store.t("nav.board")}</div></div>
                <div class="settings-items">{board_rows}</div>
            </div>
        }
    };
    let language = move |e: ev::Event| {
        store.save_all();
        storage::set_text(storage::LANGUAGE, &event_target_value(&e));
        let _ = window().location().reload();
    };
    let shortcut = move |_| {
        spawn_local(async move {
            match engine::call("desktop_shortcut", json!({})).await {
                Ok(_) => store.toast(store.t("settings.shortcut_created")),
                Err(e) => store
                    .toast(store.tp("settings.shortcut_failed", &json!({"error": e.text(store)}))),
            }
        });
    };
    let current = store.tr.with_value(|t| t.tag().to_string());
    let languages = store
        .languages
        .get_value()
        .into_iter()
        .map(|(tag, name)| {
            let selected = tag == current;
            view! { <option value=tag selected=selected>{name}</option> }
        })
        .collect_view();
    view! {
        <div id="settings-view">
            <div class="vhead">
                <b>{store.t("nav.settings")}</b>
                <span class="settings-tabs">
                    <a data-tab-keys class:on=move || !backup_tab.get() on:click=move |_| backup_tab.set(false)>{store.t("cmd.shortcuts")}</a>
                    <a data-tab-backup class:on=move || backup_tab.get() on:click=move |_| backup_tab.set(true)>{store.t("backup.title")}</a>
                </span>
                <span class="sp"></span>
                <label class="settings-language">{store.t("settings.language")}" "<select data-lang on:change=language>{languages}</select></label>
                <button data-desktop on:click=shortcut>{store.t("settings.desktop_shortcut")}</button>
                <button data-x on:click=move |_| store.view.set(None)>{store.t("common.close")}</button>
            </div>
            <div class="vbody">
                {move || backup_tab.get().then(|| view! { <div class="sek settings-root"><crate::backup::BackupSettings/></div> })}
                <div class="sek shortcuts-section settings-root" style:display=move || if backup_tab.get() { "none" } else { "" }>
                    <div class="settings-group">
                        <div class="settings-item">
                            <div class="settings-info"><div class="settings-desc">{store.t("keys.intro")}</div></div>
                            <div class="settings-control"><input class="shortcut-query" placeholder=store.t("keys.search") on:input=move |e| filter.set(event_target_value(&e))/></div>
                        </div>
                        <div class="settings-item settings-message" style:display=move || if message.with(Option::is_some) { "" } else { "none" }>
                            <div class="settings-desc settings-message-text settings-error">{move || message.get().unwrap_or_default()}</div>
                        </div>
                    </div>
                    {rows}
                </div>
            </div>
        </div>
    }
}
