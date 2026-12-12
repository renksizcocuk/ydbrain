//! File verbs of the app: listing folders, finding attachments, reading and writing notes, creating folders, file
//! info and the link graph. Every path must lie inside the vaults root; notes are written only inside a vault.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value as Json, json};

use crate::error::{Result, VaultError};
use crate::paths;
use crate::records::atomic_write;
use crate::scope::Exclusions;
use crate::subjects::turkish_lowercase;
use crate::text_rules;
use crate::vault;

/// Most attachment files indexed per vault.
const MAX_INDEXED_FILES: usize = 30_000;
/// Most notes the graph scans.
const MAX_GRAPH_FILES: usize = 30_000;
/// Notes larger than this (bytes) are left out of the graph.
const MAX_GRAPH_NOTE_BYTES: u64 = 2_000_000;
/// Graph edge key factor (pairs are keyed a * factor + b).
const EDGE_KEY_FACTOR: usize = 1_000_000;
/// Project group of notes at the top of a vault.
const TOP_GROUP: &str = "·";

#[expect(
    clippy::expect_used,
    reason = "the patterns are constants; the golden tests compile every one of them"
)]
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid files pattern")
}

static WIKI_LINK: LazyLock<Regex> = LazyLock::new(|| regex(r"\[\[([^\]\n]+?)\]\]"));
static MD_LINK: LazyLock<Regex> = LazyLock::new(|| regex(r"(?i)\]\(([^)\s]+?\.md)(?:#[^)]*)?\)"));

fn is_md(name: &str) -> bool {
    name.to_lowercase().ends_with(".md")
}

fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// Whether `abs` lies inside `root` (not equal to it), compared as Windows does (case-insensitive).
fn inside(root: &str, abs: &str) -> bool {
    let prefix = format!("{}\\", root.trim_end_matches('\\'));
    abs.len() > prefix.len() && lower(abs).starts_with(&lower(&prefix))
}

/// Whether a path that looks inside the vaults root stays there on disk: its nearest existing folder, with links and
/// junctions followed, must still lie under the real vaults root (a junction inside a vault must not lead writes out).
fn really_inside(vaults_root: &Path, p: &Path) -> bool {
    let Ok(root) = fs::canonicalize(vaults_root) else {
        // no vaults folder yet: nothing on disk can lead out of it
        return true;
    };
    let Some(existing) = p.ancestors().find(|a| a.exists()) else {
        return true;
    };
    fs::canonicalize(existing).is_ok_and(|real| real.starts_with(&root))
}

/// The path, resolved, when it lies inside (or is) the vaults root, also with links and junctions followed.
///
/// # Errors
/// `outside_root` for any other path.
pub fn in_root(vaults_root: &Path, abs: &str) -> Result<String> {
    let root = paths::resolve(&vaults_root.to_string_lossy());
    let p = paths::resolve(abs);
    if (lower(&p) == lower(&root) || inside(&root, &p)) && really_inside(vaults_root, Path::new(&p))
    {
        Ok(p)
    } else {
        Err(VaultError::new(
            "outside_root",
            "the path is outside the vaults folder",
        ))
    }
}

/// The path, resolved, when it lies inside a vault.
fn in_vault(vaults_root: &Path, abs: &str) -> Result<String> {
    let p = in_root(vaults_root, abs)?;
    let inside_vault = vault_of(vaults_root, &p)
        .is_some_and(|v| inside(&paths::resolve(&v.dir.to_string_lossy()), &p));
    if inside_vault {
        Ok(p)
    } else {
        Err(VaultError::new(
            "outside_vault",
            "notes are written only inside a vault",
        ))
    }
}

/// The vault a path belongs to (the deepest vault folder containing it).
pub fn vault_of(vaults_root: &Path, abs: &str) -> Option<vault::VaultInfo> {
    let p = lower(&paths::resolve(abs));
    vault::list_vaults(vaults_root)
        .into_iter()
        .filter_map(|v| {
            let vr = format!("{}\\", lower(&paths::resolve(&v.dir.to_string_lossy())));
            p.starts_with(&vr).then_some((vr.len(), v))
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, v)| v)
}

fn by_name(a: &str, b: &str) -> std::cmp::Ordering {
    let (fa, fb) = (turkish_lowercase(a), turkish_lowercase(b));
    fa.encode_utf16()
        .cmp(fb.encode_utf16())
        .then_with(|| a.encode_utf16().cmp(b.encode_utf16()))
}

