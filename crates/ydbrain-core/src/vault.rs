//! Vaults: the program creates every vault itself with the full skeleton (open = create if missing, else open), lists
//! vaults under the vaults root and keeps their settings in `.ydbrain/vault.yaml`: schema version, type, goal and end
//! condition, subjects, the shared vaults it reads, scopes (sub-projects with path patterns) and archive state.
//!
//! Settings keep insertion-ordered object semantics: the parsed keys in file order, then the derived keys;
//! unknown keys survive a rewrite.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value as Json, json};
use unicode_normalization::UnicodeNormalization;

use crate::board;
use crate::clock::LocalTime;
use crate::error::{Result, VaultError};
use crate::frontmatter::{self, FrontMatter, Value};
use crate::paths;
use crate::records::{self, WriteOptions, atomic_write};
use crate::schema::{
    ARCHIVED, DEFAULT_SCOPE, DEFAULT_VAULT_TYPE, FOLDERS, MARKER_DIR, PROJECT, SCHEMA_VERSION,
    SHARED, SHARED_VAULT, VAULT_FILE, VAULT_TYPES,
};
use crate::subjects::{ALIASES_FILE, ALIASES_HEADER, turkish_lowercase};
use crate::text_rules;

const NAME_MIN_UNITS: usize = 2;
const NAME_MAX_UNITS: usize = 60;
const SCAN_DEPTH: usize = 3;
/// Order of the settings in vault.yaml; any other key found in the file is kept after these.
const META_ORDER: [&str; 16] = [
    "schema_version",
    "name",
    "description",
    "type",
    "goal",
    "end_condition",
    "subjects",
    "shared_vaults",
    "scopes",
    "default_scope",
    "project_folder",
    "archived_at",
    "archived_from",
    "archived_reason",
    "created_at",
    "created_by",
];
/// Settings that are written even when they are empty lists.
const ALWAYS_WRITTEN_LISTS: [&str; 3] = ["subjects", "shared_vaults", "scopes"];
/// Key of the derived archive state in the settings object (never written to the file).
const ARCHIVED_KEY: &str = "archived";

#[expect(
    clippy::expect_used,
    reason = "the patterns are constants; the golden tests compile every one of them"
)]
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid vault pattern")
}

static SCOPE_NAME: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^[\p{L}\p{N}][\p{L}\p{N} _.-]{0,40}$"));
static WINDOWS_RESERVED: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(?i)^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\..*)?$"));

/// Names compared without case (Turkish rules), composed and trimmed.
fn fold(s: &str) -> String {
    text_rules::trim(&turkish_lowercase(s).nfc().collect::<String>()).to_string()
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Locale-independent order of vault names: folded name, then exact name, in UTF-16 code units.
fn compare_names(a: &str, b: &str) -> Ordering {
    fold(a)
        .encode_utf16()
        .cmp(fold(b).encode_utf16())
        .then_with(|| a.encode_utf16().cmp(b.encode_utf16()))
}

/// A list, or one value, as trimmed non-empty strings.
fn strings(value: Option<&Value>) -> Vec<String> {
    let items: Vec<String> = match value {
        Some(Value::List(items)) => items.clone(),
        v if text_rules::truthy(v) => v.map(text_rules::string).into_iter().collect(),
        _ => Vec::new(),
    };
    items
        .iter()
        .map(|x| text_rules::trim(x).to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

/// The schema version as a number, 0 when absent or not a number.
fn number_or_zero(value: Option<&Value>) -> f64 {
    let n = match value {
        Some(Value::Number(n)) => *n,
        Some(Value::Bool(b)) => f64::from(u8::from(*b)),
        Some(Value::Text(s)) => {
            let t = text_rules::trim(s);
            if t.is_empty() {
                0.0
            } else {
                t.parse().unwrap_or(f64::NAN)
            }
        }
        _ => 0.0,
    };
    if n.is_nan() { 0.0 } else { n }
}

/// A scope (sub-project) of a vault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    /// Scope name.
    pub name: String,
    /// Folder patterns relative to the project folder (`*` and `**` wildcards).
    pub paths: Vec<String>,
    /// Whether new work may start in it.
    pub closed: bool,
}

impl Scope {
    /// A scope is stored as `name|pattern;pattern|open|closed`.
    fn decode(raw: &str) -> Self {
        let mut parts = raw.split('|');
        let name = text_rules::trim(parts.next().unwrap_or_default()).to_string();
        let paths = parts
            .next()
            .unwrap_or_default()
            .split(';')
            .map(|p| text_rules::trim(p).to_string())
            .filter(|p| !p.is_empty())
            .collect();
        let closed = text_rules::trim(parts.next().unwrap_or("open")) == "closed";
        Self {
            name,
            paths,
            closed,
        }
    }

    fn encode(&self) -> String {
        format!("{}|{}|{}", self.name, self.paths.join(";"), self.state())
    }

    /// `open` or `closed`.
    pub fn state(&self) -> &'static str {
        if self.closed { "closed" } else { "open" }
    }

    fn to_json(&self) -> Json {
        json!({"name": self.name, "paths": self.paths, "state": self.state()})
    }
}

/// Settings of a vault: the file's keys in order plus the derived keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Meta {
    obj: FrontMatter,
    /// Scopes, decoded.
    pub scopes: Vec<Scope>,
}

