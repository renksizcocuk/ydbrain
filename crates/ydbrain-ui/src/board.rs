//! The board view (`.ydp`): every vault's task board on one surface. Cards show a title and one line of facts;
//! details open in the peek panel. Columns are statuses; rows can group by project or heading. A filter hides
//! tasks; display options only change how they are shown. Keys: arrows or hjkl move, Space/Enter peek, 1–5 set
//! the status, C adds, / searches, Esc closes. Writes go through the board verbs, which check for conflicts and
//! keep backups; status changes show at once and roll back if the write fails.

use std::collections::HashMap;
use std::time::Duration;

use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::json;
use wasm_bindgen::JsCast;
use ydbrain_i18n::escape_html as esc;
use ydbrain_ui_model::board::{self, Board, Item, Rows, STATUSES, Scan, Settings, status};

use crate::engine;
use crate::icons;
use crate::storage;
use crate::store::{Store, use_store};

/// How often the boards are read again while the view is open.
const REFRESH: Duration = Duration::from_secs(6);
/// How long board messages stay, plain, with an action, and for an error.
const TOAST_PLAIN: Duration = Duration::from_millis(2500);
const TOAST_ACTION: Duration = Duration::from_secs(10);
const TOAST_ERROR: Duration = Duration::from_secs(6);
/// Characters of a task title in messages.
const TITLE_IN_MESSAGE: usize = 48;
const TITLE_IN_DROP: usize = 40;
/// Most tags shown on a card.
const CARD_TAGS: usize = 2;
/// Popover margins inside the board, and its widest assumed width, in pixels.
const POP_MARGIN: f64 = 6.0;
const POP_TOP: f64 = 50.0;
const POP_WIDTH: f64 = 280.0;
/// The group new tasks go to when no group is chosen.
const DEFAULT_GROUP: &str = "Next";

/// An open popover.
#[derive(Debug, Clone, PartialEq)]
enum Pop {
    /// Status menu for a task.
    Status(String),
    /// The filter.
    Filter,
    /// Display options.
    Display,
    /// Asking why a task is dropped.
    Drop(String),
}

/// The quick add box: in which column and row.
#[derive(Debug, Clone, PartialEq)]
struct Adding {
    mark: char,
    row: String,
}

/// Whether a message reports a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Plain,
    Bad,
}

/// Whether a reload may replace what the owner is working on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reload {
    /// Always (after the owner's own write).
    Always,
    /// Only while nothing is being edited (the timer).
    WhenIdle,
}

/// A board message, with an optional undo of a drop.
#[derive(Debug, Clone, PartialEq)]
struct Toast {
    text: String,
    bad: bool,
    undo: Option<(String, u64)>,
}

/// The board's state while it is open.
#[derive(Debug, Clone, Copy)]
struct BoardState {
    settings: RwSignal<Settings>,
    boards: RwSignal<Vec<Board>>,
    error: RwSignal<Option<String>>,
    selected: RwSignal<Option<String>>,
    peek: RwSignal<bool>,
    adding: RwSignal<Option<Adding>>,
    pop: RwSignal<Option<(Pop, f64, f64)>>,
    optimistic: RwSignal<HashMap<String, char>>,
    toast: RwSignal<Option<Toast>>,
    dragging: StoredValue<Option<String>>,
    toast_timer: StoredValue<Option<TimeoutHandle>>,
}

impl BoardState {
    fn new() -> Self {
        Self {
            settings: RwSignal::new(Settings::read(&storage::json(storage::BOARD))),
            boards: RwSignal::new(Vec::new()),
            error: RwSignal::new(None),
            selected: RwSignal::new(None),
            peek: RwSignal::new(false),
            adding: RwSignal::new(None),
            pop: RwSignal::new(None),
            optimistic: RwSignal::new(HashMap::new()),
            toast: RwSignal::new(None),
            dragging: StoredValue::new(None),
            toast_timer: StoredValue::new(None),
        }
    }

    fn change(self, f: impl FnOnce(&mut Settings)) {
        self.settings.update(f);
        storage::set_json(storage::BOARD, &self.settings.get_untracked().to_json());
    }

    fn items(self) -> Vec<Item> {
        self.boards
            .with(|b| self.optimistic.with(|o| board::items(b, o)))
    }

    fn find(self, key: &str) -> Option<Item> {
        self.boards
            .with_untracked(|b| self.optimistic.with_untracked(|o| board::items(b, o)))
            .into_iter()
            .find(|x| x.key == key)
    }

    fn say(self, text: String, tone: Tone, undo: Option<(String, u64)>) {
        let bad = tone == Tone::Bad;
        let wait = if undo.is_some() {
            TOAST_ACTION
        } else if bad {
            TOAST_ERROR
        } else {
            TOAST_PLAIN
        };
        self.toast.set(Some(Toast { text, bad, undo }));
        let toast = self.toast;
        if let Some(h) = self.toast_timer.get_value() {
            h.clear();
        }
        self.toast_timer
            .set_value(set_timeout_with_handle(move || toast.set(None), wait).ok());
    }

    fn busy(self) -> bool {
        self.adding.with_untracked(Option::is_some)
            || self.pop.with_untracked(Option::is_some)
            || self.dragging.with_value(Option::is_some)
            || focused_in(".board-peek")
    }
}

fn focused_in(selector: &str) -> bool {
    document()
        .active_element()
        .and_then(|e| e.closest(selector).ok().flatten())
        .is_some()
}

/// Today's date in the owner's time zone.
fn today() -> String {
    let d = js_sys_date();
    format!("{:04}-{:02}-{:02}", d.0, d.1, d.2)
}

/// Year, month and day of the local clock.
fn js_sys_date() -> (u32, u32, u32) {
    let now = wasm_bindgen::JsValue::from(web_sys::js_sys::Date::new_0());
    let date = web_sys::js_sys::Date::from(now);
    (date.get_full_year(), date.get_month() + 1, date.get_date())
}

fn icon(name: &str, size: u32) -> String {
    icons::svg(name, size)
}

/// The status icon (own drawing): dashed circle, half full, warning, check, cross.
fn status_icon(mark: char, size: u32) -> String {
    let s = status(mark);
    let inner = match mark {
        ' ' => {
            r#"<circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" stroke-width="1.6" stroke-dasharray="2.2 1.6"/>"#
        }
        '/' => {
            r#"<circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M8 4a4 4 0 0 1 0 8z" fill="currentColor"/>"#
        }
        '?' => {
            r#"<circle cx="8" cy="8" r="6.6" fill="currentColor"/><rect x="7.2" y="4.2" width="1.6" height="4.8" rx=".8" fill="var(--bg)"/><circle cx="8" cy="11.2" r=".95" fill="var(--bg)"/>"#
        }
        'x' => {
            r#"<circle cx="8" cy="8" r="6.6" fill="currentColor"/><path d="M5.2 8.2l1.9 1.9 3.7-3.9" fill="none" stroke="var(--bg)" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>"#
        }
        _ => {
            r#"<circle cx="8" cy="8" r="6.6" fill="currentColor"/><path d="M5.8 5.8l4.4 4.4M10.2 5.8l-4.4 4.4" stroke="var(--bg)" stroke-width="1.6" stroke-linecap="round"/>"#
        }
    };
    format!(
        r#"<svg class="board-status-icon status-{}" width="{size}" height="{size}" viewBox="0 0 16 16" aria-hidden="true">{inner}</svg>"#,
        s.css
    )
}

/// A progress ring for sub-tasks.
fn ring(done: usize, total: usize) -> String {
    const RADIUS: f64 = 5.0;
    let circumference = 2.0 * std::f64::consts::PI * RADIUS;
    #[expect(clippy::cast_precision_loss, reason = "task counts are small")]
    let share = if total == 0 {
        0.0
    } else {
        done as f64 / total as f64
    };
    format!(
        r#"<svg width="12" height="12" viewBox="0 0 14 14"><circle cx="7" cy="7" r="{RADIUS}" fill="none" stroke="var(--line)" stroke-width="2"/><circle cx="7" cy="7" r="{RADIUS}" fill="none" stroke="var(--ok)" stroke-width="2" stroke-dasharray="{:.2} {:.2}" transform="rotate(-90 7 7)"/></svg>"#,
        circumference * share,
        circumference
    )
}

