//! A persistent index of the notes, so a search does not read every file again. The Markdown files stay the truth:
//! the index (a Tantivy index plus a manifest of file sizes and times under `data\index\notes`) is a cache that is
//! brought up to date before each search and rebuilt from the files when it is missing, damaged or from another
//! version. Tantivy only finds the candidate notes; they are ranked by the same code as the full scan
//! (`notes::rank`), with corpus statistics kept exactly, so both give the same results.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use tantivy::collector::{Count, DocSetCollector};
use tantivy::query::{BooleanQuery, Occur, Query, TermQuery};
use tantivy::schema::{
    Field, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions, Value,
};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term, doc};

use crate::error::{Result, VaultError};
use crate::notes::{self, Note, SearchOptions};
use crate::ranking::Corpus;
use crate::records::atomic_write;
use crate::vault::VaultInfo;

/// Format of the index and manifest: raise it whenever what is stored or how tokens are made changes.
const FORMAT: u32 = 2;
/// Folder of the index under the data root.
const INDEX_DIR: [&str; 2] = ["index", "notes"];
/// The manifest file inside the index folder.
const MANIFEST_FILE: &str = "manifest.json";
/// Memory the index writer may use (bytes).
const WRITER_MEMORY: usize = 50_000_000;
/// Tantivy's built-in tokenizer that splits on spaces only: tokens are made by `ranking::tokens` before indexing.
const TOKENIZER: &str = "whitespace";
/// Separator between a vault and a path in a key (a character no name can hold).
const KEY_SEPARATOR: char = '\u{1f}';

/// One indexed file: where it is, how it looked when it was read, and its body length.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    vault: String,
    modified: u128,
    size: u64,
    /// Body length in tokens; `None` when the file could not be read as a note.
    length: Option<f64>,
}

/// What the index holds, kept beside it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Manifest {
    format: u32,
    version: String,
    files: BTreeMap<String, Entry>,
}

#[derive(Debug, Clone, Copy)]
struct Fields {
    key: Field,
    vault: Field,
    tokens: Field,
    note: Field,
}

/// The note index of one install.
pub struct NoteIndex {
    dir: PathBuf,
    index: Index,
    reader: IndexReader,
    fields: Fields,
    manifest: Manifest,
}

impl std::fmt::Debug for NoteIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoteIndex")
            .field("dir", &self.dir)
            .field("files", &self.manifest.files.len())
            .finish_non_exhaustive()
    }
}

/// Error code of an index that cannot be used; callers fall back to scanning the files.
pub const UNAVAILABLE: &str = "index_unavailable";

fn failed(e: impl std::fmt::Display) -> VaultError {
    VaultError::new(UNAVAILABLE, format!("the note index cannot be used: {e}"))
}

fn schema() -> (Schema, Fields) {
    let mut b = Schema::builder();
    let tokens = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(TOKENIZER)
            .set_index_option(IndexRecordOption::Basic),
    );
    let fields = Fields {
        key: b.add_text_field("key", STRING | STORED),
        vault: b.add_text_field("vault", STRING),
        tokens: b.add_text_field("tokens", tokens),
        note: b.add_bytes_field("note", STORED),
    };
    (b.build(), fields)
}

fn key(vault: &str, rel: &str) -> String {
    format!("{vault}{KEY_SEPARATOR}{rel}")
}

/// A note file as it is on disk now.
#[derive(Debug, Clone)]
struct OnDisk {
    file: PathBuf,
    rel: String,
    modified: u128,
    size: u64,
}

impl OnDisk {
    /// Whether the manifest saw the file exactly like this.
    fn matches(&self, e: &Entry) -> bool {
        e.modified == self.modified && e.size == self.size
    }
}

/// The time and size of a file, as the manifest compares them.
fn stamp(file: &Path) -> Option<(u128, u64)> {
    let meta = fs::metadata(file).ok()?;
    let modified = meta
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((modified, meta.len()))
}

/// The note files of a vault in scan order, with their path inside the vault.
fn files_of(v: &VaultInfo) -> Vec<(PathBuf, String)> {
    notes::markdown_files(&v.dir)
        .into_iter()
        .filter_map(|f| {
            let rel = f
                .strip_prefix(&v.dir)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            Some((f, rel))
        })
        .collect()
}