impl Meta {
    fn get(&self, key: &str) -> Option<&Value> {
        self.obj.get(key)
    }

    /// Vault type.
    pub fn vault_type(&self) -> String {
        self.get("type").map(text_rules::string).unwrap_or_default()
    }

    /// Default scope.
    pub fn default_scope(&self) -> String {
        self.get("default_scope")
            .map(text_rules::string)
            .unwrap_or_default()
    }

    /// Project folder, when set.
    pub fn project_folder(&self) -> Option<String> {
        self.get("project_folder")
            .filter(|v| text_rules::truthy(Some(v)))
            .map(text_rules::string)
    }

    /// A list setting (empty when absent or not a list).
    pub fn list(&self, key: &str) -> Vec<String> {
        match self.get(key) {
            Some(Value::List(items)) => items.clone(),
            _ => Vec::new(),
        }
    }

    fn archived_json(&self) -> Json {
        if self.vault_type() != ARCHIVED {
            return Json::Null;
        }
        let or = |key: &str, default: Json| {
            self.get(key)
                .filter(|v| text_rules::truthy(Some(v)))
                .map_or(default, value_json)
        };
        json!({"at": or("archived_at", Json::Null), "from": or("archived_from", json!(DEFAULT_VAULT_TYPE)), "reason": or("archived_reason", json!(""))})
    }

    fn archived_from(&self) -> String {
        self.get("archived_from")
            .filter(|v| text_rules::truthy(Some(v)))
            .map_or_else(|| DEFAULT_VAULT_TYPE.to_string(), text_rules::string)
    }

    /// The settings object in its reported key order.
    pub fn to_json(&self) -> Json {
        let mut map = Map::new();
        for (key, value) in self.obj.entries() {
            let json = match key.as_str() {
                "scopes" => Json::Array(self.scopes.iter().map(Scope::to_json).collect()),
                ARCHIVED_KEY => self.archived_json(),
                _ => value_json(value),
            };
            map.insert(key.clone(), json);
        }
        Json::Object(map)
    }
}

/// A front matter value as JSON (whole numbers as integers).
pub fn value_json(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(b) => json!(b),
        Value::Number(n) => number_json(*n),
        Value::Text(s) => json!(s),
        Value::List(items) => json!(items),
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "only whole numbers inside the exact i64 range are converted"
)]
fn number_json(n: f64) -> Json {
    if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
        json!(n as i64)
    } else {
        json!(n)
    }
}

fn meta_file(dir: &Path) -> PathBuf {
    dir.join(MARKER_DIR).join(VAULT_FILE)
}

/// Folder for lock files under the data root.
pub fn lock_dir(data_root: &Path) -> PathBuf {
    data_root.join("locks")
}

