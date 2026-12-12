//! The board's logic: the tasks of every vault's board file, their status columns, the filter, the row grouping and
//! the display settings kept in the old window's `ydc-pano2` format.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// A task status: its box character in the file, its key, its CSS letter and its language pack key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    /// The character between the brackets (`- [x]`).
    pub mark: char,
    /// The key that sets it.
    pub key: char,
    /// The CSS name of its icon (`status-<name>`).
    pub css: &'static str,
    /// Its name's language pack key.
    pub label: &'static str,
}

/// The statuses, in column order.
pub const STATUSES: [Status; 5] = [
    Status {
        mark: ' ',
        key: '1',
        css: "todo",
        label: "board.status.todo",
    },
    Status {
        mark: '/',
        key: '2',
        css: "doing",
        label: "board.status.doing",
    },
    Status {
        mark: '?',
        key: '3',
        css: "waiting",
        label: "board.status.waiting",
    },
    Status {
        mark: 'x',
        key: '4',
        css: "done",
        label: "board.status.done",
    },
    Status {
        mark: '-',
        key: '5',
        css: "dropped",
        label: "board.status.dropped",
    },
];

/// The status with a box character (unknown characters count as to do).
#[must_use]
pub fn status(mark: char) -> Status {
    STATUSES
        .into_iter()
        .find(|s| s.mark == mark)
        .unwrap_or(STATUSES[0])
}

/// Why and when a task was dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Dropped {
    /// The status before it was dropped.
    #[serde(rename = "previous", default)]
    pub previous: Option<String>,
    /// The reason given.
    #[serde(rename = "reason", default)]
    pub reason: String,
    /// The date.
    #[serde(rename = "date", default)]
    pub date: String,
}

/// A task line of a board file, as `board_scan` reads it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Task {
    /// Line number in the file.
    pub line: u64,
    /// The box character.
    #[serde(rename = "box", default)]
    pub mark: String,
    /// The task text (Markdown).
    #[serde(rename = "text", default)]
    pub text: String,
    /// Tags.
    #[serde(rename = "tags", default)]
    pub tags: Vec<String>,
    /// Due date (`YYYY-MM-DD`).
    #[serde(rename = "due", default)]
    pub due: Option<String>,
    /// Date finished.
    #[serde(rename = "done_on", default)]
    pub finished: Option<String>,
    /// The heading group it sits under.
    #[serde(rename = "group", default)]
    pub group: String,
    /// The parent task's line, for a sub-task.
    #[serde(rename = "parent_line", default)]
    pub parent: Option<u64>,
    /// The line as it is in the file (for conflict checks on write).
    #[serde(default)]
    pub raw: String,
    /// Drop details.
    #[serde(rename = "dropped", default)]
    pub dropped: Option<Dropped>,
    /// Size, kept as it is.
    #[serde(rename = "size", default)]
    pub size: Option<Json>,
}

impl Task {
    /// The box character as a char.
    #[must_use]
    pub fn mark_char(&self) -> char {
        self.mark.chars().next().unwrap_or(' ')
    }
}

/// One board file.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Board {
    /// Absolute path of the board file.
    #[serde(rename = "file")]
    pub file: String,
    /// Project name.
    #[serde(rename = "project", default)]
    pub project: String,
    /// Vault name.
    #[serde(rename = "vault", default)]
    pub vault: String,
    /// Its tasks.
    #[serde(rename = "tasks", default)]
    pub tasks: Vec<Task>,
}

/// The `board_scan` reply.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Scan {
    /// The boards.
    #[serde(rename = "boards", default)]
    pub boards: Vec<Board>,
}

/// A task with its board, sub-tasks and display texts.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// The task.
    pub task: Task,
    /// Its status (with any optimistic change applied).
    pub mark: char,
    /// Project name.
    pub project: String,
    /// Vault name.
    pub vault: String,
    /// Board file.
    pub file: String,
    /// Sub-tasks.
    pub children: Vec<Task>,
    /// `file#line`, unique across boards.
    pub key: String,
    /// Plain title.
    pub title: String,
    /// Plain group name.
    pub group: String,
}