impl NoteIndex {
    /// Opens the index of the install whose data root is `data_root`, creating it, or rebuilding it from nothing when
    /// it is damaged or from another version.
    ///
    /// # Errors
    /// `index_unavailable` when the folder cannot be created, opened or cleared (another program may hold it).
    pub fn open(data_root: &Path) -> Result<Self> {
        let dir = INDEX_DIR
            .iter()
            .fold(data_root.to_path_buf(), |p, part| p.join(part));
        match Self::open_existing(&dir) {
            Some(index) => Ok(index),
            None => {
                if dir.exists() {
                    // renaming fails while another program has the index open, so a live index is never pulled
                    // away from under it; only a folder nobody holds is removed
                    let aside = dir.with_extension(format!("old-{}", std::process::id()));
                    fs::rename(&dir, &aside).map_err(failed)?;
                    fs::remove_dir_all(&aside).map_err(failed)?;
                }
                Self::create(&dir)
            }
        }
    }

    fn open_existing(dir: &Path) -> Option<Self> {
        let text = fs::read_to_string(dir.join(MANIFEST_FILE)).ok()?;
        let manifest: Manifest = serde_json::from_str(&text).ok()?;
        if manifest.format != FORMAT || manifest.version != crate::VERSION {
            return None;
        }
        let index = Index::open_in_dir(dir).ok()?;
        let (expected, fields) = schema();
        if index.schema() != expected {
            return None;
        }
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .ok()?;
        let found = Self {
            dir: dir.to_path_buf(),
            index,
            reader,
            fields,
            manifest,
        };
        // a document count that disagrees with the manifest means a write was cut short
        let indexed = found
            .manifest
            .files
            .values()
            .filter(|e| e.length.is_some())
            .count();
        usize::try_from(found.reader.searcher().num_docs())
            .is_ok_and(|n| n == indexed)
            .then_some(found)
    }