/// Reads a vault's settings with defaults filled in.
pub fn read_meta(dir: &Path) -> Meta {
    let Ok(text) = fs::read_to_string(meta_file(dir)) else {
        let mut obj = FrontMatter::default();
        obj.set("schema_version", Value::Number(0.0));
        obj.set("type", Value::Text(DEFAULT_VAULT_TYPE.to_string()));
        obj.set("subjects", Value::List(Vec::new()));
        obj.set("shared_vaults", Value::List(Vec::new()));
        obj.set("scopes", Value::List(Vec::new()));
        obj.set("default_scope", Value::Text(DEFAULT_SCOPE.to_string()));
        obj.set(ARCHIVED_KEY, Value::Null);
        return Meta {
            obj,
            scopes: Vec::new(),
        };
    };
    let data = frontmatter::parse(&format!("---\n{text}\n---\n")).data;
    let raw_type = data.get("type").map(text_rules::string).unwrap_or_default();
    let vault_type = if VAULT_TYPES.contains(&raw_type.as_str())
        && matches!(data.get("type"), Some(Value::Text(_)))
    {
        raw_type
    } else {
        DEFAULT_VAULT_TYPE.to_string()
    };
    let keep = |key: &str| {
        data.get(key)
            .filter(|v| text_rules::truthy(Some(v)))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let scopes: Vec<Scope> = strings(data.get("scopes"))
        .iter()
        .map(|s| Scope::decode(s))
        .collect();
    let mut obj = data.clone();
    obj.set(
        "schema_version",
        Value::Number(number_or_zero(data.get("schema_version"))),
    );
    obj.set("type", Value::Text(vault_type));
    obj.set("goal", keep("goal"));
    obj.set("end_condition", keep("end_condition"));
    obj.set("subjects", Value::List(strings(data.get("subjects"))));
    obj.set(
        "shared_vaults",
        Value::List(strings(data.get("shared_vaults"))),
    );
    obj.set("scopes", Value::List(Vec::new()));
    let default_scope = data
        .get("default_scope")
        .filter(|v| text_rules::truthy(Some(v)))
        .cloned()
        .unwrap_or_else(|| Value::Text(DEFAULT_SCOPE.to_string()));
    obj.set("default_scope", default_scope);
    obj.set("project_folder", keep("project_folder"));
    obj.set(ARCHIVED_KEY, Value::Null);
    Meta { obj, scopes }
}

/// Writes settings back in a stable order, keeping unknown keys.
fn write_meta(dir: &Path, meta: &Meta) -> Result<()> {
    let mut src = meta.obj.clone();
    src.set(
        "scopes",
        Value::List(meta.scopes.iter().map(Scope::encode).collect()),
    );
    let mut out = FrontMatter::default();
    for key in META_ORDER {
        match src.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::List(items))
                if items.is_empty() && !ALWAYS_WRITTEN_LISTS.contains(&key) => {}
            Some(value) => out.set(key, value.clone()),
        }
    }
    for (key, value) in src.entries() {
        if key != ARCHIVED_KEY && out.get(key).is_none() && !META_ORDER.contains(&key.as_str()) {
            out.set(key, value.clone());
        }
    }
    let text = frontmatter::stringify(&out, "");
    let body = text.strip_prefix("---\n").unwrap_or(&text);
    let body = body.strip_suffix("---\n").unwrap_or(body);
    atomic_write(&meta_file(dir), body)
}

/// A change to a vault's settings; only the fields given are changed.
#[derive(Debug, Clone, Default)]
pub struct MetaPatch {
    /// Plain settings by key (`type`, `goal`, `end_condition`, `subjects`, `shared_vaults`, `project_folder`, `default_scope`).
    pub values: FrontMatter,
    /// New scope list.
    pub scopes: Option<Vec<Scope>>,
}

fn non_archived_types() -> String {
    VAULT_TYPES
        .iter()
        .filter(|t| **t != ARCHIVED)
        .copied()
        .collect::<Vec<_>>()
        .join(", ")
}