/// Folders and Markdown notes of a folder, folders first, by name.
pub fn list_folder(vaults_root: &Path, dir: &str) -> Result<Json> {
    let d = in_root(vaults_root, dir)?;
    let Ok(entries) = fs::read_dir(&d) else {
        return Ok(json!([]));
    };
    let skip = Exclusions::around(Path::new(&d));
    let mut items: Vec<(String, bool)> = entries
        .filter_map(std::result::Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
            (!skip.skips(&name) && (is_dir || is_md(&name))).then_some((name, is_dir))
        })
        .collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| by_name(&a.0, &b.0)));
    let base = PathBuf::from(&d);
    Ok(Json::Array(items.into_iter().map(|(name, is_dir)| json!({"name": name, "dir": is_dir, "path": base.join(&name).to_string_lossy()})).collect()))
}

/// A non-note file of a vault by vault-relative path or by file name, or null.
pub fn find_file(vaults_root: &Path, vault_dir: &str, name: &str) -> Result<Json> {
    let root = in_root(vaults_root, vault_dir)?;
    let mut by_rel: Vec<(String, PathBuf)> = Vec::new();
    let mut by_base: Vec<(String, PathBuf)> = Vec::new();
    let mut count = 0;
    fn walk(
        root: &Path,
        dir: &Path,
        skip: &Exclusions,
        count: &mut usize,
        by_rel: &mut Vec<(String, PathBuf)>,
        by_base: &mut Vec<(String, PathBuf)>,
    ) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.filter_map(std::result::Result::ok) {
            let file_name = e.file_name().to_string_lossy().into_owned();
            if skip.skips(&file_name) || *count > MAX_INDEXED_FILES {
                continue;
            }
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                walk(root, &p, skip, count, by_rel, by_base);
            } else if !is_md(&file_name) {
                *count += 1;
                let rel = p
                    .strip_prefix(root)
                    .map(|r| r.to_string_lossy().replace('\\', "/").to_lowercase())
                    .unwrap_or_default();
                match by_rel.iter_mut().find(|(k, _)| *k == rel) {
                    Some(entry) => entry.1 = p.clone(),
                    None => by_rel.push((rel, p.clone())),
                }
                let base = file_name.to_lowercase();
                if !by_base.iter().any(|(k, _)| *k == base) {
                    by_base.push((base, p));
                }
            }
        }
    }
    let root_path = PathBuf::from(&root);
    walk(
        &root_path,
        &root_path,
        &Exclusions::of_vault(&root_path),
        &mut count,
        &mut by_rel,
        &mut by_base,
    );
    let key = text_rules::trim(&name.replace('\\', "/").to_lowercase()).to_string();
    let last = key.rsplit('/').next().unwrap_or_default().to_string();
    let found = by_rel
        .iter()
        .find(|(k, _)| *k == key)
        .or_else(|| by_base.iter().find(|(k, _)| *k == last));
    Ok(found.map_or(Json::Null, |(_, p)| json!(p.to_string_lossy())))
}

/// Whether a file exists, whether it is a folder, its modification time (ms) and size.
pub fn file_info(vaults_root: &Path, abs: &str) -> Result<Json> {
    let p = in_root(vaults_root, abs)?;
    Ok(match fs::metadata(&p) {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
            json!({"exists": true, "dir": m.is_dir(), "mtime": mtime, "size": m.len()})
        }
        Err(_) => json!({"exists": false, "dir": false, "mtime": 0, "size": 0}),
    })
}

/// Reads a note.
pub fn read_note(vaults_root: &Path, abs: &str) -> Result<String> {
    let p = in_root(vaults_root, abs)?;
    fs::read_to_string(&p).map_err(|e| VaultError::io(Path::new(&p), &e))
}

/// Replaces a note inside a vault atomically.
pub fn write_note(vaults_root: &Path, abs: &str, text: &str) -> Result<()> {
    let p = in_vault(vaults_root, abs)?;
    atomic_write(Path::new(&p), text)
}

fn base_name(p: &str) -> String {
    Path::new(p)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Creates a note inside a vault; never overwrites an existing file.
pub fn create_note(vaults_root: &Path, abs: &str, text: &str) -> Result<()> {
    let p = in_vault(vaults_root, abs)?;
    let path = Path::new(&p);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| VaultError::io(parent, &e))?;
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::AlreadyExists {
                VaultError::new("exists", format!("{} already exists", base_name(&p)))
            } else {
                VaultError::io(path, &e)
            }
        })?;
    std::io::Write::write_all(&mut file, text.as_bytes()).map_err(|e| VaultError::io(path, &e))
}

