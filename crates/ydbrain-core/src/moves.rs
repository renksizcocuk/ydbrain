//! Renaming and moving notes and folders inside a vault with every `[[wikilink]]` and relative `.md` link that points
//! at them rewritten. `plan` is a pure preview; `apply` backs the changed notes up outside the vault, writes them and
//! moves; `undo` restores from that backup. Nothing is deleted; a taken target is refused; links inside code blocks
//! and inline code are left alone. Error codes are language pack keys.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::{Map, Value as Json, json};
use unicode_normalization::UnicodeNormalization;

use crate::clock::{self, LocalTime};
use crate::error::{Result, VaultError};
use crate::notes;
use crate::paths;
use crate::records::atomic_write;
use crate::text_rules;

/// Folder under the backups root where move backups go.
const MOVES_FOLDER: &str = "tasi";
/// Folder of the saved note texts inside one backup.
const TEXTS_FOLDER: &str = "dosyalar";
/// The backup's description file.
const MANIFEST_FILE: &str = "manifest.json";
/// Folder whose sub-folders name projects.
const PROJECTS_PREFIX: &str = "Projeler/";

#[expect(
    clippy::expect_used,
    reason = "the patterns are constants; the golden tests compile every one of them"
)]
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid moves pattern")
}

static FENCED: LazyLock<Regex> = LazyLock::new(|| regex(r"```[\s\S]*?```|~~~[\s\S]*?~~~"));
static INLINE_CODE: LazyLock<Regex> = LazyLock::new(|| regex(r"`[^`\n]*`"));
static WIKI: LazyLock<Regex> =
    LazyLock::new(|| regex(r"(!?\[\[)([^\]|#\n]+)((?:#[^\]|\n]*)?)((?:\|[^\]\n]*)?)(\]\])"));
static MD_LINK: LazyLock<Regex> = LazyLock::new(|| regex(r"(\]\()([^)\s]+?\.md)((?:#[^)]*)?)(\))"));
static IMAGE: LazyLock<Regex> = LazyLock::new(|| regex(r"(!\[[^\]\n]*\]\()([^)\s]+)(\))"));
static SCHEME: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)^[a-z][a-z0-9+.-]*:"));
static ESCAPE: LazyLock<Regex> = LazyLock::new(|| regex(r"%[0-9A-Fa-f]{2}"));
static BAD_NAME: LazyLock<Regex> = LazyLock::new(|| regex(r#"[<>:"|?*]"#));

fn err(code: &'static str, message: &str, params: Json) -> VaultError {
    VaultError::translated(code, message, params)
}

/// Folding used to match link targets: lower case, Turkish dotless and dotted i as i, accents removed, trimmed.
fn fold(s: &str) -> String {
    let lowered = s.to_lowercase().replace(['ı', 'İ'], "i");
    let stripped: String = lowered
        .nfd()
        .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
        .collect();
    text_rules::trim(&stripped).to_string()
}

fn strip_md(s: &str) -> &str {
    if s.to_lowercase().ends_with(".md") {
        &s[..s.len() - 3]
    } else {
        s
    }
}

// ------------------------------------------------------------------------------------------ "/"-separated paths ---

fn posix_dirname(p: &str) -> String {
    let s = if p.len() > 1 {
        p.trim_end_matches('/')
    } else {
        p
    };
    match s.rfind('/') {
        None => ".".into(),
        Some(0) => "/".into(),
        Some(i) => s[..i].to_string(),
    }
}

fn posix_basename(p: &str, ext: &str) -> String {
    let base = p
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    if !ext.is_empty() && base != ext && base.ends_with(ext) {
        base[..base.len() - ext.len()].to_string()
    } else {
        base.to_string()
    }
}

fn posix_normalize(p: &str) -> String {
    let absolute = p.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if out.last().is_some_and(|l| *l != "..") {
                    out.pop();
                } else if !absolute {
                    out.push("..");
                }
            }
            s => out.push(s),
        }
    }
    let body = out.join("/");
    let trailing = p.ends_with('/') && !body.is_empty();
    let joined = if absolute {
        format!("/{body}")
    } else if body.is_empty() {
        ".".into()
    } else {
        body
    };
    if trailing {
        format!("{joined}/")
    } else {
        joined
    }
}

