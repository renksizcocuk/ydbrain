//! The window's state, shared through context: fine-grained signals, changed only through the methods here.
//! Writes to a note are ordered (a save never overtakes the one before), and preview replies that arrive after a
//! newer edit are dropped.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value as Json, json};
use ydbrain_i18n::Translator;
use ydbrain_ui_model::commands::Keymap;
use ydbrain_ui_model::layout::{self, Layout, Panel};
use ydbrain_ui_model::types::{Env, FileInfo, FrontMatter, NotesIndex, Vault};
use ydbrain_ui_model::{paths, tabs};

use crate::engine;
use crate::storage;

/// Pause after the last keystroke before a note is saved.
const SAVE_DELAY: Duration = Duration::from_millis(800);
/// Pause after the last keystroke before the preview is rendered again.
const PREVIEW_DELAY: Duration = Duration::from_millis(120);
/// Pause after the last keystroke before the properties panel is read again.
const PROPS_DELAY: Duration = Duration::from_millis(400);
/// How often the shell's change counter is read.
const CHANGE_POLL: Duration = Duration::from_secs(1);
/// Without a watched folder, reload every this many polls.
const UNWATCHED_EVERY: u64 = 30;
/// File times within this many milliseconds count as unchanged.
const MTIME_SLACK: f64 = 1.0;
/// How long a message stays on screen.
const TOAST_TIME: Duration = Duration::from_millis(3200);
/// Prefix the shell serves vault files under.
pub const FILE_PREFIX: &str = "http://ydbrain.localhost/file?path=";

/// How the editor area shows a note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Text only.
    Edit,
    /// Text and preview side by side.
    Split,
    /// Preview only.
    View,
}

impl Mode {
    /// The stored and class name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Split => "split",
            Self::View => "view",
        }
    }

    fn from_name(name: &str) -> Self {
        match name {
            "edit" => Self::Edit,
            "view" => Self::View,
            _ => Self::Split,
        }
    }
}

/// An open note.
#[derive(Debug, Clone)]
pub struct Doc {
    /// Absolute path.
    pub path: String,
    /// Its vault.
    pub vault: Vault,
    /// Vault-relative path.
    pub rel: String,
    /// Current text.
    pub text: RwSignal<String>,
    /// Text last written to disk.
    pub saved: RwSignal<String>,
    /// File time of the last read or write.
    pub mtime: RwSignal<f64>,
}

impl Doc {
    /// Whether the text differs from the file.
    pub fn dirty(&self) -> bool {
        self.text.with(|t| self.saved.with(|s| t != s))
    }
}

/// Whether a tree node starts open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    /// Open until closed (vaults).
    Open,
    /// Closed until opened (folders).
    Closed,
}

/// A side panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The files panel.
    Left,
    /// The properties panel.
    Right,
}

/// Whether a change is stored for the next run (a drag stores only when it ends).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keep {
    /// Store it now.
    Store,
    /// Show it only.
    Show,
}

/// What the modal box shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModalKind {
    /// Pick a note by name, for a tab or for the side pane.
    Switcher(Pane),
    /// Pick a command by name.
    Palette,
    /// Ask for a text; Enter answers.
    Ask {
        /// The question, shown as the placeholder.
        prompt: String,
        /// The text the box starts with.
        initial: String,
        /// What the answer is for.
        then: Answer,
    },
    /// Pick one of fixed choices (a confirmation, a target folder).
    Choose {
        /// The question or summary, shown as the placeholder.
        prompt: String,
        /// The choices.
        choices: Vec<Choice>,
    },
}

/// Which pane a note opens in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    /// A tab of the main editor.
    Main,
    /// The side pane.
    Side,
}

/// A file or a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    /// A note file.
    File,
    /// A folder.
    Folder,
}

/// What an answer in the question box is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The name of a new folder in this folder.
    NewFolder(String),
    /// The name of a new note in this folder.
    NewNote(String),
    /// The new name of a file or folder.
    Rename(String, ItemKind),
    /// An answer for the brain view.
    Brain(crate::brain::BrainAsk),
    /// The name of a new vault.
    NewVault,
}