    fn create(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir).map_err(failed)?;
        let (schema, fields) = schema();
        let index = Index::create_in_dir(dir, schema).map_err(failed)?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(failed)?;
        let created = Self {
            dir: dir.to_path_buf(),
            index,
            reader,
            fields,
            manifest: Manifest {
                format: FORMAT,
                version: crate::VERSION.to_string(),
                files: BTreeMap::new(),
            },
        };
        created.save_manifest()?;
        Ok(created)
    }

    fn save_manifest(&self) -> Result<()> {
        let text = serde_json::to_string(&self.manifest).map_err(failed)?;
        atomic_write(&self.dir.join(MANIFEST_FILE), &text).map_err(|e| failed(e.message))
    }

    /// The stored notes of one vault, by path.
    fn stored_notes(&self, vault: &str) -> Result<HashMap<String, Note>> {
        let searcher = self.reader.searcher();
        let query = TermQuery::new(
            Term::from_field_text(self.fields.vault, vault),
            IndexRecordOption::Basic,
        );
        let mut out = HashMap::new();
        for address in searcher.search(&query, &DocSetCollector).map_err(failed)? {
            let note = self.note_at(&searcher, address)?;
            out.insert(note.path.clone(), note);
        }
        Ok(out)
    }

    fn note_at(&self, searcher: &tantivy::Searcher, address: tantivy::DocAddress) -> Result<Note> {
        let document: TantivyDocument = searcher.doc(address).map_err(failed)?;
        let bytes = document
            .get_first(self.fields.note)
            .and_then(|v| v.as_bytes())
            .ok_or_else(|| failed("a stored note is missing"))?;
        serde_json::from_slice(bytes).map_err(failed)
    }

    /// Brings the index up to date with the files of `vaults`: a vault with a new, changed or removed note is read
    /// again (unchanged notes come from the index) and its links resolved as a whole, as the scan does; vaults that
    /// are gone are dropped. Returns how many vaults were rewritten.
    ///
    /// # Errors
    /// `index_unavailable` when the index cannot be written (another program may be writing it).
    pub fn sync(&mut self, vaults: &[VaultInfo]) -> Result<usize> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut stale: Vec<(&VaultInfo, Vec<OnDisk>)> = Vec::new();
        for v in vaults {
            let files: Vec<OnDisk> = files_of(v)
                .into_iter()
                .filter_map(|(file, rel)| {
                    stamp(&file).map(|(modified, size)| OnDisk {
                        file,
                        rel,
                        modified,
                        size,
                    })
                })
                .collect();
            let mut changed = false;
            for f in &files {
                let k = key(&v.name, &f.rel);
                changed |= self.manifest.files.get(&k).is_none_or(|e| !f.matches(e));
                seen.insert(k);
            }
            changed |= self
                .manifest
                .files
                .iter()
                .any(|(k, e)| e.vault == v.name && !seen.contains(k));
            if changed {
                stale.push((v, files));
            }
        }
        let gone: Vec<String> = self
            .manifest
            .files
            .values()
            .map(|e| e.vault.clone())
            .filter(|name| !vaults.iter().any(|v| v.name == *name))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if stale.is_empty() && gone.is_empty() {
            return Ok(0);
        }
        let mut writer: IndexWriter = self
            .index
            .writer_with_num_threads(1, WRITER_MEMORY)
            .map_err(failed)?;
        // the manifest changes only once the index has committed: a failed write leaves both as they were
        let mut next = self.manifest.clone();
        for name in &gone {
            writer.delete_term(Term::from_field_text(self.fields.vault, name));
            next.files.retain(|_, e| e.vault != *name);
        }
        let rewritten = stale.len();
        for (v, files) in stale {
            self.rewrite_vault(&mut writer, &mut next, v, &files)?;
        }
        writer.commit().map_err(failed)?;
        self.reader.reload().map_err(failed)?;
        self.manifest = next;
        self.save_manifest()?;
        Ok(rewritten)
    }

    fn rewrite_vault(
        &self,
        writer: &mut IndexWriter,
        next: &mut Manifest,
        v: &VaultInfo,
        files: &[OnDisk],
    ) -> Result<()> {
        let mut stored = self.stored_notes(&v.name)?;
        let mut entries = BTreeMap::new();
        let mut list: Vec<Note> = Vec::new();
        for f in files {
            let k = key(&v.name, &f.rel);
            let unchanged = self.manifest.files.get(&k).is_some_and(|e| f.matches(e));
            let note = if unchanged {
                stored.remove(&f.rel)
            } else {
                notes::read_note(&v.name, &f.file, &f.rel)
            };
            if note.is_none() {
                // not readable now (another program may hold it): no entry, so the next sync tries again
                continue;
            }
            entries.insert(
                k,
                Entry {
                    vault: v.name.clone(),
                    modified: f.modified,
                    size: f.size,
                    length: note.as_ref().map(Note::length),
                },
            );
            list.extend(note);
        }
        notes::resolve_links(&mut list);
        writer.delete_term(Term::from_field_text(self.fields.vault, &v.name));
        for n in &list {
            let bytes = serde_json::to_vec(&n.for_search()).map_err(failed)?;
            writer
                .add_document(doc!(
                    self.fields.key => key(&v.name, &n.path),
                    self.fields.vault => v.name.clone(),
                    self.fields.tokens => n.search_tokens().join(" "),
                    self.fields.note => bytes,
                ))
                .map_err(failed)?;
        }
        next.files.retain(|_, e| e.vault != v.name);
        next.files.extend(entries);
        Ok(())
    }

    /// Searches the indexed notes, ranked exactly as `notes::search` ranks a full scan of the same files.
    ///
    /// # Errors
    /// `missing_field` for a query without a meaningful word; `index_unavailable` when the index cannot be read.
    pub fn search(&self, query: &str, opts: &SearchOptions<'_>) -> Result<Json> {
        let wanted = notes::wanted_tokens(query)?;
        let searcher = self.reader.searcher();
        let term = |t: &str| Term::from_field_text(self.fields.tokens, t);
        let mut df = HashMap::new();
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
        for t in &wanted {
            let q = TermQuery::new(term(t), IndexRecordOption::Basic);
            #[expect(clippy::cast_precision_loss, reason = "counts are small")]
            let count = searcher.search(&q, &Count).map_err(failed)? as f64;
            df.insert(t.clone(), count);
            clauses.push((Occur::Should, Box::new(q)));
        }
        let lengths: Vec<f64> = self
            .manifest
            .files
            .values()
            .filter_map(|e| e.length)
            .collect();
        let corpus = Corpus::from_counts(lengths.len(), lengths.iter().sum(), df);
        let mut candidates = Vec::new();
        for address in searcher
            .search(&BooleanQuery::new(clauses), &DocSetCollector)
            .map_err(failed)?
        {
            candidates.push(self.note_at(&searcher, address)?);
        }
        let found = notes::rank(candidates.iter().collect(), &corpus, wanted, query, opts);
        Ok(found.to_json())
    }
}