fn posix_join(a: &str, b: &str) -> String {
    posix_normalize(
        &[a, b]
            .iter()
            .filter(|s| !s.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join("/"),
    )
}

/// `path.posix.relative` for two vault-relative paths (both taken from the same base folder).
fn posix_relative(from: &str, to: &str) -> String {
    let segs = |p: &str| {
        posix_normalize(p)
            .split('/')
            .filter(|s| !s.is_empty() && *s != ".")
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let (a, b) = (segs(from), segs(to));
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out: Vec<String> = vec!["..".to_string(); a.len() - common];
    out.extend(b[common..].iter().cloned());
    out.join("/")
}

/// Windows relative path between two absolute paths, with "/" separators.
fn win_relative_slash(from: &str, to: &str) -> String {
    let (a, b) = (paths::resolve(from), paths::resolve(to));
    let split = |p: &str| {
        p.split('\\')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let (x, y) = (split(&a), split(&b));
    if x.first().map(|s| s.to_lowercase()) != y.first().map(|s| s.to_lowercase()) {
        return b.replace('\\', "/");
    }
    let common = x
        .iter()
        .zip(&y)
        .take_while(|(p, q)| p.to_lowercase() == q.to_lowercase())
        .count();
    let mut out: Vec<String> = vec!["..".to_string(); x.len() - common];
    out.extend(y[common..].iter().cloned());
    out.join("/")
}

// ------------------------------------------------------------------------------------------------- resolution ---

/// A note as link resolution sees it.
#[derive(Debug, Clone)]
struct Named {
    path: String,
    name: String,
}

fn project(p: &str) -> Option<&str> {
    p.strip_prefix(PROJECTS_PREFIX)
        .and_then(|rest| rest.split_once('/').map(|(n, _)| n))
        .filter(|n| !n.is_empty())
}

/// Resolves a `[[target]]` from a note: a path suffix, else a name; the nearest of several notes of one name wins.
fn resolve<'a>(notes: &'a [Named], target: &str, from: &str) -> Option<&'a Named> {
    let f = fold(strip_md(target));
    if f.is_empty() {
        return None;
    }
    let mut candidates: Vec<&Named> = if f.contains('/') {
        let suffix = format!("/{f}");
        notes
            .iter()
            .filter(|n| {
                let y = fold(strip_md(&n.path));
                y == f || y.ends_with(&suffix)
            })
            .collect()
    } else {
        notes.iter().filter(|n| fold(&n.name) == f).collect()
    };
    if candidates.is_empty() {
        return None;
    }
    let dir = if from.is_empty() {
        String::new()
    } else {
        posix_dirname(from)
    };
    let own = project(from);
    let rank = |n: &Named| {
        if posix_dirname(&n.path) == dir {
            0
        } else if own.is_some() && project(&n.path) == own {
            1
        } else {
            2
        }
    };
    candidates.sort_by(|a, b| {
        rank(a).cmp(&rank(b)).then_with(|| {
            a.path
                .encode_utf16()
                .count()
                .cmp(&b.path.encode_utf16().count())
        })
    });
    candidates.first().copied()
}

/// Applies `f` to plain text only: fenced code blocks and inline code are kept as they are.
fn in_plain_text(text: &str, f: &mut dyn FnMut(&str) -> String) -> String {
    let mut out = String::new();
    let mut plain = |segment: &str, out: &mut String| {
        let mut last = 0;
        for m in INLINE_CODE.find_iter(segment) {
            out.push_str(&f(&segment[last..m.start()]));
            out.push_str(m.as_str());
            last = m.end();
        }
        out.push_str(&f(&segment[last..]));
    };
    let mut last = 0;
    for m in FENCED.find_iter(text) {
        plain(&text[last..m.start()], &mut out);
        out.push_str(m.as_str());
        last = m.end();
    }
    plain(&text[last..], &mut out);
    out
}

/// What the rewrite of every note needs.
struct Context<'a> {
    map: &'a [(String, String)],
    before: &'a [Named],
    after: &'a [Named],
    vault_path: &'a str,
}

