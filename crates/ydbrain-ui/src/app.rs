//! The window frame and its parts. The DOM ids and classes match the stylesheet and the window test: they are the
//! contract between the views, the CSS and the checks.

use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use ydbrain_ui_model::commands::Command;
use ydbrain_ui_model::layout;
use ydbrain_ui_model::paths;
use ydbrain_ui_model::switcher;
use ydbrain_ui_model::types::{Entry, SearchHit, SearchReply, Vault, field_text};

use crate::engine;
use crate::files;
use crate::icons;
use crate::modal::Modal;
use crate::store::{
    Answer, ContextMenu, Fold, ItemKind, Keep, ModalKind, Mode, Pane, Side, Store, View, use_store,
};

/// Indent per tree level, and the base indents of folders and files, in pixels.
const TREE_STEP: usize = 14;
const TREE_DIR_BASE: usize = 8;
const TREE_FILE_BASE: usize = 22;
/// Icon size in the ribbon and bars.
const ICON_SIZE: u32 = 18;
/// Most headings listed in the properties panel.
const MAX_HEADINGS: usize = 40;

/// The whole window.
#[component]
pub fn App(store: Store) -> impl IntoView {
    provide_context(store);
    provide_context(crate::brain::BrainState::new());
    store.refresh_vaults();
    store.restore_session();
    store.follow_disk();
    Effect::new(move || {
        let theme = store.theme.get();
        if let Some(root) = document().document_element() {
            let _ = root.set_attribute("data-theme", &theme);
        }
    });
    let keys = window_event_listener(ev::keydown, move |e| crate::commands::on_key(store, &e));
    // a press anywhere outside the context menu closes it
    let outside = window_event_listener(ev::mousedown, move |e| {
        use wasm_bindgen::JsCast;
        let in_menu = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|el| el.closest("#ctx").ok().flatten())
            .is_some();
        if !in_menu {
            store.menu.set(None);
        }
    });
    on_cleanup(move || {
        keys.remove();
        outside.remove();
    });
    let layout_style = move || {
        let l = store.layout.get();
        format!(
            "--w-side:{}px;--w-props:{}px",
            l.side.shown_width(),
            l.props.shown_width()
        )
    };
    view! {
        <div id="app" style=layout_style class:side-closed=move || !store.layout.get().side.open class:props-closed=move || !store.layout.get().props.open class:note-missing=move || store.active.get().is_none() class:view-open=move || store.view.get().is_some() class:view-left=move || matches!(store.view.get(), Some(View::Graph | View::LocalGraph))>
            <Ribbon/>
            <aside id="side"><div id="side-files" class="sidepane"><Search/></div></aside>
            <Resizer side=Side::Left/>
            <main id="main">
                <div id="top-bar">
                    <button data-act="toggle-side" class="top-panel" class:on=move || store.layout.get().side.open title=store.t("bar.toggle_side") on:click=move |_| store.toggle_panel(Side::Left) inner_html=icons::svg("panel-left", ICON_SIZE)></button>
                    <Tabs/>
                </div>
                <Bar/>
                <div id="content" class:has-p2=move || store.side.with(Option::is_some)>
                    <Show when=move || store.active.get().is_none()><Welcome/></Show>
                    <Editor/>
                    <SidePane/>
                    <Overlay/>
                </div>
            </main>
            <Resizer side=Side::Right/>
            <aside id="props"><Properties/></aside>
        </div>
        <Modal/>
        <Menu/>
        <div id="toast" hidden=move || store.toast.get().is_none()>{move || store.toast.get().unwrap_or_default()}</div>
    }
}

/// Width change of one arrow key press, and with Shift.
const KEY_STEP: i64 = 16;
const KEY_STEP_LARGE: i64 = 64;

