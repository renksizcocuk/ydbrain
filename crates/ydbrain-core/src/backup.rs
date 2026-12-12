//! Backup images: a full snapshot of every vault in one zip, written into a folder the owner chooses (often the sync
//! folder of a cloud drive, a network share or a USB disk), on a schedule the owner sets, and restored as new vaults.
//!
//! An image is built and checked in the data folder first, then copied to the target under a temporary name and
//! renamed, so the target never holds half an image under a final name. Old images are pruned only after a new one
//! checked out, and the newest is never pruned. Every attempt leaves a status record both the window and the agents
//! read, so a failing backup is never silent. Restoring never overwrites a vault.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;

use crate::clock::LocalTime;
use crate::error::{Result, VaultError};
use crate::lock::with_lock;
use crate::records::atomic_write;
use crate::vault;

/// Format of the image layout and manifest; a newer format is refused on restore.
pub const FORMAT: u32 = 1;
/// The manifest inside every image.
const MANIFEST: &str = "manifest.json";
/// Where the vaults sit inside an image.
const VAULTS_PREFIX: &str = "vaults/";
/// File name start and end of an image.
const IMAGE_PREFIX: &str = "ydbrain-";
const IMAGE_SUFFIX: &str = ".zip";
/// Suffix of a file still being written.
const PART: &str = ".part";
/// Settings and status files under the data folder.
const SETTINGS_FILE: &str = "backup.json";
const STATUS_FILE: &str = "backup-status.json";
/// The lock that keeps two programs from backing up at once, and the age after which it counts as left behind.
const LOCK_FILE: &str = "backup.lock";
const STALE_LOCK_SECONDS: i64 = 3_600;
/// Working folders under the data folder.
const STAGING: &str = "backup-staging";
const RESTORE_STAGING: &str = "restore-staging";
/// Limits a restored image must stay within (entries, and bytes once unpacked).
const MAX_ENTRIES: usize = 200_000;
const MAX_UNPACKED_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Images kept when the owner set none, and the fewest ever kept.
const DEFAULT_KEEP: u32 = 30;
const MIN_KEEP: u32 = 1;
/// An image is overdue when the last success is older than this many intervals.
const OVERDUE_INTERVALS: i64 = 2;
/// Seconds in an hour.
const HOUR: i64 = 3_600;
/// File names that are temporary and never backed up.
const TEMPORARY_SUFFIXES: [&str; 2] = [".tmp", PART];

/// The owner's backup settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// The chosen folder the images are written into. Empty: backups are off.
    pub folder: String,
    /// Hours between automatic images; 0 means only when asked.
    pub every_hours: u32,
    /// How many images to keep.
    pub keep: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            folder: String::new(),
            every_hours: 0,
            keep: DEFAULT_KEEP,
        }
    }
}

/// What the last attempts did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// When the last attempt started.
    pub last_attempt: Option<String>,
    /// When the last image was written and checked.
    pub last_success: Option<String>,
    /// The last image written.
    pub last_image: Option<String>,
    /// Its size in bytes.
    pub last_size: Option<u64>,
    /// Why the last attempt failed (code), when it did.
    pub last_error: Option<String>,
}

/// One file in an image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FileEntry {
    path: String,
    size: u64,
    sha256: String,
}

/// The manifest every image carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Manifest {
    format: u32,
    app_version: String,
    created: String,
    host: String,
    vaults: Vec<String>,
    files: Vec<FileEntry>,
    /// Reserved for encrypted images.
    encrypted: bool,
}

/// An image in the target folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Image {
    /// Its file name.
    pub name: String,
    /// Its full path.
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
}

fn failed(code: &'static str, message: impl Into<String>) -> VaultError {
    VaultError::new(code, message)
}

fn io(code: &'static str, e: impl std::fmt::Display) -> VaultError {
    failed(code, e.to_string())
}