/// Decodes the HTML entities the board files may hold.
fn decode_entities(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Wikilinks reduced to their shown text (`[[Note|alias]]` → `alias`, `[[Note]]` → `Note`).
fn unlink(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("[[") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("]]") {
            Some(end) => {
                let inner = &after[..end];
                out.push_str(inner.rsplit_once('|').map_or(inner, |(_, alias)| alias));
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn without_checkmarks(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '✅' | '☑' | '✔' | '\u{FE0F}'))
        .collect()
}

fn squeeze_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Pairs of a marker around text, replaced through `wrap` (`**b**`, `` `c` ``).
fn replace_pairs(s: &str, marker: &str, wrap: impl Fn(&str) -> String) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find(marker) {
        let after = &rest[start + marker.len()..];
        match after.find(marker) {
            Some(end) if end > 0 => {
                out.push_str(&rest[..start]);
                out.push_str(&wrap(&after[..end]));
                rest = &after[end + marker.len()..];
            }
            _ => break,
        }
    }
    out.push_str(rest);
    out
}

/// A task text as plain readable text.
#[must_use]
pub fn plain(text: &str) -> String {
    let s = without_checkmarks(&unlink(&decode_entities(text)));
    let s = replace_pairs(&s, "**", str::to_string);
    let s = replace_pairs(&s, "`", str::to_string);
    squeeze_spaces(&s)
}

/// A task text as safe HTML: links reduced, `code` and **bold** kept, everything else escaped.
#[must_use]
pub fn rich(text: &str, escape: impl Fn(&str) -> String) -> String {
    let s = squeeze_spaces(&without_checkmarks(&unlink(&decode_entities(text))));
    let escaped = escape(&s);
    let coded = replace_pairs(&escaped, "`", |c| format!("<code>{c}</code>"));
    replace_pairs(&coded, "**", |b| format!("<b>{b}</b>"))
}

/// Lower case as Turkish writes it (`I` → `ı`, `İ` → `i`).
#[must_use]
pub fn fold(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            'I' => vec!['ı'],
            'İ' => vec!['i'],
            other => other.to_lowercase().collect(),
        })
        .collect()
}

/// Every task of every board, with optimistic status changes applied.
#[must_use]
pub fn items(boards: &[Board], optimistic: &HashMap<String, char>) -> Vec<Item> {
    let mut out = Vec::new();
    for b in boards {
        let mut children: BTreeMap<u64, Vec<Task>> = BTreeMap::new();
        for t in &b.tasks {
            if let Some(p) = t.parent {
                children.entry(p).or_default().push(t.clone());
            }
        }
        for t in &b.tasks {
            let key = format!("{}#{}", b.file, t.line);
            out.push(Item {
                mark: optimistic
                    .get(&key)
                    .copied()
                    .unwrap_or_else(|| t.mark_char()),
                project: b.project.clone(),
                vault: b.vault.clone(),
                file: b.file.clone(),
                children: children.get(&t.line).cloned().unwrap_or_default(),
                title: plain(&t.text),
                group: plain(&t.group),
                key,
                task: t.clone(),
            });
        }
    }
    out
}

/// How tasks are grouped into rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rows {
    /// One row.
    #[serde(rename = "none", alias = "yok")]
    None,
    /// A row per project.
    #[serde(rename = "project", alias = "proje")]
    Project,
    /// A row per heading group.
    #[serde(rename = "group", alias = "grup")]
    Group,
}

/// What a card shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent on/off display switches kept in the stored format"
)]
pub struct Shown {
    /// The project name.
    #[serde(rename = "project", alias = "proje", default = "yes")]
    pub project: bool,
    /// Tags.
    #[serde(rename = "tags", alias = "etiket", default = "yes")]
    pub tags: bool,
    /// Due date.
    #[serde(rename = "due", alias = "hedef", default = "yes")]
    pub due: bool,
    /// Heading group.
    #[serde(rename = "group", alias = "grup", default)]
    pub group: bool,
    /// Sub-task progress.
    #[serde(rename = "subtasks", alias = "alt", default = "yes")]
    pub subtasks: bool,
}

fn yes() -> bool {
    true
}