/// A panel edge: drag to resize, arrow keys step, Home or a double click resets.
#[component]
fn Resizer(side: Side) -> impl IntoView {
    let store = use_store();
    let (id, label, limits) = match side {
        Side::Left => ("resizer-side", "layout.left_width", layout::SIDE),
        Side::Right => ("resizer-props", "layout.right_width", layout::PROPS),
    };
    let width = move || {
        store
            .layout
            .with(|l| if side == Side::Left { l.side } else { l.props })
    };
    // dragging the left edge to the right widens the left panel; the right panel grows the other way
    let direction = if side == Side::Left { 1 } else { -1 };
    let drag = StoredValue::new(None::<(i32, i64)>);
    let dragging = RwSignal::new(false);
    let moves = window_event_listener(ev::mousemove, move |e| {
        if let Some((x0, w0)) = drag.get_value() {
            store.set_width(
                side,
                w0 + direction * i64::from(e.client_x() - x0),
                Keep::Show,
            );
        }
    });
    let ups = window_event_listener(ev::mouseup, move |_| {
        if drag.get_value().is_some() {
            drag.set_value(None);
            dragging.set(false);
            store.set_width(side, width().width, Keep::Store);
        }
    });
    on_cleanup(move || {
        moves.remove();
        ups.remove();
    });
    let start = move |e: web_sys::MouseEvent| {
        if e.button() != 0 || !width().open {
            return;
        }
        e.prevent_default();
        drag.set_value(Some((e.client_x(), width().width)));
        dragging.set(true);
    };
    let on_key = move |e: web_sys::KeyboardEvent| {
        let step = if e.shift_key() {
            KEY_STEP_LARGE
        } else {
            KEY_STEP
        };
        let w = width().width;
        let next = match e.key().as_str() {
            "ArrowRight" => w + direction * step,
            "ArrowLeft" => w - direction * step,
            "Home" => limits.default,
            _ => return,
        };
        e.prevent_default();
        store.set_width(side, next, Keep::Store);
    };
    view! {
        <div id=id class="rz" class:on=move || dragging.get() tabindex="0" role="separator" aria-orientation="vertical" aria-label=store.t(label)
            aria-valuemin=limits.min aria-valuemax=limits.max aria-valuenow=move || width().width title=store.t("layout.resize_hint")
            on:mousedown=start on:dblclick=move |_| store.set_width(side, limits.default, Keep::Store) on:keydown=on_key></div>
    }
}

#[component]
fn Ribbon() -> impl IntoView {
    let store = use_store();
    let button = move |view: View, title: &str, icon: &str| {
        let on = move || store.view.get().is_some_and(|v| v.act() == view.act());
        view! { <button data-act=view.act() class:on=on title=store.t(title) on:click=move |_| store.show_view(view) inner_html=icons::svg(icon, ICON_SIZE)></button> }
    };
    view! {
        <nav id="ribbon">
            {button(View::Brain, "nav.brain", "brain")}
            {button(View::Board, "nav.board", "square-kanban")}
            <button data-act="graph" class:on=move || matches!(store.view.get(), Some(View::Graph | View::LocalGraph)) title=store.t("nav.vaults") on:click=move |_| crate::graph::ribbon_press(store) inner_html=icons::svg("network", ICON_SIZE)></button>
            <span class="sp"></span>
            {button(View::Settings, "nav.settings", "settings")}
            <button data-act="theme" title=store.t("nav.theme") on:click=move |_| store.toggle_theme() inner_html=icons::svg("sun-moon", ICON_SIZE)></button>
        </nav>
    }
}

/// The view shown over the editor.
#[component]
fn Overlay() -> impl IntoView {
    let store = use_store();
    move || match store.view.get() {
        Some(View::Settings) => view! { <crate::settings::Settings/> }.into_any(),
        Some(View::Brain) => view! { <crate::brain::Brain/> }.into_any(),
        Some(View::Board) => view! { <crate::board::BoardView/> }.into_any(),
        Some(View::Graph) => {
            view! { <crate::graph::GraphView scope=crate::graph::Scope::All/> }.into_any()
        }
        Some(View::LocalGraph) => {
            view! { <crate::graph::GraphView scope=crate::graph::Scope::Local/> }.into_any()
        }
        _ => ().into_any(),
    }
}

/// Pause after the last keystroke before searching.
const SEARCH_DELAY: std::time::Duration = std::time::Duration::from_millis(250);
/// Most search hits listed.
const SEARCH_LIMIT: usize = 40;