/// Changes vault settings, checking the type, the goal rule (only projects have a goal and an end condition), scope
/// names and the default scope. Archive state changes only through `archive` and `unarchive`.
pub fn set_meta(dir: &Path, patch: &MetaPatch) -> Result<Meta> {
    let mut next = read_meta(dir);
    let p = &patch.values;
    if let Some(t) = p.get("type") {
        let t = text_rules::string(t);
        if !VAULT_TYPES.contains(&t.as_str()) || t == ARCHIVED {
            return Err(VaultError::with_hint(
                "bad_type",
                format!("type must be one of {}", non_archived_types()),
                "archive a vault with vault_archive",
            ));
        }
        next.obj.set("type", Value::Text(t));
    }
    for key in ["goal", "end_condition"] {
        if let Some(v) = p.get(key) {
            let t = text_rules::trim(&text_rules::string(v)).to_string();
            next.obj.set(
                key,
                if t.is_empty() {
                    Value::Null
                } else {
                    Value::Text(t)
                },
            );
        }
    }
    if next.vault_type() != PROJECT
        && (text_rules::truthy(p.get("goal")) || text_rules::truthy(p.get("end_condition")))
    {
        return Err(VaultError::with_hint(
            "bad_field",
            "only a project has a goal and an end condition",
            "an ongoing vault has no end; a shared vault is shared reference",
        ));
    }
    for key in ["subjects", "shared_vaults"] {
        if let Some(v) = p.get(key) {
            next.obj.set(key, Value::List(strings(Some(v))));
        }
    }
    if let Some(v) = p.get("project_folder") {
        let folder = if text_rules::truthy(Some(v)) {
            text_rules::string(v)
        } else {
            String::new()
        };
        if !paths::is_absolute(&folder) {
            return Err(VaultError::new(
                "bad_folder",
                "project folder must be an absolute path",
            ));
        }
        next.obj
            .set("project_folder", Value::Text(paths::resolve(&folder)));
    }
    if let Some(v) = p.get("default_scope") {
        let t = text_rules::trim(&text_rules::string(v)).to_string();
        next.obj.set(
            "default_scope",
            Value::Text(if t.is_empty() {
                DEFAULT_SCOPE.to_string()
            } else {
                t
            }),
        );
    }
    if let Some(scopes) = &patch.scopes {
        next.scopes = scopes.clone();
    }
    for s in &next.scopes {
        if !SCOPE_NAME.is_match(&s.name)
            || (fold(&s.name) == fold(DEFAULT_SCOPE) && s.name != DEFAULT_SCOPE)
        {
            return Err(VaultError::new(
                "bad_scope",
                format!("scope name not allowed: {}", s.name),
            ));
        }
    }
    let default_scope = next.default_scope();
    if default_scope != DEFAULT_SCOPE && !next.scopes.iter().any(|s| s.name == default_scope) {
        return Err(VaultError::new(
            "unknown_scope",
            format!("default scope \"{default_scope}\" is not a scope of this vault"),
        ));
    }
    write_meta(dir, &next)?;
    Ok(read_meta(dir))
}

/// Adds a scope with optional path patterns; refuses duplicates.
pub fn add_scope(dir: &Path, name: &str, paths: &[String]) -> Result<Meta> {
    let meta = read_meta(dir);
    let n = text_rules::trim(name).to_string();
    if n.is_empty() || fold(&n) == fold(DEFAULT_SCOPE) {
        return Err(VaultError::new(
            "bad_scope",
            format!("scope name not allowed: {n}"),
        ));
    }
    if meta.scopes.iter().any(|s| fold(&s.name) == fold(&n)) {
        return Err(VaultError::new(
            "scope_exists",
            format!("scope \"{n}\" already exists"),
        ));
    }
    let mut scopes = meta.scopes;
    let list = Value::List(paths.to_vec());
    scopes.push(Scope {
        name: n,
        paths: strings(Some(&list)),
        closed: false,
    });
    set_meta(
        dir,
        &MetaPatch {
            scopes: Some(scopes),
            ..MetaPatch::default()
        },
    )
}

