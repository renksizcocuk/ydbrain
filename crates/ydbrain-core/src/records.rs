//! Vault records: one Markdown file per record with front matter. Creates ids, enforces each type's status machine,
//! freezes accepted decision bodies (`body_sha`), links supersessions and closes replaced facts and handoffs. Nothing
//! is deleted. Callers hold the vault lock around every write.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::clock::LocalTime;
use crate::error::{Result, VaultError};
use crate::frontmatter::{self, FrontMatter, Value};
use crate::schema::{self, DECISION, FACT, HANDOFF, RecordType};
use crate::text_rules;

/// Hex digits of the body hash stored in `body_sha`.
const BODY_SHA_HEX_DIGITS: usize = 16;
/// Digits of the number part of an id (`D-0001`).
const ID_DIGITS: usize = 4;

/// One record read from its file.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// Id, e.g. `D-0001`.
    pub id: String,
    /// The record type.
    pub record_type: &'static RecordType,
    /// Front matter.
    pub data: FrontMatter,
    /// Markdown body.
    pub body: String,
    /// The record's file.
    pub file: PathBuf,
}

impl Record {
    /// Text of a front matter field, or "" when absent.
    pub fn text(&self, key: &str) -> String {
        self.data
            .get(key)
            .map(text_rules::string)
            .unwrap_or_default()
    }

    /// The record's status.
    pub fn status(&self) -> String {
        self.text("status")
    }
}

/// Who writes, when, and in which scope.
#[derive(Debug, Clone, Copy)]
pub struct WriteOptions<'a> {
    /// Actor name (`owner` or an agent name).
    pub actor: &'a str,
    /// Current local time.
    pub now: LocalTime,
    /// Scope of a log entry, when not the default.
    pub scope: Option<&'a str>,
}

/// Hash of a body with line endings and outer whitespace normalised, so re-saving does not count as a change.
pub fn body_sha(body: &str) -> String {
    let normalised = body.replace("\r\n", "\n");
    let digest = Sha256::digest(text_rules::trim(&normalised).as_bytes());
    digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        .chars()
        .take(BODY_SHA_HEX_DIGITS)
        .collect()
}