/// The search box over the file tree: with a query the hits replace the tree, without one the tree is back.
#[component]
fn Search() -> impl IntoView {
    let store = use_store();
    let query = RwSignal::new(String::new());
    let reply = RwSignal::new(None::<Result<SearchReply, String>>);
    let seq = StoredValue::new(0_u64);
    let timer = StoredValue::new(None::<TimeoutHandle>);
    let search = move |q: String| {
        let n = seq.get_value() + 1;
        seq.set_value(n);
        if q.trim().is_empty() {
            reply.set(None);
            return;
        }
        spawn_local(async move {
            let found = engine::call_as::<SearchReply>(
                "notes_search",
                json!({"query": q.trim(), "limit": SEARCH_LIMIT}),
            )
            .await
            .map_err(|e| e.text(store));
            if seq.get_value() == n {
                reply.set(Some(found));
            }
        });
    };
    let on_input = move |e: ev::Event| {
        let q = event_target_value(&e);
        query.set(q.clone());
        if let Some(h) = timer.get_value() {
            h.clear();
        }
        timer.set_value(set_timeout_with_handle(move || search(q), SEARCH_DELAY).ok());
    };
    let open = move |hit: &SearchHit| {
        store.vaults.with_untracked(|vs| {
            vs.iter()
                .find(|v| v.name == hit.vault)
                .map(|v| paths::join(&v.path, &hit.rel))
        })
    };
    let hits = move || {
        match reply.get() {
        None => ().into_any(),
        Some(Err(message)) => view! { <div class="mu pad">{message}</div> }.into_any(),
        Some(Ok(r)) => view! {
            <div class="mu pad">{store.tp("search.results", &json!({"count": r.total}))}</div>
            {r.hits.into_iter().map(|hit| {
                let target = open(&hit);
                view! { <div class="sr" data-sr=target.clone().unwrap_or_default() on:click=move |_| { if let Some(p) = target.clone() { store.open_note(p); } }><b>{hit.title.clone()}</b><em>{format!("{} / {}", hit.vault, hit.rel)}</em><div>{hit.excerpt}</div></div> }
            }).collect_view()}
        }.into_any(),
    }
    };
    let searching = move || !query.get().trim().is_empty();
    view! {
        <div id="dsearch"><input id="q" type="search" spellcheck="false" placeholder=store.t("search.all_vaults") on:input=on_input/></div>
        <div id="qres" hidden=move || !searching()>{hits}</div>
        <div id="dtree" hidden=searching><Tree/></div>
    }
}

#[component]
fn Tree() -> impl IntoView {
    let store = use_store();
    view! {
        <div class="sh">
            <b>{store.t("nav.vaults")}</b><span class="n">{move || store.vaults.with(Vec::len)}</span><span class="sp"></span>
            <button data-newvault title=store.t("tree.new_vault_hint") on:click=move |_| files::ask_new_vault(store)>"＋ "{store.t("tree.new_vault")}</button>
        </div>
        <For each=move || store.vaults.get() key=|v| v.path.clone() let:vault>
            <VaultNode vault=vault/>
        </For>
    }
}

#[component]
fn VaultNode(vault: Vault) -> impl IntoView {
    let store = use_store();
    let path = vault.path.clone();
    let open = {
        let path = path.clone();
        Memo::new(move |_| store.open.with(|m| m.get(&path).copied().unwrap_or(true)))
    };
    let count = {
        let vault = vault.clone();
        move || store.index_of(&vault).map_or(0, |ix| ix.notes.len())
    };
    let is_current = {
        let path = path.clone();
        move || store.current_vault.get() == path
    };
    let toggle = {
        let path = path.clone();
        move |_| {
            store.toggle_open(&path, Fold::Open);
            store.current_vault.set(path.clone());
        }
    };
    let dir = path.clone();
    let menu_path = path.clone();
    let plus_dir = path.clone();
    view! {
        <div class="vh" class:cur=is_current data-vault=path.clone() title=path on:click=toggle on:contextmenu=move |e| show_menu(store, &e, &menu_path, None)>
            <i class="ch" class:o=move || open.get()></i><span>{vault.name}</span><em>{count}</em>
            <NewNoteHere dir=plus_dir title_key="tree.new_note_root"/>
        </div>
        <Show when=move || open.get()>
            <Folder dir=dir.clone() depth=0/>
        </Show>
    }
}

#[component]
fn Folder(dir: String, depth: usize) -> impl IntoView {
    let store = use_store();
    let listing = LocalResource::new(move || {
        let dir = dir.clone();
        let _ = store.files_rev.get();
        async move {
            engine::call_as::<Vec<Entry>>("files_list", json!({"dir": dir}))
                .await
                .unwrap_or_default()
        }
    });
    move || {
        listing
            .get()
            .unwrap_or_default()
            .into_iter()
            .map(|entry| view! { <TreeEntry entry=entry depth=depth/> }.into_any())
            .collect_view()
    }
}