/// A fixed choice in the modal box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// Main text.
    pub label: String,
    /// Smaller second text.
    pub sub: String,
    /// What choosing it does.
    pub action: ChoiceAction,
}

/// A view shown over the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// The board of tasks.
    Board,
    /// The brain view: status, decisions, inbox, guide.
    Brain,
    /// The graph of every vault.
    Graph,
    /// The graph around the active note.
    LocalGraph,
    /// The settings.
    Settings,
}

impl View {
    /// The ribbon button's `data-act`.
    #[must_use]
    pub fn act(self) -> &'static str {
        match self {
            Self::Brain => "brain",
            Self::Board => "board",
            Self::Graph | Self::LocalGraph => "graph",
            Self::Settings => "settings",
        }
    }
}

/// A context menu at a screen position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMenu {
    /// Left edge, in pixels.
    pub x: i32,
    /// Top edge, in pixels.
    pub y: i32,
    /// The entries, in order.
    pub items: Vec<MenuItem>,
}

/// A context menu entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    /// Its text.
    pub label: String,
    /// What it does.
    pub action: MenuAction,
}

/// What a context menu entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    /// Open a note in the side pane.
    OpenSide(String),
    /// Ask for a new note's name in a folder.
    NewNote(String),
    /// Ask for a new folder's name in a folder.
    NewFolder(String),
    /// Ask for a new name.
    Rename(String, ItemKind),
    /// Pick a folder to move into.
    Move(String, ItemKind),
}

/// What a fixed choice does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChoiceAction {
    /// Plan moving `source` to `target` and ask for confirmation.
    PlanMove(String, String),
    /// Carry out a confirmed move.
    ApplyMove(String, String),
    /// Do nothing.
    Cancel,
}

/// The window's state.
#[derive(Debug, Clone, Copy)]
pub struct Store {
    /// The engine's environment.
    pub env: StoredValue<Env>,
    /// Languages with a pack: (tag, native name).
    pub languages: StoredValue<Vec<(String, String)>>,
    /// Whether the settings page is waiting for a key chord (global keys pause meanwhile).
    pub capturing_keys: RwSignal<bool>,
    /// Interface texts.
    pub tr: StoredValue<Arc<Translator>>,
    /// The vaults.
    pub vaults: RwSignal<Vec<Vault>>,
    /// The vault new notes go to.
    pub current_vault: RwSignal<String>,
    /// Open state of vaults and folders in the tree (a vault is open unless set to false).
    pub open: RwSignal<HashMap<String, bool>>,
    /// Bumped when the files on disk may have changed.
    pub files_rev: RwSignal<u64>,
    /// Note indexes by vault folder.
    pub index: RwSignal<HashMap<String, Arc<NotesIndex>>>,
    /// Open notes in tab order.
    pub docs: RwSignal<Vec<Doc>>,
    /// The active tab.
    pub active: RwSignal<Option<usize>>,
    /// Editor mode.
    pub mode: RwSignal<Mode>,
    /// Dark or light.
    pub theme: RwSignal<String>,
    /// Side panels.
    pub layout: RwSignal<Layout>,
    /// Rendered preview of the active note.
    pub preview: RwSignal<String>,
    /// Front matter of the active note.
    pub fields: RwSignal<serde_json::Map<String, Json>>,
    /// Save state shown in the bar.
    pub state: RwSignal<String>,
    /// The user's key chords over the defaults.
    pub keymap: RwSignal<Keymap>,
    /// The open modal, if any.
    pub modal: RwSignal<Option<ModalKind>>,
    /// The message on screen.
    pub toast: RwSignal<Option<String>>,
    /// Bumped when the active note was reloaded from disk (the editor then takes the new text).
    pub reloaded: RwSignal<u64>,
    /// The note in the side pane.
    pub side: RwSignal<Option<Doc>>,
    /// The side pane's mode (edit or view).
    pub side_mode: RwSignal<Mode>,
    /// Rendered preview of the side pane's note.
    pub side_preview: RwSignal<String>,
    /// Bumped when the side pane shows another note (its text area then takes the note's text).
    pub side_shown: RwSignal<u64>,
    /// The view shown over the editor, if any.
    pub view: RwSignal<Option<View>>,
    /// The open context menu.
    pub menu: RwSignal<Option<ContextMenu>>,
    preview_seq: StoredValue<u64>,
    side_seq: StoredValue<u64>,
    timers: StoredValue<Timers>,
    writes: StoredValue<Writes>,
}

