//! Safe updates. Before a new version replaces the program files, a restore point is made in the install's
//! `rollback\<old version>\`: a checked image of every vault, a copy of the old program files and a copy of the program
//! data. After the new files are in, the new program checks that every vault file is still as the image recorded it.
//! A failed check puts the old program files back at once; anything later is the owner's call: rolling back moves the
//! current vaults and data aside (nothing written since the update is lost) and brings back the program, vaults and
//! data of the restore point. A journal records how far an update got, so an interrupted one is noticed.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::backup;
use crate::clock::LocalTime;
use crate::error::{Result, VaultError};
use crate::records::atomic_write;

/// The folder of restore points under the install.
pub const ROLLBACK_DIR: &str = "rollback";
/// Inside a restore point: the old program files, the vault image, the data copy and the record.
const PROGRAM: &str = "program";
const VAULT_IMAGE: &str = "vaults.zip";
const DATA_COPY: &str = "data";
const POINT_FILE: &str = "point.json";
/// The update journal under the data folder.
const JOURNAL: &str = "update.json";
/// Restore points kept; the newest is never pruned.
const KEEP_POINTS: usize = 2;
/// Folders of the data that are rebuilt or belong to one run, never copied into a restore point.
const DATA_SKIPPED: [&str; 6] = [
    "index",
    "webview",
    "locks",
    "backup-staging",
    "restore-staging",
    "update-staging",
];
/// Suffix of a restore point still being made.
const PART: &str = ".part";

/// How far an update got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// The restore point is made; the new files may be partly in.
    Prepared,
    /// The new version passed its check.
    Committed,
    /// The restore point was brought back.
    RolledBack,
}

/// The update journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    /// The version updated from.
    pub from: String,
    /// The version updated to.
    pub to: String,
    /// How far it got.
    pub state: State,
    /// When it last changed.
    pub at: String,
}

/// A restore point.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    /// The version it brings back.
    pub version: String,
    /// When it was made.
    pub created: String,
    /// Its folder.
    #[serde(skip)]
    pub dir: PathBuf,
}

/// Where the vaults and data stood aside after a rollback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RolledBack {
    /// The version brought back.
    pub version: String,
    /// The vaults as they were before the rollback.
    pub vaults_aside: PathBuf,
    /// The data as it was before the rollback.
    pub data_aside: PathBuf,
}

fn io(code: &'static str, e: impl std::fmt::Display) -> VaultError {
    VaultError::new(code, e.to_string())
}

fn join_rel(dir: &Path, rel: &str) -> PathBuf {
    rel.split('/')
        .fold(dir.to_path_buf(), |p, part| p.join(part))
}

/// The journal, if an update ever ran here.
#[must_use]
pub fn journal(data_root: &Path) -> Option<Journal> {
    fs::read_to_string(data_root.join(JOURNAL))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

fn write_journal(data_root: &Path, j: &Journal) -> Result<()> {
    fs::create_dir_all(data_root).map_err(|e| io("io", e))?;
    let text = serde_json::to_string_pretty(j).map_err(|e| io("io", e))?;
    atomic_write(&data_root.join(JOURNAL), &text)
}

/// Marks the update as passed or rolled back.
///
/// # Errors
/// When there is no journal, or it cannot be written.
pub fn set_state(data_root: &Path, state: State, now: LocalTime) -> Result<()> {
    let mut j =
        journal(data_root).ok_or_else(|| VaultError::new("not_found", "no update was prepared"))?;
    j.state = state;
    j.at = now.stamp();
    write_journal(data_root, &j)
}

/// Whether an update stopped half way (prepared, never checked or rolled back).
#[must_use]
pub fn interrupted(data_root: &Path) -> bool {
    journal(data_root).is_some_and(|j| j.state == State::Prepared)
}

/// The restore points, newest first.
#[must_use]
pub fn points(root: &Path) -> Vec<Point> {
    let mut out: Vec<Point> = fs::read_dir(root.join(ROLLBACK_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().ends_with(PART))
        .filter_map(|e| {
            let dir = e.path();
            let text = fs::read_to_string(dir.join(POINT_FILE)).ok()?;
            let mut p: Point = serde_json::from_str(&text).ok()?;
            p.dir = dir;
            Some(p)
        })
        .collect();
    out.sort_by(|a, b| b.created.cmp(&a.created));
    out
}

fn copy_tree(from: &Path, to: &Path, skip: &[&str]) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if skip.iter().any(|s| name == *s) {
            continue;
        }
        let target = to.join(&name);
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target, &[])?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Makes the restore point of the installed version `from` before `to` is installed, and journals the update. The
/// point is made under a temporary name and renamed when whole, so a stopped run leaves no half point. Older points
/// beyond the last two are pruned.
///
/// # Errors
/// When the image, a copy or the record cannot be written; nothing is installed then.
pub fn prepare(
    root: &Path,
    program_files: &[&str],
    from: &str,
    to: &str,
    now: LocalTime,
) -> Result<Point> {
    let vaults = root.join("vaults");
    let data = root.join("data");
    let points_dir = root.join(ROLLBACK_DIR);
    let final_dir = points_dir.join(from);
    let part = points_dir.join(format!("{from}{PART}"));
    let _ = fs::remove_dir_all(&part);
    fs::create_dir_all(part.join(PROGRAM)).map_err(|e| io("io", e))?;
    for rel in program_files {
        let source = join_rel(root, rel);
        if source.is_file() {
            let target = join_rel(&part.join(PROGRAM), rel);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| io("io", e))?;
            }
            fs::copy(&source, &target).map_err(|e| io("io", e))?;
        }
    }
    fs::create_dir_all(&vaults).map_err(|e| io("io", e))?;
    fs::create_dir_all(&data).map_err(|e| io("io", e))?;
    backup::snapshot(
        &vaults,
        &data,
        &part.join(VAULT_IMAGE),
        now,
        &backup::this_host(),
        from,
    )?;
    copy_tree(&data, &part.join(DATA_COPY), &DATA_SKIPPED).map_err(|e| io("io", e))?;
    let point = Point {
        version: from.to_string(),
        created: now.stamp(),
        dir: final_dir.clone(),
    };
    let text = serde_json::to_string_pretty(&point).map_err(|e| io("io", e))?;
    fs::write(part.join(POINT_FILE), text).map_err(|e| io("io", e))?;
    let _ = fs::remove_dir_all(&final_dir);
    fs::rename(&part, &final_dir).map_err(|e| io("io", e))?;
    for old in points(root).into_iter().skip(KEEP_POINTS) {
        let _ = fs::remove_dir_all(&old.dir);
    }
    write_journal(
        &data,
        &Journal {
            from: from.to_string(),
            to: to.to_string(),
            state: State::Prepared,
            at: now.stamp(),
        },
    )?;
    Ok(point)
}

