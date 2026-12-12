//! Free notes: a scan of every Markdown file in a folder with its simple front matter, headings and `[[links]]`
//! resolved both ways, and a field-weighted BM25 search over them. Read only. The JSON field names are the ones the
//! app's views read today.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value as Json, json};
use unicode_normalization::UnicodeNormalization;

use crate::clock::LocalTime;
use crate::error::{Result, VaultError};
use crate::ranking::{self, Corpus, Fields, Score, Terms, WEIGHTS};
use crate::scope::Exclusions;
use crate::subjects::turkish_lowercase;
use crate::text_rules::{self, DOT, WHITESPACE as WS};

/// Results returned without a limit.
const DEFAULT_LIMIT: f64 = 10.0;
/// Most results.
const MAX_LIMIT: f64 = 50.0;
/// Longest snippet (UTF-16 code units) before it is cut.
const SNIPPET_MAX: usize = 220;
/// Reported fields a search reads (the rest is left out of the search index).
const SEARCH_FIELDS: [&str; 2] = ["vault", "fm"];
/// Folder whose sub-folders name projects.
const PROJECTS_FOLDER: &str = "Projeler/";

#[expect(
    clippy::expect_used,
    reason = "the patterns are constants; the golden tests compile every one of them"
)]
fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid notes pattern")
}

static FRONT: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^\x{FEFF}?---\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)"));
static KEY: LazyLock<Regex> = LazyLock::new(|| {
    regex(&format!(
        r"^([^{ws}:#][^:]*?):{WS}*({DOT}*)$",
        ws = &WS[1..WS.len() - 1]
    ))
});
static ITEM: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^{WS}*-{WS}+({DOT}*)$")));
static CODE_BLOCK: LazyLock<Regex> = LazyLock::new(|| regex(r"```[\s\S]*?```"));
static INLINE_CODE: LazyLock<Regex> = LazyLock::new(|| regex(r"`[^`\n]*`"));
static HEADING: LazyLock<Regex> =
    LazyLock::new(|| regex(&format!(r"(?m)^#{{1,6}}{WS}+({DOT}+?){WS}*#*{WS}*$")));
static LINK: LazyLock<Regex> =
    LazyLock::new(|| regex(r"\[\[([^\]|#\n]+)(?:#[^\]|\n]*)?(?:\|[^\]\n]*)?\]\]"));
static WS_RUN: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"{WS}+")));

/// Turkish-aware folding: lower case, accents removed, dotless i as i.
pub fn fold(s: &str) -> String {
    let lowered: String = turkish_lowercase(s)
        .nfd()
        .filter(|c| !('\u{0300}'..='\u{036F}').contains(c))
        .collect();
    lowered.replace('ı', "i")
}

fn strip_quotes(v: &str) -> String {
    let v = v.strip_prefix(['"', '\'']).unwrap_or(v);
    let v = v.strip_suffix(['"', '\'']).unwrap_or(v);
    text_rules::trim(v).to_string()
}

fn value_of(v: &str) -> Json {
    if v.len() >= 2 && v.starts_with('[') && v.ends_with(']') {
        let inner = &v[1..v.len() - 1];
        return Json::Array(
            inner
                .split(',')
                .map(|x| strip_quotes(text_rules::trim(x)))
                .filter(|x| !x.is_empty())
                .map(Json::String)
                .collect(),
        );
    }
    match v {
        "true" => json!(true),
        "false" => json!(false),
        _ => json!(strip_quotes(v)),
    }
}