impl Context<'_> {
    fn moved_to(&self, rel: &str) -> Option<&str> {
        self.map
            .iter()
            .find(|(from, _)| from == rel)
            .map(|(_, to)| to.as_str())
    }
}

fn new_wiki_target(old: &str, new_rel: &str, after: &[Named], source_new_rel: &str) -> String {
    let path_style = old.contains('/');
    let md = old.trim().to_lowercase().ends_with(".md");
    let name = posix_basename(new_rel, ".md");
    let without_ext = strip_md(new_rel).to_string();
    let mut target = if path_style {
        without_ext.clone()
    } else {
        name
    };
    if resolve(after, &target, source_new_rel).is_none_or(|c| c.path != new_rel) {
        target = without_ext;
    }
    if md { format!("{target}.md") } else { target }
}

fn leading_ws(s: &str) -> &str {
    &s[..s.len() - s.trim_start_matches(text_rules::is_whitespace).len()]
}

fn trailing_ws(s: &str) -> &str {
    &s[s.trim_end_matches(text_rules::is_whitespace).len()..]
}

/// The new text of one note and how many links changed.
fn rewrite(text: &str, rel: &str, ctx: &Context<'_>) -> (String, usize) {
    let mut count = 0;
    let new_rel = ctx.moved_to(rel).unwrap_or(rel).to_string();
    let moved = new_rel != rel;
    let out = in_plain_text(text, &mut |seg: &str| {
        let seg = WIKI.replace_all(seg, |c: &Captures<'_>| {
            let all = c.get(0).map_or("", |m| m.as_str()).to_string();
            let t = c.get(2).map_or("", |m| m.as_str());
            let Some(target) = resolve(ctx.before, t, rel) else {
                return all;
            };
            let Some(to) = ctx.moved_to(&target.path) else {
                return all;
            };
            let new_target = new_wiki_target(text_rules::trim(t), to, ctx.after, &new_rel);
            if new_target == text_rules::trim(t) {
                return all;
            }
            count += 1;
            let part = |i| c.get(i).map_or("", |m| m.as_str());
            format!(
                "{}{}{new_target}{}{}{}{}",
                part(1),
                leading_ws(t),
                trailing_ws(t),
                part(3),
                part(4),
                part(5)
            )
        });
        let seg = MD_LINK.replace_all(&seg, |c: &Captures<'_>| {
            let all = c.get(0).map_or("", |m| m.as_str()).to_string();
            let t = c.get(2).map_or("", |m| m.as_str());
            if SCHEME.is_match(t) {
                return all;
            }
            let Some(decoded) = text_rules::decode_uri_component(t) else {
                return all;
            };
            let abs = posix_normalize(&posix_join(
                &posix_dirname(rel),
                &decoded.replace('\\', "/"),
            ));
            let new_target = ctx
                .moved_to(&abs)
                .map_or_else(|| abs.clone(), str::to_string);
            if new_target == abs && !moved {
                return all;
            }
            let rel_link = posix_relative(&posix_dirname(&new_rel), &new_target);
            let written = if ESCAPE.is_match(t) {
                text_rules::encode_uri(&rel_link)
            } else {
                rel_link
            };
            if written == t {
                return all;
            }
            count += 1;
            format!(
                "{}{written}{}{}",
                c.get(1).map_or("", |m| m.as_str()),
                c.get(3).map_or("", |m| m.as_str()),
                c.get(4).map_or("", |m| m.as_str())
            )
        });
        if !moved {
            return seg.into_owned();
        }
        IMAGE
            .replace_all(&seg, |c: &Captures<'_>| {
                let all = c.get(0).map_or("", |m| m.as_str()).to_string();
                let t = c.get(2).map_or("", |m| m.as_str());
                if SCHEME.is_match(t) || t.starts_with('#') {
                    return all;
                }
                let Some(decoded) = text_rules::decode_uri_component(t) else {
                    return all;
                };
                let old_dir = Path::new(ctx.vault_path).join(posix_dirname(rel).replace('/', "\\"));
                let target = paths::resolve(&old_dir.join(&decoded).to_string_lossy());
                if !Path::new(&target).exists() {
                    return all;
                }
                let new_dir = paths::resolve(
                    &Path::new(ctx.vault_path)
                        .join(posix_dirname(&new_rel).replace('/', "\\"))
                        .to_string_lossy(),
                );
                let rel_link = win_relative_slash(&new_dir, &target);
                let written = if ESCAPE.is_match(t) {
                    text_rules::encode_uri(&rel_link)
                } else {
                    rel_link
                };
                if written == t {
                    return all;
                }
                count += 1;
                format!(
                    "{}{written}{}",
                    c.get(1).map_or("", |m| m.as_str()),
                    c.get(3).map_or("", |m| m.as_str())
                )
            })
            .into_owned()
    });
    (out, count)
}