/// Reads the owner's settings (defaults when there are none).
#[must_use]
pub fn settings(data_root: &Path) -> Settings {
    fs::read_to_string(data_root.join(SETTINGS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Saves the owner's settings; the number kept is at least one.
///
/// # Errors
/// When the settings file cannot be written.
pub fn save_settings(data_root: &Path, mut s: Settings) -> Result<Settings> {
    s.keep = s.keep.max(MIN_KEEP);
    let text = serde_json::to_string_pretty(&s).map_err(|e| io("io", e))?;
    atomic_write(&data_root.join(SETTINGS_FILE), &text)?;
    Ok(s)
}

/// Reads the status of the last attempts.
#[must_use]
pub fn status(data_root: &Path) -> Status {
    fs::read_to_string(data_root.join(STATUS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_status(data_root: &Path, s: &Status) {
    if let Ok(text) = serde_json::to_string_pretty(s) {
        let _ = atomic_write(&data_root.join(STATUS_FILE), &text);
    }
}

fn seconds_between(earlier: &str, later: LocalTime) -> Option<i64> {
    LocalTime::parse(earlier).map(|t| later.wall_seconds() - t.wall_seconds())
}

/// Whether an automatic image is due: backups are on and the last success is at least one interval old (or there
/// was none). Computed from the last success, so sleep and clock changes cannot skip one.
#[must_use]
pub fn due(s: &Settings, st: &Status, now: LocalTime) -> bool {
    if s.folder.is_empty() || s.every_hours == 0 {
        return false;
    }
    st.last_success
        .as_deref()
        .and_then(|t| seconds_between(t, now))
        .is_none_or(|age| age >= i64::from(s.every_hours) * HOUR)
}

/// Whether backups are late enough to warn about: on, and no success for more than two intervals.
#[must_use]
pub fn overdue(s: &Settings, st: &Status, now: LocalTime) -> bool {
    if s.folder.is_empty() || s.every_hours == 0 {
        return false;
    }
    st.last_success
        .as_deref()
        .and_then(|t| seconds_between(t, now))
        .is_none_or(|age| age > OVERDUE_INTERVALS * i64::from(s.every_hours) * HOUR)
}

/// The name of an image made at `now` on `host`: `ydbrain-<yyyyMMdd-HHmmss>-<host>.zip`, so names sort by time.
#[must_use]
pub fn image_name(now: LocalTime, host: &str) -> String {
    let host: String = host
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!(
        "{IMAGE_PREFIX}{:04}{:02}{:02}-{:02}{:02}{:02}-{host}{IMAGE_SUFFIX}",
        now.year, now.month, now.day, now.hour, now.minute, now.second
    )
}

fn is_image_name(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix(IMAGE_PREFIX)
        .and_then(|r| r.strip_suffix(IMAGE_SUFFIX))
    else {
        return false;
    };
    let bytes = rest.as_bytes();
    bytes.len() > 15
        && bytes[..8].iter().all(u8::is_ascii_digit)
        && bytes[8] == b'-'
        && bytes[9..15].iter().all(u8::is_ascii_digit)
}

/// The images in the target folder, newest first (by name; their contents are not read, so cloud placeholders that
/// are not downloaded do not matter).
#[must_use]
pub fn images(folder: &Path) -> Vec<Image> {
    let mut out: Vec<Image> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            is_image_name(&name).then(|| Image {
                path: e.path().to_string_lossy().into_owned(),
                size: e.metadata().map(|m| m.len()).unwrap_or(0),
                name,
            })
        })
        .collect();
    out.sort_by(|a, b| b.name.cmp(&a.name));
    out
}

/// The name of this computer, put into image names so images of several computers can share one folder.
#[must_use]
pub fn this_host() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "pc".to_string())
}

/// Refuses a chosen folder inside the install (an image would hold the images before it); an empty folder turns
/// backups off and is accepted.
///
/// # Errors
/// `backup_target_inside`.
pub fn check_folder(install_root: &Path, folder: &str) -> Result<()> {
    if !folder.is_empty() && inside(Path::new(folder), install_root) {
        return Err(failed(
            "backup_target_inside",
            "the backup folder lies inside this install",
        ));
    }
    Ok(())
}

/// Whether `inner` lies inside (or is) `outer`, both as they really are on disk where they exist.
fn inside(inner: &Path, outer: &Path) -> bool {
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    real(inner).starts_with(real(outer))
}

/// Holds the backup lock while it lives; taken over when left behind for an hour.
struct BackupLock(PathBuf);

impl BackupLock {
    fn take(data_root: &Path, now: LocalTime) -> Result<Self> {
        let file = data_root.join(LOCK_FILE);
        fs::create_dir_all(data_root).map_err(|e| io("io", e))?;
        let open = || {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&file)
        };
        let mut handle = match open() {
            Ok(h) => h,
            Err(_) => {
                let started = fs::read_to_string(&file).unwrap_or_default();
                let stale =
                    seconds_between(started.trim(), now).is_none_or(|age| age > STALE_LOCK_SECONDS);
                if !stale {
                    return Err(failed("backup_running", "another backup is running"));
                }
                let _ = fs::remove_file(&file);
                open().map_err(|_| failed("backup_running", "another backup is running"))?
            }
        };
        let _ = handle.write_all(now.stamp().as_bytes());
        Ok(Self(file))
    }
}

impl Drop for BackupLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn is_temporary(name: &str) -> bool {
    TEMPORARY_SUFFIXES.iter().any(|s| name.ends_with(s))
}

/// Every file of a vault folder with its path inside the vault (forward slashes), temporary files left out.
fn vault_files(dir: &Path) -> Vec<(PathBuf, String)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, String)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(fs::DirEntry::file_name);
        for e in entries {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                walk(root, &path, out);
            } else if !is_temporary(&name)
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.push((path.clone(), rel.to_string_lossy().replace('\\', "/")));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out
}