/// Simple front matter (`key: value`, `[a, b]`, `- item` lists; nesting ignored) and the body after it.
pub fn split_front(text: &str) -> (Map<String, Json>, String) {
    let Some(caps) = FRONT.captures(text) else {
        return (Map::new(), text.to_string());
    };
    let mut fm = Map::new();
    let mut key: Option<String> = None;
    for line in caps
        .get(1)
        .map_or("", |m| m.as_str())
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
    {
        if let Some(k) = KEY.captures(line) {
            let name = text_rules::trim(k.get(1).map_or("", |m| m.as_str())).to_string();
            let raw = text_rules::trim(k.get(2).map_or("", |m| m.as_str()));
            fm.insert(
                name.clone(),
                if raw.is_empty() {
                    json!([])
                } else {
                    value_of(raw)
                },
            );
            key = Some(name);
            continue;
        }
        if let (Some(item), Some(k)) = (ITEM.captures(line), key.as_ref()) {
            let entry = fm.entry(k.clone()).or_insert_with(|| json!([]));
            if !entry.is_array() {
                *entry = json!([]);
            }
            if let Json::Array(list) = entry {
                list.push(json!(strip_quotes(item.get(1).map_or("", |m| m.as_str()))));
            }
        }
    }
    let end = caps.get(0).map_or(0, |m| m.end());
    (fm, text[end..].to_string())
}

/// `dizi()`: a value as a list of strings.
fn as_list(v: Option<&Json>) -> Vec<String> {
    match v {
        Some(Json::Array(items)) => items.iter().map(text_rules::json_string).collect(),
        None | Some(Json::Null) => Vec::new(),
        Some(Json::String(s)) if s.is_empty() => Vec::new(),
        Some(other) => vec![text_rules::json_string(other)],
    }
}

/// One note.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Note {
    /// Reported fields (front matter, headings, links resolved both ways…).
    pub fields: Map<String, Json>,
    /// Relative path with `/`.
    pub path: String,
    /// File name without extension.
    pub name: String,
    /// Body text.
    pub body: String,
    tags: Vec<String>,
    status: Option<String>,
    project: Option<String>,
    private: bool,
    title_folded: String,
    text_folded: String,
    terms: Terms,
    links: Vec<String>,
    outgoing: Vec<String>,
    incoming: Vec<String>,
    broken: Vec<String>,
    ambiguous: Vec<String>,
}

impl Note {
    /// The vault the note belongs to.
    pub fn vault(&self) -> String {
        text_rules::json_string(&self.fields["vault"])
    }

    /// The note with only what searching it reads: the reported fields shrink to its vault and front matter.
    pub(crate) fn for_search(&self) -> Self {
        let mut slim = self.clone();
        slim.fields
            .retain(|k, _| SEARCH_FIELDS.contains(&k.as_str()));
        slim
    }

    /// Every distinct search token of the note, sorted.
    pub(crate) fn search_tokens(&self) -> Vec<String> {
        self.terms.all_tokens()
    }

    /// Body length in tokens.
    pub(crate) const fn length(&self) -> f64 {
        self.terms.length()
    }

    /// As the app reads it (without term counts and file time).
    pub fn to_json(&self) -> Json {
        let mut m = self.fields.clone();
        for (k, v) in [
            ("outlinks", &self.outgoing),
            ("backlinks", &self.incoming),
            ("broken", &self.broken),
            ("ambiguous", &self.ambiguous),
        ] {
            m.insert(k.into(), json!(v));
        }
        Json::Object(m)
    }
}