/// Closes a scope: its records stay, new work cannot start in it.
pub fn close_scope(dir: &Path, name: &str) -> Result<Meta> {
    let meta = read_meta(dir);
    let Some(index) = meta.scopes.iter().position(|s| fold(&s.name) == fold(name)) else {
        let names: Vec<String> = std::iter::once(DEFAULT_SCOPE.to_string())
            .chain(meta.scopes.iter().map(|s| s.name.clone()))
            .collect();
        return Err(VaultError::with_hint(
            "unknown_scope",
            format!("no scope \"{name}\""),
            format!("scopes: {}", names.join(", ")),
        ));
    };
    let mut scopes = meta.scopes;
    scopes[index].closed = true;
    set_meta(
        dir,
        &MetaPatch {
            scopes: Some(scopes),
            ..MetaPatch::default()
        },
    )
}

/// Archives a vault; it keeps its previous type to restore.
pub fn archive(dir: &Path, reason: &str, now: LocalTime) -> Result<()> {
    let mut meta = read_meta(dir);
    if meta.vault_type() == ARCHIVED {
        return Err(VaultError::new("archived", "the vault is already archived"));
    }
    let previous = meta.vault_type();
    meta.obj.set("type", Value::Text(ARCHIVED.to_string()));
    meta.obj.set("archived_at", Value::Text(now.stamp()));
    meta.obj.set("archived_from", Value::Text(previous));
    meta.obj.set(
        "archived_reason",
        Value::Text(text_rules::trim(reason).to_string()),
    );
    write_meta(dir, &meta)
}

/// Restores an archived vault to the type it had.
pub fn unarchive(dir: &Path) -> Result<()> {
    let meta = read_meta(dir);
    if meta.vault_type() != ARCHIVED {
        return Err(VaultError::new("not_archived", "the vault is not archived"));
    }
    let mut obj = FrontMatter::default();
    for (key, value) in meta.obj.entries() {
        if !["archived_at", "archived_from", "archived_reason"].contains(&key.as_str()) {
            obj.set(key, value.clone());
        }
    }
    obj.set("type", Value::Text(meta.archived_from()));
    write_meta(
        dir,
        &Meta {
            obj,
            scopes: meta.scopes,
        },
    )
}

/// Public description of a vault.
#[derive(Debug, Clone, PartialEq)]
pub struct VaultInfo {
    /// Name: the folder path under the vaults root, with `/`.
    pub name: String,
    /// The vault folder.
    pub dir: PathBuf,
    /// Settings.
    pub meta: Meta,
}

impl VaultInfo {
    /// Vault type.
    pub fn vault_type(&self) -> String {
        self.meta.vault_type()
    }

    /// Scopes.
    pub fn scopes(&self) -> &[Scope] {
        &self.meta.scopes
    }

    /// Whether writes are allowed (not archived).
    pub fn writable(&self) -> bool {
        self.vault_type() != ARCHIVED
    }

    /// The description of the vault, in its reported key order.
    pub fn to_json(&self) -> Json {
        let m = &self.meta;
        let value = |key: &str| m.get(key).map_or(Json::Null, value_json);
        json!({
            "name": self.name,
            "dir": self.dir.to_string_lossy(),
            "description": m.get("description").filter(|v| text_rules::truthy(Some(v))).map_or(json!(""), value_json),
            "type": m.vault_type(),
            "goal": value("goal"),
            "end_condition": value("end_condition"),
            "subjects": m.list("subjects"),
            "shared_vaults": m.list("shared_vaults"),
            "scopes": m.scopes.iter().map(Scope::to_json).collect::<Vec<_>>(),
            "default_scope": value("default_scope"),
            "project_folder": value("project_folder"),
            "archived": m.archived_json(),
            "schema_version": value("schema_version"),
            "writable": self.writable(),
        })
    }
}

fn describe(root: &Path, dir: &Path) -> VaultInfo {
    let name = dir
        .strip_prefix(root)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    VaultInfo {
        name,
        dir: dir.to_path_buf(),
        meta: read_meta(dir),
    }
}

