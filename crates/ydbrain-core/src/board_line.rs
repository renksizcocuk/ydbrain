//! The task line format of a board, shared by the app's Board view and the engine:
//! `- [ ] Text #tag ~M ⏳ 2026-11-01 ✅ 2026-10-21`, boxes ` ` todo, `/` doing, `?` waiting, `x` done, `-` dropped, and a
//! drop marker at the end of the line: `⛔ 2026-11-01 (previous: doing) Reason: the owner's note`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value as Json, json};

use crate::error::{Result, VaultError};
use crate::schema::DEFAULT_GROUP;
use crate::text_rules::{self, DOT, NOT_WHITESPACE as NOT_WS, WHITESPACE as WS};

/// Boxes and the task status each one stands for.
pub const STATUSES: [(char, &str); 5] = [
    (' ', "todo"),
    ('/', "doing"),
    ('?', "waiting"),
    ('x', "done"),
    ('-', "dropped"),
];

#[expect(
    clippy::expect_used,
    reason = "the patterns are constants; the golden tests compile every one of them"
)]
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid board pattern")
}

static BOX: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^({WS}*)[-*]{WS}+\[([ /?xX\-])\]{WS}+({DOT}*)$")));
static BOX_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"^({WS}*[-*]{WS}+)\[[ /?xX\-]\]")));
static DONE_MARK: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"{WS}*✅{WS}*[0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}}")));
static DONE_DATE: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"✅{WS}*([0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}})")));
static DUE_MARK: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"{WS}*⏳{WS}*[0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}}")));
static DUE_DATE: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"⏳{WS}*([0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}})")));
static DROP_MARK: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"{WS}*⛔{WS}*([0-9]{{4}}-[0-9]{{2}}-[0-9]{{2}})(?:{WS}*\(previous:{WS}*([^)]*)\))?(?:{WS}*Reason:{WS}*({DOT}*))?$"
    ))
});
static TAG: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"(?:^|{WS})#([^\t\n\x0B\x0C\r \x{{A0}}\x{{1680}}\x{{2000}}-\x{{200A}}\x{{2028}}\x{{2029}}\x{{202F}}\x{{205F}}\x{{3000}}\x{{FEFF}}#]+)"
    ))
});
static SIZE: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"(?:^|{WS})~([SML])(?-u:\b)")));
static MARKER_WORD: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"(?:^|{WS})[#~]{NOT_WS}+")));
static WS_RUN: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"{WS}+")));
static REASON_JUNK: LazyLock<Regex> = LazyLock::new(|| regex(r"[#~⏳✅⛔()]"));
static GROUP_HEADING: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^##{WS}+")));

/// Status name of a box.
pub fn status_of(box_char: char) -> Option<&'static str> {
    STATUSES
        .iter()
        .find(|(b, _)| *b == box_char)
        .map(|(_, s)| *s)
}

fn box_of(status: &str) -> Option<char> {
    STATUSES.iter().find(|(_, s)| *s == status).map(|(b, _)| *b)
}

/// The drop marker of a dropped task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    /// Day it was dropped.
    pub date: String,
    /// Box it had before, when the marker names a known status.
    pub previous: Option<char>,
    /// The owner's reason.
    pub reason: String,
}

/// One parsed task line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskLine {
    /// Indentation width (UTF-16 code units).
    pub indent: usize,
    /// The box character.
    pub box_char: char,
    /// The text without markers, tags and size.
    pub text: String,
    /// Tags (`#tag`).
    pub tags: Vec<String>,
    /// Size (`~S`, `~M`, `~L`).
    pub size: Option<String>,
    /// Due date (`⏳ YYYY-MM-DD`).
    pub due: Option<String>,
    /// Done date (`✅ YYYY-MM-DD`).
    pub done_on: Option<String>,
    /// Drop marker.
    pub dropped: Option<Dropped>,
}

impl TaskLine {
    /// Status name.
    pub fn status(&self) -> &'static str {
        status_of(self.box_char).unwrap_or("todo")
    }

    /// The line as the window reads it.
    pub fn to_json(&self) -> Json {
        json!({
            "indent": self.indent, "box": self.box_char.to_string(), "status": self.status(), "text": self.text,
            "tags": self.tags, "size": self.size, "due": self.due, "done_on": self.done_on,
            "dropped": self.dropped.as_ref().map(|d| json!({"date": d.date, "previous": d.previous.map(|c| c.to_string()), "reason": d.reason})),
        })
    }
}