// --------------------------------------------------------------------------------------------------- the plan ---

/// A vault as a move sees it.
#[derive(Debug, Clone)]
pub struct VaultRef {
    /// The vault folder.
    pub path: String,
    /// Its name.
    pub name: String,
}

/// A move preview plus the rewritten texts.
#[derive(Debug, Clone)]
pub struct Plan {
    vault: VaultRef,
    folder: bool,
    source: String,
    target: String,
    moves: Vec<(String, String)>,
    changed: Vec<(String, String, usize)>,
    total: usize,
    texts: Vec<(String, String)>,
}

impl Plan {
    /// The preview as the app reads it.
    pub fn to_json(&self) -> Json {
        json!({
            "vault": {"path": self.vault.path, "name": self.vault.name},
            "kind": if self.folder { "folder" } else { "note" },
            "source": self.source, "target": self.target,
            "moves": self.moves.iter().map(|(f, t)| json!({"from": f, "to": t})).collect::<Vec<_>>(),
            "moved_notes": self.moves.len(),
            "changed": self.changed.iter().map(|(r, n, s)| json!({"rel": r, "new_rel": n, "count": s})).collect::<Vec<_>>(),
            "total_links": self.total,
        })
    }
}

fn inside(root: &str, p: &str) -> bool {
    let prefix = format!(
        "{}\\",
        paths::resolve(root).trim_end_matches('\\').to_lowercase()
    );
    let p = p.to_lowercase();
    p.len() > prefix.len() && p.starts_with(&prefix)
}