/// The filter: which tasks are hidden.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    /// Only tasks with one of these tags.
    #[serde(rename = "tags", alias = "etiket", default)]
    pub tags: Vec<String>,
    /// Only overdue tasks.
    #[serde(rename = "overdue", alias = "gecikmis", default)]
    pub overdue: bool,
    /// Only tasks waiting on the owner.
    #[serde(rename = "mine", alias = "bende", default)]
    pub mine: bool,
}

/// The board's display settings, stored as the old window stored them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// `board` (columns) or `list`.
    #[serde(rename = "view", alias = "gorunum", default = "board_view")]
    pub view: String,
    /// Only this project (empty: all).
    #[serde(rename = "project", alias = "proje", default)]
    pub project: String,
    /// The search text.
    #[serde(rename = "search", alias = "ara", default)]
    pub search: String,
    /// Row grouping.
    #[serde(rename = "rows", alias = "satir", default = "no_rows")]
    pub rows: Rows,
    /// Days of finished tasks shown (`7`, `14`, `30` or `all`).
    #[serde(rename = "done", alias = "bitti", default = "done_days")]
    pub done: String,
    /// Whether dropped tasks are shown.
    #[serde(rename = "dropped", alias = "iptal", default)]
    pub dropped: bool,
    /// Whether empty status groups are listed.
    #[serde(rename = "empty", alias = "bos", default = "yes")]
    pub empty: bool,
    /// Work-in-progress limit of the doing column.
    #[serde(default = "wip_limit")]
    pub wip: u32,
    /// Collapsed columns by box character.
    #[serde(rename = "collapsed", alias = "daralt", default)]
    pub collapsed: BTreeMap<String, bool>,
    /// Closed rows by id.
    #[serde(rename = "closed_rows", alias = "kapaliSatir", default)]
    pub closed_rows: BTreeMap<String, bool>,
    /// What cards show.
    #[serde(rename = "shown", alias = "goster", default = "shown_default")]
    pub shown: Shown,
    /// The filter.
    #[serde(rename = "filter", alias = "suz", default)]
    pub filter: Filter,
}

/// Every finished task is shown.
pub const ALL_DONE: &str = "all";
/// The column view and the list view.
pub const VIEW_BOARD: &str = "board";
/// The list view.
pub const VIEW_LIST: &str = "list";
/// Most finished tasks per column when not showing all.
pub const DONE_LIMIT: usize = 25;
/// Days of finished tasks when the setting is unreadable.
const DEFAULT_DONE_DAYS: i64 = 14;
/// Bounds of the work-in-progress limit.
pub const WIP_RANGE: std::ops::RangeInclusive<u32> = 1..=20;

fn board_view() -> String {
    VIEW_BOARD.into()
}
fn no_rows() -> Rows {
    Rows::None
}
fn done_days() -> String {
    "7".into()
}
fn wip_limit() -> u32 {
    3
}
fn shown_default() -> Shown {
    Shown {
        project: true,
        tags: true,
        due: true,
        group: false,
        subtasks: true,
    }
}

impl Default for Settings {
    fn default() -> Self {
        serde_json::from_value(Json::Object(serde_json::Map::new()))
            .unwrap_or_else(|_| unreachable!("every field has a default"))
    }
}

impl Settings {
    /// The settings from their stored form (unreadable parts fall back to defaults).
    #[must_use]
    pub fn read(stored: &Json) -> Self {
        let mut s: Self = serde_json::from_value(stored.clone()).unwrap_or_default();
        // values stored before the rename
        match s.view.as_str() {
            "pano" => s.view = VIEW_BOARD.into(),
            "liste" => s.view = VIEW_LIST.into(),
            _ => {}
        }
        if s.done == "hepsi" {
            s.done = ALL_DONE.into();
        }
        s
    }

    /// The stored form.
    #[must_use]
    pub fn to_json(&self) -> Json {
        serde_json::to_value(self).unwrap_or(Json::Null)
    }

    /// The status columns shown.
    #[must_use]
    pub fn columns(&self) -> Vec<Status> {
        STATUSES
            .into_iter()
            .filter(|s| s.mark != '-' || self.dropped)
            .collect()
    }

    /// Whether a column is collapsed.
    #[must_use]
    pub fn is_collapsed(&self, mark: char) -> bool {
        self.collapsed
            .get(&mark.to_string())
            .copied()
            .unwrap_or(false)
    }