pub(crate) fn read_note(vault_name: &str, file: &Path, rel: &str) -> Option<Note> {
    let raw = fs::read_to_string(file).ok()?;
    let size = fs::metadata(file).map_or(0, |m| m.len());
    let (fm, body) = split_front(&raw);
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let name = name
        .rsplit_once('.')
        .map_or(name, |(stem, _)| stem)
        .to_string();
    let without_blocks = CODE_BLOCK.replace_all(&body, "").into_owned();
    let without_code = INLINE_CODE.replace_all(&without_blocks, "").into_owned();
    let headings: Vec<String> = HEADING
        .captures_iter(&without_blocks)
        .filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))
        .collect();
    let links: Vec<String> = LINK
        .captures_iter(&without_code)
        .filter_map(|c| c.get(1))
        .map(|m| text_rules::trim(text_rules::trim(m.as_str()).trim_end_matches('\\')).to_string())
        .filter(|h| !h.is_empty())
        .collect();
    let tags = as_list(fm.get("tags"));
    let status = as_list(fm.get("durum"))
        .into_iter()
        .next()
        .filter(|s| !s.is_empty());
    let project = rel
        .strip_prefix(PROJECTS_FOLDER)
        .and_then(|rest| rest.split_once('/').map(|(p, _)| p.to_string()))
        .filter(|p| !p.is_empty())
        .or_else(|| {
            as_list(fm.get("proje"))
                .into_iter()
                .next()
                .filter(|p| !p.is_empty())
        });
    let private = fm.get("private") == Some(&json!(true))
        || tags
            .iter()
            .any(|t| ["private", "gizli"].contains(&fold(t).as_str()))
        || as_list(fm.get("sensitivity"))
            .first()
            .is_some_and(|s| s == "sensitive");
    let tags_text = tags.join(" ");
    let headings_text = headings.join(" ");
    let title_text = std::iter::once(name.clone())
        .chain(as_list(fm.get("aliases")))
        .collect::<Vec<_>>()
        .join(" ");
    let terms = Terms::of(&Fields {
        title: &title_text,
        path: rel,
        tags: &tags_text,
        headings: &headings_text,
        body: &body,
    });
    let length = terms.length();
    let title_folded = fold(&name);
    let text_folded = WS_RUN.replace_all(&fold(&body), " ").into_owned();
    let mut fields = Map::new();
    fields.insert("vault".into(), json!(vault_name));
    fields.insert("path".into(), json!(rel));
    fields.insert("name".into(), json!(name));
    fields.insert("fm".into(), Json::Object(fm));
    fields.insert("tags".into(), json!(tags));
    fields.insert("status".into(), json!(status));
    fields.insert("project".into(), json!(project));
    fields.insert("private".into(), json!(private));
    fields.insert("headings".into(), json!(headings));
    fields.insert("links".into(), json!(links));
    fields.insert("body".into(), json!(body));
    fields.insert("size".into(), json!(size));
    fields.insert(
        "length".into(),
        crate::vault::value_json(&crate::frontmatter::Value::Number(length)),
    );
    fields.insert("title_folded".into(), json!(title_folded));
    fields.insert("text_folded".into(), json!(text_folded));
    Some(Note {
        fields,
        path: rel.to_string(),
        name,
        body,
        tags,
        status,
        project,
        private,
        title_folded,
        text_folded,
        terms,
        links,
        outgoing: Vec::new(),
        incoming: Vec::new(),
        broken: Vec::new(),
        ambiguous: Vec::new(),
    })
}