fn collapse(s: &str) -> String {
    WS_RUN.replace_all(s, " ").into_owned()
}

/// Parses a task line; `None` for any other line.
pub fn parse(line: &str) -> Option<TaskLine> {
    let caps = BOX.captures(line)?;
    let indent = caps.get(1).map_or(0, |m| m.as_str().encode_utf16().count());
    let raw_box = caps
        .get(2)
        .and_then(|m| m.as_str().chars().next())
        .unwrap_or(' ');
    let box_char = if raw_box == 'X' { 'x' } else { raw_box };
    let rest = caps.get(3).map_or("", |m| m.as_str());
    let drop_caps = DROP_MARK.captures(rest);
    let dropped = drop_caps.as_ref().map(|d| {
        let previous_name = text_rules::trim(d.get(2).map_or("", |m| m.as_str()));
        Dropped {
            date: d.get(1).map_or("", |m| m.as_str()).to_string(),
            previous: box_of(previous_name),
            reason: text_rules::trim(d.get(3).map_or("", |m| m.as_str())).to_string(),
        }
    });
    let body = match drop_caps.as_ref().and_then(|d| d.get(0)) {
        Some(m) => &rest[..m.start()],
        None => rest,
    };
    let tags = TAG
        .captures_iter(body)
        .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
        .collect();
    let size = SIZE
        .captures(body)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string());
    let due = DUE_DATE
        .captures(body)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string());
    let done_on = DONE_DATE
        .captures(body)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string());
    let without_done = DONE_MARK.replace_all(body, "");
    let without_due = DUE_MARK.replace_all(&without_done, "");
    let without_markers = MARKER_WORD.replace_all(&without_due, " ");
    let text = text_rules::trim(&collapse(&without_markers)).to_string();
    Some(TaskLine {
        indent,
        box_char,
        text,
        tags,
        size,
        due,
        done_on,
        dropped,
    })
}

/// A refusal whose code is the language pack key the window shows.
fn invalid(key: &'static str, message: impl Into<String>) -> VaultError {
    VaultError::translated(key, message, serde_json::json!({}))
}

/// Changes the box; `x` adds `✅ day`, any other box removes the done date (`⏳` stays); leaving a drop removes its
/// marker.
pub fn set_box(line: &str, box_char: char, day: &str) -> Result<String> {
    if status_of(box_char).is_none() {
        return Err(invalid(
            "board.error.bad_status",
            format!("invalid status: {box_char}"),
        )
        .with_params(serde_json::json!({"status": box_char.to_string()})));
    }
    let boxed = BOX_PREFIX
        .replace(line, format!("${{1}}[{box_char}]").as_str())
        .into_owned();
    let mut s = DONE_MARK.replace_all(&boxed, "").into_owned();
    if box_char != '-' {
        s = DROP_MARK.replace(&s, "").into_owned();
    }
    if box_char == 'x' {
        s = format!("{} ✅ {day}", text_rules::trim_end(&s));
    }
    Ok(s)
}

/// Drops a task with a reason: box `-`, then `⛔ day (previous: status) Reason: reason` at the end. Markers and
/// brackets are removed from the reason so they are not read as tags or markers.
pub fn drop_line(line: &str, reason: &str, day: &str) -> Result<String> {
    let task = parse(line).ok_or_else(|| invalid("board.error.not_task", "not a task line"))?;
    if task.box_char == '-' {
        return Err(invalid(
            "board.error.already_dropped",
            "the task is already dropped",
        ));
    }
    let reason = text_rules::trim(&collapse(&REASON_JUNK.replace_all(reason, ""))).to_string();
    if reason.is_empty() {
        return Err(invalid(
            "board.error.need_reason",
            "a reason for dropping is required",
        ));
    }
    let dropped = set_box(line, '-', day)?;
    Ok(format!(
        "{} ⛔ {day} (previous: {}) Reason: {reason}",
        text_rules::trim_end(&dropped),
        task.status()
    ))
}