    /// Whether a row is closed.
    #[must_use]
    pub fn is_closed(&self, row: &str) -> bool {
        self.closed_rows.get(row).copied().unwrap_or(false)
    }
}

/// Days since 1970-01-01 of a `YYYY-MM-DD` date.
fn days(date: &str) -> Option<i64> {
    let mut parts = date.get(..10)?.split('-');
    let (y, m, d): (i64, i64, i64) = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// The `YYYY-MM-DD` date of a day count since 1970-01-01.
fn date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The date `n` days before a date.
#[must_use]
pub fn days_before(today: &str, n: i64) -> String {
    days(today).map_or_else(|| today.to_string(), |d| date(d - n))
}

/// Whether a task is past its due date and still open.
#[must_use]
pub fn overdue(item: &Item, today: &str) -> bool {
    item.task
        .due
        .as_deref()
        .is_some_and(|d| !d.is_empty() && d < today)
        && item.mark != 'x'
        && item.mark != '-'
}

/// Whether a finished task is recent enough to show.
#[must_use]
pub fn done_visible(item: &Item, settings: &Settings, today: &str) -> bool {
    if settings.done == ALL_DONE || !settings.search.is_empty() {
        return true;
    }
    let n = settings.done.parse().unwrap_or(DEFAULT_DONE_DAYS);
    let cutoff = days_before(today, n);
    item.task
        .finished
        .as_deref()
        .is_some_and(|f| !f.is_empty() && f >= cutoff.as_str())
}

/// The top-level tasks the filter and the project choice leave.
#[must_use]
pub fn filter(items: &[Item], settings: &Settings, today: &str) -> Vec<Item> {
    let query = fold(settings.search.trim());
    let tag_query = query.strip_prefix('#').map(str::to_string);
    let f = &settings.filter;
    items
        .iter()
        .filter(|x| {
            if x.task.parent.is_some()
                || (!settings.project.is_empty() && x.project != settings.project)
            {
                return false;
            }
            if (!settings.dropped && x.mark == '-')
                || (f.mine && x.mark != '?')
                || (f.overdue && !overdue(x, today))
            {
                return false;
            }
            if !f.tags.is_empty() && !x.task.tags.iter().any(|t| f.tags.contains(t)) {
                return false;
            }
            if let Some(tq) = &tag_query {
                return x.task.tags.iter().any(|t| fold(t).starts_with(tq.as_str()));
            }
            query.is_empty()
                || fold(&format!(
                    "{} {} {} {}",
                    x.title,
                    x.task.tags.join(" "),
                    x.project,
                    x.group
                ))
                .contains(&query)
        })
        .cloned()
        .collect()
}

/// A row of the board: its id, its title and its tasks.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// `p:<project>`, `g:<group>` or empty.
    pub id: String,
    /// Its title.
    pub title: String,
    /// Its tasks.
    pub items: Vec<Item>,
}

/// The tasks grouped into rows; `ungrouped` names tasks outside any heading group.
#[must_use]
pub fn rows(items: &[Item], settings: &Settings, ungrouped: &str) -> Vec<Row> {
    let label = |x: &Item| -> String {
        let group = if x.group.is_empty() {
            ungrouped.to_string()
        } else {
            x.group.clone()
        };
        if settings.project.is_empty() {
            format!("{} › {group}", x.project)
        } else {
            group
        }
    };
    let grouped = |key: &dyn Fn(&Item) -> String, prefix: &str| -> Vec<Row> {
        let mut order: Vec<String> = Vec::new();
        for x in items {
            let k = key(x);
            if !order.contains(&k) {
                order.push(k);
            }
        }
        order
            .into_iter()
            .map(|k| Row {
                id: format!("{prefix}{k}"),
                items: items.iter().filter(|x| key(x) == k).cloned().collect(),
                title: k,
            })
            .collect()
    };
    match settings.rows {
        Rows::None => vec![Row {
            id: String::new(),
            title: String::new(),
            items: items.to_vec(),
        }],
        Rows::Project => grouped(&|x: &Item| x.project.clone(), "p:"),
        Rows::Group => grouped(&label, "g:"),
    }
}

