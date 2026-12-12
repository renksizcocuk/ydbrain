//! Task boards: the vault's task files are the task store (the app's Board view shows the same files). The default
//! scope uses `tasks/tasks.md`; every other scope has its own `tasks/<scope>/tasks.md`. Writes check that the line is
//! unchanged, back the file up under `data/backups` first, then replace it atomically.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::SystemTime;

use regex::Regex;
use serde_json::{Value as Json, json};
use unicode_normalization::UnicodeNormalization;

use crate::board_line::{self, NewTask, TaskLine, line_ending, split_lines};
use crate::clock::{self, LocalTime};
use crate::error::{Result, VaultError};
use crate::paths;
use crate::records::atomic_write;
use crate::schema::{BOARD_FILE, BOARD_FOLDER, DEFAULT_GROUP, DEFAULT_SCOPE};
use crate::scope::Exclusions;
use crate::subjects::turkish_lowercase;
use crate::text_rules::{self, DOT, WHITESPACE as WS};

/// Backups kept per board file.
const BACKUPS_KEPT: usize = 20;
/// Folder depth searched for boards under the vaults root.
const SCAN_DEPTH: usize = 6;
/// Statuses of a task that is still open.
pub const OPEN: [&str; 3] = ["todo", "doing", "waiting"];

#[expect(
    clippy::expect_used,
    reason = "the patterns are constants; the golden tests compile every one of them"
)]
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid board pattern")
}

static HEADING: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^##{WS}+({DOT}+?){WS}*$")));
static FRONT: LazyLock<Regex> = LazyLock::new(|| regex(r"^\x{FEFF}?---\r?\n([\s\S]*?)\r?\n---"));
static FRONT_SPLIT: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^(\x{FEFF}?---\r?\n)([\s\S]*?)(\r?\n---)"));
static FRONT_KEY: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^([^:#]+):{WS}*({DOT}*)$")));

fn is_default(scope: Option<&str>) -> bool {
    scope.is_none_or(|s| s.is_empty() || s == DEFAULT_SCOPE)
}

/// Board file of a scope.
pub fn board_file(vault: &Path, scope: Option<&str>) -> PathBuf {
    match scope {
        Some(s) if !is_default(scope) => vault.join(BOARD_FOLDER).join(s).join(BOARD_FILE),
        _ => vault.join(BOARD_FOLDER).join(BOARD_FILE),
    }
}

/// Text of a new board.
pub fn initial_board(name: &str, day: &str) -> String {
    format!(
        "---\ntags: [board]\nproject: {name}\nupdated: {day}\n---\n# {name} · Tasks\n\n## {DEFAULT_GROUP}\n\n## Doing\n\n## Done\n"
    )
}

/// Creates a scope's board when it does not exist yet; `write` stores the file.
pub fn ensure_board(
    vault: &Path,
    name: &str,
    day: &str,
    scope: Option<&str>,
    write: impl FnOnce(&Path, &str) -> Result<()>,
) -> Result<()> {
    let file = board_file(vault, scope);
    if file.exists() {
        return Ok(());
    }
    let title = match scope {
        Some(s) if !is_default(scope) => format!("{name} · {s}"),
        _ => name.to_string(),
    };
    write(&file, &initial_board(&title, day))
}

/// One task line of a board with its place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardTask {
    /// Line index in the file (0-based).
    pub line_no: usize,
    /// The raw line.
    pub raw: String,
    /// The parsed line.
    pub task: TaskLine,
    /// Group heading it is under ("" before the first heading).
    pub group: String,
    /// Line index of the parent task (the nearest less indented task above it).
    pub parent: Option<usize>,
}

/// A parsed board text: its groups in order and its task lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedBoard {
    /// Group headings, first appearance order.
    pub groups: Vec<String>,
    /// Task lines.
    pub tasks: Vec<BoardTask>,
}