#[component]
fn TreeEntry(entry: Entry, depth: usize) -> impl IntoView {
    let store = use_store();
    let path = entry.path.clone();
    if entry.dir {
        let open = {
            let path = path.clone();
            Memo::new(move |_| store.open.with(|m| m.get(&path).copied().unwrap_or(false)))
        };
        let toggle = {
            let path = path.clone();
            move |_| store.toggle_open(&path, Fold::Closed)
        };
        let child = path.clone();
        let menu_path = path.clone();
        let plus_dir = path.clone();
        view! {
            <div class="tn dir" style:padding-left=format!("{}px", TREE_DIR_BASE + depth * TREE_STEP) data-dir=path on:click=toggle
                on:contextmenu=move |e| show_menu(store, &e, &menu_path, Some(ItemKind::Folder))>
                <i class="ch" class:o=move || open.get()></i>{entry.name}
                <NewNoteHere dir=plus_dir title_key="tree.new_note_here"/>
            </div>
            <Show when=move || open.get()>
                {
                    let child = child.clone();
                    move || view! { <Folder dir=child.clone() depth=depth + 1/> }.into_any()
                }
            </Show>
        }
        .into_any()
    } else {
        let on = {
            let path = path.clone();
            move || store.current().is_some_and(|d| d.path == path)
        };
        let open = path.clone();
        let menu_path = path.clone();
        let click = move |e: web_sys::MouseEvent| {
            if e.ctrl_key() || e.meta_key() {
                store.open_side(open.clone());
            } else {
                store.open_note(open.clone());
            }
        };
        view! {
            <div class="tn file" class:on=on style:padding-left=format!("{}px", TREE_FILE_BASE + depth * TREE_STEP) data-file=path on:click=click
                on:contextmenu=move |e| show_menu(store, &e, &menu_path, Some(ItemKind::File))>
                {paths::strip_md(&entry.name).to_string()}
            </div>
        }
        .into_any()
    }
}

#[component]
fn Tabs() -> impl IntoView {
    let store = use_store();
    let tabs = move || {
        store.docs.with(|docs| {
            docs.iter()
                .enumerate()
                .map(|(i, d)| {
                    let doc = d.clone();
                    let path = d.path.clone();
                    let title = format!("{} / {}", d.vault.name, d.rel);
                    let name = paths::note_name(&d.rel);
                    let press = move |e: web_sys::MouseEvent| {
                        if e.ctrl_key() || e.meta_key() {
                            store.open_side(path.clone());
                        } else {
                            store.switch_to(i);
                        }
                    };
                    view! {
                        <div class="tab" class:on=move || store.active.get() == Some(i) data-tab=i title=title on:mousedown=press>
                            <span>{name}{move || if doc.dirty() { " •" } else { "" }}</span>
                            <b data-close=i title=store.t("cmd.close_tab") aria-label=store.t("cmd.close_tab") on:mousedown=move |e| { e.stop_propagation(); store.close_tab(i); }>"×"</b>
                        </div>
                    }
                })
                .collect_view()
        })
    };
    view! { <div id="tabs">{tabs}</div> }
}

#[component]
fn Bar() -> impl IntoView {
    let store = use_store();
    let crumb = move || {
        store
            .current()
            .map(|d| format!("{} › {}", d.vault.name, d.rel))
            .unwrap_or_default()
    };
    let mode_link = move |mode: Mode, key: &str| {
        view! { <a data-mode=mode.name() class:on=move || store.mode.get() == mode on:click=move |_| store.set_mode(mode)>{store.t(key)}</a> }
    };
    view! {
        <div id="bar" hidden=move || store.active.get().is_none()>
            <span id="crumb">{crumb}</span><span class="sp"></span>
            <button id="localgraph" title=store.t("bar.local_graph_hint") on:click=move |_| crate::commands::run(store, Command::LocalGraph)>{store.t("bar.local_graph")}</button>
            <button id="p2open" title=store.t("bar.side_pane_hint") on:click=move |_| crate::commands::run(store, Command::OpenSide)>{store.t("bar.side_pane")}</button>
            <span class="seg">{mode_link(Mode::Edit, "mode.edit")}{mode_link(Mode::Split, "mode.split")}{mode_link(Mode::View, "mode.view")}</span>
            <button id="save" title=store.t("common.save") on:click=move |_| { if let Some(d) = store.current() { store.save_now(d); } }>{store.t("common.save")}</button>
            <span id="state">{move || store.state.get()}</span>
            <button data-act="toggle-props" class="board-toggle" class:on=move || store.layout.get().props.open title=store.t("bar.toggle_props") on:click=move |_| store.toggle_panel(Side::Right) inner_html=icons::svg("panel-right", ICON_SIZE)></button>
        </div>
    }
}