/// Undoes a drop: back to the previous box (todo when the marker names none); back to done adds `✅ day` again.
pub fn undrop_line(line: &str, day: &str) -> Result<String> {
    let task = parse(line).ok_or_else(|| invalid("board.error.not_task", "not a task line"))?;
    if task.box_char != '-' {
        return Err(invalid(
            "board.error.not_dropped",
            "the task is not dropped",
        ));
    }
    let previous = task.dropped.and_then(|d| d.previous).unwrap_or(' ');
    set_box(&DROP_MARK.replace(line, ""), previous, day)
}

/// Fields of a new task line.
#[derive(Debug, Clone, Default)]
pub struct NewTask<'a> {
    /// Task text.
    pub text: &'a str,
    /// Tags (a leading `#` is optional).
    pub tags: &'a [String],
    /// Size: S, M or L.
    pub size: Option<&'a str>,
    /// Due date, YYYY-MM-DD.
    pub due: Option<&'a str>,
    /// Indentation width in spaces.
    pub indent: usize,
}

/// Builds a new task line (box `[ ]`).
pub fn make_line(task: &NewTask<'_>) -> Result<String> {
    let text = text_rules::trim(&collapse(task.text)).to_string();
    if text.is_empty() {
        return Err(invalid("board.error.no_text", "task text is required"));
    }
    let size = task.size.filter(|s| !s.is_empty());
    if size.is_some_and(|s| !matches!(s, "S" | "M" | "L")) {
        return Err(invalid("board.error.bad_size", "size must be S, M or L"));
    }
    let due = task.due.filter(|d| !d.is_empty());
    let date_ok = |d: &str| {
        d.len() == 10
            && d.bytes().enumerate().all(|(i, b)| {
                if i == 4 || i == 7 {
                    b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
    };
    if due.is_some_and(|d| !date_ok(d)) {
        return Err(invalid(
            "board.error.bad_due",
            "due date must be YYYY-MM-DD",
        ));
    }
    let tags = task
        .tags
        .iter()
        .map(|t| {
            format!(
                "#{}",
                WS_RUN.replace_all(t.strip_prefix('#').unwrap_or(t), "-")
            )
        })
        .collect::<Vec<_>>()
        .join(" ");
    let parts: Vec<String> = [
        text,
        tags,
        size.map(|s| format!("~{s}")).unwrap_or_default(),
        due.map(|d| format!("⏳ {d}")).unwrap_or_default(),
    ]
    .into_iter()
    .filter(|p| !p.is_empty())
    .collect();
    Ok(format!(
        "{}- [ ] {}",
        " ".repeat(task.indent),
        parts.join(" ")
    ))
}

/// Line ending of a text: CRLF when it has any, else LF.
pub fn line_ending(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

/// Splits on `\r?\n`.
pub fn split_lines(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect()
}

fn group_name(line: &str) -> Option<String> {
    let m = GROUP_HEADING.find(line)?;
    Some(text_rules::trim(&line[m.end()..]).to_string())
}

/// Adds a task line to a group (`## heading`, matched without case); a missing group is opened at the end of the text.
/// The text's line ending is kept.
pub fn add_to_group(text: &str, group: Option<&str>, line: &str) -> String {
    let ending = line_ending(text);
    let mut lines = split_lines(text);
    let heading =
        text_rules::trim(group.filter(|g| !g.is_empty()).unwrap_or(DEFAULT_GROUP)).to_string();
    let found = lines
        .iter()
        .position(|l| group_name(l).is_some_and(|g| g.to_lowercase() == heading.to_lowercase()));
    match found {
        None => {
            while lines.last().is_some_and(String::is_empty) {
                lines.pop();
            }
            lines.extend([
                String::new(),
                format!("## {heading}"),
                line.to_string(),
                String::new(),
            ]);
        }
        Some(g) => {
            let mut end = g + 1;
            while end < lines.len() && !GROUP_HEADING.is_match(&lines[end]) {
                end += 1;
            }
            let mut at = end;
            while at > g + 1 && lines[at - 1].is_empty() {
                at -= 1;
            }
            lines.insert(at, line.to_string());
        }
    }
    lines.join(ending)
}