impl ParsedBoard {
    /// As the window reads it.
    pub fn to_json(&self) -> Json {
        json!({"groups": self.groups, "tasks": self.tasks.iter().map(task_json).collect::<Vec<_>>()})
    }
}

fn task_json(t: &BoardTask) -> Json {
    let mut v = json!({"line": t.line_no, "raw": t.raw});
    if let (Json::Object(map), Json::Object(line)) = (&mut v, t.task.to_json()) {
        map.extend(line);
        map.insert("group".into(), json!(t.group));
        map.insert("parent_line".into(), json!(t.parent));
    }
    v
}

/// Parses a board's text into groups and task lines with their parents.
pub fn parse_board(text: &str) -> ParsedBoard {
    let mut groups: Vec<String> = Vec::new();
    let mut tasks = Vec::new();
    let mut group = String::new();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for (no, line) in split_lines(text).iter().enumerate() {
        if let Some(caps) = HEADING.captures(line) {
            group = caps.get(1).map_or("", |m| m.as_str()).to_string();
            if !groups.contains(&group) {
                groups.push(group.clone());
            }
            stack.clear();
            continue;
        }
        let Some(task) = board_line::parse(line) else {
            continue;
        };
        while stack
            .last()
            .is_some_and(|(indent, _)| *indent >= task.indent)
        {
            stack.pop();
        }
        let parent = stack.last().map(|(_, n)| *n);
        stack.push((task.indent, no));
        tasks.push(BoardTask {
            line_no: no,
            raw: line.clone(),
            task,
            group: group.clone(),
            parent,
        });
    }
    ParsedBoard { groups, tasks }
}

/// The simple front matter reading of the board scanner (`key: value`, quotes stripped).
fn front_values(text: &str) -> Vec<(String, String)> {
    let Some(block) = FRONT.captures(text).and_then(|c| c.get(1)) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for line in split_lines(block.as_str()) {
        if let Some(c) = FRONT_KEY.captures(&line) {
            let key = text_rules::trim(c.get(1).map_or("", |m| m.as_str())).to_string();
            let raw = text_rules::trim(c.get(2).map_or("", |m| m.as_str()));
            let value = raw.strip_prefix(['"', '\'']).unwrap_or(raw);
            let value = value.strip_suffix(['"', '\'']).unwrap_or(value).to_string();
            match out.iter_mut().find(|(k, _)| *k == key) {
                Some(entry) => entry.1 = value,
                None => out.push((key, value)),
            }
        }
    }
    out
}

fn value_of<'a>(values: &'a [(String, String)], key: &str) -> Option<&'a str> {
    values
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty())
}

/// A board found by the scanner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardSummary {
    /// The vault folder it belongs to (first folder under the vaults root).
    pub vault: String,
    /// Project name: the front matter's `project`, else the folder around it.
    pub project: String,
    /// The board file.
    pub file: PathBuf,
    /// The front matter's `updated` day.
    pub updated: String,
    /// The parsed board.
    pub board: ParsedBoard,
}