/// Creates a folder inside the vaults root; refuses an existing one.
pub fn create_folder(vaults_root: &Path, abs: &str) -> Result<()> {
    let p = in_root(vaults_root, abs)?;
    if Path::new(&p).exists() {
        return Err(VaultError::new(
            "exists",
            format!("{} already exists", base_name(&p)),
        ));
    }
    fs::create_dir(&p).map_err(|e| VaultError::io(Path::new(&p), &e))
}

fn strip_md(s: &str) -> &str {
    if is_md(s) { &s[..s.len() - 3] } else { s }
}

/// The link graph of a folder: one node per note, an edge per `[[link]]` or Markdown link between two notes.
pub fn graph(vaults_root: &Path, root_dir: &str) -> Result<Json> {
    let root = PathBuf::from(in_root(vaults_root, root_dir)?);
    let mut files: Vec<PathBuf> = Vec::new();
    fn walk(dir: &Path, skip: &Exclusions, files: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.filter_map(std::result::Result::ok) {
            let name = e.file_name().to_string_lossy().into_owned();
            if skip.skips(&name) {
                continue;
            }
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if files.len() < MAX_GRAPH_FILES {
                    walk(&e.path(), skip, files);
                }
            } else if is_md(&name) {
                files.push(e.path());
            }
        }
    }
    walk(&root, &Exclusions::around(&root), &mut files);
    let mut groups: Vec<String> = Vec::new();
    let mut nodes: Vec<(String, String, String, usize, usize)> = Vec::new();
    for p in &files {
        let rel = p
            .strip_prefix(&root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let group = if rel.contains('/') {
            rel.split('/').next().unwrap_or_default().to_string()
        } else {
            TOP_GROUP.to_string()
        };
        let gi = groups.iter().position(|g| *g == group).unwrap_or_else(|| {
            groups.push(group.clone());
            groups.len() - 1
        });
        let key = strip_md(&rel).to_lowercase();
        let name = strip_md(&base_name(&p.to_string_lossy())).to_string();
        nodes.push((rel, key, name, 0, gi));
    }
    let mut by_key: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut by_base: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, n) in nodes.iter().enumerate() {
        by_key.insert(n.1.clone(), i);
        by_base
            .entry(n.1.rsplit('/').next().unwrap_or_default().to_string())
            .or_insert(i);
    }
    let resolve = |target: &str| -> Option<usize> {
        let first = target
            .split('|')
            .next()
            .unwrap_or_default()
            .split('#')
            .next()
            .unwrap_or_default()
            .split('^')
            .next()
            .unwrap_or_default();
        let t = strip_md(text_rules::trim(first)).to_lowercase();
        if t.is_empty() {
            return None;
        }
        by_key
            .get(&t)
            .or_else(|| by_base.get(t.rsplit('/').next().unwrap_or_default()))
            .copied()
    };
    let mut edges: Vec<usize> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (idx, p) in files.iter().enumerate() {
        if fs::metadata(p).map_or(true, |m| m.len() > MAX_GRAPH_NOTE_BYTES) {
            continue;
        }
        let Ok(text) = fs::read_to_string(p) else {
            continue;
        };
        let mut targets: Vec<Option<usize>> = WIKI_LINK
            .captures_iter(&text)
            .filter_map(|c| c.get(1))
            .map(|m| resolve(m.as_str()))
            .collect();
        targets.extend(
            MD_LINK
                .captures_iter(&text)
                .filter_map(|c| c.get(1))
                .map(|m| {
                    let raw = m.as_str();
                    resolve(
                        &text_rules::decode_uri_component(raw).unwrap_or_else(|| raw.to_string()),
                    )
                }),
        );
        for b in targets.into_iter().flatten() {
            if b == idx {
                continue;
            }
            let key = if idx < b {
                idx * EDGE_KEY_FACTOR + b
            } else {
                b * EDGE_KEY_FACTOR + idx
            };
            if seen.insert(key) {
                edges.push(idx);
                edges.push(b);
                nodes[idx].3 += 1;
                nodes[b].3 += 1;
            }
        }
    }
    let nodes_json: Vec<Json> = nodes.into_iter().map(|(rel, key, name, deg, gi)| json!({"rel": rel, "key": key, "name": name, "deg": deg, "gi": gi})).collect();
    Ok(json!({"nodes": nodes_json, "edges": edges, "project_names": groups}))
}