/// All vaults (folders holding the marker folder with its settings file) under the vaults root, sorted by name.
pub fn list_vaults(root: &Path) -> Vec<VaultInfo> {
    fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
        if depth > SCAN_DEPTH {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let entries: Vec<fs::DirEntry> = entries.filter_map(std::result::Result::ok).collect();
        let is_dir = |e: &fs::DirEntry| e.file_type().is_ok_and(|t| t.is_dir());
        if depth > 0
            && entries
                .iter()
                .any(|e| is_dir(e) && e.file_name() == MARKER_DIR)
        {
            if meta_file(dir).exists() {
                found.push(dir.to_path_buf());
            }
            return;
        }
        for e in entries
            .iter()
            .filter(|e| is_dir(e) && !e.file_name().to_string_lossy().starts_with('.'))
        {
            walk(&e.path(), depth + 1, found);
        }
    }
    let mut found = Vec::new();
    walk(root, 0, &mut found);
    let mut vaults: Vec<VaultInfo> = found.iter().map(|d| describe(root, d)).collect();
    vaults.sort_by(|a, b| compare_names(&a.name, &b.name));
    vaults
}

/// The vault whose project folder contains the working folder (longest match), or none.
pub fn vault_for_folder(root: &Path, cwd: &str) -> Option<VaultInfo> {
    let want = paths::comparable(cwd);
    let inside = |folder: &str| {
        let f = paths::comparable(folder);
        if want == f {
            return true;
        }
        let prefix = if f.ends_with('/') { f } else { format!("{f}/") };
        want.starts_with(&prefix)
    };
    let mut hits: Vec<(usize, VaultInfo)> = list_vaults(root)
        .into_iter()
        .filter(|v| v.vault_type() != ARCHIVED)
        .filter_map(|v| {
            v.meta
                .project_folder()
                .filter(|f| inside(f))
                .map(|f| (utf16_len(&f), v))
        })
        .collect();
    hits.sort_by_key(|h| std::cmp::Reverse(h.0));
    hits.into_iter().next().map(|(_, v)| v)
}

/// A path pattern (relative to the project folder, `*` and `**` wildcards) as a regular expression on comparable paths.
fn pattern_to_regex(pattern: &str, base: Option<&str>) -> Option<Regex> {
    let absolute = if paths::is_absolute(pattern) {
        pattern.to_string()
    } else {
        paths::join(base.unwrap_or(""), pattern)
    };
    let p = paths::comparable(&absolute);
    let mut out = String::from("^");
    let chars: Vec<char> = p.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            out.push_str(".*");
            i += 2;
            continue;
        }
        if c == '*' {
            out.push_str("[^/]*");
        } else if ".+^${}()|[]\\".contains(c) {
            out.push('\\');
            out.push(c);
        } else {
            out.push(c);
        }
        i += 1;
    }
    out.push_str("(/.*)?$");
    Regex::new(&out).ok()
}

/// The scope chosen for a session and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeChoice {
    /// Scope name.
    pub scope: String,
    /// `explicit`, `folder`, `default`, or why the default was used.
    pub reason: String,
}