pub(crate) fn markdown_files(root: &Path) -> Vec<std::path::PathBuf> {
    fn walk(dir: &Path, skip: &Exclusions, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.filter_map(std::result::Result::ok) {
            let name = e.file_name().to_string_lossy().into_owned();
            if skip.skips(&name) {
                continue;
            }
            let kind = e.file_type();
            if kind.as_ref().is_ok_and(fs::FileType::is_dir) {
                walk(&e.path(), skip, out);
            } else if kind.as_ref().is_ok_and(fs::FileType::is_file)
                && name.to_lowercase().ends_with(".md")
            {
                out.push(e.path());
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &Exclusions::of_vault(root), &mut out);
    out
}

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

fn dirname(p: &str) -> &str {
    p.rsplit_once('/').map_or(".", |(d, _)| d)
}

/// Resolves a link from one note: a path suffix, else a name; among several notes of one name the nearest wins.
fn resolve(
    target: &str,
    from: usize,
    notes: &[Note],
    by_name: &HashMap<String, Vec<usize>>,
    by_path: &[(String, usize)],
) -> (Option<usize>, bool) {
    let stripped = target
        .strip_suffix(".md")
        .or_else(|| target.strip_suffix(".MD"))
        .unwrap_or(target);
    let key = text_rules::trim(&fold(stripped)).to_string();
    if key.contains('/') {
        if let Some((_, i)) = by_path.iter().find(|(k, _)| *k == key) {
            return (Some(*i), false);
        }
        let suffix = format!("/{key}");
        return (
            by_path
                .iter()
                .find(|(k, _)| k.ends_with(&suffix))
                .map(|(_, i)| *i),
            false,
        );
    }
    let Some(candidates) = by_name.get(&key) else {
        return (None, false);
    };
    if candidates.len() == 1 {
        return (Some(candidates[0]), false);
    }
    let n = &notes[from];
    let rank = |c: usize| {
        let other = &notes[c];
        if dirname(&other.path) == dirname(&n.path) {
            0
        } else if other.project.is_some() && other.project == n.project {
            1
        } else {
            2
        }
    };
    let mut sorted = candidates.clone();
    sorted.sort_by(|a, b| {
        rank(*a)
            .cmp(&rank(*b))
            .then_with(|| units(&notes[*a].path).cmp(&units(&notes[*b].path)))
    });
    (Some(sorted[0]), rank(sorted[0]) == rank(sorted[1]))
}

pub(crate) fn resolve_links(notes: &mut [Note]) {
    for n in notes.iter_mut() {
        n.outgoing.clear();
        n.incoming.clear();
        n.broken.clear();
        n.ambiguous.clear();
    }
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_path: Vec<(String, usize)> = Vec::new();
    for (i, n) in notes.iter().enumerate() {
        by_name.entry(fold(&n.name)).or_default().push(i);
        let key = fold(
            n.path
                .strip_suffix(".md")
                .or_else(|| n.path.strip_suffix(".MD"))
                .unwrap_or(&n.path),
        );
        match by_path.iter_mut().find(|(k, _)| *k == key) {
            Some(entry) => entry.1 = i,
            None => by_path.push((key, i)),
        }
    }
    for from in 0..notes.len() {
        for link in notes[from].links.clone() {
            match resolve(&link, from, notes, &by_name, &by_path) {
                (None, _) => notes[from].broken.push(link),
                (Some(to), ambiguous) => {
                    let (to_path, from_path) = (notes[to].path.clone(), notes[from].path.clone());
                    if !notes[from].outgoing.contains(&to_path) {
                        notes[from].outgoing.push(to_path);
                    }
                    if !notes[to].incoming.contains(&from_path) {
                        notes[to].incoming.push(from_path);
                    }
                    if ambiguous {
                        notes[from].ambiguous.push(link);
                    }
                }
            }
        }
    }
}

/// Every note of a folder with links resolved.
pub fn scan(vault_name: &str, root: &Path) -> Vec<Note> {
    let mut notes: Vec<Note> = markdown_files(root)
        .iter()
        .filter_map(|f| {
            let rel = f
                .strip_prefix(root)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            read_note(vault_name, f, &rel)
        })
        .collect();
    resolve_links(&mut notes);
    notes
}

/// Search filters.
#[derive(Debug, Clone, Default)]
pub struct SearchOptions<'a> {
    /// Most results (1 to 50, default 10).
    pub limit: Option<f64>,
    /// Only this project.
    pub project: Option<&'a str>,
    /// Only notes with this tag.
    pub tag: Option<&'a str>,
    /// Only notes whose status starts with this.
    pub status: Option<&'a str>,
    /// Include private notes.
    pub include_private: bool,
    /// The current time, for freshness; without it every note counts as new.
    pub now: Option<LocalTime>,
}

fn snippet(note: &Note, wanted: &[String]) -> String {
    let mut best: Option<String> = None;
    let mut best_hits = 0;
    for line in note.body.split('\n') {
        let s = text_rules::trim(line.strip_suffix('\r').unwrap_or(line));
        if s.is_empty() || s.starts_with("---") || s.starts_with("```") {
            continue;
        }
        let f = fold(s);
        let hits = wanted.iter().filter(|t| f.contains(t.as_str())).count();
        if hits > best_hits {
            best_hits = hits;
            best = Some(s.to_string());
        }
    }
    let line = best.unwrap_or_else(|| {
        note.body
            .split('\n')
            .map(|l| text_rules::trim(l.strip_suffix('\r').unwrap_or(l)))
            .find(|l| !l.is_empty())
            .unwrap_or_default()
            .to_string()
    });
    if units(&line) > SNIPPET_MAX {
        let mut used = 0;
        let cut: String = line
            .chars()
            .take_while(|c| {
                used += c.len_utf16();
                used <= SNIPPET_MAX - 3
            })
            .collect();
        format!("{cut}…")
    } else {
        line
    }
}

/// A search result.
#[derive(Debug, Clone)]
pub struct Hit<'a> {
    /// The note.
    pub note: &'a Note,
    /// Rounded score.
    pub score: f64,
    /// Reported fields.
    pub fields: Json,
}

