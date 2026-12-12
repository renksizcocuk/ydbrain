//! The modal box (`#modal`): one input and a list. It serves the quick switcher, the command palette, questions
//! (Enter answers) and fixed choices such as a confirmation or a target folder.

use leptos::html;
use leptos::prelude::*;
use ydbrain_ui_model::commands::{self, Command};
use ydbrain_ui_model::paths;
use ydbrain_ui_model::switcher::{self, Candidate};
use ydbrain_ui_model::types::Vault;

use crate::files;
use crate::store::{ChoiceAction, ModalKind, Pane, Store, use_store};

/// One row of the list and what choosing it does.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    label: String,
    sub: String,
    action: RowAction,
}

#[derive(Debug, Clone, PartialEq)]
enum RowAction {
    Open(String, Pane),
    Run(Command),
    Choose(ChoiceAction),
}

/// The notes of every vault as the quick switcher offers them.
fn switcher_rows(store: Store, query: &str, pane: Pane) -> Vec<Row> {
    let all: Vec<(Vault, Candidate)> = store
        .vaults
        .get()
        .iter()
        .flat_map(|v| {
            store
                .index_of(v)
                .map(|ix| {
                    ix.notes
                        .iter()
                        .map(|n| {
                            (
                                v.clone(),
                                Candidate {
                                    name: n.name.clone(),
                                    rel: n.rel.clone(),
                                },
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .collect();
    let names: Vec<Candidate> = all.iter().map(|(_, c)| c.clone()).collect();
    switcher::rank(query, &names)
        .into_iter()
        .map(|i| {
            let (vault, c) = &all[i];
            Row {
                label: c.name.clone(),
                sub: format!("{} / {}", vault.name, c.rel),
                action: RowAction::Open(paths::join(&vault.path, &c.rel), pane),
            }
        })
        .collect()
}

/// The commands whose name contains the query.
fn palette_rows(store: Store, query: &str) -> Vec<Row> {
    let wanted = switcher::fold(query);
    let keymap = store.keymap.get();
    commands::ALL
        .into_iter()
        .map(|c| (c, store.t(&format!("cmd.{}", c.id()))))
        .filter(|(_, label)| switcher::fold(label).contains(&wanted))
        .map(|(c, label)| Row {
            label,
            sub: keymap.chord_of(c).unwrap_or_default().to_string(),
            action: RowAction::Run(c),
        })
        .collect()
}

fn rows(store: Store, kind: Option<&ModalKind>, query: &str) -> Vec<Row> {
    match kind {
        Some(ModalKind::Switcher(pane)) => switcher_rows(store, query, *pane),
        Some(ModalKind::Palette) => palette_rows(store, query),
        Some(ModalKind::Choose { choices, .. }) => choices
            .iter()
            .filter(|c| files::matches(c, query))
            .map(|c| Row {
                label: c.label.clone(),
                sub: c.sub.clone(),
                action: RowAction::Choose(c.action.clone()),
            })
            .collect(),
        Some(ModalKind::Ask { .. }) | None => Vec::new(),
    }
}

fn run(store: Store, action: RowAction) {
    match action {
        RowAction::Open(path, Pane::Main) => store.open_note(path),
        RowAction::Open(path, Pane::Side) => store.open_side(path),
        RowAction::Run(command) => crate::commands::run(store, command),
        RowAction::Choose(choice) => files::on_choice(store, choice),
    }
}

#[component]
pub fn Modal() -> impl IntoView {
    let store = use_store();
    let query = RwSignal::new(String::new());
    let selected = RwSignal::new(0_usize);
    let input: NodeRef<html::Input> = NodeRef::new();
    let list = Memo::new(move |_| {
        store
            .modal
            .with(|k| query.with(|q| rows(store, k.as_ref(), q)))
    });
    // a newly opened box starts empty (a question starts with its suggested text, selected)
    Effect::new(move || {
        let initial = store.modal.with(|k| match k {
            Some(ModalKind::Ask { initial, .. }) => Some(initial.clone()),
            Some(_) => Some(String::new()),
            None => None,
        });
        if let (Some(text), Some(el)) = (initial, input.get()) {
            el.set_value(&text);
            query.set(String::new());
            selected.set(0);
            let _ = el.focus();
            el.select();
        }
    });
    let placeholder = move || {
        store.modal.with(|k| match k {
            Some(ModalKind::Palette) => store.t("cmd.prompt"),
            Some(ModalKind::Ask { prompt, .. } | ModalKind::Choose { prompt, .. }) => {
                prompt.clone()
            }
            _ => store.t("switch.prompt"),
        })
    };
    let close = move || store.modal.set(None);
    let pick = move |i: usize| {
        let chosen = list.with_untracked(|r| r.get(i).cloned());
        close();
        if let Some(row) = chosen {
            run(store, row.action);
        }
    };
    let enter = move || {
        let asked = store.modal.with_untracked(|k| match k {
            Some(ModalKind::Ask { then, .. }) => Some(then.clone()),
            _ => None,
        });
        match asked {
            Some(then) => {
                let text = input
                    .get_untracked()
                    .map(|el| el.value())
                    .unwrap_or_default();
                close();
                files::on_answer(store, then, &text);
            }
            None => pick(selected.get_untracked()),
        }
    };
    let on_keydown = move |e: web_sys::KeyboardEvent| match e.key().as_str() {
        "Escape" => {
            e.prevent_default();
            close();
        }
        "ArrowDown" => {
            e.prevent_default();
            selected.update(|s| *s = (*s + 1).min(list.with_untracked(Vec::len).saturating_sub(1)));
        }
        "ArrowUp" => {
            e.prevent_default();
            selected.update(|s| *s = s.saturating_sub(1));
        }
        "Enter" => {
            e.prevent_default();
            enter();
        }
        _ => {}
    };
    let items = move || {
        list.get()
            .into_iter()
            .enumerate()
            .map(|(i, row)| {
                let sub = (!row.sub.is_empty()).then(|| view! { <em>{row.sub.clone()}</em> });
                view! { <div class="mi" class:on=move || selected.get() == i data-i=i on:click=move |_| pick(i)><span>{row.label}</span>{sub}</div> }
            })
            .collect_view()
    };
    view! {
        <div id="modal" hidden=move || store.modal.with(Option::is_none) on:mousedown=move |e| { if e.target() == e.current_target() { close(); } }>
            <div id="mbox">
                <input id="minput" spellcheck="false" node_ref=input placeholder=placeholder on:input=move |e| { query.set(event_target_value(&e)); selected.set(0); } on:keydown=on_keydown/>
                <div id="mlist">{items}</div>
            </div>
        </div>
    }
}