/// Finished tasks newest first.
pub fn newest_first(items: &mut [Item]) {
    items.sort_by(|a, b| b.task.finished.cmp(&a.task.finished));
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn scan() -> Vec<Board> {
        let s: Scan = serde_json::from_value(json!({"boards": [
            {"file": "A.md", "project": "Web", "vault": "K", "tasks": [
                {"line": 1, "box": " ", "text": "Ana [[Not|sayfa]] **kalın** ✅", "tags": ["ui"], "due": "2026-12-01", "group": "Next"},
                {"line": 2, "box": "x", "text": "Bitti", "done_on": "2026-12-09", "group": "Next"},
                {"line": 3, "box": "x", "text": "Eski bitti", "done_on": "2026-10-01"},
                {"line": 4, "box": " ", "text": "Alt", "parent_line": 1},
                {"line": 5, "box": "-", "text": "İptal", "dropped": {"previous": "/", "reason": "gerek yok", "date": "2026-12-01"}}
            ]},
            {"file": "B.md", "project": "Mobil", "vault": "K", "tasks": [{"line": 1, "box": "?", "text": "Bekliyor", "tags": ["Işık"]}]}
        ]})).unwrap_or_default();
        s.boards
    }

    #[test]
    fn cleans_task_texts() {
        assert_eq!(
            plain("Ana [[Not|sayfa]] **kalın** `kod` ✅ &amp; x"),
            "Ana sayfa kalın kod & x"
        );
        assert_eq!(
            rich("a <b> **k** `c`", |s| s
                .replace('<', "&lt;")
                .replace('>', "&gt;")),
            "a &lt;b&gt; <b>k</b> <code>c</code>"
        );
        assert_eq!(fold("IŞIK İz"), "ışık iz");
    }

    #[test]
    fn flattens_filters_and_groups() {
        let boards = scan();
        let mut optimistic = HashMap::new();
        optimistic.insert("B.md#1".to_string(), '/');
        let all = items(&boards, &optimistic);
        assert_eq!(all.len(), 6);
        assert_eq!(all[0].children.len(), 1, "sub-tasks attach to their parent");
        assert_eq!(all[5].mark, '/', "an optimistic change shows at once");
        let s = Settings::default();
        let today = "2026-12-11";
        let shown = filter(&all, &s, today);
        assert_eq!(shown.len(), 4, "sub-tasks and dropped tasks are hidden");
        assert!(overdue(&all[0], today));
        assert!(done_visible(&all[1], &s, today) && !done_visible(&all[2], &s, today));
        let mut web = s.clone();
        web.project = "Web".into();
        assert_eq!(filter(&all, &web, today).len(), 3);
        let mut tagged = s.clone();
        tagged.search = "#ışı".into();
        assert_eq!(
            filter(&all, &tagged, today).len(),
            1,
            "a # search matches tag prefixes, Turkish case"
        );
        let mut by_project = s;
        by_project.rows = Rows::Project;
        let r = rows(&shown, &by_project, "Ungrouped");
        assert_eq!(
            r.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(),
            ["p:Web", "p:Mobil"]
        );
    }

    #[test]
    fn reads_and_writes_the_stored_settings() {
        let s = Settings::read(
            &json!({"gorunum": "liste", "satir": "grup", "bitti": "hepsi", "wip": 5, "goster": {"grup": true}, "suz": {"bende": true}}),
        );
        assert_eq!(
            s.view, VIEW_LIST,
            "settings stored with the old names still read"
        );
        assert_eq!(s.done, ALL_DONE);
        assert!(
            s.to_json().get("view").is_some() && s.to_json().get("gorunum").is_none(),
            "they are written with the new names"
        );
        assert_eq!(s.rows, Rows::Group);
        assert!(
            s.shown.group && s.shown.project,
            "missing switches keep their defaults"
        );
        assert!(s.filter.mine);
        assert_eq!(Settings::read(&s.to_json()), s);
        assert_eq!(Settings::read(&json!("broken")), Settings::default());
        assert_eq!(Settings::default().columns().len(), 4);
    }

    #[test]
    fn counts_days_across_months_and_years() {
        assert_eq!(days_before("2026-03-01", 1), "2026-02-28");
        assert_eq!(days_before("2024-03-01", 1), "2024-02-29");
        assert_eq!(days_before("2027-01-05", 14), "2026-12-22");
    }
}