/// Picks the scope for a session: an explicit name, else the scope whose path pattern matches the working folder most
/// specifically, else the vault's default scope. An unknown name is refused; scopes are never created here.
pub fn resolve_scope(
    vault: &VaultInfo,
    explicit: Option<&str>,
    cwd: Option<&str>,
) -> Result<ScopeChoice> {
    let names: Vec<String> = std::iter::once(DEFAULT_SCOPE.to_string())
        .chain(vault.scopes().iter().map(|s| s.name.clone()))
        .collect();
    if let Some(explicit) = explicit.filter(|e| !e.is_empty()) {
        let hit = names
            .iter()
            .find(|n| fold(n) == fold(explicit))
            .ok_or_else(|| {
                VaultError::with_hint(
                    "unknown_scope",
                    format!("no scope \"{explicit}\" in vault \"{}\"", vault.name),
                    format!("scopes: {}", names.join(", ")),
                )
            })?;
        return Ok(ScopeChoice {
            scope: hit.clone(),
            reason: "explicit".to_string(),
        });
    }
    let default = || vault.meta.default_scope();
    if let Some(cwd) = cwd.filter(|c| !c.is_empty()) {
        let want = paths::comparable(cwd);
        let base = vault.meta.project_folder();
        let mut matches: Vec<(usize, &Scope)> = vault
            .scopes()
            .iter()
            .filter(|s| !s.closed)
            .flat_map(|s| s.paths.iter().map(move |p| (s, p)))
            .filter(|(_, p)| {
                pattern_to_regex(p, base.as_deref()).is_some_and(|re| re.is_match(&want))
            })
            .map(|(s, p)| (utf16_len(p), s))
            .collect();
        matches.sort_by_key(|m| std::cmp::Reverse(m.0));
        if let Some(first) = matches.first() {
            let unique =
                matches.len() == 1 || first.0 > matches[1].0 || std::ptr::eq(first.1, matches[1].1);
            return Ok(if unique {
                ScopeChoice {
                    scope: first.1.name.clone(),
                    reason: "folder".to_string(),
                }
            } else {
                ScopeChoice {
                    scope: default(),
                    reason: "folder matches several scopes equally; default used".to_string(),
                }
            });
        }
    }
    Ok(ScopeChoice {
        scope: default(),
        reason: "default".to_string(),
    })
}