impl BoardSummary {
    /// As the window reads it, with the file relative to `root`.
    pub fn to_json(&self, root: &Path) -> Json {
        let rel = self
            .file
            .strip_prefix(root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let mut v = json!({"vault": self.vault, "project": self.project, "file": rel, "updated": self.updated});
        if let (Json::Object(map), Json::Object(b)) = (&mut v, self.board.to_json()) {
            map.extend(b);
        }
        v
    }
}

/// Folders starting with an underscore hold templates, not live boards.
fn is_template_folder(name: &str) -> bool {
    name.starts_with('_')
}

fn board_files(root: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, skip: &Exclusions, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.filter_map(std::result::Result::ok) {
            let name = e.file_name().to_string_lossy().into_owned();
            if skip.skips(&name) || is_template_folder(&name) {
                continue;
            }
            let path = e.path();
            let kind = e.file_type();
            if kind.as_ref().is_ok_and(fs::FileType::is_dir) && depth < SCAN_DEPTH {
                // each vault (the first level) brings its own exclusions
                let inner = if depth == 0 {
                    Exclusions::of_vault(&path)
                } else {
                    skip.clone()
                };
                walk(root, &path, &inner, depth + 1, out);
            } else if kind.as_ref().is_ok_and(fs::FileType::is_file)
                && name == BOARD_FILE
                && in_board_folder(root, &path)
            {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &Exclusions::default(), 0, &mut out);
    out
}

fn relative_parts(root: &Path, file: &Path) -> Vec<String> {
    file.strip_prefix(root)
        .map(|p| p.iter().map(|c| c.to_string_lossy().into_owned()).collect())
        .unwrap_or_default()
}

fn in_board_folder(root: &Path, file: &Path) -> bool {
    relative_parts(root, file).iter().any(|p| p == BOARD_FOLDER)
}

fn fold(s: &str) -> String {
    turkish_lowercase(s).nfc().collect()
}

/// Every board under the vaults root, sorted by project name.
pub fn scan(root: &Path) -> Vec<BoardSummary> {
    let mut boards: Vec<BoardSummary> = board_files(root)
        .into_iter()
        .filter_map(|file| {
            let text = fs::read_to_string(&file).ok()?;
            let values = front_values(&text);
            let rel = relative_parts(root, &file);
            let i = rel.iter().rposition(|p| p == BOARD_FOLDER).unwrap_or(0);
            let around = match rel.get(i + 1) {
                Some(next) if next != BOARD_FILE => next.clone(),
                _ => i
                    .checked_sub(1)
                    .and_then(|j| rel.get(j))
                    .or_else(|| rel.first())
                    .cloned()
                    .unwrap_or_default(),
            };
            let project = value_of(&values, "project").map_or(around, str::to_string);
            Some(BoardSummary {
                vault: rel.first().cloned().unwrap_or_default(),
                project,
                updated: value_of(&values, "updated").unwrap_or_default().to_string(),
                board: parse_board(&text),
                file,
            })
        })
        .collect();
    boards.sort_by(|a, b| {
        fold(&a.project)
            .encode_utf16()
            .cmp(fold(&b.project).encode_utf16())
    });
    boards
}

/// Where boards live and where their backups go.
#[derive(Debug, Clone, Copy)]
pub struct BoardPlace<'a> {
    /// The vaults root; only boards inside it are written.
    pub vaults_root: &'a Path,
    /// The data root; backups go to `backups/` under it.
    pub data_root: &'a Path,
    /// Current local time (done dates, `updated`, backup names).
    pub now: LocalTime,
}

struct Prepared {
    file: PathBuf,
    rel: Vec<String>,
    text: String,
    ending: &'static str,
    lines: Vec<String>,
}

/// A refusal whose code is the language pack key the window shows.
fn invalid(key: &'static str, message: &str) -> VaultError {
    VaultError::translated(key, message, serde_json::json!({}))
}

fn prepare(place: &BoardPlace<'_>, file: &Path) -> Result<Prepared> {
    let root = paths::resolve(&place.vaults_root.to_string_lossy());
    let target =
        crate::files::in_root(place.vaults_root, &file.to_string_lossy()).map_err(|_| {
            invalid(
                "board.error.outside",
                "the file is outside the vaults folder: not written",
            )
        })?;
    let prefix = format!("{}\\", root.trim_end_matches('\\'));
    if target.len() <= prefix.len() {
        return Err(invalid(
            "board.error.outside",
            "the file is outside the vaults folder: not written",
        ));
    }
    let rel: Vec<String> = target[prefix.len()..]
        .split('\\')
        .map(str::to_string)
        .collect();
    let file = PathBuf::from(&target);
    if file.file_name().is_none_or(|n| n != BOARD_FILE) || !rel.iter().any(|p| p == BOARD_FOLDER) {
        return Err(invalid(
            "board.error.not_board",
            "this file is not a task board: not written",
        ));
    }
    let text = fs::read_to_string(&file).map_err(|e| VaultError::io(&file, &e))?;
    let ending = line_ending(&text);
    let lines = split_lines(&text);
    Ok(Prepared {
        file,
        rel,
        text,
        ending,
        lines,
    })
}

fn check_line(prepared: &Prepared, line_no: usize, old: &str) -> Result<usize> {
    match prepared.lines.get(line_no) {
        Some(current) if current == old => Ok(line_no),
        _ => Err(VaultError::new(
            "board_changed",
            "the board file changed meanwhile: reload and try again",
        )),
    }
}

/// Sets `key: value` lines in the front matter (replaces the first line starting with `key:` or adds one).
fn set_front_values(text: &str, values: &[(&str, &str)]) -> String {
    let Some(caps) = FRONT_SPLIT.captures(text) else {
        return text.to_string();
    };
    let ending = line_ending(text);
    let mut lines = split_lines(caps.get(2).map_or("", |m| m.as_str()));
    for (key, value) in values {
        let prefix = format!("{key}:");
        let line = format!("{key}: {value}");
        match lines.iter().position(|l| l.starts_with(&prefix)) {
            Some(i) => lines[i] = line,
            None => lines.push(line),
        }
    }
    let end = caps.get(0).map_or(0, |m| m.end());
    format!(
        "{}{}{}{}",
        caps.get(1).map_or("", |m| m.as_str()),
        lines.join(ending),
        caps.get(3).map_or("", |m| m.as_str()),
        &text[end..]
    )
}

fn compact_stamp(now: LocalTime) -> String {
    format!(
        "{:04}{:02}{:02}{:02}{:02}{:02}",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    )
}

/// Copies a board file into `data/backups/<vault>/<folders>/` before it is written; keeps the newest copies.
fn backup(place: &BoardPlace<'_>, rel: &[String], file: &Path) -> Result<()> {
    let (vault, inner) = rel.split_first().ok_or_else(|| {
        invalid(
            "board.error.no_backup",
            "backup failed, not written: no vault",
        )
    })?;
    let (name, folders) = inner.split_last().ok_or_else(|| {
        invalid(
            "board.error.no_backup",
            "backup failed, not written: no file",
        )
    })?;
    let mut dir = place.data_root.join("backups").join(vault);
    for f in folders {
        dir.push(f);
    }
    let fail = |e: &std::io::Error| {
        invalid(
            "board.error.no_backup",
            &format!("backup failed, not written: {e}"),
        )
    };
    fs::create_dir_all(&dir).map_err(|e| fail(&e))?;
    let stamp = compact_stamp(place.now);
    let mut target = dir.join(format!("{name}.{stamp}.bak"));
    let mut n = 0;
    while target.exists() {
        n += 1;
        target = dir.join(format!("{name}.{stamp}-{n}.bak"));
    }
    fs::copy(file, &target).map_err(|e| fail(&e))?;
    let mut copies: Vec<String> = fs::read_dir(&dir)
        .map_err(|e| fail(&e))?
        .filter_map(std::result::Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|f| f.starts_with(&format!("{name}.")) && f.ends_with(".bak"))
        .collect();
    copies.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let excess = copies.len().saturating_sub(BACKUPS_KEPT);
    for old in &copies[..excess] {
        let _ = fs::remove_file(dir.join(old));
    }
    Ok(())
}

fn write_lines(place: &BoardPlace<'_>, prepared: &Prepared, lines: &[String]) -> Result<()> {
    let text = set_front_values(
        &lines.join(prepared.ending),
        &[("updated", &place.now.date())],
    );
    backup(place, &prepared.rel, &prepared.file)?;
    atomic_write(&prepared.file, &text)
}

/// Changes a task's box after checking the line is unchanged. Returns the new line.
pub fn write_box(
    place: &BoardPlace<'_>,
    file: &Path,
    line_no: usize,
    old: &str,
    box_char: char,
) -> Result<String> {
    if board_line::status_of(box_char).is_none() {
        return Err(invalid(
            "board.error.bad_status",
            &format!("invalid status: {box_char} (' ', '/', '?', 'x', '-')"),
        )
        .with_params(serde_json::json!({"status": box_char.to_string()})));
    }
    let prepared = prepare(place, file)?;
    let no = check_line(&prepared, line_no, old)?;
    let mut lines = prepared.lines.clone();
    lines[no] = board_line::set_box(&lines[no], box_char, &place.now.date())?;
    write_lines(place, &prepared, &lines)?;
    Ok(lines[no].clone())
}

/// Rewrites a task's text, tags, size and due date; its box, indentation and done date stay.
pub fn write_edit(
    place: &BoardPlace<'_>,
    file: &Path,
    line_no: usize,
    old: &str,
    task: &NewTask<'_>,
) -> Result<String> {
    let prepared = prepare(place, file)?;
    let no = check_line(&prepared, line_no, old)?;
    let current = board_line::parse(&prepared.lines[no])
        .ok_or_else(|| invalid("board.error.not_task", "not a task line"))?;
    let made = board_line::make_line(&NewTask {
        indent: current.indent,
        ..task.clone()
    })?;
    let mut new_line = made.replacen("- [ ]", &format!("- [{}]", current.box_char), 1);
    if let Some(done) = &current.done_on {
        new_line.push_str(&format!(" ✅ {done}"));
    }
    let mut lines = prepared.lines.clone();
    lines[no] = new_line.clone();
    write_lines(place, &prepared, &lines)?;
    Ok(new_line)
}

/// Adds a task to a group; refuses a task whose text is already on the board (compared with Turkish lower case).
pub fn write_add(
    place: &BoardPlace<'_>,
    file: &Path,
    task: &NewTask<'_>,
    group: Option<&str>,
) -> Result<String> {
    if text_rules::trim(task.text).is_empty() {
        return Err(invalid("board.error.no_text", "task text is required"));
    }
    let prepared = prepare(place, file)?;
    let line = board_line::make_line(task)?;
    let wanted = board_line::parse(&line)
        .map(|t| fold(&t.text))
        .unwrap_or_default();
    if prepared
        .lines
        .iter()
        .any(|l| board_line::parse(l).is_some_and(|t| fold(&t.text) == wanted))
    {
        return Err(invalid(
            "board.error.duplicate",
            "this task is already on the board",
        ));
    }
    let added = board_line::add_to_group(
        &prepared.text,
        Some(group.filter(|g| !g.is_empty()).unwrap_or(DEFAULT_GROUP)),
        &line,
    );
    write_lines(place, &prepared, &split_lines(&added))?;
    Ok(line)
}

/// Drops a task with a reason.
pub fn write_drop(
    place: &BoardPlace<'_>,
    file: &Path,
    line_no: usize,
    old: &str,
    reason: &str,
) -> Result<String> {
    let prepared = prepare(place, file)?;
    let no = check_line(&prepared, line_no, old)?;
    let mut lines = prepared.lines.clone();
    lines[no] = board_line::drop_line(&lines[no], reason, &place.now.date())?;
    write_lines(place, &prepared, &lines)?;
    Ok(lines[no].clone())
}

/// Undoes a drop.
pub fn write_undrop(
    place: &BoardPlace<'_>,
    file: &Path,
    line_no: usize,
    old: &str,
) -> Result<String> {
    let prepared = prepare(place, file)?;
    let no = check_line(&prepared, line_no, old)?;
    let mut lines = prepared.lines.clone();
    lines[no] = board_line::undrop_line(&lines[no], &place.now.date())?;
    write_lines(place, &prepared, &lines)?;
    Ok(lines[no].clone())
}

/// A task as the engine reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// Line index in its board.
    pub line: usize,
    /// Text.
    pub text: String,
    /// Status (todo, doing, waiting, done, dropped).
    pub status: &'static str,
    /// Group heading.
    pub group: String,
    /// Tags.
    pub tags: Vec<String>,
    /// Size.
    pub size: Option<String>,
    /// Due date.
    pub due: Option<String>,
    /// Done date.
    pub done_on: Option<String>,
    /// Reason given when it was dropped.
    pub cancel_reason: Option<String>,
    /// Line of the parent task.
    pub parent_line: Option<usize>,
    /// Scope of the board.
    pub scope: String,
    /// A todo task with no open sub-task.
    pub ready: bool,
    /// The raw line.
    pub raw: String,
    /// When the board file was last changed.
    pub file_mtime: Option<SystemTime>,
}