#[component]
fn Welcome() -> impl IntoView {
    let store = use_store();
    let cards = move || {
        store
            .vaults
            .get()
            .into_iter()
            .map(|v| {
                let count = {
                    let v = v.clone();
                    move || store.tp("welcome.notes", &json!({"count": store.index_of(&v).map_or(0, |ix| ix.notes.len())}))
                };
                let home = paths::join(&v.path, "Ana Sayfa.md");
                view! { <div class="vc" data-vault=v.path on:click=move |_| store.open_note(home.clone())><b>{v.name.clone()}</b><em>{count}</em></div> }
            })
            .collect_view()
    };
    view! {
        <div id="welcome">
            <div class="wel">
                <h1>"YDBrain"</h1>
                <p class="mu">{store.t("welcome.tagline")}</p>
                <h3>{store.t("nav.vaults")}" "<span class="n">{move || store.vaults.with(Vec::len)}</span></h3>
                {cards}
                {move || store.vaults.with(Vec::is_empty).then(|| view! { <p class="mu">{store.tp("tree.no_vaults", &json!({"folder": store.env.with_value(|e| e.vaults.clone())}))}</p> })}
                <p class="mu">{store.t("welcome.shortcuts")}" "<a data-shortcut on:click=move |_| crate::commands::run(store, Command::Shortcuts)>{format!("{} › {}", store.t("nav.settings"), store.t("cmd.shortcuts"))}</a></p>
            </div>
        </div>
    }
}

#[component]
fn Editor() -> impl IntoView {
    let store = use_store();
    let textarea: NodeRef<html::Textarea> = NodeRef::new();
    // the text area is set only when another note becomes active, so typing keeps the caret
    Effect::new(move || {
        let _ = store.reloaded.get();
        let doc = store.current();
        if let (Some(el), Some(doc)) = (textarea.get(), doc) {
            el.set_value(&doc.text.get_untracked());
            if store.mode.get_untracked() != Mode::View {
                let _ = el.focus();
            }
        }
    });
    view! {
        <div id="editor" class=move || format!("mode-{}", store.mode.get().name()) hidden=move || store.active.get().is_none()>
            <textarea id="ed" spellcheck="false" node_ref=textarea on:input=move |e| store.edited(event_target_value(&e)) on:keydown=move |e| indent_on_tab(store, &e, textarea)></textarea>
            <div id="pv" inner_html=move || store.preview.get() on:click=move |e| preview_click(store, &e, Pane::Main)></div>
        </div>
    }
}

/// A click in the preview opens the linked note.
fn preview_click(store: Store, e: &web_sys::MouseEvent, pane: Pane) {
    use wasm_bindgen::JsCast;
    let Some(target) = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    if let Some(url) = target
        .closest("[data-ext]")
        .ok()
        .flatten()
        .and_then(|l| l.get_attribute("data-ext"))
    {
        store.toast(store.tp("link.offline", &json!({"url": url})));
        return;
    }
    let Some(name) = target
        .closest("[data-wl]")
        .ok()
        .flatten()
        .and_then(|l| l.get_attribute("data-wl"))
    else {
        return;
    };
    let doc = if pane == Pane::Side {
        store.side.get_untracked()
    } else {
        store.current()
    };
    let Some(doc) = doc else { return };
    let Some(index) = store.index_of(&doc.vault) else {
        return;
    };
    let key = switcher::fold(&name);
    let mut found: Vec<_> = index
        .notes
        .iter()
        .filter(|n| {
            switcher::fold(&n.name) == key
                || switcher::fold(paths::strip_md(&n.rel)).ends_with(&key)
        })
        .collect();
    let here = paths::parent(&doc.rel).to_string();
    found.sort_by_key(|n| (paths::parent(&n.rel) != here, n.rel.len()));
    let Some(note) = found.first() else {
        // a broken link offers to create the note next to this one
        let dir = paths::dirname(&doc.path).to_string();
        store.modal.set(Some(ModalKind::Ask {
            prompt: store.t("note.create_from_link"),
            initial: name,
            then: Answer::NewNote(dir),
        }));
        return;
    };
    let abs = paths::join(&doc.vault.path, &note.rel);
    let ctrl = e.ctrl_key() || e.meta_key();
    // in the main pane Ctrl opens beside it; in the side pane a plain click stays there
    if (pane == Pane::Side) != ctrl {
        store.open_side(abs)
    } else {
        store.open_note(abs)
    }
}