fn rich(text: &str) -> String {
    board::rich(text, esc)
}

fn first_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn status_name(store: Store, mark: char) -> String {
    store.t(status(mark).label)
}

fn meta(store: Store, b: BoardState, x: &Item, today: &str) -> String {
    let s = b.settings.get();
    let g = s.shown;
    let mut h = String::new();
    if g.project && s.project.is_empty() && s.rows != Rows::Project {
        h += &format!(
            r#"<span class="board-meta-item pr" title="{}">{}</span>"#,
            esc(&store.t("board.project")),
            esc(&x.project)
        );
    }
    if let Some(due) = x.task.due.as_deref().filter(|d| g.due && !d.is_empty()) {
        let late = if board::overdue(x, today) {
            " late"
        } else {
            ""
        };
        let short = due.get(5..).unwrap_or(due).replacen('-', ".", 1);
        h += &format!(
            r#"<span class="board-meta-item hd{late}" title="{}">{}{}</span>"#,
            esc(&store.t("board.due_date")),
            icon("calendar", 12),
            esc(&short)
        );
    }
    if g.subtasks && !x.children.is_empty() {
        let done = x.children.iter().filter(|c| c.mark_char() == 'x').count();
        h += &format!(
            r#"<span class="board-meta-item al" title="{}">{}{done}/{}</span>"#,
            esc(&store.t("board.subtasks")),
            ring(done, x.children.len()),
            x.children.len()
        );
    }
    if g.tags && !x.task.tags.is_empty() {
        for t in x.task.tags.iter().take(CARD_TAGS) {
            h += &format!(r#"<span class="board-meta-item label">{}</span>"#, esc(t));
        }
        if x.task.tags.len() > CARD_TAGS {
            h += &format!(
                r#"<span class="board-meta-item label">+{}</span>"#,
                x.task.tags.len() - CARD_TAGS
            );
        }
    }
    if g.group && !x.group.is_empty() && s.rows != Rows::Group {
        h += &format!(
            r#"<span class="board-meta-item gr" title="{}">{}</span>"#,
            esc(&store.t("board.group")),
            esc(&x.group)
        );
    }
    h
}

fn card(store: Store, b: BoardState, x: &Item, today: &str) -> String {
    let selected = if b.selected.get().as_deref() == Some(x.key.as_str()) {
        " selected"
    } else {
        ""
    };
    let closed = if x.mark == 'x' || x.mark == '-' {
        " closed"
    } else {
        ""
    };
    let key = esc(&x.key);
    let action = if x.mark == '-' {
        let previous = x
            .task
            .dropped
            .as_ref()
            .and_then(|d| d.previous.as_deref())
            .and_then(|p| p.chars().next())
            .unwrap_or(' ');
        format!(
            r#"<button class="board-card-actions visible" data-undo="{key}" title="{}">{} {}</button>"#,
            esc(&store.tp(
                "board.undo_drop_hint",
                &json!({"status": status_name(store, previous)})
            )),
            icon("rotate-cw", 13),
            esc(&store.t("board.undo"))
        )
    } else {
        format!(
            r#"<button class="board-card-actions" data-drop="{key}" title="{}">{}</button>"#,
            esc(&store.t("board.drop_hint")),
            icon("x", 13)
        )
    };
    let reason = x
        .task
        .dropped
        .as_ref()
        .filter(|d| x.mark == '-' && !d.reason.is_empty())
        .map(|d| {
            format!(
                r#"<div class="board-drop-note" title="{}">{}</div>"#,
                esc(&store.t("board.drop_reason")),
                esc(&d.reason)
            )
        })
        .unwrap_or_default();
    format!(
        r#"<div class="board-card{selected}{closed}" draggable="true" data-k="{key}" tabindex="-1"><div class="board-card-bar"><button class="board-status-button" data-status-menu="{key}" title="{}">{}</button><div class="board-card-text">{}</div>{action}</div>{reason}<div class="board-meta">{}</div></div>"#,
        esc(&store.tp(
            "board.status_change",
            &json!({"status": status_name(store, x.mark)})
        )),
        status_icon(x.mark, 14),
        rich(&x.task.text),
        meta(store, b, x, today)
    )
}

fn quick_add_html(store: Store, b: BoardState, row_project: Option<&str>) -> String {
    let s = b.settings.get();
    let single = !s.project.is_empty() || row_project.is_some();
    let picker = if single {
        String::new()
    } else {
        let options: String = b
            .boards
            .get()
            .iter()
            .map(|p| {
                format!(
                    r#"<option value="{}">{}</option>"#,
                    esc(&p.file),
                    esc(&p.project)
                )
            })
            .collect();
        format!(r#"<select class="board-quick-project">{options}</select>"#)
    };
    format!(
        r#"<div class="board-quick"><textarea rows="2" placeholder="{}"></textarea><div class="board-quick-sub">{picker}<span class="sp"></span><button data-a="quick-cancel">{}</button><button class="primary" data-a="quick-add">{}</button></div></div>"#,
        esc(&store.t("board.task_title")),
        esc(&store.t("common.cancel")),
        esc(&store.t("board.add"))
    )
}

fn columns_html(store: Store, b: BoardState, list: &[Item], today: &str) -> String {
    let s = b.settings.get();
    let cols = s.columns();
    let rows = board::rows(list, &s, &store.t("board.ungrouped"));
    let lanes = s.rows != Rows::None;
    let adding = b.adding.get();
    let mut head = String::from(r#"<div class="board-sticky-head">"#);
    for c in &cols {
        let n = list.iter().filter(|x| x.mark == c.mark).count();
        let narrow = s.is_collapsed(c.mark);
        let right = if c.mark == '/' {
            let over = if u32::try_from(n).unwrap_or(u32::MAX) > s.wip {
                " over"
            } else {
                ""
            };
            format!(
                r#"<span class="board-wip{over}" title="{}">{n} / {}</span>"#,
                esc(&store.t("board.wip_hint")),
                s.wip
            )
        } else {
            format!(r#"<span class="board-count">{n}</span>"#)
        };
        let add = if c.mark == 'x' || c.mark == '-' {
            String::new()
        } else {
            format!(
                r#"<button class="board-icon" data-quick="{}" title="{}">{}</button>"#,
                esc(&c.mark.to_string()),
                esc(&store.t("board.add_to_column")),
                icon("plus", 13)
            )
        };
        let fold_key = if narrow {
            "board.expand"
        } else {
            "board.collapse"
        };
        head += &format!(
            r#"<div class="board-section-head{}" data-s="{}">{}<b>{}</b>{right}<span class="sp"></span>{add}<button class="board-icon" data-collapse="{}" title="{}">{}</button></div>"#,
            if narrow { " narrow" } else { "" },
            esc(&c.mark.to_string()),
            status_icon(c.mark, 14),
            esc(&store.t(c.label)),
            esc(&c.mark.to_string()),
            esc(&store.t(fold_key)),
            icon("collapse-side", 13)
        );
    }
    head += "</div>";
    let mut body = String::new();
    for r in &rows {
        if lanes && r.items.is_empty() {
            continue;
        }
        let closed = lanes && s.is_closed(&r.id);
        if lanes {
            let open_count = r
                .items
                .iter()
                .filter(|x| x.mark != 'x' && x.mark != '-')
                .count();
            body += &format!(
                r#"<div class="board-lane-head" data-row="{}">{}<b>{}</b><span class="board-count">{}</span></div>"#,
                esc(&r.id),
                icon(
                    if closed {
                        "chevron-right"
                    } else {
                        "chevron-down"
                    },
                    13
                ),
                esc(&r.title),
                esc(&store.tp("board.open_count", &json!({"count": open_count})))
            );
        }
        if closed {
            continue;
        }
        body += r#"<div class="board-lane">"#;
        for c in &cols {
            let all: Vec<Item> = r
                .items
                .iter()
                .filter(|x| x.mark == c.mark)
                .cloned()
                .collect();
            let mut shown = all.clone();
            if c.mark == 'x' {
                shown.retain(|x| board::done_visible(x, &s, today));
                board::newest_first(&mut shown);
                if s.done != board::ALL_DONE {
                    shown.truncate(board::DONE_LIMIT);
                }
            }
            let mark = esc(&c.mark.to_string());
            if s.is_collapsed(c.mark) {
                body += &format!(
                    r#"<div class="board-column narrow" data-s="{mark}" data-row="{}"><span class="board-narrow-count">{}</span></div>"#,
                    esc(&r.id),
                    all.len()
                );
                continue;
            }
            let adding_here = adding
                .as_ref()
                .is_some_and(|a| a.mark == c.mark && a.row == r.id);
            let add_box = if adding_here {
                quick_add_html(store, b, r.id.strip_prefix("p:"))
            } else {
                String::new()
            };
            let cards: String = shown.iter().map(|x| card(store, b, x, today)).collect();
            let older = all.len() - shown.len();
            let more = if older > 0 {
                format!(
                    r#"<button class="board-link board-stale" data-a="done-all">{}</button>"#,
                    esc(&store.tp("board.more_done", &json!({"count": older})))
                )
            } else {
                String::new()
            };
            let empty = if shown.is_empty() && !adding_here {
                format!(
                    r#"<div class="board-empty">{}</div>"#,
                    esc(&store.t(if c.mark == '?' {
                        "board.nothing_waiting"
                    } else {
                        "board.empty"
                    }))
                )
            } else {
                String::new()
            };
            body += &format!(
                r#"<div class="board-column" data-s="{mark}" data-row="{}">{add_box}{cards}{more}{empty}</div>"#,
                esc(&r.id)
            );
        }
        body += "</div>";
    }
    if list.is_empty() {
        body = if b.boards.with(Vec::is_empty) {
            format!(
                r#"<div class="board-none">{}</div>"#,
                esc(&store.t("board.no_boards"))
            )
        } else {
            format!(
                r#"<div class="board-none">{} <button class="board-link" data-filter-clear="*">{}</button></div>"#,
                esc(&store.t("board.no_match")),
                esc(&store.t("board.clear_filters"))
            )
        };
    }
    format!(
        r#"<div class="board-canvas{}" style="--sutun-say:{}">{head}{body}</div>"#,
        if lanes { " with-lanes" } else { "" },
        cols.len()
    )
}

fn list_html(store: Store, b: BoardState, list: &[Item], today: &str) -> String {
    if list.is_empty() {
        return format!(
            r#"<div class="board-canvas"><div class="board-none">{}</div></div>"#,
            esc(&store.t("board.no_match"))
        );
    }
    let s = b.settings.get();
    let selected = b.selected.get();
    let mut h = String::from(r#"<div class="board-list">"#);
    for c in s.columns() {
        let mut shown: Vec<Item> = list.iter().filter(|x| x.mark == c.mark).cloned().collect();
        if c.mark == 'x' {
            shown.retain(|x| board::done_visible(x, &s, today));
            board::newest_first(&mut shown);
        }
        if shown.is_empty() && !s.empty {
            continue;
        }
        let row_id = format!("l:{}", c.mark);
        let closed = s.is_closed(&row_id);
        h += &format!(
            r#"<div class="board-lane-label" data-row="{}">{}{}<b>{}</b><span class="board-count">{}</span></div>"#,
            esc(&row_id),
            icon(
                if closed {
                    "chevron-right"
                } else {
                    "chevron-down"
                },
                13
            ),
            status_icon(c.mark, 14),
            esc(&store.t(c.label)),
            shown.len()
        );
        if closed {
            continue;
        }
        for x in &shown {
            let sel = if selected.as_deref() == Some(x.key.as_str()) {
                " selected"
            } else {
                ""
            };
            h += &format!(
                r#"<div class="board-row{sel}" data-k="{key}" tabindex="-1"><button class="board-status-button" data-status-menu="{key}">{}</button><span class="board-subtask">{}</span><span class="board-row-meta">{}</span></div>"#,
                status_icon(x.mark, 14),
                rich(&x.task.text),
                meta(store, b, x, today),
                key = esc(&x.key)
            );
        }
    }
    h + "</div>"
}

fn peek_html(store: Store, b: BoardState) -> Option<String> {
    if !b.peek.get() {
        return None;
    }
    let key = b.selected.get()?;
    let x = b.items().into_iter().find(|i| i.key == key)?;
    let row = |label: &str, value: String| {
        format!("<span>{}</span><div>{value}</div>", esc(&store.t(label)))
    };
    let mut props = format!(
        r#"<span>{}</span><div><button class="peek-status" data-status-menu="{}" title="{}">{}{}{}</button></div>"#,
        esc(&store.t("board.status")),
        esc(&x.key),
        esc(&store.t("board.change_status")),
        status_icon(x.mark, 14),
        esc(&status_name(store, x.mark)),
        icon("chevron-down", 12)
    );
    if let Some(d) = x.task.dropped.as_ref().filter(|_| x.mark == '-') {
        let reason = if d.reason.is_empty() {
            store.t("board.no_reason")
        } else {
            d.reason.clone()
        };
        let previous = d
            .previous
            .as_deref()
            .and_then(|p| p.chars().next())
            .map_or_else(|| "?".to_string(), |p| status_name(store, p));
        props += &format!(
            r#"<span>{}</span><div class="peek-drop"><div>{}</div><div class="mu">{} · {} {}</div></div>"#,
            esc(&store.t("board.status.dropped")),
            esc(&reason),
            esc(&d.date),
            esc(&store.t("board.previous")),
            esc(&previous)
        );
    }
    props += &row("board.project", esc(&x.project));
    props += &row(
        "board.group",
        esc(if x.group.is_empty() { "—" } else { &x.group }),
    );
    props += &row(
        "board.tags",
        format!(
            r#"<input data-f="tags" value="{}" placeholder="{}">"#,
            esc(&x.task.tags.join(", ")),
            esc(&store.t("board.comma_separated"))
        ),
    );
    props += &row(
        "board.due",
        format!(
            r#"<input type="date" data-f="target" value="{}">"#,
            esc(x.task.due.as_deref().unwrap_or_default())
        ),
    );
    if let Some(f) = x.task.finished.as_deref().filter(|f| !f.is_empty()) {
        props += &row("board.finished", esc(f));
    }
    let subtasks = if x.children.is_empty() {
        String::new()
    } else {
        let done = x.children.iter().filter(|c| c.mark_char() == 'x').count();
        let rows: String = x
            .children
            .iter()
            .map(|c| {
                let k = esc(&format!("{}#{}", x.file, c.line));
                let finished = c.mark_char() == 'x';
                format!(
                    r#"<div class="peek-subtask" data-sub-key="{k}"><button class="board-status-button" data-sub-status="{k}" title="{}">{}</button><span class="{}">{}</span></div>"#,
                    esc(&store.t("board.toggle_done")),
                    status_icon(if finished { 'x' } else { ' ' }, 14),
                    if finished { "struck" } else { "" },
                    rich(&c.text)
                )
            })
            .collect();
        format!(
            r#"<div class="peek-sub"><b>{}</b> <span class="mu">{done}/{}</span>{rows}</div>"#,
            esc(&store.t("board.subtasks")),
            x.children.len()
        )
    };
    let drop_or_undo = if x.mark == '-' {
        format!(
            r#"<button data-undo="{}" title="{}">{} {}</button>"#,
            esc(&x.key),
            esc(&store.t("board.back_to_previous")),
            icon("rotate-cw", 14),
            esc(&store.t("board.undo"))
        )
    } else {
        format!(
            r#"<button class="danger-subtle" data-drop="{}" title="{}">{} {}</button>"#,
            esc(&x.key),
            esc(&store.t("board.drop_with_note")),
            icon("x", 14),
            esc(&store.t("board.drop"))
        )
    };
    Some(format!(
        r#"<div class="peek-top"><span class="mu">{} › {}</span><span class="sp"></span><button class="board-icon" data-a="in-vault" title="{}">{}</button><button class="board-icon" data-a="peek-close" title="{}">{}</button></div><div class="peek-body"><textarea class="peek-title" data-f="text" rows="2" spellcheck="false">{}</textarea><div class="peek-props">{props}</div>{subtasks}<div class="peek-buttons"><button data-a="save" class="primary">{} {}</button><span class="sp"></span>{drop_or_undo}</div></div>"#,
        esc(&x.vault),
        esc(&x.project),
        esc(&store.t("board.open_in_vault")),
        icon("external-link", 14),
        esc(&store.t("common.close")),
        icon("x", 15),
        esc(&x.task.text.replace("&amp;", "&")),
        icon("save", 14),
        esc(&store.t("common.save"))
    ))
}

fn pop_html(store: Store, b: BoardState) -> Option<(String, String)> {
    let (pop, _, _) = b.pop.get()?;
    let s = b.settings.get();
    let html = match &pop {
        Pop::Status(_) => STATUSES
            .iter()
            .map(|st| {
                format!(
                    r#"<button data-pop-status="{}">{}{}<kbd>{}</kbd></button>"#,
                    esc(&st.mark.to_string()),
                    status_icon(st.mark, 14),
                    esc(&store.t(st.label)),
                    st.key
                )
            })
            .collect(),
        Pop::Filter => {
            let mut tags: Vec<String> = b
                .items()
                .into_iter()
                .filter(|x| s.project.is_empty() || x.project == s.project)
                .flat_map(|x| x.task.tags)
                .collect();
            tags.sort();
            tags.dedup();
            let check = |on: bool| if on { " checked" } else { "" };
            let tag_boxes: String = tags
                .iter()
                .map(|t| {
                    format!(
                        r#"<label><input type="checkbox" data-filter-tag="{}"{}>#{}</label>"#,
                        esc(t),
                        check(s.filter.tags.contains(t)),
                        esc(t)
                    )
                })
                .collect();
            let tag_boxes = if tag_boxes.is_empty() {
                format!(
                    r#"<span class="mu">{}</span>"#,
                    esc(&store.t("board.no_tags"))
                )
            } else {
                tag_boxes
            };
            format!(
                r#"<div class="popup-heading">{}</div><label><input type="checkbox" data-filter-by="mine"{}>{} {}</label><label><input type="checkbox" data-filter-by="overdue"{}> {}</label><div class="popup-heading">{}</div><div class="popup-tags">{tag_boxes}</div>"#,
                esc(&store.t("board.status")),
                check(s.filter.mine),
                status_icon('?', 12),
                esc(&store.t("board.only_waiting")),
                check(s.filter.overdue),
                esc(&store.t("board.only_overdue")),
                esc(&store.t("board.tag"))
            )
        }
        Pop::Display => {
            let seg = |items: &[(&str, String)], attr: &str, current: &str| -> String {
                items
                    .iter()
                    .map(|(v, l)| {
                        format!(
                            r#"<button data-{attr}="{v}" class="{}">{}</button>"#,
                            if *v == current { "on" } else { "" },
                            esc(l)
                        )
                    })
                    .collect()
            };
            let rows_now = match s.rows {
                Rows::None => "none",
                Rows::Project => "project",
                Rows::Group => "group",
            };
            let days = |n: u32| store.tp("board.days", &json!({"count": n}));
            let shown = [
                ("project", s.shown.project, "board.project"),
                ("tags", s.shown.tags, "board.tag"),
                ("due", s.shown.due, "board.due"),
                ("subtasks", s.shown.subtasks, "board.subtasks"),
                ("group", s.shown.group, "board.group"),
            ];
            let chips: String = shown
                .iter()
                .map(|(k, on, l)| {
                    format!(
                        r#"<button data-show="{k}" class="{}">{}</button>"#,
                        if *on { "on" } else { "" },
                        esc(&store.t(l))
                    )
                })
                .collect();
            format!(
                r#"<div class="popup-heading">{}</div><div class="popup-segments">{}</div><div class="popup-heading">{}</div><div class="popup-segments">{}</div><label><input type="checkbox" data-setting="dropped"{}> {}</label><label><input type="checkbox" data-setting="empty"{}> {}</label><label class="popup-wip">{} <input type="number" min="1" max="20" data-wip value="{}"></label><div class="popup-heading">{}</div><div class="popup-chips">{chips}</div>"#,
                esc(&store.t("board.rows")),
                seg(
                    &[
                        ("none", store.t("board.rows_none")),
                        ("project", store.t("board.project")),
                        ("group", store.t("board.group"))
                    ],
                    "satir-sec",
                    rows_now
                ),
                esc(&store.t("board.done_items")),
                seg(
                    &[
                        ("7", days(7)),
                        ("14", days(14)),
                        ("30", days(30)),
                        (board::ALL_DONE, store.t("board.all"))
                    ],
                    "bitti",
                    &s.done
                ),
                if s.dropped { " checked" } else { "" },
                esc(&store.t("board.show_dropped")),
                if s.empty { " checked" } else { "" },
                esc(&store.t("board.show_empty")),
                esc(&store.t("board.wip_limit")),
                s.wip,
                esc(&store.t("board.show_on_card"))
            )
        }
        Pop::Drop(key) => {
            let text = b.find(key).map(|x| rich(&x.task.text)).unwrap_or_default();
            format!(
                r#"<div class="popup-heading">{}</div><div class="popup-drop-task">{text}</div><textarea class="popup-drop-reason" rows="3" placeholder="{}"></textarea><div class="popup-drop-buttons"><span class="sp"></span><button data-a="drop-cancel">{}</button><button class="danger" data-a="drop-confirm">{} {}</button></div>"#,
                esc(&store.t("board.drop")),
                esc(&store.t("board.drop_reason_ask")),
                esc(&store.t("common.cancel")),
                icon("x", 13),
                esc(&store.t("board.drop"))
            )
        }
    };
    let class = match pop {
        Pop::Status(_) => "board-popup popup-status",
        Pop::Filter => "board-popup popup-filter",
        Pop::Display => "board-popup popup-view",
        Pop::Drop(_) => "board-popup popup-drop",
    };
    Some((class.to_string(), html))
}

async fn refresh(store: Store, b: BoardState, when: Reload) {
    let reply = engine::call_as::<Scan>("board_scan", json!({})).await;
    // the board may have closed while the engine was answering
    if b.boards.try_with_untracked(|_| ()).is_none() {
        return;
    }
    match reply {
        Ok(scan) => {
            if when == Reload::WhenIdle && b.busy() {
                return;
            }
            b.boards.set(scan.boards);
            b.error.set(None);
            if let Some(key) = b.selected.get_untracked()
                && b.find(&key).is_none()
            {
                b.selected.set(None);
                b.peek.set(false);
            }
        }
        Err(e) => b.error.set(Some(e.text(store))),
    }
}

/// Sets a task's status: shown at once, written, then read back (rolled back if the write failed).
fn set_status(store: Store, b: BoardState, x: Item, mark: char) {
    if x.mark == mark {
        return;
    }
    b.optimistic.update(|o| {
        o.insert(x.key.clone(), mark);
    });
    spawn_local(async move {
        let args = json!({"file": x.file, "line": x.task.line, "raw": x.task.raw, "status": mark.to_string()});
        match engine::call("board_status", args).await {
            Ok(_) => b.say(store.tp("board.moved", &json!({"task": first_chars(&x.title, TITLE_IN_MESSAGE), "status": status_name(store, mark)})), Tone::Plain, None),
            Err(e) => b.say(e.text(store), Tone::Bad, None),
        }
        refresh(store, b, Reload::Always).await;
        b.optimistic.update(|o| {
            o.remove(&x.key);
        });
    });
}

/// A dropped task back to another status: undo the drop, then set the status.
fn undrop_to(store: Store, b: BoardState, x: Item, mark: char) {
    spawn_local(async move {
        if let Err(e) = engine::call(
            "board_undrop",
            json!({"file": x.file, "line": x.task.line, "raw": x.task.raw}),
        )
        .await
        {
            b.say(e.text(store), Tone::Bad, None);
            return;
        }
        refresh(store, b, Reload::Always).await;
        if let Some(back) = b
            .boards
            .with_untracked(|bs| board::items(bs, &HashMap::new()))
            .into_iter()
            .find(|y| y.file == x.file && y.task.line == x.task.line)
        {
            set_status(store, b, back, mark);
            b.say(
                store.tp(
                    "board.drop_removed",
                    &json!({"status": status_name(store, mark)}),
                ),
                Tone::Plain,
                None,
            );
        }
    });
}

fn undrop(store: Store, b: BoardState, x: Item) {
    if x.mark != '-' {
        return;
    }
    let back = x
        .task
        .dropped
        .as_ref()
        .and_then(|d| d.previous.as_deref())
        .and_then(|p| p.chars().next())
        .unwrap_or(' ');
    b.optimistic.update(|o| {
        o.insert(x.key.clone(), back);
    });
    spawn_local(async move {
        match engine::call("board_undrop", json!({"file": x.file, "line": x.task.line, "raw": x.task.raw})).await {
            Ok(_) => b.say(store.tp("board.restored", &json!({"task": first_chars(&x.title, TITLE_IN_DROP), "status": status_name(store, back)})), Tone::Plain, None),
            Err(e) => b.say(e.text(store), Tone::Bad, None),
        }
        refresh(store, b, Reload::Always).await;
        b.optimistic.update(|o| {
            o.remove(&x.key);
        });
    });
}

/// Opens the drop question under an anchor.
fn ask_drop(b: BoardState, x: &Item, anchor: Option<&web_sys::Element>, root: &web_sys::Element) {
    if x.mark == '-' {
        return;
    }
    let (left, top) = pop_place(anchor, root);
    b.pop
        .set(Some((Pop::Drop(x.key.clone()), left, top.max(POP_TOP))));
    focus_later(".popup-drop-reason");
}

fn confirm_drop(store: Store, b: BoardState) {
    let Some((Pop::Drop(key), _, _)) = b.pop.get_untracked() else {
        return;
    };
    let reason = query::<web_sys::HtmlTextAreaElement>(".popup-drop-reason")
        .map(|t| t.value().trim().to_string())
        .unwrap_or_default();
    let Some(x) = b.find(&key) else {
        b.pop.set(None);
        return;
    };
    if reason.is_empty() {
        if let Some(t) = query::<web_sys::HtmlTextAreaElement>(".popup-drop-reason") {
            let _ = t.class_list().add_1("invalid");
            let _ = t.focus();
        }
        return;
    }
    b.pop.set(None);
    b.optimistic.update(|o| {
        o.insert(x.key.clone(), '-');
    });
    spawn_local(async move {
        match engine::call(
            "board_drop",
            json!({"file": x.file, "line": x.task.line, "raw": x.task.raw, "reason": reason}),
        )
        .await
        {
            Ok(_) => b.say(
                store.tp(
                    "board.dropped_toast",
                    &json!({"task": first_chars(&x.title, TITLE_IN_DROP)}),
                ),
                Tone::Plain,
                Some((x.file.clone(), x.task.line)),
            ),
            Err(e) => b.say(e.text(store), Tone::Bad, None),
        }
        refresh(store, b, Reload::Always).await;
        b.optimistic.update(|o| {
            o.remove(&x.key);
        });
    });
}

fn save_peek(store: Store, b: BoardState) {
    let Some(x) = b.selected.get_untracked().and_then(|k| b.find(&k)) else {
        return;
    };
    let field = |name: &str| -> String {
        let selector = format!(r#".board-peek [data-f="{name}"]"#);
        query::<web_sys::HtmlTextAreaElement>(&selector)
            .map(|t| t.value())
            .or_else(|| query::<web_sys::HtmlInputElement>(&selector).map(|i| i.value()))
            .unwrap_or_default()
    };
    let text = field("text")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let tags: Vec<String> = field("tags")
        .split(',')
        .map(|t| t.trim().trim_start_matches('#').to_string())
        .filter(|t| !t.is_empty())
        .collect();
    let due = Some(field("target")).filter(|d| !d.is_empty());
    spawn_local(async move {
        let args = json!({"file": x.file, "line": x.task.line, "raw": x.task.raw, "text": text, "tags": tags, "size": x.task.size, "due": due});
        match engine::call("board_edit", args).await {
            Ok(_) => {
                b.say(store.t("save.saved"), Tone::Plain, None);
                if let Some(el) = document()
                    .active_element()
                    .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
                {
                    let _ = el.blur();
                }
                refresh(store, b, Reload::Always).await;
            }
            Err(e) => b.say(e.text(store), Tone::Bad, None),
        }
    });
}

fn quick_add(store: Store, b: BoardState) {
    let Some(adding) = b.adding.get_untracked() else {
        return;
    };
    let text = query::<web_sys::HtmlTextAreaElement>(".board-quick textarea")
        .map(|t| t.value().split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    if text.is_empty() {
        return;
    }
    let s = b.settings.get_untracked();
    let project = if s.project.is_empty() {
        adding.row.strip_prefix("p:").map(str::to_string)
    } else {
        Some(s.project)
    };
    let file = query::<web_sys::HtmlSelectElement>(".board-quick-project")
        .map(|sel| sel.value())
        .or_else(|| {
            b.boards.with_untracked(|bs| {
                bs.iter()
                    .find(|p| Some(&p.project) == project.as_ref())
                    .map(|p| p.file.clone())
            })
        });
    let Some(file) = file else {
        b.say(store.t("board.pick_project"), Tone::Bad, None);
        return;
    };
    let ungrouped = store.t("board.ungrouped");
    let group = adding
        .row
        .strip_prefix("g:")
        .and_then(|g| g.rsplit(" › ").next())
        .filter(|g| *g != ungrouped)
        .unwrap_or(DEFAULT_GROUP)
        .to_string();
    b.adding.set(None);
    spawn_local(async move {
        if let Err(e) = engine::call(
            "board_add",
            json!({"file": file, "text": text, "group": group}),
        )
        .await
        {
            b.say(e.text(store), Tone::Bad, None);
            return;
        }
        refresh(store, b, Reload::Always).await;
        if adding.mark == ' ' {
            b.say(store.t("board.added"), Tone::Plain, None);
        } else if let Some(new) = b.items().into_iter().find(|x| {
            x.file == file && x.mark == ' ' && board::fold(&x.task.text) == board::fold(&text)
        }) {
            set_status(store, b, new, adding.mark);
        }
    });
}

fn query<T: JsCast>(selector: &str) -> Option<T> {
    document()
        .query_selector(selector)
        .ok()
        .flatten()
        .and_then(|e| e.dyn_into::<T>().ok())
}

fn focus_later(selector: &'static str) {
    request_animation_frame(move || {
        if let Some(el) = query::<web_sys::HtmlElement>(selector) {
            let _ = el.focus();
        }
    });
}

/// Where a popover goes: under its anchor, kept inside the board.
fn pop_place(anchor: Option<&web_sys::Element>, root: &web_sys::Element) -> (f64, f64) {
    let r = root.get_bounding_client_rect();
    let a = anchor.map_or_else(|| r.clone(), web_sys::Element::get_bounding_client_rect);
    let left = (a.left() - r.left())
        .min(r.width() - POP_WIDTH - POP_MARGIN)
        .max(POP_MARGIN);
    (left, a.bottom() - r.top() + POP_MARGIN)
}

/// Selects a card (and opens or closes the peek panel) and keeps the board focused for keys.
fn select(b: BoardState, key: Option<String>, peek: Option<bool>) {
    b.selected.set(key.clone());
    if let Some(p) = peek {
        b.peek.set(p);
    }
    if let Some(k) = key {
        request_animation_frame(move || {
            let selector = format!(
                r#".board-root [data-k="{}"]"#,
                k.replace('\\', "\\\\").replace('"', "\\\"")
            );
            if let Some(el) = document().query_selector(&selector).ok().flatten() {
                el.scroll_into_view_with_bool(false);
            }
        });
    }
}

/// Moves the selection with the arrow keys.
fn move_selection(b: BoardState, dx: i32, dy: i32) {
    let cards: Vec<web_sys::Element> = document()
        .query_selector_all(".board-field [data-k]")
        .ok()
        .map(|l| {
            (0..l.length())
                .filter_map(|i| l.get(i)?.dyn_into().ok())
                .collect()
        })
        .unwrap_or_default();
    if cards.is_empty() {
        return;
    }
    let key_of = |e: &web_sys::Element| e.get_attribute("data-k");
    let current = b.selected.get_untracked().and_then(|k| {
        cards
            .iter()
            .position(|c| key_of(c).as_deref() == Some(k.as_str()))
    });
    let Some(i) = current else {
        select(b, key_of(&cards[0]), None);
        return;
    };
    let cur = &cards[i];
    let list_view = b.settings.get_untracked().view == board::VIEW_LIST;
    if dy != 0 && dx == 0 {
        let siblings: Vec<web_sys::Element> = cur
            .parent_element()
            .and_then(|p| p.query_selector_all("[data-k]").ok())
            .map(|l| {
                (0..l.length())
                    .filter_map(|j| l.get(j)?.dyn_into().ok())
                    .collect()
            })
            .unwrap_or_default();
        let at = siblings.iter().position(|s| s == cur).unwrap_or(0);
        let next = usize::try_from(i64::try_from(at).unwrap_or(0) + i64::from(dy))
            .ok()
            .and_then(|n| siblings.get(n))
            .cloned();
        let next = next.or_else(|| {
            if list_view {
                usize::try_from(i64::try_from(i).unwrap_or(0) + i64::from(dy))
                    .ok()
                    .and_then(|n| cards.get(n))
                    .cloned()
            } else {
                None
            }
        });
        if let Some(n) = next {
            select(b, key_of(&n), None);
        }
        return;
    }
    if list_view {
        return;
    }
    let Some(lane) = cur.closest(".board-lane").ok().flatten() else {
        return;
    };
    let columns: Vec<web_sys::Element> = lane
        .query_selector_all(".board-column:not(.narrow)")
        .ok()
        .map(|l| {
            (0..l.length())
                .filter_map(|j| l.get(j)?.dyn_into().ok())
                .collect()
        })
        .unwrap_or_default();
    let Some(parent) = cur.parent_element() else {
        return;
    };
    let col = columns.iter().position(|c| *c == parent).unwrap_or(0);
    let index = parent
        .query_selector_all("[data-k]")
        .ok()
        .map(|l| {
            (0..l.length())
                .position(|j| {
                    l.get(j)
                        .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
                        .as_ref()
                        == Some(cur)
                })
                .unwrap_or(0)
        })
        .unwrap_or(0);
    let mut c = i64::try_from(col).unwrap_or(0) + i64::from(dx);
    while let Some(column) = usize::try_from(c).ok().and_then(|n| columns.get(n)) {
        if let Ok(list) = column.query_selector_all("[data-k]")
            && list.length() > 0
        {
            let pick = u32::try_from(index).unwrap_or(0).min(list.length() - 1);
            if let Some(e) = list
                .get(pick)
                .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
            {
                select(b, key_of(&e), None);
            }
            return;
        }
        c += i64::from(dx);
    }
}

fn on_click(store: Store, b: BoardState, e: &ev::MouseEvent) {
    let Some(t) = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    let Some(root) = t.closest(".board-root").ok().flatten() else {
        return;
    };
    let closest = |sel: &str| t.closest(sel).ok().flatten();
    let attr_of = |sel: &str, name: &str| closest(sel).and_then(|el| el.get_attribute(name));
    if b.pop.with_untracked(Option::is_some)
        && closest(".board-popup").is_none()
        && closest("[data-pop]").is_none()
        && closest("[data-status-menu]").is_none()
        && closest("[data-drop]").is_none()
    {
        b.pop.set(None);
    }
    if let Some(el) = closest("[data-drop]") {
        e.stop_propagation();
        if let Some(x) = el.get_attribute("data-drop").and_then(|k| b.find(&k)) {
            ask_drop(b, &x, Some(&el), &root);
        }
    } else if let Some(k) = attr_of("[data-undo]", "data-undo") {
        e.stop_propagation();
        if let Some(x) = b.find(&k) {
            undrop(store, b, x);
        }
    } else if let Some(mark) =
        attr_of("[data-pop-status]", "data-pop-status").and_then(|m| m.chars().next())
    {
        let Some((Pop::Status(key), _, _)) = b.pop.get_untracked() else {
            return;
        };
        b.pop.set(None);
        let Some(x) = b.find(&key) else { return };
        if mark == '-' {
            ask_drop(b, &x, None, &root);
        } else if x.mark == '-' {
            undrop_to(store, b, x, mark);
        } else {
            set_status(store, b, x, mark);
        }
    } else if let Some(el) = closest("[data-status-menu]") {
        e.stop_propagation();
        let key = el.get_attribute("data-status-menu").unwrap_or_default();
        if b.pop
            .with_untracked(|p| matches!(p, Some((Pop::Status(k), _, _)) if *k == key))
        {
            b.pop.set(None);
        } else {
            let (left, top) = pop_place(Some(&el), &root);
            b.pop.set(Some((Pop::Status(key), left, top)));
        }
    } else if let Some(el) = closest("[data-pop]") {
        let kind = if el.get_attribute("data-pop").as_deref() == Some("filter") {
            Pop::Filter
        } else {
            Pop::Display
        };
        if b.pop
            .with_untracked(|p| p.as_ref().is_some_and(|(k, _, _)| *k == kind))
        {
            b.pop.set(None);
        } else {
            let (left, top) = pop_place(Some(&el), &root);
            b.pop.set(Some((kind, left, top)));
        }
    } else if let Some(v) = attr_of("[data-g]", "data-g") {
        b.change(|s| s.view = v);
    } else if let Some(v) = attr_of("[data-row-select]", "data-row-select") {
        b.change(|s| s.rows = serde_json::from_value(json!(v)).unwrap_or(Rows::None));
    } else if let Some(v) = attr_of("[data-done]", "data-done") {
        b.change(|s| s.done = v);
    } else if let Some(v) = attr_of("[data-show]", "data-show") {
        b.change(|s| match v.as_str() {
            "project" => s.shown.project = !s.shown.project,
            "tags" => s.shown.tags = !s.shown.tags,
            "due" => s.shown.due = !s.shown.due,
            "subtasks" => s.shown.subtasks = !s.shown.subtasks,
            _ => s.shown.group = !s.shown.group,
        });
    } else if let Some(v) = attr_of("[data-filter-clear]", "data-filter-clear") {
        b.change(|s| match v.as_str() {
            "*" => {
                s.filter = board::Filter::default();
                s.search.clear();
            }
            "mine" => s.filter.mine = false,
            "overdue" => s.filter.overdue = false,
            other => {
                let tag = other.strip_prefix("tag:").unwrap_or(other).to_string();
                s.filter.tags.retain(|t| *t != tag);
            }
        });
    } else if let Some(v) = attr_of("[data-collapse]", "data-collapse") {
        b.change(|s| {
            let now = s.collapsed.get(&v).copied().unwrap_or(false);
            s.collapsed.insert(v, !now);
        });
    } else if let Some(col) = closest(".board-column.narrow, .board-section-head.narrow")
        .filter(|_| closest("button").is_none())
    {
        let mark = col.get_attribute("data-s").unwrap_or_default();
        b.change(|s| {
            s.collapsed.insert(mark, false);
        });
    } else if let Some(mark) = attr_of("[data-quick]", "data-quick").and_then(|m| m.chars().next())
    {
        let row = if b.settings.get_untracked().rows == Rows::None {
            String::new()
        } else {
            document()
                .query_selector(".board-lane-head")
                .ok()
                .flatten()
                .and_then(|l| l.get_attribute("data-row"))
                .unwrap_or_default()
        };
        b.change(|s| {
            s.collapsed.insert(mark.to_string(), false);
        });
        b.adding.set(Some(Adding { mark, row }));
        focus_later(".board-quick textarea");
    } else if let Some(row) = attr_of(".board-lane-head, .board-lane-label", "data-row") {
        b.change(|s| {
            let now = s.closed_rows.get(&row).copied().unwrap_or(false);
            s.closed_rows.insert(row, !now);
        });
    } else if let Some(k) = attr_of("[data-sub-status]", "data-sub-status") {
        let Some((file, no)) = k.rsplit_once('#') else {
            return;
        };
        let no: u64 = no.parse().unwrap_or(0);
        if let Some(sub) = b
            .boards
            .with_untracked(|bs| board::items(bs, &HashMap::new()))
            .into_iter()
            .find(|x| x.file == file && x.task.line == no)
        {
            let mark = if sub.mark == 'x' { ' ' } else { 'x' };
            set_status(store, b, sub, mark);
        }
    } else if let Some(action) = attr_of("[data-a]", "data-a") {
        match action.as_str() {
            "close" => store.view.set(None),
            "new" => {
                b.change(|s| {
                    s.view = board::VIEW_BOARD.into();
                    s.collapsed.insert(" ".into(), false);
                });
                b.adding.set(Some(Adding {
                    mark: ' ',
                    row: String::new(),
                }));
                focus_later(".board-quick textarea");
            }
            "quick-add" => quick_add(store, b),
            "quick-cancel" => b.adding.set(None),
            "drop-confirm" => confirm_drop(store, b),
            "drop-cancel" => b.pop.set(None),
            "mine" => b.change(|s| s.filter.mine = !s.filter.mine),
            "done-all" => b.change(|s| s.done = board::ALL_DONE.into()),
            "peek-close" => b.peek.set(false),
            "save" => save_peek(store, b),
            "in-vault" => {
                if let Some(x) = b.selected.get_untracked().and_then(|k| b.find(&k)) {
                    store.view.set(None);
                    store.open_note(x.file);
                }
            }
            _ => {}
        }
    } else if let Some(k) =
        attr_of("[data-k]", "data-k").filter(|_| closest("select,input,textarea").is_none())
    {
        select(b, Some(k), Some(true));
        if let Ok(el) = root.dyn_into::<web_sys::HtmlElement>() {
            let _ = el.focus();
        }
    }
}

fn on_change(b: BoardState, e: &ev::Event) {
    let Some(t) = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    let checked = t
        .dyn_ref::<web_sys::HtmlInputElement>()
        .is_some_and(web_sys::HtmlInputElement::checked);
    let value = t
        .dyn_ref::<web_sys::HtmlInputElement>()
        .map(web_sys::HtmlInputElement::value)
        .or_else(|| {
            t.dyn_ref::<web_sys::HtmlSelectElement>()
                .map(web_sys::HtmlSelectElement::value)
        })
        .unwrap_or_default();
    if t.class_list().contains("board-project") {
        b.change(|s| s.project = value);
    } else if let Some(k) = t.get_attribute("data-filter-by") {
        b.change(|s| {
            if k == "mine" {
                s.filter.mine = checked
            } else {
                s.filter.overdue = checked
            }
        });
    } else if let Some(tag) = t.get_attribute("data-filter-tag") {
        b.change(|s| {
            s.filter.tags.retain(|x| *x != tag);
            if checked {
                s.filter.tags.push(tag);
            }
        });
    } else if let Some(k) = t.get_attribute("data-setting") {
        b.change(|s| {
            if k == "dropped" {
                s.dropped = checked
            } else {
                s.empty = checked
            }
        });
    } else if t.has_attribute("data-wip") {
        let wip = value
            .parse::<u32>()
            .unwrap_or(3)
            .clamp(*board::WIP_RANGE.start(), *board::WIP_RANGE.end());
        b.change(|s| s.wip = wip);
    }
}

fn on_keydown(store: Store, b: BoardState, e: &ev::KeyboardEvent) {
    let Some(t) = e
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    else {
        return;
    };
    let typing = matches!(t.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT");
    let key = e.key();
    let ctrl = e.ctrl_key() || e.meta_key();
    let blur = |el: &web_sys::Element| {
        if let Some(h) = el.dyn_ref::<web_sys::HtmlElement>() {
            let _ = h.blur();
        }
    };
    if t.closest(".popup-drop").ok().flatten().is_some() {
        if key == "Enter" && ctrl {
            e.prevent_default();
            confirm_drop(store, b);
        } else if key == "Escape" {
            e.prevent_default();
            b.pop.set(None);
        }
        return;
    }
    if t.closest(".board-quick").ok().flatten().is_some() {
        if key == "Enter" && !e.shift_key() {
            e.prevent_default();
            quick_add(store, b);
        } else if key == "Escape" {
            b.adding.set(None);
        }
        return;
    }
    if t.closest(".board-peek").ok().flatten().is_some() && typing {
        let textarea = t.tag_name() == "TEXTAREA";
        if key == "Enter" && (ctrl || (textarea && !e.shift_key()) || t.tag_name() == "INPUT") {
            e.prevent_default();
            save_peek(store, b);
        } else if key == "Escape" {
            blur(&t);
        }
        return;
    }
    if typing {
        if key == "Escape" {
            blur(&t);
        }
        return;
    }
    if key == "Escape" {
        if b.pop.with_untracked(Option::is_some) {
            b.pop.set(None);
        } else if b.peek.get_untracked() {
            b.peek.set(false);
        } else if b.selected.with_untracked(Option::is_some) {
            b.selected.set(None);
        }
        return;
    }
    if key == "/" {
        e.prevent_default();
        focus_later(".board-search input");
        return;
    }
    if key.eq_ignore_ascii_case("c") {
        e.prevent_default();
        b.change(|s| s.view = board::VIEW_BOARD.into());
        b.adding.set(Some(Adding {
            mark: ' ',
            row: String::new(),
        }));
        focus_later(".board-quick textarea");
        return;
    }
    let selected = b.selected.get_untracked().and_then(|k| b.find(&k));
    if let (Some(st), Some(x)) = (
        STATUSES
            .iter()
            .find(|s| key.starts_with(s.key) && key.len() == 1),
        selected.clone(),
    ) {
        e.prevent_default();
        if st.mark == '-' {
            if let Some(root) = t.closest(".board-root").ok().flatten() {
                ask_drop(b, &x, None, &root);
            }
        } else if x.mark == '-' {
            undrop_to(store, b, x, st.mark);
        } else {
            set_status(store, b, x, st.mark);
        }
        return;
    }
    if (key == " " || key == "Enter") && selected.is_some() {
        e.prevent_default();
        let open = !b.peek.get_untracked() || key == "Enter";
        b.peek.set(open);
        return;
    }
    let direction = match key.as_str() {
        "ArrowDown" | "j" => Some((0, 1)),
        "ArrowUp" | "k" => Some((0, -1)),
        "ArrowRight" | "l" => Some((1, 0)),
        "ArrowLeft" | "h" => Some((-1, 0)),
        _ => None,
    };
    if let Some((dx, dy)) = direction {
        e.prevent_default();
        move_selection(b, dx, dy);
    }
}

/// The column a dragged card is over, and whether it may go there (a card stays in its own project's row).
fn drop_target(b: BoardState, e: &ev::DragEvent) -> Option<(web_sys::Element, Item, bool)> {
    let column = e
        .target()?
        .dyn_into::<web_sys::Element>()
        .ok()?
        .closest(".board-column")
        .ok()
        .flatten()?;
    let x = b.find(&b.dragging.get_value()?)?;
    let row = column.get_attribute("data-row").unwrap_or_default();
    let project_ok = row.strip_prefix("p:").is_none_or(|p| p == x.project);
    let s = b.settings.get_untracked();
    let group_ok = row
        .strip_prefix("g:")
        .is_none_or(|g| !s.project.is_empty() || g.starts_with(&format!("{} › ", x.project)));
    Some((column, x, project_ok && group_ok))
}

fn clear_drag_marks() {
    if let Ok(list) = document().query_selector_all(
        ".board-root .being-dragged, .board-root .drop-over, .board-root .forbidden",
    ) {
        for i in 0..list.length() {
            if let Some(el) = list
                .get(i)
                .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
            {
                let _ = el
                    .class_list()
                    .remove_3("being-dragged", "drop-over", "forbidden");
            }
        }
    }
}

#[component]
pub fn BoardView() -> impl IntoView {
    let store = use_store();
    let b = BoardState::new();
    let root: NodeRef<html::Div> = NodeRef::new();
    spawn_local(refresh(store, b, Reload::Always));
    let timer = set_interval_with_handle(
        move || {
            if !document().hidden() {
                spawn_local(refresh(store, b, Reload::WhenIdle));
            }
        },
        REFRESH,
    )
    .ok();
    on_cleanup(move || {
        if let Some(t) = timer {
            t.clear();
        }
    });
    let today_now = today();
    let area = move || {
        if let Some(err) = b.error.get() {
            return format!(
                r#"<div class="board-none invalid">{}</div>"#,
                esc(&store.tp("board.read_failed", &json!({"error": err})))
            );
        }
        let s = b.settings.get();
        let list = board::filter(&b.items(), &s, &today_now);
        if s.view == board::VIEW_LIST {
            list_html(store, b, &list, &today_now)
        } else {
            columns_html(store, b, &list, &today_now)
        }
    };
    let projects = move || {
        let names: Vec<String> = b.boards.get().into_iter().map(|p| p.project).collect();
        let current = b.settings.get().project;
        let mut h = format!(
            r#"<option value="">{}</option>"#,
            esc(&store.tp("board.all_projects", &json!({"count": names.len()})))
        );
        for n in names {
            h += &format!(
                r#"<option{}>{}</option>"#,
                if n == current { " selected" } else { "" },
                esc(&n)
            );
        }
        h
    };
    let summary =
        move || {
            let s = b.settings.get();
            let mut count: HashMap<char, usize> = HashMap::new();
            for x in b.items().iter().filter(|x| {
                x.task.parent.is_none() && (s.project.is_empty() || x.project == s.project)
            }) {
                *count.entry(x.mark).or_default() += 1;
            }
            let waiting = count.get(&'?').copied().unwrap_or(0);
            let chip = if waiting > 0 {
                format!(
                    r#"<button class="board-chip-mine" data-a="mine" title="{}">{} {}</button>"#,
                    esc(&store.t("board.only_waiting")),
                    status_icon('?', 12),
                    esc(&store.tp("board.waiting_on_you", &json!({"count": waiting})))
                )
            } else {
                String::new()
            };
            format!(
                "{chip}<span>{} {}</span><span>{} {}</span>",
                status_icon('/', 12),
                count.get(&'/').copied().unwrap_or(0),
                status_icon(' ', 12),
                count.get(&' ').copied().unwrap_or(0)
            )
        };
    let chips = move || {
        let s = b.settings.get();
        let mut c: Vec<(String, String)> = Vec::new();
        if s.filter.mine {
            c.push(("mine".into(), store.t("board.chip_waiting")));
        }
        if s.filter.overdue {
            c.push(("overdue".into(), store.t("board.chip_overdue")));
        }
        for t in &s.filter.tags {
            c.push((format!("tag:{t}"), format!("#{t}")));
        }
        let mut h: String = c.iter().map(|(k, l)| format!(r#"<span class="board-filter-chip">{}<button data-filter-clear="{}" title="{}">{}</button></span>"#, esc(l), esc(k), esc(&store.t("board.remove")), icon("x", 11))).collect();
        if !c.is_empty() {
            h += &format!(
                r#"<button class="board-link" data-filter-clear="*">{}</button>"#,
                esc(&store.t("board.clear_filters"))
            );
        }
        (c.len(), h)
    };
    let pop = move || pop_html(store, b);
    let toast = move || b.toast.get();
    let undo_drop = move |_| {
        if let Some(Toast {
            undo: Some((file, no)),
            ..
        }) = b.toast.get_untracked()
        {
            b.toast.set(None);
            if let Some(x) = b
                .boards
                .with_untracked(|bs| board::items(bs, &HashMap::new()))
                .into_iter()
                .find(|y| y.file == file && y.task.line == no)
            {
                undrop(store, b, x);
            }
        }
    };
    let on_input = move |e: ev::Event| {
        let Some(t) = e
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        if t.closest(".board-search").ok().flatten().is_some() {
            b.change(|s| s.search = t.value());
        }
    };
    let view_button = move |v: &'static str,
                            label: &'static str,
                            icon_name: &'static str,
                            title: &'static str| {
        view! { <button data-g=v class:on=move || b.settings.get().view == v title=store.t(title) inner_html=format!("{} {}", icon(icon_name, 14), esc(&store.t(label)))></button> }
    };
    view! {
        <div class="board-root" tabindex="-1" node_ref=root
            on:click=move |e| on_click(store, b, &e)
            on:change=move |e| on_change(b, &e)
            on:input=on_input
            on:keydown=move |e| on_keydown(store, b, &e)
            on:dragstart=move |e: ev::DragEvent| {
                let Some(card) = e.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()).and_then(|t| t.closest(".board-card").ok().flatten()) else { return };
                b.dragging.set_value(card.get_attribute("data-k"));
                if let Some(dt) = e.data_transfer() {
                    dt.set_effect_allowed("move");
                    let _ = dt.set_data("text/plain", &card.get_attribute("data-k").unwrap_or_default());
                }
                request_animation_frame(move || {
                    let _ = card.class_list().add_1("being-dragged");
                });
            }
            on:dragend=move |_| {
                b.dragging.set_value(None);
                clear_drag_marks();
            }
            on:dragover=move |e: ev::DragEvent| {
                let Some((column, _, allowed)) = drop_target(b, &e) else { return };
                clear_drag_marks();
                if allowed {
                    e.prevent_default();
                    let _ = column.class_list().add_1("drop-over");
                } else {
                    let _ = column.class_list().add_1("forbidden");
                }
            }
            on:drop=move |e: ev::DragEvent| {
                let Some((column, x, allowed)) = drop_target(b, &e) else { return };
                e.prevent_default();
                b.dragging.set_value(None);
                clear_drag_marks();
                if !allowed {
                    return;
                }
                let Some(mark) = column.get_attribute("data-s").and_then(|m| m.chars().next()) else { return };
                if mark == '-' {
                    if let Some(r) = root.get_untracked() {
                        ask_drop(b, &x, Some(&column), &r);
                    }
                } else if x.mark == '-' {
                    undrop_to(store, b, x, mark);
                } else {
                    set_status(store, b, x, mark);
                }
            }>
            <div class="board-top">
                <b class="board-title" inner_html=format!("{} {}", icon("square-kanban", 16), esc(&store.t("nav.board")))></b>
                <span class="board-segments" role="tablist">{view_button(board::VIEW_BOARD, "nav.board", "square-kanban", "board.view_board")}{view_button(board::VIEW_LIST, "board.list", "list", "board.view_list")}</span>
                <span class="board-divider"></span>
                <select class="board-project" title=store.t("board.project") inner_html=projects></select>
                <label class="board-search"><span inner_html=icon("search", 13)></span><input type="search" placeholder=store.t("board.search") spellcheck="false" prop:value=move || b.settings.get().search/></label>
                <button class="board-button" data-pop="filter"><span inner_html=format!("{} {}", icon("filter", 14), esc(&store.t("board.filter")))></span><span class="board-total" hidden=move || chips().0 == 0>{move || chips().0}</span></button>
                <button class="board-button" data-pop="view" inner_html=format!("{} {}", icon("details", 14), esc(&store.t("board.display")))></button>
                <span class="sp"></span>
                <span class="board-summary" inner_html=summary></span>
                <button class="board-button primary" data-a="new" title=store.t("board.new_task") inner_html=format!("{} {}", icon("plus", 14), esc(&store.t("board.new_task")))></button>
                <button class="board-icon" data-a="close" title=store.t("common.close") inner_html=icon("x", 15)></button>
            </div>
            <div class="board-chips" hidden=move || chips().0 == 0 inner_html=move || chips().1></div>
            <div class="board-body">
                <div class="board-field" inner_html=area></div>
                <aside class="board-peek" hidden=move || peek_html(store, b).is_none() inner_html=move || peek_html(store, b).unwrap_or_default()></aside>
            </div>
            <div class=move || pop().map_or_else(|| "board-popup".to_string(), |p| p.0) hidden=move || pop().is_none()
                style=move || b.pop.get().map(|(_, l, t)| format!("left:{l}px;top:{t}px")).unwrap_or_default()
                inner_html=move || pop().map(|p| p.1).unwrap_or_default()></div>
            <div class=move || if toast().is_some_and(|t| t.bad) { "board-notice invalid" } else { "board-notice" } hidden=move || toast().is_none()>
                {move || toast().map(|t| t.text).unwrap_or_default()}
                {move || toast().and_then(|t| t.undo).map(|_| view! { <button on:click=undo_drop>{store.t("board.undo")}</button> })}
            </div>
        </div>
    }
}