/// Writes a new image of every vault into the chosen folder, checks it, prunes old images and records the result.
/// Returns the image written.
///
/// # Errors
/// `backup_off` (no folder chosen), `backup_target_missing` (the folder is not there: an unplugged disk is never
/// skipped silently), `backup_target_inside` (the folder lies inside this install), `backup_running`, or the
/// step that failed; every error is also recorded in the status.
pub fn create_image(
    vaults_root: &Path,
    data_root: &Path,
    now: LocalTime,
    host: &str,
    app_version: &str,
) -> Result<Image> {
    let s = settings(data_root);
    let mut st = status(data_root);
    st.last_attempt = Some(now.stamp());
    let result = write_image(vaults_root, data_root, &s, now, host, app_version);
    match &result {
        Ok(image) => {
            st.last_success = Some(now.stamp());
            st.last_image = Some(image.path.clone());
            st.last_size = Some(image.size);
            st.last_error = None;
        }
        Err(e) => st.last_error = Some(e.code.to_string()),
    }
    save_status(data_root, &st);
    result
}

fn write_image(
    vaults_root: &Path,
    data_root: &Path,
    s: &Settings,
    now: LocalTime,
    host: &str,
    app_version: &str,
) -> Result<Image> {
    if s.folder.is_empty() {
        return Err(failed("backup_off", "no backup folder is chosen"));
    }
    let folder = PathBuf::from(&s.folder);
    if !folder.is_dir() {
        return Err(failed(
            "backup_target_missing",
            format!("{} is not there", s.folder),
        ));
    }
    check_folder(vaults_root.parent().unwrap_or(vaults_root), &s.folder)?;
    let _lock = BackupLock::take(data_root, now)?;
    let name = image_name(now, host);
    let staging = data_root.join(STAGING);
    fs::create_dir_all(&staging).map_err(|e| io("io", e))?;
    let built = staging.join(format!("{name}{PART}"));
    build(vaults_root, data_root, &built, now, host, app_version)?;
    check(&built)?;
    let part = folder.join(format!("{name}{PART}"));
    let target = folder.join(&name);
    let size = fs::copy(&built, &part).map_err(|e| io("backup_write", e))?;
    fs::rename(&part, &target).map_err(|e| io("backup_write", e))?;
    let _ = fs::remove_file(&built);
    let written = fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    if written != size {
        return Err(failed(
            "backup_write",
            "the image in the folder is incomplete",
        ));
    }
    prune(&folder, s.keep.max(MIN_KEEP));
    Ok(Image {
        name,
        path: target.to_string_lossy().into_owned(),
        size,
    })
}