#[component]
fn Properties() -> impl IntoView {
    let store = use_store();
    let body = move || {
        let Some(doc) = store.current() else {
            return view! { <div class="ph">{store.t("props.title")}</div><div class="mu pad">{store.t("props.open_note")}</div> }.into_any();
        };
        let fields: Vec<(String, String)> = store
            .fields
            .with(|f| f.iter().map(|(k, v)| (k.clone(), field_text(v))).collect());
        let empty = fields
            .is_empty()
            .then(|| view! { <div class="mu pad">{store.t("props.no_frontmatter")}</div> });
        let rows = fields.into_iter().map(|(k, v)| view! { <div class="pr"><label>{k}</label><span title=v>{v.clone()}</span></div> }).collect_view();
        let note = store
            .index_of(&doc.vault)
            .and_then(|ix| ix.notes.iter().find(|n| n.rel == doc.rel).cloned());
        let links = note.map(|n| {
            let list = |items: Vec<String>| items.into_iter().map(|rel| {
                let open = paths::join(&doc.vault.path, &rel);
                let click = move |e: web_sys::MouseEvent| if e.ctrl_key() || e.meta_key() { store.open_side(open.clone()) } else { store.open_note(open.clone()) };
                view! { <a class="lk" data-open=rel on:click=click>{paths::note_name(&rel)}<em>{paths::parent(&rel).to_string()}</em></a> }
            }).collect_view();
            let headings = n.headings.iter().take(MAX_HEADINGS).map(|h| view! { <div class="lk out">{h.clone()}</div> }).collect_view();
            view! {
                <div class="ph">{store.t("props.backlinks")}" "<span class="n">{n.backlinks.len()}</span></div>{list(n.backlinks.clone())}
                <div class="ph">{store.t("props.outlinks")}" "<span class="n">{n.outlinks.len()}</span></div>{list(n.outlinks.clone())}
                <BrokenLinks vault=doc.vault.path.clone() targets=n.broken.clone()/>
                <div class="ph">{store.t("props.headings")}</div>{headings}
            }
        });
        view! { <div class="ph">{store.t("props.title")}</div>{empty}{rows}{links} }.into_any()
    };
    view! { {body} }
}

/// Opens the context menu for a tree item (`kind` is `None` for a vault).
fn show_menu(store: Store, e: &web_sys::MouseEvent, abs: &str, kind: Option<ItemKind>) {
    e.prevent_default();
    e.stop_propagation();
    let items = files::menu_for(store, abs, kind);
    store.menu.set(Some(ContextMenu {
        x: e.client_x(),
        y: e.client_y(),
        items,
    }));
}

/// Width the context menu is kept away from the right edge, and the height of one entry, in pixels.
const MENU_WIDTH: i32 = 230;
const MENU_ITEM_HEIGHT: i32 = 32;
const MENU_PADDING: i32 = 16;

#[component]
fn Menu() -> impl IntoView {
    let store = use_store();
    let position = move || {
        store.menu.with(|m| {
            m.as_ref().map_or_else(String::new, |m| {
                let (width, height) = (
                    window()
                        .inner_width()
                        .ok()
                        .and_then(|w| w.as_f64())
                        .unwrap_or_default(),
                    window()
                        .inner_height()
                        .ok()
                        .and_then(|h| h.as_f64())
                        .unwrap_or_default(),
                );
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "window sizes in pixels fit in i32"
                )]
                let (width, height) = (width as i32, height as i32);
                let rows = i32::try_from(m.items.len()).unwrap_or(0);
                let x = m.x.min(width - MENU_WIDTH).max(0);
                let y =
                    m.y.min(height - MENU_ITEM_HEIGHT * rows - MENU_PADDING)
                        .max(0);
                format!("left:{x}px;top:{y}px")
            })
        })
    };
    let items = move || {
        store
            .menu
            .get()
            .map(|m| m.items)
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .map(|(i, item)| {
                let action = item.action.clone();
                view! { <div data-ci=i on:click=move |_| files::on_menu(store, action.clone())>{item.label}</div> }
            })
            .collect_view()
    };
    view! { <div id="ctx" hidden=move || store.menu.with(Option::is_none) style=position>{items}</div> }
}