/// Whether a write may overwrite a change made outside the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteMode {
    /// An automatic save: refuses when the file changed outside.
    Auto,
    /// The owner asked: writes anyway.
    Forced,
}

/// Pending note writes, run one at a time in order.
#[derive(Debug, Default)]
struct Writes {
    queue: VecDeque<(Doc, String, WriteMode)>,
    running: bool,
}

#[derive(Debug, Default)]
struct Timers {
    save: Option<TimeoutHandle>,
    preview: Option<TimeoutHandle>,
    props: Option<TimeoutHandle>,
    toast: Option<TimeoutHandle>,
    side_save: Option<TimeoutHandle>,
}

fn restart(slot: &mut Option<TimeoutHandle>, delay: Duration, run: impl FnOnce() + 'static) {
    if let Some(h) = slot.take() {
        h.clear();
    }
    *slot = set_timeout_with_handle(run, delay).ok();
}

/// The store from context.
pub fn use_store() -> Store {
    use_context::<Store>().unwrap_or_else(|| unreachable!("the store is provided at the root"))
}

impl Store {
    /// A store with the saved theme, layout and session settings.
    pub fn new(env: Env, tr: Translator, languages: Vec<(String, String)>) -> Self {
        let session = storage::json(storage::SESSION);
        let open = session["open"]
            .as_object()
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_bool()?)))
                    .collect()
            })
            .unwrap_or_default();
        let theme = if storage::json(storage::THEME) == "light" {
            "light"
        } else {
            "dark"
        };
        Self {
            env: StoredValue::new(env),
            languages: StoredValue::new(languages),
            capturing_keys: RwSignal::new(false),
            tr: StoredValue::new(Arc::new(tr)),
            vaults: RwSignal::new(Vec::new()),
            current_vault: RwSignal::new(String::new()),
            open: RwSignal::new(open),
            files_rev: RwSignal::new(0),
            index: RwSignal::new(HashMap::new()),
            docs: RwSignal::new(Vec::new()),
            active: RwSignal::new(None),
            mode: RwSignal::new(Mode::from_name(
                session["mode"].as_str().unwrap_or_default(),
            )),
            theme: RwSignal::new(theme.to_string()),
            layout: RwSignal::new(Layout::read(&storage::json(storage::LAYOUT))),
            preview: RwSignal::new(String::new()),
            fields: RwSignal::new(serde_json::Map::new()),
            state: RwSignal::new(String::new()),
            keymap: RwSignal::new(Keymap::read(&storage::json(storage::KEYS))),
            modal: RwSignal::new(None),
            toast: RwSignal::new(None),
            reloaded: RwSignal::new(0),
            side: RwSignal::new(None),
            side_mode: RwSignal::new(Mode::View),
            side_preview: RwSignal::new(String::new()),
            side_shown: RwSignal::new(0),
            view: RwSignal::new(None),
            menu: RwSignal::new(None),
            preview_seq: StoredValue::new(0),
            side_seq: StoredValue::new(0),
            timers: StoredValue::new(Timers::default()),
            writes: StoredValue::new(Writes::default()),
        }
    }

    /// An interface text.
    pub fn t(&self, key: &str) -> String {
        self.tr.with_value(|t| t.t(key, &Json::Null))
    }

    /// An interface text with placeholders.
    pub fn tp(&self, key: &str, params: &Json) -> String {
        self.tr.with_value(|t| t.t(key, params))
    }

    /// Shows a message for a while.
    pub fn toast(&self, message: String) {
        let toast = self.toast;
        toast.set(Some(message));
        self.timers
            .update_value(|t| restart(&mut t.toast, TOAST_TIME, move || toast.set(None)));
    }

    /// The active note.
    pub fn current(&self) -> Option<Doc> {
        let i = self.active.get()?;
        self.docs.with(|d| d.get(i).cloned())
    }

    /// The active note, read without subscribing.
    pub fn current_untracked_doc(&self) -> Option<Doc> {
        self.current_untracked()
    }

    fn current_untracked(&self) -> Option<Doc> {
        let i = self.active.get_untracked()?;
        self.docs.with_untracked(|d| d.get(i).cloned())
    }

    /// Follows changes on disk: the shell counts them; when the count moves (or, if the folder is not watched, on a slow
    /// timer) the vaults, indexes and tree are read again and open notes changed by another program are reloaded.
    pub fn follow_disk(&self) {
        let store = *self;
        let last = StoredValue::new(None::<u64>);
        let ticks = StoredValue::new(0_u64);
        set_interval(
            move || {
                spawn_local(async move {
                    let Ok(reply) = engine::call("changes", json!({})).await else {
                        return;
                    };
                    let count = reply["count"].as_u64();
                    let watching = reply["watching"].as_bool().unwrap_or(false);
                    ticks.update_value(|t| *t += 1);
                    let fallback = !watching && ticks.get_value().is_multiple_of(UNWATCHED_EVERY);
                    if last.get_value() != count || fallback {
                        last.set_value(count);
                        store.files_changed();
                    }
                });
            },
            CHANGE_POLL,
        );
    }

    /// Reads the vaults, indexes and tree again and reloads open notes that changed on disk.
    pub fn files_changed(&self) {
        self.refresh_vaults();
        self.index.set(HashMap::new());
        self.files_rev.update(|r| *r += 1);
        let store = *self;
        for doc in self.docs.get_untracked() {
            spawn_local(async move { store.reload_if_changed(doc).await });
        }
    }

    /// Reloads a note changed by another program; an unsaved note is kept and the change is reported instead.
    async fn reload_if_changed(self, doc: Doc) {
        let Ok(info) = engine::call_as::<FileInfo>("file_info", json!({"path": doc.path})).await
        else {
            return;
        };
        if info.mtime <= doc.mtime.get_untracked() + MTIME_SLACK {
            return;
        }
        if doc.dirty() {
            self.state.set(self.t("save.changed_outside_check"));
            return;
        }
        let Ok(text) = engine::call_as::<String>("note_read", json!({"path": doc.path})).await
        else {
            return;
        };
        doc.mtime.set(info.mtime);
        doc.saved.set(text.clone());
        doc.text.set(text);
        if self.current_untracked().is_some_and(|c| c.path == doc.path) {
            self.reloaded.update(|r| *r += 1);
            self.render_preview();
            self.read_fields();
            self.state.set(self.t("save.reloaded"));
        }
    }

    /// Lists the vaults again and waits for the list.
    pub async fn refresh_vaults_now(&self) {
        if let Ok(list) = engine::call_as::<Vec<Vault>>("vaults", json!({})).await {
            self.vaults.set(list);
        }
    }

    /// Lists the vaults again; when the list changed, the tree is redrawn.
    pub fn refresh_vaults(&self) {
        let (vaults, files_rev, index) = (self.vaults, self.files_rev, self.index);
        spawn_local(async move {
            if let Ok(list) = engine::call_as::<Vec<Vault>>("vaults", json!({})).await
                && vaults.with_untracked(|v| *v != list)
            {
                vaults.set(list);
                index.set(HashMap::new());
                files_rev.update(|r| *r += 1);
            }
        });
    }

    /// The note index of a vault, read once and kept until the files change.
    pub fn index_of(&self, vault: &Vault) -> Option<Arc<NotesIndex>> {
        if let Some(found) = self.index.with(|m| m.get(&vault.path).cloned()) {
            return Some(found);
        }
        let (index, vault) = (self.index, vault.clone());
        spawn_local(async move {
            if let Ok(ix) = engine::call_as::<NotesIndex>(
                "notes_index",
                json!({"name": vault.name, "dir": vault.path}),
            )
            .await
            {
                index.update(|m| {
                    m.insert(vault.path.clone(), Arc::new(ix));
                });
            }
        });
        None
    }

    /// Opens a note in a tab (or switches to its tab).
    pub fn open_note(&self, abs: String) {
        if let Some(i) = self
            .docs
            .with_untracked(|d| d.iter().position(|x| x.path == abs))
        {
            self.switch_to(i);
            return;
        }
        let Some(vault) = self
            .vaults
            .with_untracked(|v| paths::vault_of(v, &abs).cloned())
        else {
            self.toast(self.t("note.not_in_vault"));
            return;
        };
        let store = *self;
        spawn_local(async move {
            if let Some(doc) = store.load(vault, abs).await {
                if store
                    .side
                    .with_untracked(|s| s.as_ref().is_some_and(|x| x.path == doc.path))
                {
                    store.close_side();
                }
                store.docs.update(|d| d.push(doc));
                store.switch_to(store.docs.with_untracked(Vec::len) - 1);
            }
        });
    }

    /// Reads a note from disk; a failure is shown and gives `None`.
    async fn load(self, vault: Vault, abs: String) -> Option<Doc> {
        let text = match engine::call_as::<String>("note_read", json!({"path": abs})).await {
            Ok(t) => t,
            Err(e) => {
                self.toast(self.tp("note.open_failed", &json!({"error": e.text(self)})));
                return None;
            }
        };
        let mtime = engine::call_as::<FileInfo>("file_info", json!({"path": abs}))
            .await
            .map(|i| i.mtime)
            .unwrap_or_default();
        Some(Doc {
            rel: paths::relative(&vault.path, &abs),
            path: abs,
            vault,
            text: RwSignal::new(text.clone()),
            saved: RwSignal::new(text),
            mtime: RwSignal::new(mtime),
        })
    }

    /// Opens a note in the side pane, next to the active note (with no note open it opens as a tab).
    pub fn open_side(&self, abs: String) {
        if self.active.get_untracked().is_none() {
            self.open_note(abs);
            return;
        }
        if self.current_untracked().is_some_and(|c| c.path == abs) {
            self.toast(self.t("note.already_left"));
            return;
        }
        let Some(vault) = self
            .vaults
            .with_untracked(|v| paths::vault_of(v, &abs).cloned())
        else {
            self.toast(self.t("note.not_in_vault"));
            return;
        };
        let store = *self;
        let open_tab = self
            .docs
            .with_untracked(|d| d.iter().find(|x| x.path == abs).cloned());
        spawn_local(async move {
            let doc = match open_tab {
                Some(d) => Some(d),
                None => store.load(vault, abs).await,
            };
            if let Some(doc) = doc {
                if let Some(old) = store.side.get_untracked()
                    && old.dirty()
                {
                    store.save(old);
                }
                store.side.set(Some(doc));
                store.persist();
                store.side_shown.update(|n| *n += 1);
                store.render_side_preview();
            }
        });
    }

    /// Closes the side pane, saving its note first.
    pub fn close_side(&self) {
        if let Some(doc) = self.side.get_untracked()
            && doc.dirty()
        {
            self.save(doc);
        }
        self.side.set(None);
        self.persist();
    }

    /// The side pane's text changed.
    pub fn side_edited(&self, text: String) {
        let Some(doc) = self.side.get_untracked() else {
            return;
        };
        doc.text.set(text);
        let store = *self;
        self.timers
            .update_value(|t| restart(&mut t.side_save, SAVE_DELAY, move || store.save(doc)));
    }

    /// Sets the side pane's mode.
    pub fn set_side_mode(&self, mode: Mode) {
        self.side_mode.set(mode);
        if mode == Mode::View {
            self.render_side_preview();
        }
    }

    /// Renders the side pane's preview (latest request wins).
    pub fn render_side_preview(&self) {
        let Some(doc) = self.side.get_untracked() else {
            return;
        };
        let seq = self.side_seq.get_value() + 1;
        self.side_seq.set_value(seq);
        let (preview, latest) = (self.side_preview, self.side_seq);
        let lang = self.tr.with_value(|t| t.tag().to_string());
        let args = json!({"vault_dir": doc.vault.path, "path": doc.path, "text": doc.text.get_untracked(), "file_prefix": FILE_PREFIX, "lang": lang});
        spawn_local(async move {
            if let Ok(html) = engine::call_as::<String>("note_render", args).await
                && latest.get_value() == seq
            {
                preview.set(html);
            }
        });
    }

    /// After a rename or move from `from` to `to`: open notes follow their new paths and are read again.
    pub fn after_move(&self, from: &str, to: &str) {
        self.docs.update(|docs| {
            for d in docs.iter_mut() {
                d.path = paths::remap(&d.path, from, to);
                d.rel = paths::relative(&d.vault.path, &d.path);
            }
        });
        self.side.update(|s| {
            if let Some(d) = s {
                d.path = paths::remap(&d.path, from, to);
                d.rel = paths::relative(&d.vault.path, &d.path);
            }
        });
        let store = *self;
        for doc in self
            .docs
            .get_untracked()
            .into_iter()
            .chain(self.side.get_untracked())
        {
            spawn_local(async move {
                if let Ok(text) =
                    engine::call_as::<String>("note_read", json!({"path": doc.path})).await
                {
                    doc.saved.set(text.clone());
                    doc.text.set(text);
                    if let Ok(info) =
                        engine::call_as::<FileInfo>("file_info", json!({"path": doc.path})).await
                    {
                        doc.mtime.set(info.mtime);
                    }
                    store.reloaded.update(|r| *r += 1);
                    store.render_preview();
                }
            });
        }
        self.files_changed();
        self.persist();
    }

    /// Saves every open note with unsaved text (before a move rewrites files).
    pub fn save_all(&self) {
        for doc in self
            .docs
            .get_untracked()
            .into_iter()
            .chain(self.side.get_untracked())
        {
            if doc.dirty() {
                self.save(doc);
            }
        }
    }

    /// Makes a tab active.
    pub fn switch_to(&self, i: usize) {
        if let Some(prev) = self.current_untracked()
            && prev.dirty()
        {
            self.save(prev);
        }
        let chosen = self
            .docs
            .with_untracked(|d| d.get(i).map(|x| x.path.clone()));
        if chosen.is_some()
            && self
                .side
                .with_untracked(|s| s.as_ref().map(|x| x.path.clone()))
                == chosen
        {
            self.close_side();
        }
        self.active.set(Some(i));
        if let Some(doc) = self.current_untracked() {
            self.current_vault.set(doc.vault.path);
        }
        self.state.set(String::new());
        self.render_preview();
        self.read_fields();
        self.persist();
    }

    /// Makes the next tab active (wrapping around).
    pub fn next_tab(&self) {
        let count = self.docs.with_untracked(Vec::len);
        if count > 1 {
            self.switch_to(self.active.get_untracked().map_or(0, |a| (a + 1) % count));
        }
    }

    /// Closes a tab, saving it first.
    pub fn close_tab(&self, i: usize) {
        let Some(doc) = self.docs.with_untracked(|d| d.get(i).cloned()) else {
            return;
        };
        if doc.dirty() {
            self.save(doc);
        }
        let next = tabs::active_after_close(
            self.docs.with_untracked(Vec::len),
            self.active.get_untracked(),
            i,
        );
        self.docs.update(|d| {
            d.remove(i);
        });
        match next {
            Some(n) => self.switch_to(n),
            None => {
                self.active.set(None);
                self.persist();
            }
        }
    }

    /// The text of the active note changed in the editor.
    pub fn edited(&self, text: String) {
        let Some(doc) = self.current_untracked() else {
            return;
        };
        doc.text.set(text);
        self.state.set(self.t("save.unsaved"));
        let store = *self;
        self.timers.update_value(|t| {
            restart(&mut t.save, SAVE_DELAY, move || store.save(doc));
            restart(&mut t.preview, PREVIEW_DELAY, move || {
                store.render_preview()
            });
            restart(&mut t.props, PROPS_DELAY, move || store.read_fields());
        });
    }

    /// Queues a write of a note when its text differs from the file. Writes run one at a time in order, and a note
    /// is only marked saved with the text that was written.
    /// An automatic save does not overwrite a file another program changed meanwhile; the owner is told instead.
    pub fn save(&self, doc: Doc) {
        self.queue_write(doc, WriteMode::Auto);
    }

    /// The owner's explicit save (the Save button, Ctrl+S): writes even over a change made outside.
    pub fn save_now(&self, doc: Doc) {
        self.queue_write(doc, WriteMode::Forced);
    }

    fn queue_write(&self, doc: Doc, mode: WriteMode) {
        let text = doc.text.get_untracked();
        if doc.saved.with_untracked(|s| *s == text) {
            return;
        }
        let start = self.writes.try_update_value(|w| {
            w.queue.push_back((doc, text, mode));
            !std::mem::replace(&mut w.running, true)
        });
        if start == Some(true) {
            let store = *self;
            spawn_local(async move { store.drain_writes().await });
        }
    }

    async fn drain_writes(self) {
        while let Some((doc, text, mode)) = self
            .writes
            .try_update_value(|w| {
                let next = w.queue.pop_front();
                w.running = next.is_some();
                next
            })
            .flatten()
        {
            if mode == WriteMode::Auto {
                let on_disk = engine::call_as::<FileInfo>("file_info", json!({"path": doc.path}))
                    .await
                    .map(|i| i.mtime)
                    .unwrap_or_default();
                let known = doc.mtime.get_untracked();
                if known > 0.0 && on_disk > known + MTIME_SLACK {
                    self.state.set(self.t("save.changed_outside"));
                    continue;
                }
            }
            match engine::call("note_write", json!({"path": doc.path, "text": text})).await {
                Ok(_) => {
                    doc.saved.set(text);
                    if let Ok(info) =
                        engine::call_as::<FileInfo>("file_info", json!({"path": doc.path})).await
                    {
                        doc.mtime.set(info.mtime);
                    }
                    self.state.set(self.t("save.saved"));
                    self.index.update(|m| {
                        m.remove(&doc.vault.path);
                    });
                }
                Err(e) => self
                    .state
                    .set(self.tp("save.failed", &json!({"error": e.text(self)}))),
            }
        }
    }

    /// Renders the active note's preview; a reply older than the latest request is dropped.
    pub fn render_preview(&self) {
        let Some(doc) = self.current_untracked() else {
            self.preview.set(String::new());
            return;
        };
        let seq = self.preview_seq.get_value() + 1;
        self.preview_seq.set_value(seq);
        let (preview, latest) = (self.preview, self.preview_seq);
        let lang = self.tr.with_value(|t| t.tag().to_string());
        let args = json!({"vault_dir": doc.vault.path, "path": doc.path, "text": doc.text.get_untracked(), "file_prefix": FILE_PREFIX, "lang": lang});
        spawn_local(async move {
            if let Ok(html) = engine::call_as::<String>("note_render", args).await
                && latest.get_value() == seq
            {
                preview.set(html);
            }
        });
    }

    /// Reads the active note's front matter for the properties panel.
    pub fn read_fields(&self) {
        let Some(doc) = self.current_untracked() else {
            return;
        };
        let fields = self.fields;
        let text = doc.text.get_untracked();
        spawn_local(async move {
            if let Ok(fm) =
                engine::call_as::<FrontMatter>("notes_front_matter", json!({"text": text})).await
            {
                fields.set(fm.fm);
            }
        });
    }

    /// Sets the editor mode.
    pub fn set_mode(&self, mode: Mode) {
        self.mode.set(mode);
        self.render_preview();
        self.persist();
    }

    /// Switches between dark and light.
    pub fn toggle_theme(&self) {
        let next = if self.theme.get_untracked() == "dark" {
            "light"
        } else {
            "dark"
        };
        self.theme.set(next.to_string());
        storage::set_json(storage::THEME, &json!(next));
    }

    /// Opens or closes a folder or vault in the tree.
    pub fn toggle_open(&self, path: &str, fold: Fold) {
        self.open.update(|m| {
            let now = m.get(path).copied().unwrap_or(fold == Fold::Open);
            m.insert(path.to_string(), !now);
        });
        self.persist();
    }

    /// Sets a side panel's width (kept within its limits); `keep` also stores it for the next run.
    pub fn set_width(&self, side: Side, width: i64, keep: Keep) {
        self.layout.update(|l| match side {
            Side::Left => l.side.width = Panel::clamp(layout::SIDE, width),
            Side::Right => l.props.width = Panel::clamp(layout::PROPS, width),
        });
        if keep == Keep::Store {
            storage::set_json(storage::LAYOUT, &self.layout.get_untracked().to_json());
        }
    }

    /// Shows a view over the editor; showing the open view again closes it.
    pub fn show_view(&self, view: View) {
        if self.view.get_untracked() == Some(view) {
            self.view.set(None);
            return;
        }
        if view == View::Graph || view == View::LocalGraph {
            // the vault graphs keep the files panel beside them
            self.layout.update(|l| l.side.open = true);
        }
        self.view.set(Some(view));
    }

    /// Opens or closes a side panel.
    pub fn toggle_panel(&self, side: Side) {
        self.layout.update(|l| {
            let panel = if side == Side::Left {
                &mut l.side
            } else {
                &mut l.props
            };
            panel.open = !panel.open;
        });
        storage::set_json(storage::LAYOUT, &self.layout.get_untracked().to_json());
    }

    /// Saves the open tabs, mode and open folders.
    fn persist(&self) {
        let tabs: Vec<String> = self
            .docs
            .with_untracked(|d| d.iter().map(|x| x.path.clone()).collect());
        let active = self
            .active
            .get_untracked()
            .map_or(-1, |a| i64::try_from(a).unwrap_or(-1));
        let open: serde_json::Map<String, Json> = self
            .open
            .with_untracked(|m| m.iter().map(|(k, v)| (k.clone(), Json::Bool(*v))).collect());
        storage::set_json(
            storage::SESSION,
            &json!({"tabs": tabs, "active": active, "mode": self.mode.get_untracked().name(), "panel": "files", "open": open, "side": self.side.with_untracked(|d| d.as_ref().map(|x| x.path.clone()).unwrap_or_default())}),
        );
    }

    /// Reopens the tabs of the last session.
    pub fn restore_session(&self) {
        let session = storage::json(storage::SESSION);
        let paths: Vec<String> = session["tabs"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|p| p.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let active = session["active"]
            .as_u64()
            .and_then(|a| usize::try_from(a).ok());
        let side = session
            .get("side")
            .or_else(|| session.get("p2"))
            .unwrap_or(&Json::Null)
            .as_str()
            .filter(|p| !p.is_empty())
            .map(str::to_string);
        let store = *self;
        spawn_local(async move {
            store.refresh_vaults_now().await;
            if store.vaults.with_untracked(Vec::is_empty) {
                // a new install starts with a shared vault and a getting-started vault in the window's language
                let lang = store.tr.with_value(|t| t.tag().to_string());
                if let Ok(made) = engine::call("starter_vaults", json!({"lang": lang})).await {
                    store.refresh_vaults_now().await;
                    if let Some(welcome) = made["welcome"].as_str() {
                        store.open_note(welcome.to_string());
                    }
                }
            }
            // tabs come back in their order (a note that is gone or outside every vault is skipped)
            for p in paths {
                if let Some(vault) = store
                    .vaults
                    .with_untracked(|v| paths::vault_of(v, &p).cloned())
                    && let Some(doc) = store.load(vault, p).await
                {
                    store.docs.update(|d| d.push(doc));
                }
            }
            let count = store.docs.with_untracked(Vec::len);
            if count > 0 {
                store.switch_to(active.unwrap_or(0).min(count - 1));
            }
            if let Some(p) = side {
                store.open_side(p);
            }
        });
    }
}