/// The vault with this name (case-insensitive), or an error listing the vaults.
pub fn resolve_vault(root: &Path, name: &str) -> Result<VaultInfo> {
    let all = list_vaults(root);
    let want = fold(name);
    let base = |v: &VaultInfo| {
        v.dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let hit = all
        .iter()
        .position(|v| fold(&v.name) == want)
        .or_else(|| all.iter().position(|v| fold(&base(v)) == want));
    match hit {
        Some(i) => Ok(all[i].clone()),
        None => {
            let hint = if all.is_empty() {
                "create one with vault_open".to_string()
            } else {
                format!(
                    "vaults: {}",
                    all.iter()
                        .map(|v| v.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            Err(VaultError::with_hint(
                "vault_not_found",
                format!("no vault \"{name}\""),
                hint,
            ))
        }
    }
}

/// Checks a new vault name; returns the cleaned name.
fn validate_name(name: &str) -> Result<String> {
    let n = text_rules::trim(name)
        .split(text_rules::is_whitespace)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let len = utf16_len(&n);
    if !(NAME_MIN_UNITS..=NAME_MAX_UNITS).contains(&len) {
        return Err(VaultError::new(
            "bad_name",
            format!("vault name must be {NAME_MIN_UNITS}-{NAME_MAX_UNITS} characters"),
        ));
    }
    let forbidden = n.chars().any(|c| {
        matches!(
            c,
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'..='\u{1F}'
        )
    });
    if forbidden || n.starts_with('.') || n.ends_with(['.', ' ']) || WINDOWS_RESERVED.is_match(&n) {
        return Err(VaultError::with_hint(
            "bad_name",
            format!("vault name not allowed: {n}"),
            "no \\ / : * ? \" < > |, no leading or trailing dot or space",
        ));
    }
    Ok(n)
}

/// Settings of a new vault.
#[derive(Debug, Clone, Default)]
pub struct NewVault {
    /// Type (default project).
    pub vault_type: Option<String>,
    /// Goal (projects only).
    pub goal: Option<String>,
    /// End condition (projects only).
    pub end_condition: Option<String>,
    /// Subjects.
    pub subjects: Vec<String>,
}

/// Result of opening a vault.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    /// Whether the vault was created now.
    pub created: bool,
    /// The vault.
    pub vault: VaultInfo,
}

fn text_or_null(s: Option<&String>) -> Value {
    s.filter(|x| !x.is_empty())
        .map_or(Value::Null, |x| Value::Text(x.clone()))
}

/// Opens a vault: creates it with the full skeleton when missing, otherwise returns it unchanged.
pub fn open_vault(
    root: &Path,
    name: &str,
    description: &str,
    opts: &WriteOptions<'_>,
    project_folder: Option<&str>,
    settings: &NewVault,
) -> Result<Opened> {
    if let Some(existing) = list_vaults(root)
        .into_iter()
        .find(|v| fold(&v.name) == fold(name))
    {
        return Ok(Opened {
            created: false,
            vault: existing,
        });
    }
    let clean = validate_name(name)?;
    let folder = project_folder.filter(|f| !f.is_empty());
    if folder.is_some_and(|f| !paths::is_absolute(f)) {
        return Err(VaultError::new(
            "bad_folder",
            "project folder must be an absolute path",
        ));
    }
    let vault_type = settings
        .vault_type
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| DEFAULT_VAULT_TYPE.to_string());
    if !VAULT_TYPES.contains(&vault_type.as_str()) || vault_type == ARCHIVED {
        return Err(VaultError::new(
            "bad_type",
            format!("type must be one of {}", non_archived_types()),
        ));
    }
    let has = |s: &Option<String>| s.as_ref().is_some_and(|x| !x.is_empty());
    if vault_type != PROJECT && (has(&settings.goal) || has(&settings.end_condition)) {
        return Err(VaultError::new(
            "bad_field",
            "only a project has a goal and an end condition",
        ));
    }
    let dir = root.join(&clean);
    if dir.exists() {
        return Err(VaultError::with_hint(
            "folder_exists",
            format!("a folder named \"{clean}\" exists but is not a vault"),
            "pick another name",
        ));
    }
    let shared_exists = list_vaults(root)
        .iter()
        .any(|v| v.vault_type() == SHARED && fold(&v.name) == fold(SHARED_VAULT));
    fs::create_dir_all(&dir).map_err(|e| VaultError::io(&dir, &e))?;
    for f in FOLDERS {
        let sub = dir.join(f);
        fs::create_dir_all(&sub).map_err(|e| VaultError::io(&sub, &e))?;
    }
    let subjects_list = Value::List(settings.subjects.clone());
    let mut obj = FrontMatter::default();
    obj.set("schema_version", Value::Number(f64::from(SCHEMA_VERSION)));
    obj.set("name", Value::Text(clean.clone()));
    obj.set(
        "description",
        Value::Text(text_rules::trim(description).to_string()),
    );
    obj.set("type", Value::Text(vault_type.clone()));
    obj.set("goal", text_or_null(settings.goal.as_ref()));
    obj.set(
        "end_condition",
        text_or_null(settings.end_condition.as_ref()),
    );
    obj.set("subjects", Value::List(strings(Some(&subjects_list))));
    let shared = if vault_type == SHARED || !shared_exists {
        Vec::new()
    } else {
        vec![SHARED_VAULT.to_string()]
    };
    obj.set("shared_vaults", Value::List(shared));
    obj.set("default_scope", Value::Text(DEFAULT_SCOPE.to_string()));
    obj.set(
        "project_folder",
        folder.map_or(Value::Null, |f| Value::Text(paths::resolve(f))),
    );
    obj.set("created_at", Value::Text(opts.now.stamp()));
    obj.set("created_by", Value::Text(opts.actor.to_string()));
    if !meta_file(&dir).exists() {
        write_meta(
            &dir,
            &Meta {
                obj,
                scopes: Vec::new(),
            },
        )?;
    }
    let write_missing = |file: &Path, text: &str| {
        if file.exists() {
            Ok(())
        } else {
            atomic_write(file, text)
        }
    };
    write_missing(&dir.join(ALIASES_FILE), &format!("{ALIASES_HEADER}\n"))?;
    board::ensure_board(&dir, &clean, &opts.now.date(), None, write_missing)?;
    let note = if description.is_empty() {
        String::new()
    } else {
        format!(": {}", text_rules::trim(description))
    };
    records::append_log(&dir, &format!("vault created ({vault_type}){note}"), opts)?;
    let vault = list_vaults(root)
        .into_iter()
        .find(|v| v.dir == dir)
        .ok_or_else(|| {
            VaultError::new("io", format!("vault {clean} was not listed after creation"))
        })?;
    Ok(Opened {
        created: true,
        vault,
    })
}