/// The side pane: a second note next to the active one, read or edited, saved as typed.
#[component]
fn SidePane() -> impl IntoView {
    let store = use_store();
    let textarea: NodeRef<html::Textarea> = NodeRef::new();
    Effect::new(move || {
        let _ = store.side_shown.get();
        if let (Some(el), Some(doc)) = (textarea.get(), store.side.get_untracked()) {
            el.set_value(&doc.text.get_untracked());
        }
    });
    let title = move || {
        store.side.with(|s| {
            s.as_ref()
                .map(|d| format!("{} › {}", d.vault.name, d.rel))
                .unwrap_or_default()
        })
    };
    let mode_link = move |mode: Mode, key: &str| {
        view! { <a data-m2=mode.name() class:on=move || store.side_mode.get() == mode on:click=move |_| store.set_side_mode(mode)>{store.t(key)}</a> }
    };
    view! {
        <div id="pane2" hidden=move || store.side.with(Option::is_none) class=move || format!("m-{}", store.side_mode.get().name())>
            <div class="p2bar">
                <b id="p2title">{title}</b><span class="sp"></span>
                <span class="seg">{mode_link(Mode::Edit, "mode.edit")}{mode_link(Mode::View, "mode.view")}</span>
                <button id="p2close" title=store.t("bar.side_pane_close") on:click=move |_| store.close_side()>"×"</button>
            </div>
            <textarea id="ed2" spellcheck="false" node_ref=textarea on:input=move |e| store.side_edited(event_target_value(&e))></textarea>
            <div id="pv2" inner_html=move || store.side_preview.get() on:click=move |e| preview_click(store, &e, Pane::Side)></div>
        </div>
    }
}

/// The `＋` on a vault or folder row: a new note in that folder.
#[component]
fn NewNoteHere(dir: String, title_key: &'static str) -> impl IntoView {
    let store = use_store();
    let click = move |e: web_sys::MouseEvent| {
        e.stop_propagation();
        files::ask_new_note(store, dir.clone());
    };
    view! { <b class="plus" title=store.t(title_key) on:click=click>"＋"</b> }
}

/// Tab in the editor indents by two spaces instead of leaving the text area.
fn indent_on_tab(store: Store, e: &web_sys::KeyboardEvent, textarea: NodeRef<html::Textarea>) {
    const INDENT: &str = "  ";
    if e.key() != "Tab" || e.ctrl_key() || e.alt_key() || e.meta_key() {
        return;
    }
    e.prevent_default();
    let Some(el) = textarea.get_untracked() else {
        return;
    };
    let (start, end) = (
        el.selection_start().ok().flatten().unwrap_or(0),
        el.selection_end().ok().flatten().unwrap_or(0),
    );
    let _ = el.set_range_text_with_start_and_end_and_mode(INDENT, start, end, "end");
    store.edited(el.value());
}

/// Links that lead nowhere; links to a file in the vault (an embedded image) do not count.
#[component]
fn BrokenLinks(vault: String, targets: Vec<String>) -> impl IntoView {
    let store = use_store();
    let broken = LocalResource::new(move || {
        let (vault, targets) = (vault.clone(), targets.clone());
        async move {
            let mut left = Vec::new();
            for t in targets {
                let is_file = t.rsplit_once('.').is_some_and(|(_, ext)| {
                    (2..=5).contains(&ext.len())
                        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
                        && !ext.eq_ignore_ascii_case("md")
                });
                let exists = is_file
                    && engine::call("files_find", json!({"vault_dir": vault, "name": t}))
                        .await
                        .is_ok_and(|r| !r.is_null());
                if !exists {
                    left.push(t);
                }
            }
            left
        }
    });
    move || {
        let list = broken.get().unwrap_or_default();
        (!list.is_empty()).then(|| {
            let rows = list.iter().map(|t| view! { <div class="lk bad">{t.clone()}</div> }).collect_view();
            view! { <div class="ph">{store.t("props.broken_links")}" "<span class="n">{list.len()}</span></div>{rows} }
        })
    }
}
