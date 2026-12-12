//! Snapshots of vaults kept in memory for the read-only tools, so an agent's repeated queries do not read every
//! record again. A snapshot is reused only while every file of its vault has the same size and modification time as
//! when it was read; any change, addition or removal reads the vault again. Writes never use this cache.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::UNIX_EPOCH;

use crate::error::Result;
use crate::query::{self, Snapshot};

/// A file of a vault as it was when the snapshot was read.
type Stamp = (PathBuf, u128, u64);

/// A cached snapshot with the stamps of the files it was read from.
type Cached = (Vec<Stamp>, Arc<Snapshot>);

/// The cached snapshot of each vault folder.
static SNAPSHOTS: LazyLock<Mutex<HashMap<PathBuf, Cached>>> = LazyLock::new(Mutex::default);

/// The one hidden folder a snapshot reads (the vault's settings); other hidden folders (.git, editors') are skipped.
const SETTINGS_FOLDER: &str = ".ydbrain";

/// Size and modification time of every file a snapshot may read under `dir`, sorted by path.
fn stamps(dir: &Path) -> Vec<Stamp> {
    fn walk(dir: &Path, out: &mut Vec<Stamp>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let path = e.path();
            let Ok(meta) = e.metadata() else {
                continue;
            };
            if meta.is_dir() {
                let name = e.file_name();
                let name = name.to_string_lossy();
                if name.starts_with('.') && name != SETTINGS_FOLDER {
                    continue;
                }
                walk(&path, out);
            } else {
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                out.push((path, modified, meta.len()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out.sort();
    out
}

/// Drops the snapshot of every vault that holds `file`, so a write by this program is seen by the next read even
/// when it kept the file's size within the same clock tick.
pub fn forget(file: &Path) {
    if let Ok(mut cache) = SNAPSHOTS.lock() {
        cache.retain(|vault, _| !file.starts_with(vault));
    }
}

/// The snapshot of `vault`, read again only when one of its files changed since the last read.
///
/// # Errors
/// As `query::snapshot`.
pub fn snapshot(vault: &Path) -> Result<Arc<Snapshot>> {
    let now = stamps(vault);
    if let Ok(cache) = SNAPSHOTS.lock()
        && let Some((seen, snap)) = cache.get(vault)
        && *seen == now
    {
        return Ok(Arc::clone(snap));
    }
    let snap = Arc::new(query::snapshot(vault)?);
    if let Ok(mut cache) = SNAPSHOTS.lock() {
        cache.insert(vault.to_path_buf(), (now, Arc::clone(&snap)));
    }
    Ok(snap)
}