fn base_name(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn rel_slash(root: &str, p: &str) -> String {
    p.get(paths::resolve(root).trim_end_matches('\\').len() + 1..)
        .unwrap_or_default()
        .replace('\\', "/")
}

fn validate(vault: &VaultRef, source: &str, target: &str) -> Result<bool> {
    if !inside(&vault.path, source) || !inside(&vault.path, target) {
        return Err(err(
            "files.outside_vault",
            "the source and the target must be inside the vault",
            json!({}),
        ));
    }
    let source_path = Path::new(source);
    if !source_path.exists() {
        return Err(err(
            "files.source_missing",
            &format!("source not found: {}", base_name(source)),
            json!({"name": base_name(source)}),
        ));
    }
    let same_ignoring_case = source.to_lowercase() == target.to_lowercase();
    if Path::new(target).exists() && !same_ignoring_case {
        return Err(err(
            "files.target_exists",
            &format!("{} already exists", base_name(target)),
            json!({"name": base_name(target)}),
        ));
    }
    if source == target {
        return Err(err(
            "files.same",
            "source and target are the same",
            json!({}),
        ));
    }
    let folder = source_path.is_dir();
    if folder
        && format!("{}\\", target.to_lowercase())
            .starts_with(&format!("{}\\", source.to_lowercase()))
    {
        return Err(err(
            "files.into_itself",
            "a folder cannot move into itself",
            json!({}),
        ));
    }
    if !folder && !source.to_lowercase().ends_with(".md") {
        return Err(err(
            "files.md_only",
            "only .md notes can be renamed or moved",
            json!({}),
        ));
    }
    if !folder && !target.to_lowercase().ends_with(".md") {
        return Err(err(
            "files.md_target",
            "the new name must end with .md",
            json!({}),
        ));
    }
    let name = base_name(target);
    if BAD_NAME.is_match(&name) || name.ends_with(['.', ' ']) {
        return Err(err("files.bad_name", "invalid name", json!({})));
    }
    Ok(folder)
}

/// Previews a move of a note or folder: what moves and which links change in which notes. Writes nothing.
pub fn plan(vault: &VaultRef, source: &str, target: &str) -> Result<Plan> {
    let (source, target) = (paths::resolve(source), paths::resolve(target));
    let folder = validate(vault, &source, &target)?;
    let index = notes::scan(&vault.name, Path::new(&vault.path));
    let (source_rel, target_rel) = (
        rel_slash(&vault.path, &source),
        rel_slash(&vault.path, &target),
    );
    let mut map: Vec<(String, String)> = Vec::new();
    for n in &index {
        if !folder && n.path == source_rel {
            map.push((n.path.clone(), target_rel.clone()));
        } else if folder && n.path.starts_with(&format!("{source_rel}/")) {
            map.push((
                n.path.clone(),
                format!("{target_rel}{}", &n.path[source_rel.len()..]),
            ));
        }
    }
    let before: Vec<Named> = index
        .iter()
        .map(|n| Named {
            path: n.path.clone(),
            name: n.name.clone(),
        })
        .collect();
    let after: Vec<Named> = index
        .iter()
        .map(|n| {
            let y = map
                .iter()
                .find(|(f, _)| *f == n.path)
                .map_or_else(|| n.path.clone(), |(_, t)| t.clone());
            Named {
                name: posix_basename(&y, ".md"),
                path: y,
            }
        })
        .collect();
    let ctx = Context {
        map: &map,
        before: &before,
        after: &after,
        vault_path: &vault.path,
    };
    let (mut changed, mut texts, mut total) = (Vec::new(), Vec::new(), 0);
    for n in &index {
        let Ok(raw) = fs::read_to_string(Path::new(&vault.path).join(n.path.replace('/', "\\")))
        else {
            continue;
        };
        let (text, count) = rewrite(&raw, &n.path, &ctx);
        if count > 0 && text != raw {
            let new_rel = ctx.moved_to(&n.path).unwrap_or(&n.path).to_string();
            changed.push((n.path.clone(), new_rel, count));
            texts.push((n.path.clone(), text));
            total += count;
        }
    }
    Ok(Plan {
        vault: vault.clone(),
        folder,
        source,
        target,
        moves: map,
        changed,
        total,
        texts,
    })
}

/// Where a move's backup went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// The backup's manifest file.
    pub manifest: PathBuf,
    /// The backup folder.
    pub backup_dir: PathBuf,
}

/// Backup folder stamp: local date and time with milliseconds (always zero: the engine clock counts seconds).
fn stamp(now: LocalTime) -> String {
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-000",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    )
}

fn io(p: &Path) -> impl Fn(std::io::Error) -> VaultError + '_ {
    move |e| VaultError::io(p, &e)
}