/// Writes the zip: each vault read under its lock, then the manifest.
fn build(
    vaults_root: &Path,
    data_root: &Path,
    out: &Path,
    now: LocalTime,
    host: &str,
    app_version: &str,
) -> Result<()> {
    let file = fs::File::create(out).map_err(|e| io("io", e))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut manifest = Manifest {
        format: FORMAT,
        app_version: app_version.to_string(),
        created: now.stamp(),
        host: host.to_string(),
        vaults: Vec::new(),
        files: Vec::new(),
        encrypted: false,
    };
    for v in vault::list_vaults(vaults_root) {
        let files = with_lock(&vault::lock_dir(data_root), &v.name, || {
            let mut read = Vec::new();
            for (path, rel) in vault_files(&v.dir) {
                let bytes = fs::read(&path).map_err(|e| io("io", e))?;
                read.push((rel, bytes));
            }
            Ok(read)
        })?;
        for (rel, bytes) in files {
            let entry = format!("{VAULTS_PREFIX}{}/{rel}", v.name);
            zip.start_file(entry.as_str(), options)
                .map_err(|e| io("io", e))?;
            zip.write_all(&bytes).map_err(|e| io("io", e))?;
            manifest.files.push(FileEntry {
                path: entry,
                size: bytes.len() as u64,
                sha256: hex(&Sha256::digest(&bytes)),
            });
        }
        manifest.vaults.push(v.name);
    }
    let text = serde_json::to_vec_pretty(&manifest).map_err(|e| io("io", e))?;
    zip.start_file(MANIFEST, options).map_err(|e| io("io", e))?;
    zip.write_all(&text).map_err(|e| io("io", e))?;
    zip.finish().map_err(|e| io("io", e))?;
    Ok(())
}

/// Writes a checked image of every vault to `out` (a restore point before an update), outside the chosen backup
/// folder and its schedule.
///
/// # Errors
/// When a vault cannot be read or the image cannot be written or does not check out.
pub fn snapshot(
    vaults_root: &Path,
    data_root: &Path,
    out: &Path,
    now: LocalTime,
    host: &str,
    app_version: &str,
) -> Result<()> {
    build(vaults_root, data_root, out, now, host, app_version)?;
    check(out).map(|_| ())
}