impl Task {
    /// As the window and the agents read it (the file time as an ISO UTC string).
    pub fn to_json(&self) -> Json {
        json!({
            "line": self.line, "text": self.text, "status": self.status, "group": self.group, "tags": self.tags, "size": self.size,
            "due": self.due, "done_on": self.done_on, "cancel_reason": self.cancel_reason, "parent_line": self.parent_line,
            "scope": self.scope, "ready": self.ready, "raw": self.raw,
            "file_mtime": self.file_mtime.map(clock::iso_utc),
        })
    }
}

/// Tasks of one board in file order. A task with open sub-tasks is not ready: its steps come first.
pub fn tasks(vault: &Path, scope: Option<&str>) -> Vec<Task> {
    let file = board_file(vault, scope);
    let Ok(text) = fs::read_to_string(&file) else {
        return Vec::new();
    };
    let file_mtime = fs::metadata(&file).and_then(|m| m.modified()).ok();
    let scope_name = if is_default(scope) {
        DEFAULT_SCOPE.to_string()
    } else {
        scope.unwrap_or_default().to_string()
    };
    let board = parse_board(&text);
    let open_parents: Vec<usize> = board
        .tasks
        .iter()
        .filter(|t| OPEN.contains(&t.task.status()))
        .filter_map(|t| t.parent)
        .collect();
    board
        .tasks
        .into_iter()
        .map(|t| {
            let status = t.task.status();
            Task {
                line: t.line_no,
                text: t.task.text.clone(),
                status,
                group: t.group,
                tags: t.task.tags.clone(),
                size: t.task.size.clone(),
                due: t.task.due.clone(),
                done_on: t.task.done_on.clone(),
                cancel_reason: t
                    .task
                    .dropped
                    .as_ref()
                    .map(|d| d.reason.clone())
                    .filter(|r| !r.is_empty()),
                parent_line: t.parent,
                scope: scope_name.clone(),
                ready: status == "todo" && !open_parents.contains(&t.line_no),
                raw: t.raw,
                file_mtime,
            }
        })
        .collect()
}