fn pretty(value: &Json) -> String {
    let mut out = Vec::new();
    let mut writer = serde_json::Serializer::with_formatter(
        &mut out,
        serde_json::ser::PrettyFormatter::with_indent(b" "),
    );
    if serde::Serialize::serialize(value, &mut writer).is_err() {
        return value.to_string();
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Backs the changed notes up under `backups_root`, writes the new texts and moves; restores the texts if a step fails.
pub fn apply(
    plan: &Plan,
    backups_root: &Path,
    now: LocalTime,
    utc_offset_minutes: i32,
) -> Result<Applied> {
    if Path::new(&plan.target).exists() && plan.source.to_lowercase() != plan.target.to_lowercase()
    {
        return Err(err(
            "files.target_exists_short",
            "the target already exists",
            json!({}),
        ));
    }
    let safe_name: String = plan
        .vault
        .name
        .chars()
        .map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    let backup_dir = backups_root
        .join(MOVES_FOLDER)
        .join(format!("{}-{safe_name}", stamp(now)));
    let texts_dir = backup_dir.join(TEXTS_FOLDER);
    fs::create_dir_all(&texts_dir).map_err(io(&texts_dir))?;
    let vault = Path::new(&plan.vault.path);
    for (rel, _, _) in &plan.changed {
        let saved = texts_dir.join(rel.replace('/', "\\"));
        if let Some(parent) = saved.parent() {
            fs::create_dir_all(parent).map_err(io(parent))?;
        }
        fs::copy(vault.join(rel.replace('/', "\\")), &saved).map_err(io(&saved))?;
    }
    let utc_seconds = now.wall_seconds() - i64::from(utc_offset_minutes) * 60;
    let when = u64::try_from(utc_seconds).map_or(std::time::UNIX_EPOCH, |s| {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(s)
    });
    let manifest = json!({
        "vault": {"path": plan.vault.path, "name": plan.vault.name}, "source": plan.source, "target": plan.target,
        "moves": plan.to_json()["moves"], "changed": plan.to_json()["changed"], "kind": plan.to_json()["kind"], "time": clock::iso_utc(when),
    });
    let manifest_file = backup_dir.join(MANIFEST_FILE);
    fs::write(&manifest_file, pretty(&manifest)).map_err(io(&manifest_file))?;
    let mut written: Vec<&str> = Vec::new();
    let result = (|| -> Result<()> {
        for (rel, text) in &plan.texts {
            atomic_write(&vault.join(rel.replace('/', "\\")), text)?;
            written.push(rel);
        }
        if let Some(parent) = Path::new(&plan.target).parent() {
            fs::create_dir_all(parent).map_err(io(parent))?;
        }
        fs::rename(&plan.source, &plan.target).map_err(io(Path::new(&plan.target)))
    })();
    if let Err(e) = result {
        for rel in written {
            let _ = fs::copy(
                texts_dir.join(rel.replace('/', "\\")),
                vault.join(rel.replace('/', "\\")),
            );
        }
        return Err(err(
            "files.rolled_back",
            &format!("the move failed and was rolled back: {}", e.message),
            json!({"error": e.message}),
        ));
    }
    Ok(Applied {
        manifest: manifest_file,
        backup_dir,
    })
}

/// What an undo restored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undone {
    /// Notes moved back.
    pub moved_back: usize,
    /// Note texts restored.
    pub texts: usize,
}

/// A text field under its current name, or under the name manifests used before the key rename.
fn text_of_either(m: &Map<String, Json>, key: &str, old_key: &str) -> String {
    m.get(key)
        .or_else(|| m.get(old_key))
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Moves back and restores the rewritten notes from a move's backup.
pub fn undo(manifest_file: &Path) -> Result<Undone> {
    let text = fs::read_to_string(manifest_file).map_err(io(manifest_file))?;
    let m: Map<String, Json> =
        serde_json::from_str(&text).map_err(|e| VaultError::new("bad_manifest", e.to_string()))?;
    let texts_dir = manifest_file
        .parent()
        .map(|p| p.join(TEXTS_FOLDER))
        .unwrap_or_default();
    // manifests written before the key rename use the old names: read either, write only the new ones
    let (source, target) = (
        text_of_either(&m, "source", "kaynak"),
        text_of_either(&m, "target", "hedef"),
    );
    if !Path::new(&target).exists() {
        return Err(err(
            "files.moved_gone",
            "the moved item is no longer there",
            json!({}),
        ));
    }
    if Path::new(&source).exists() && source.to_lowercase() != target.to_lowercase() {
        return Err(err(
            "files.old_place_taken",
            "the old place is taken",
            json!({}),
        ));
    }
    if let Some(parent) = Path::new(&source).parent() {
        fs::create_dir_all(parent).map_err(io(parent))?;
    }
    fs::rename(&target, &source).map_err(io(Path::new(&source)))?;
    let vault_path = m
        .get("vault")
        .and_then(|v| v.get("path"))
        .and_then(Json::as_str)
        .unwrap_or_default()
        .to_string();
    let changed = m
        .get("changed")
        .or_else(|| m.get("degisen"))
        .and_then(Json::as_array)
        .cloned()
        .unwrap_or_default();
    for d in &changed {
        let rel = d
            .get("rel")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .replace('/', "\\");
        let to = Path::new(&vault_path).join(&rel);
        fs::copy(texts_dir.join(&rel), &to).map_err(io(&to))?;
    }
    let moved_back = m.get("moves").and_then(Json::as_array).map_or(0, Vec::len);
    Ok(Undone {
        moved_back,
        texts: changed.len(),
    })
}