/// Search results.
#[derive(Debug, Clone)]
pub struct Found<'a> {
    /// Matches before the limit.
    pub total: usize,
    /// Private notes left out.
    pub private_left_out: usize,
    /// Query tokens.
    pub tokens: Vec<String>,
    /// Results.
    pub hits: Vec<Hit<'a>>,
}

impl Found<'_> {
    /// As the app reads it (without the note objects).
    pub fn to_json(&self) -> Json {
        json!({"total": self.total, "private_left_out": self.private_left_out, "tokens": self.tokens, "results": self.hits.iter().map(|h| h.fields.clone()).collect::<Vec<_>>()})
    }
}

/// Seconds in a day, for ages.
const SECONDS_PER_DAY: f64 = 86_400.0;
/// Front matter keys that date a note, the first found counting.
const DATE_KEYS: [&str; 3] = ["updated", "date", "created"];

/// A note's freshness multiplier from its front matter date (file times are left out so results stay reproducible).
fn freshness(n: &Note, now: Option<LocalTime>) -> f64 {
    let fm = &n.fields["fm"];
    let dated = DATE_KEYS
        .iter()
        .find_map(|k| fm.get(*k).and_then(Json::as_str).and_then(LocalTime::parse));
    #[expect(
        clippy::cast_precision_loss,
        reason = "ages in seconds stay far below 2^52"
    )]
    now.zip(dated).map_or(1.0, |(now, then)| {
        let age = (now.wall_seconds() - then.wall_seconds()) as f64 / SECONDS_PER_DAY;
        ranking::freshness_weight(age, ranking::half_life_days("note"))
    })
}

/// For each matched note, the indices of the other matched notes of its vault it links to or is linked from.
fn linked(matched: &[&Note]) -> Vec<Vec<usize>> {
    let key = |vault: &Json, path: &str| format!("{}\u{0}{path}", text_rules::json_string(vault));
    let index: HashMap<String, usize> = matched
        .iter()
        .enumerate()
        .map(|(i, n)| (key(&n.fields["vault"], &n.path), i))
        .collect();
    matched
        .iter()
        .map(|n| {
            let mut out: Vec<usize> = n
                .outgoing
                .iter()
                .chain(&n.incoming)
                .filter_map(|p| index.get(&key(&n.fields["vault"], p)).copied())
                .collect();
            out.sort_unstable();
            out.dedup();
            out
        })
        .collect()
}

/// Field-weighted BM25 search over notes.
pub fn search<'a>(notes: &'a [Note], query: &str, opts: &SearchOptions<'_>) -> Result<Found<'a>> {
    let wanted = wanted_tokens(query)?;
    let corpus = Corpus::of(notes.iter().map(|n| &n.terms), &wanted);
    Ok(rank(notes.iter().collect(), &corpus, wanted, query, opts))
}