/// Tasks of every scope's board: the default board, then each scope board in name order.
pub fn all_tasks(vault: &Path) -> Vec<Task> {
    let mut scopes: Vec<String> = fs::read_dir(vault.join(BOARD_FOLDER))
        .map(|entries| {
            entries
                .filter_map(std::result::Result::ok)
                .filter(|e| {
                    e.file_type().is_ok_and(|t| t.is_dir()) && e.path().join(BOARD_FILE).exists()
                })
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    scopes.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let mut out = tasks(vault, Some(DEFAULT_SCOPE));
    for s in &scopes {
        out.extend(tasks(vault, Some(s)));
    }
    out
}

/// How a caller names a task: by line number or by its text.
#[derive(Debug, Clone, Default)]
pub struct TaskRef<'a> {
    /// Line index.
    pub line: Option<usize>,
    /// Exact text or a unique part of it.
    pub text: Option<&'a str>,
}

/// Finds one task of a scope by line number or by its text (exact first, then a unique partial match).
pub fn find(vault: &Path, reference: &TaskRef<'_>, scope: Option<&str>) -> Result<Task> {
    let list = tasks(vault, scope);
    if let Some(line) = reference.line
        && let Some(t) = list.iter().find(|t| t.line == line)
    {
        return Ok(t.clone());
    }
    let wanted =
        text_rules::trim(&turkish_lowercase(reference.text.unwrap_or_default())).to_string();
    if wanted.is_empty() {
        return Err(VaultError::new("missing_field", "task needs line or text"));
    }
    let exact: Vec<&Task> = list
        .iter()
        .filter(|t| turkish_lowercase(&t.text) == wanted)
        .collect();
    if exact.len() == 1 {
        return Ok(exact[0].clone());
    }
    let partial: Vec<&Task> = list
        .iter()
        .filter(|t| turkish_lowercase(&t.text).contains(&wanted))
        .collect();
    if partial.len() == 1 {
        return Ok(partial[0].clone());
    }
    let text = reference.text.unwrap_or_default();
    let hint = "give the exact text or the line number from query";
    if partial.is_empty() {
        let place = if is_default(scope) {
            String::new()
        } else {
            format!(" in scope {}", scope.unwrap_or_default())
        };
        Err(VaultError::with_hint(
            "not_found",
            format!("no task \"{text}\"{place}"),
            hint,
        ))
    } else {
        Err(VaultError::with_hint(
            "ambiguous",
            format!("{} tasks match \"{text}\"", partial.len()),
            hint,
        ))
    }
}

fn vaults_root_of(vault: &Path) -> &Path {
    vault.parent().unwrap_or(vault)
}

/// Adds a task to a group (default: the board's default group) of a scope's board, creating the board if needed.
pub fn add(
    vault: &Path,
    data_root: &Path,
    text: &str,
    group: Option<&str>,
    scope: Option<&str>,
    now: LocalTime,
) -> Result<String> {
    let name = vault
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    ensure_board(vault, &name, &now.date(), scope, atomic_write)?;
    let place = BoardPlace {
        vaults_root: vaults_root_of(vault),
        data_root,
        now,
    };
    write_add(
        &place,
        &board_file(vault, scope),
        &NewTask {
            text,
            ..NewTask::default()
        },
        group,
    )
}

/// Changes a task's status (todo, doing, waiting, done); dropping needs a reason and goes through `drop`.
pub fn set_status(
    vault: &Path,
    data_root: &Path,
    reference: &TaskRef<'_>,
    status: &str,
    scope: Option<&str>,
    now: LocalTime,
) -> Result<String> {
    if status == "dropped" {
        return Err(VaultError::with_hint(
            "bad_status",
            "dropping a task needs a reason",
            "use action drop with reason",
        ));
    }
    let box_char = board_line::STATUSES
        .iter()
        .find(|(_, s)| *s == status)
        .map(|(b, _)| *b)
        .ok_or_else(|| {
            let names: Vec<&str> = board_line::STATUSES.iter().map(|(_, s)| *s).collect();
            VaultError::new(
                "bad_status",
                format!("task status must be one of {}", names.join(", ")),
            )
        })?;
    let task = find(vault, reference, scope)?;
    let place = BoardPlace {
        vaults_root: vaults_root_of(vault),
        data_root,
        now,
    };
    write_box(
        &place,
        &board_file(vault, scope),
        task.line,
        &task.raw,
        box_char,
    )
}

/// Drops a task with a reason (kept on the line).
pub fn drop(
    vault: &Path,
    data_root: &Path,
    reference: &TaskRef<'_>,
    reason: &str,
    scope: Option<&str>,
    now: LocalTime,
) -> Result<String> {
    if text_rules::trim(reason).is_empty() {
        return Err(VaultError::new(
            "missing_field",
            "dropping a task needs a reason",
        ));
    }
    let task = find(vault, reference, scope)?;
    let place = BoardPlace {
        vaults_root: vaults_root_of(vault),
        data_root,
        now,
    };
    write_drop(
        &place,
        &board_file(vault, scope),
        task.line,
        &task.raw,
        reason,
    )
}