fn normalise_body(body: &str) -> String {
    let normalised = body.replace("\r\n", "\n");
    let trimmed = text_rules::trim(&normalised);
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

/// File-name safe title fragment, cut at 60 UTF-16 code units.
pub fn slug(title: &str) -> String {
    let replaced: String = title
        .chars()
        .map(|c| {
            if matches!(
                c,
                '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'..='\u{1F}'
            ) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let collapsed = replaced
        .split(text_rules::is_whitespace)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut units = 0;
    let cut: String = text_rules::trim(&collapsed)
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= schema::MAX_SLUG_UNITS
        })
        .collect();
    let trimmed = cut.trim_end_matches(['.', ' ']);
    if trimmed.is_empty() {
        schema::UNTITLED_SLUG.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Splits `D-0001` into its type and number.
fn parse_id(id: &str) -> Option<(&'static RecordType, u64)> {
    let (prefix, number) = id.split_once('-')?;
    let mut chars = prefix.chars();
    let letter = chars.next()?;
    if chars.next().is_some()
        || !letter.is_ascii_uppercase()
        || number.len() < ID_DIGITS
        || !number.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some((schema::record_type_by_prefix(letter)?, number.parse().ok()?))
}

fn id_number(id: &str) -> u64 {
    parse_id(id).map_or(0, |(_, n)| n)
}

/// Writes a file through a temporary file and a rename, so readers never see half a file.
pub fn atomic_write(file: &Path, text: &str) -> Result<()> {
    let dir = file
        .parent()
        .ok_or_else(|| VaultError::new("io", format!("{} has no parent folder", file.display())))?;
    fs::create_dir_all(dir).map_err(|e| VaultError::io(dir, &e))?;
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp{}", std::process::id()));
    fs::write(&tmp, text).map_err(|e| VaultError::io(&tmp, &e))?;
    fs::rename(&tmp, file).map_err(|e| VaultError::io(file, &e))?;
    crate::snapshot_cache::forget(file);
    Ok(())
}

fn read_record(file: &Path, record_type: &'static RecordType) -> Option<Record> {
    let text = fs::read_to_string(file).ok()?;
    let doc = frontmatter::parse(&text);
    let id = match doc.data.get("id") {
        None | Some(Value::Null | Value::Bool(false)) => return None,
        Some(Value::Text(s)) if s.is_empty() => return None,
        Some(v) => text_rules::string(v),
    };
    if doc.data.get("type") != Some(&Value::Text(record_type.name.to_string())) {
        return None;
    }
    Some(Record {
        id,
        record_type,
        data: doc.data,
        body: doc.body,
        file: file.to_path_buf(),
    })
}

/// All records of a type in a vault, sorted by id number.
pub fn list(vault: &Path, type_name: &str) -> Result<Vec<Record>> {
    let record_type = schema::record_type(type_name)
        .ok_or_else(|| VaultError::new("bad_type", format!("unknown record type: {type_name}")))?;
    Ok(list_of(vault, record_type))
}

fn list_of(vault: &Path, record_type: &'static RecordType) -> Vec<Record> {
    let Ok(entries) = fs::read_dir(vault.join(record_type.folder)) else {
        return Vec::new();
    };
    let mut records: Vec<Record> = entries
        .filter_map(std::result::Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md"))
        .filter_map(|p| read_record(&p, record_type))
        .collect();
    records.sort_by_key(|r| id_number(&r.id));
    records
}

/// One record by id.
pub fn get(vault: &Path, id: &str) -> Result<Record> {
    let (record_type, _) = parse_id(id).ok_or_else(|| {
        VaultError::with_hint(
            "bad_id",
            format!("not a record id: {id}"),
            "ids look like D-0001 (decision), F-0001 (fact), H-0001 (handover)",
        )
    })?;
    list_of(vault, record_type)
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| {
            VaultError::with_hint(
                "not_found",
                format!("no record {id}"),
                "use query to find the id",
            )
        })
}

fn next_id(vault: &Path, record_type: &'static RecordType) -> String {
    let next = list_of(vault, record_type)
        .last()
        .map_or(1, |r| id_number(&r.id) + 1);
    format!("{}-{next:0width$}", record_type.prefix, width = ID_DIGITS)
}

fn save(record: &Record) -> Result<()> {
    atomic_write(
        &record.file,
        &frontmatter::stringify(&record.data, &record.body),
    )
}

fn is_blank(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(v) => text_rules::trim(&text_rules::string(v)).is_empty(),
    }
}

/// Creates a record. Required fields are checked; unknown fields are rejected so typos do not become data.
pub fn create(
    vault: &Path,
    type_name: &str,
    fields: &FrontMatter,
    body: &str,
    opts: &WriteOptions<'_>,
) -> Result<Record> {
    let record_type = schema::record_type(type_name)
        .ok_or_else(|| VaultError::new("bad_type", format!("unknown record type: {type_name}")))?;
    for key in record_type.required {
        if is_blank(fields.get(key)) {
            return Err(VaultError::new(
                "missing_field",
                format!("{type_name} needs {key}"),
            ));
        }
    }
    let base = ["title", "status", "subject", "key", "value"];
    let known: Vec<&str> = base.iter().chain(record_type.fields).copied().collect();
    if let Some((unknown, _)) = fields
        .entries()
        .iter()
        .find(|(k, _)| !known.contains(&k.as_str()))
    {
        return Err(VaultError::with_hint(
            "unknown_field",
            format!("{type_name} has no field {unknown}"),
            format!("fields: {}", known.join(", ")),
        ));
    }
    let status = if text_rules::truthy(fields.get("status")) {
        fields
            .get("status")
            .map(text_rules::string)
            .unwrap_or_default()
    } else {
        record_type.initial.to_string()
    };
    if status != record_type.initial && !record_type.reachable(&status) {
        return Err(VaultError::new(
            "bad_status",
            format!("{type_name} cannot start as {status}"),
        ));
    }
    let now = opts.now.stamp();
    let id = next_id(vault, record_type);
    let title = text_rules::trim(
        &fields
            .get("title")
            .map(text_rules::string)
            .unwrap_or_default(),
    )
    .to_string();
    let mut data = FrontMatter::default();
    data.set("id", Value::Text(id.clone()));
    data.set("type", Value::Text(record_type.name.to_string()));
    data.set("title", Value::Text(title.clone()));
    data.set("status", Value::Text(status.clone()));
    for key in ["subject", "key", "value"].iter().chain(record_type.fields) {
        if let Some(value) = fields.get(key) {
            data.set(key, value.clone());
        }
    }
    data.set("recorded_by", Value::Text(opts.actor.to_string()));
    data.set("created_at", Value::Text(now.clone()));
    data.set("updated_at", Value::Text(now));
    data.set("schema", Value::Number(f64::from(schema::SCHEMA_VERSION)));
    let body = normalise_body(body);
    if record_type.frozen_when == Some(status.as_str()) {
        data.set("body_sha", Value::Text(body_sha(&body)));
    }
    let file = vault
        .join(record_type.folder)
        .join(format!("{id} {}.md", slug(&title)));
    let record = Record {
        id,
        record_type,
        data,
        body,
        file,
    };
    save(&record)?;
    Ok(record)
}

/// Moves a record to a new status if its machine allows it; `extra` fields are set together with the status.
pub fn transition(
    vault: &Path,
    id: &str,
    status: &str,
    opts: &WriteOptions<'_>,
    extra: &FrontMatter,
) -> Result<Record> {
    let mut record = get(vault, id)?;
    let current = record.status();
    let allowed = record.record_type.next_statuses(&current);
    if !allowed.contains(&status) {
        let hint = if allowed.is_empty() {
            format!("{current} is final")
        } else {
            format!("allowed: {}", allowed.join(", "))
        };
        return Err(VaultError::with_hint(
            "bad_transition",
            format!("{id} is {current}; it cannot become {status}"),
            hint,
        ));
    }
    record.data.set("status", Value::Text(status.to_string()));
    for (key, value) in extra.entries() {
        record.data.set(key, value.clone());
    }
    record.data.set("updated_at", Value::Text(opts.now.stamp()));
    if record.record_type.frozen_when == Some(status) {
        record
            .data
            .set("body_sha", Value::Text(body_sha(&record.body)));
    }
    save(&record)?;
    Ok(record)
}

/// Sets plain fields on a record without a status change (e.g. confirmed, verified_at, pinned).
pub fn set_fields(
    vault: &Path,
    id: &str,
    fields: &FrontMatter,
    opts: &WriteOptions<'_>,
) -> Result<Record> {
    let mut record = get(vault, id)?;
    if let Some((unknown, _)) = fields
        .entries()
        .iter()
        .find(|(k, _)| !record.record_type.fields.contains(&k.as_str()))
    {
        return Err(VaultError::new(
            "unknown_field",
            format!("{} has no field {unknown}", record.record_type.name),
        ));
    }
    for (key, value) in fields.entries() {
        record.data.set(key, value.clone());
    }
    record.data.set("updated_at", Value::Text(opts.now.stamp()));
    save(&record)?;
    Ok(record)
}

/// Supersedes an accepted decision: writes the new accepted decision first (with `supersedes`), then stamps the old
/// one. If the process dies between the two writes, `effective_status` still treats the old decision as superseded.
pub fn supersede(
    vault: &Path,
    old_id: &str,
    fields: &FrontMatter,
    body: &str,
    opts: &WriteOptions<'_>,
) -> Result<Record> {
    let old = get(vault, old_id)?;
    if old.record_type.name != DECISION.name {
        return Err(VaultError::new(
            "bad_type",
            format!("{old_id} is not a decision"),
        ));
    }
    if old.status() != "accepted" {
        return Err(VaultError::new(
            "bad_transition",
            format!(
                "{old_id} is {}; only an accepted decision can be superseded",
                old.status()
            ),
        ));
    }
    // a decision replaces only a decision on its own subject: anything else would silently retire another subject
    let old_subject = old
        .data
        .get("subject")
        .map(text_rules::string)
        .unwrap_or_default();
    if let Some(new_subject) = fields.get("subject").map(text_rules::string)
        && !new_subject.is_empty()
        && !old_subject.is_empty()
        && crate::notes::fold(&new_subject) != crate::notes::fold(&old_subject)
    {
        return Err(VaultError::with_hint(
            "conflict",
            format!("{old_id} decides {old_subject}, not {new_subject}"),
            "supersede the current decision on the same subject, or record without supersedes",
        )
        .with_params(serde_json::json!({"id": old_id})));
    }
    let mut merged = FrontMatter::default();
    if let Some(subject) = old.data.get("subject") {
        merged.set("subject", subject.clone());
    }
    if text_rules::truthy(old.data.get("scope"))
        && let Some(scope) = old.data.get("scope")
    {
        merged.set("scope", scope.clone());
    }
    for (key, value) in fields.entries() {
        merged.set(key, value.clone());
    }
    merged.set("status", Value::Text("accepted".to_string()));
    merged.set("supersedes", Value::Text(old_id.to_string()));
    let next = create(vault, DECISION.name, &merged, body, opts)?;
    let mut link = FrontMatter::default();
    link.set("superseded_by", Value::Text(next.id.clone()));
    transition(vault, old_id, "superseded", opts, &link)?;
    Ok(next)
}

/// Records a fact; an active fact with the same key is closed (`valid_to`, `invalidated_by`), not deleted.
pub fn set_fact(
    vault: &Path,
    fields: &FrontMatter,
    body: &str,
    opts: &WriteOptions<'_>,
) -> Result<Record> {
    let key = text_rules::trim(
        &fields
            .get("key")
            .filter(|v| text_rules::truthy(Some(v)))
            .map(text_rules::string)
            .unwrap_or_default(),
    )
    .to_string();
    if key.is_empty() {
        return Err(VaultError::new("missing_field", "fact needs key"));
    }
    let now = opts.now.stamp();
    let previous: Vec<Record> = list_of(vault, &FACT)
        .into_iter()
        .filter(|f| f.status() == "active" && f.text("key") == key)
        .collect();
    let mut merged = FrontMatter::default();
    merged.set("valid_from", Value::Text(now.clone()));
    merged.set("verified_at", Value::Text(now.clone()));
    for (k, v) in fields.entries() {
        merged.set(k, v.clone());
    }
    merged.set("key", Value::Text(key));
    let next = create(vault, FACT.name, &merged, body, opts)?;
    for p in previous {
        let mut close = FrontMatter::default();
        close.set("valid_to", Value::Text(now.clone()));
        close.set("invalidated_by", Value::Text(next.id.clone()));
        transition(vault, &p.id, "invalidated", opts, &close)?;
    }
    Ok(next)
}

fn scope_of(data: &FrontMatter) -> String {
    if text_rules::truthy(data.get("scope")) {
        data.get("scope")
            .map(text_rules::string)
            .unwrap_or_default()
    } else {
        schema::DEFAULT_SCOPE.to_string()
    }
}

/// What writing a handoff did.
#[derive(Debug)]
pub enum HandoffWrite {
    /// A new current handoff; the previous one of the scope is replaced.
    Written(Record),
    /// The current handoff of the scope already says the same (title and text): nothing is written.
    Unchanged(Record),
}

impl HandoffWrite {
    /// The current handoff after the write.
    #[must_use]
    pub fn record(&self) -> &Record {
        match self {
            Self::Written(r) | Self::Unchanged(r) => r,
        }
    }
}

/// Writes a new current handoff; the previous current handoff of the same scope becomes replaced. The same handoff
/// sent twice (an agent retrying, two hooks firing) leaves one record.
pub fn write_handoff(
    vault: &Path,
    fields: &FrontMatter,
    body: &str,
    opts: &WriteOptions<'_>,
) -> Result<HandoffWrite> {
    let scope = scope_of(fields);
    let previous: Vec<Record> = list_of(vault, &HANDOFF)
        .into_iter()
        .filter(|h| h.status() == "current" && scope_of(&h.data) == scope)
        .collect();
    let title = fields
        .get("title")
        .map(text_rules::string)
        .unwrap_or_default();
    if let Some(same) = previous
        .iter()
        .find(|p| p.text("title") == title && text_rules::trim(&p.body) == text_rules::trim(body))
    {
        return Ok(HandoffWrite::Unchanged(same.clone()));
    }
    let next = create(vault, HANDOFF.name, fields, body, opts)?;
    for p in previous {
        let mut link = FrontMatter::default();
        link.set("replaced_by", Value::Text(next.id.clone()));
        transition(vault, &p.id, "replaced", opts, &link)?;
    }
    Ok(HandoffWrite::Written(next))
}

/// Appends an entry to today's log file (one file per day, newest entry last, nothing is rewritten). Returns the day.
pub fn append_log(vault: &Path, text: &str, opts: &WriteOptions<'_>) -> Result<String> {
    let day = opts.now.date();
    let file = vault.join(schema::LOGS_FOLDER).join(format!("{day}.md"));
    let head = fs::read_to_string(&file).unwrap_or_else(|_| format!("# {day}\n"));
    let scope_tag = match opts.scope {
        Some(scope) if !scope.is_empty() && scope != schema::DEFAULT_SCOPE => format!(" · {scope}"),
        _ => String::new(),
    };
    let entry = format!(
        "\n## {} · {}{scope_tag}\n{}\n",
        opts.now.hour_minute(),
        opts.actor,
        text_rules::trim(text)
    );
    atomic_write(&file, &format!("{}\n{entry}", text_rules::trim_end(&head)))?;
    Ok(day)
}

/// Effective statuses after repairing half-finished supersessions: a decision named in another accepted record's
/// `supersedes` counts as superseded even if its own file was not stamped yet. Returns id -> status in id order.
pub fn effective_status(decisions: &[Record]) -> Vec<(String, String)> {
    let mut map: Vec<(String, String)> = decisions
        .iter()
        .map(|d| (d.id.clone(), d.status()))
        .collect();
    let index: BTreeMap<String, usize> = map
        .iter()
        .enumerate()
        .map(|(i, (id, _))| (id.clone(), i))
        .collect();
    for d in decisions {
        let supersedes = d.text("supersedes");
        if !supersedes.is_empty()
            && ["accepted", "superseded", "deprecated"].contains(&d.status().as_str())
            && let Some(&i) = index.get(&supersedes)
        {
            map[i].1 = "superseded".to_string();
        }
    }
    map
}

/// Whether an accepted decision's body was edited outside the engine after acceptance.
pub fn tampered(record: &Record) -> bool {
    record.record_type.name == DECISION.name
        && text_rules::truthy(record.data.get("body_sha"))
        && body_sha(&record.body) != record.text("body_sha")
}