/// The query's tokens, or an error when it has no meaningful word.
pub(crate) fn wanted_tokens(query: &str) -> Result<Vec<String>> {
    let wanted = ranking::query_tokens(query);
    if wanted.is_empty() {
        return Err(VaultError::with_hint(
            "missing_field",
            "the search query is empty",
            "give at least one meaningful word",
        ));
    }
    Ok(wanted)
}

/// Ranks `candidates` (every note that may match, in any order) against corpus statistics of all notes.
pub(crate) fn rank<'a>(
    mut candidates: Vec<&'a Note>,
    corpus: &Corpus,
    wanted: Vec<String>,
    query: &str,
    opts: &SearchOptions<'_>,
) -> Found<'a> {
    // a fixed order, whatever produced the candidates, keeps ties and the link lift reproducible
    candidates.sort_by(|a, b| note_order(a, b));
    let limit = opts
        .limit
        .filter(|n| *n != 0.0 && !n.is_nan())
        .unwrap_or(DEFAULT_LIMIT)
        .clamp(1.0, MAX_LIMIT);
    let phrase = text_rules::trim(&WS_RUN.replace_all(&fold(query), " ")).to_string();
    let (project, tag, status) = (
        opts.project.map(fold),
        opts.tag.map(fold),
        opts.status.map(fold),
    );
    let mut matches: Vec<(&'a Note, f64, usize)> = Vec::new();
    let mut private_left_out = 0;
    for n in candidates {
        if project
            .as_ref()
            .is_some_and(|p| fold(n.project.as_deref().unwrap_or_default()) != *p)
        {
            continue;
        }
        if tag
            .as_ref()
            .is_some_and(|t| !n.tags.iter().any(|x| fold(x) == *t))
        {
            continue;
        }
        if status
            .as_ref()
            .is_some_and(|s| !fold(n.status.as_deref().unwrap_or_default()).starts_with(s.as_str()))
        {
            continue;
        }
        let Score { value, matched } = ranking::bm25(&n.terms, &wanted, corpus, &WEIGHTS);
        if matched == 0 {
            continue;
        }
        let s = (value
            + ranking::phrase_bonus(&n.title_folded, &n.text_folded, &phrase, wanted.len()))
            * freshness(n, opts.now);
        if n.private && !opts.include_private {
            private_left_out += 1;
            continue;
        }
        matches.push((n, s, matched));
    }
    let lift = ranking::graph_lift(
        &matches.iter().map(|m| m.1).collect::<Vec<_>>(),
        &linked(&matches.iter().map(|m| m.0).collect::<Vec<_>>()),
    );
    let mut ranked: Vec<(&'a Note, f64, usize)> = matches
        .into_iter()
        .zip(lift)
        .map(|((n, s, matched), lifted)| (n, ((s + lifted) * 100.0).round() / 100.0, matched))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| note_order(a.0, b.0)));
    let total_hits = ranked.len();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to 1..=50"
    )]
    ranked.truncate(limit as usize);
    // excerpts and fields only for the results returned
    let hits = ranked
        .into_iter()
        .map(|(n, rounded, matched)| Hit {
            note: n,
            score: rounded,
            fields: json!({
                "vault": n.fields["vault"], "path": n.path, "title": n.name, "score": crate::vault::value_json(&crate::frontmatter::Value::Number(rounded)),
                "matched": format!("{matched}/{}", wanted.len()), "status": n.status, "project": n.project, "tags": n.tags, "excerpt": snippet(n, &wanted),
            }),
        })
        .collect();
    Found {
        total: total_hits,
        private_left_out,
        tokens: wanted,
        hits,
    }
}

/// Notes in path order (by UTF-16 code units, as the window sorts), then by vault.
fn note_order(a: &Note, b: &Note) -> std::cmp::Ordering {
    a.path
        .encode_utf16()
        .cmp(b.path.encode_utf16())
        .then_with(|| {
            text_rules::json_string(&a.fields["vault"])
                .cmp(&text_rules::json_string(&b.fields["vault"]))
        })
}