/// Checks the vaults after an update against the newest restore point's image: every file it recorded is still there
/// with the same content. Returns the files that are missing or changed (empty: the check passed).
///
/// # Errors
/// When there is no restore point or its image cannot be read.
pub fn verify(root: &Path) -> Result<Vec<String>> {
    let point = points(root)
        .into_iter()
        .next()
        .ok_or_else(|| VaultError::new("not_found", "no restore point"))?;
    let vaults = root.join("vaults");
    let mut problems = Vec::new();
    for (entry, sha) in backup::image_files(&point.dir.join(VAULT_IMAGE))? {
        let Some(rel) = entry.strip_prefix("vaults/") else {
            continue;
        };
        let now_there = fs::read(join_rel(&vaults, rel)).map(|bytes| {
            Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        });
        if now_there.ok().as_deref() != Some(sha.as_str()) {
            problems.push(rel.to_string());
        }
    }
    Ok(problems)
}

/// Puts the old program files of the newest restore point back (after a failed check).
///
/// # Errors
/// When a file cannot be copied back.
pub fn restore_program(root: &Path) -> Result<String> {
    let point = points(root)
        .into_iter()
        .next()
        .ok_or_else(|| VaultError::new("not_found", "no restore point"))?;
    copy_tree(&point.dir.join(PROGRAM), root, &[]).map_err(|e| io("io", e))?;
    Ok(point.version)
}

/// Brings the newest restore point back: the current vaults and data are moved aside (`vaults.after-<stamp>`,
/// `data.after-<stamp>`), the old program files are put back, and the vaults and data of the point are restored and
/// checked. Run only while no program file is in use.
///
/// # Errors
/// When there is no restore point or a step fails; a failed restore moves the aside folders back.
pub fn rollback(root: &Path, now: LocalTime) -> Result<RolledBack> {
    let point = points(root)
        .into_iter()
        .next()
        .ok_or_else(|| VaultError::new("not_found", "no restore point"))?;
    let stamp = now.stamp().replace(':', "-");
    let vaults = root.join("vaults");
    let data = root.join("data");
    let vaults_aside = root.join(format!("vaults.after-{stamp}"));
    let data_aside = root.join(format!("data.after-{stamp}"));
    fs::rename(&vaults, &vaults_aside).map_err(|e| io("io", e))?;
    if let Err(e) = fs::rename(&data, &data_aside) {
        let _ = fs::rename(&vaults_aside, &vaults);
        return Err(io("io", e));
    }
    let restored = (|| {
        copy_tree(&point.dir.join(DATA_COPY), &data, &[]).map_err(|e| io("io", e))?;
        fs::create_dir_all(&vaults).map_err(|e| io("io", e))?;
        backup::restore(&point.dir.join(VAULT_IMAGE), &vaults, &data, now, "{name}")?;
        copy_tree(&point.dir.join(PROGRAM), root, &[]).map_err(|e| io("io", e))
    })();
    if let Err(e) = restored {
        let _ = fs::remove_dir_all(&vaults);
        let _ = fs::remove_dir_all(&data);
        let _ = fs::rename(&vaults_aside, &vaults);
        let _ = fs::rename(&data_aside, &data);
        return Err(e);
    }
    let mut j = journal(&data).unwrap_or(Journal {
        from: point.version.clone(),
        to: String::new(),
        state: State::RolledBack,
        at: String::new(),
    });
    j.state = State::RolledBack;
    j.at = now.stamp();
    write_journal(&data, &j)?;
    Ok(RolledBack {
        version: point.version,
        vaults_aside,
        data_aside,
    })
}