/// Every file an image holds, as (entry path, SHA-256), from its manifest.
///
/// # Errors
/// When the image or its manifest cannot be read.
pub fn image_files(image: &Path) -> Result<Vec<(String, String)>> {
    let file = fs::File::open(image).map_err(|e| io("backup_bad_image", e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| io("backup_bad_image", e))?;
    Ok(read_manifest(&mut archive)?
        .files
        .into_iter()
        .map(|f| (f.path, f.sha256))
        .collect())
}

/// The manifest of an image, refused when its format is newer than this program.
fn read_manifest(archive: &mut zip::ZipArchive<fs::File>) -> Result<Manifest> {
    let mut text = String::new();
    archive
        .by_name(MANIFEST)
        .map_err(|_| failed("backup_bad_image", "the image has no manifest"))?
        .read_to_string(&mut text)
        .map_err(|e| io("backup_bad_image", e))?;
    let m: Manifest = serde_json::from_str(&text).map_err(|e| io("backup_bad_image", e))?;
    if m.format > FORMAT {
        return Err(failed(
            "backup_newer_image",
            "the image was made by a newer YDBrain",
        ));
    }
    Ok(m)
}

/// Reads back every file of an image and compares it with the manifest.
fn check(image: &Path) -> Result<Manifest> {
    let file = fs::File::open(image).map_err(|e| io("backup_bad_image", e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| io("backup_bad_image", e))?;
    let manifest = read_manifest(&mut archive)?;
    for f in &manifest.files {
        let mut bytes = Vec::new();
        archive
            .by_name(&f.path)
            .map_err(|e| io("backup_bad_image", e))?
            .read_to_end(&mut bytes)
            .map_err(|e| io("backup_bad_image", e))?;
        if bytes.len() as u64 != f.size || hex(&Sha256::digest(&bytes)) != f.sha256 {
            return Err(failed(
                "backup_bad_image",
                format!("{} does not match", f.path),
            ));
        }
    }
    Ok(manifest)
}

/// Removes the oldest images beyond `keep`, never the newest, and only files named as our images.
fn prune(folder: &Path, keep: u32) {
    let keep = usize::try_from(keep.max(MIN_KEEP)).unwrap_or(usize::MAX);
    for old in images(folder).into_iter().skip(keep) {
        let _ = fs::remove_file(&old.path);
    }
}

/// Whether an image entry name is a safe relative path under `vaults/`: no absolute path, drive, `..` or backslash.
fn safe_entry(name: &str) -> bool {
    name.starts_with(VAULTS_PREFIX)
        && !name.contains('\\')
        && !name.contains(':')
        && Path::new(name)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// Restores an image as new vaults: it is unpacked and checked in the data folder first, and each vault is then moved
/// in under its own name, or under `clash_name` (a template with `{name}` and `{date}`, in the owner's language) when
/// that name is taken. Returns the names of the restored vaults.
///
/// # Errors
/// `backup_bad_image` (unreadable, unsafe paths, too large, or a file that does not match), `backup_newer_image`,
/// or the step that failed.
pub fn restore(
    image: &Path,
    vaults_root: &Path,
    data_root: &Path,
    now: LocalTime,
    clash_name: &str,
) -> Result<Vec<String>> {
    let file = fs::File::open(image).map_err(|e| io("backup_bad_image", e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| io("backup_bad_image", e))?;
    let manifest = read_manifest(&mut archive)?;
    if archive.len() > MAX_ENTRIES || manifest.files.len() > MAX_ENTRIES {
        return Err(failed("backup_bad_image", "the image has too many files"));
    }
    let total: u64 = manifest.files.iter().map(|f| f.size).sum();
    if total > MAX_UNPACKED_BYTES {
        return Err(failed("backup_bad_image", "the image is too large"));
    }
    let staging = data_root
        .join(RESTORE_STAGING)
        .join(image_name(now, "restore"));
    let _ = fs::remove_dir_all(&staging);
    for f in &manifest.files {
        if !safe_entry(&f.path) {
            return Err(failed(
                "backup_bad_image",
                format!("unsafe path: {}", f.path),
            ));
        }
        let mut bytes = Vec::new();
        archive
            .by_name(&f.path)
            .map_err(|e| io("backup_bad_image", e))?
            .take(f.size + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| io("backup_bad_image", e))?;
        if bytes.len() as u64 != f.size || hex(&Sha256::digest(&bytes)) != f.sha256 {
            return Err(failed(
                "backup_bad_image",
                format!("{} does not match", f.path),
            ));
        }
        let out = f
            .path
            .split('/')
            .fold(staging.clone(), |p, part| p.join(part));
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| io("io", e))?;
        }
        fs::write(&out, bytes).map_err(|e| io("io", e))?;
    }
    let mut restored = Vec::new();
    let taken: BTreeMap<String, ()> = vault::list_vaults(vaults_root)
        .into_iter()
        .map(|v| (v.name.to_lowercase(), ()))
        .collect();
    for name in &manifest.vaults {
        let from = name
            .split('/')
            .fold(staging.join("vaults"), |p, part| p.join(part));
        if !from.is_dir() {
            continue;
        }
        let mut target = name.clone();
        if taken.contains_key(&target.to_lowercase()) || vaults_root.join(&target).exists() {
            target = clash_name
                .replace("{name}", name)
                .replace("{date}", &now.date());
        }
        let to = target
            .split('/')
            .fold(vaults_root.to_path_buf(), |p, part| p.join(part));
        if to.exists() {
            return Err(failed("exists", format!("{target} already exists")));
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|e| io("io", e))?;
        }
        fs::rename(&from, &to).map_err(|e| io("io", e))?;
        restored.push(target);
    }
    let _ = fs::remove_dir_all(&staging);
    Ok(restored)
}
