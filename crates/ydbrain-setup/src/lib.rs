//! The safety steps of installing and updating YDBrain. The installer wizard (Inno Setup, `installer\ydbrain.iss`)
//! shows the pages, copies the files and registers the program; before it replaces anything it runs
//! `ydbrain-setup-helper prepare`, after it `ydbrain-setup-helper verify`, and it maps the helper's exit code to a
//! message in the chosen language. The vaults, the program data and the restore points are never program files.

use std::fs;
use std::path::Path;

/// The app.
pub const APP: &str = "YDBrain.exe";
/// The program agents start; it reports its version and checks the vaults after an update.
pub const AGENT_PROGRAM: &str = "ydbrain-cli.exe";
/// The registry key name of the Settings › Apps entry the wizard writes (its AppId with Inno's suffix); the helper
/// corrects the version shown there after it puts an old version back.
pub const APPS_ENTRY: &str = "{6B1E4C2A-7D3F-4E85-9A61-2F0C8B5D7E43}_is1";
/// Top-level folders that hold no program files: the owner's vaults and data, and the restore points.
const NOT_PROGRAM: [&str; 3] = ["vaults", "data", "rollback"];
/// Folders a rollback moves aside start with these.
const ASIDE_PREFIXES: [&str; 2] = ["vaults.after-", "data.after-"];
/// The uninstaller files the wizard writes start with this.
const UNINSTALLER_PREFIX: &str = "unins";

/// What a helper step ended with; the number is its exit code, which the wizard maps to a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Done.
    Done = 0,
    /// The command line was not understood.
    Usage = 2,
    /// A program file is held open (YDBrain or an agent's `ydbrain-cli.exe` runs).
    InUse = 10,
    /// The restore point could not be made; nothing was changed.
    PointFailed = 11,
    /// A Windows component could not be downloaded or installed.
    ComponentsFailed = 12,
    /// The new version failed its check; the old program is back.
    CheckFailedRestored = 20,
    /// The new version failed its check and the old program could not be put back.
    CheckFailedNotRestored = 21,
}

impl Outcome {
    /// The exit code.
    #[must_use]
    pub fn code(self) -> u8 {
        self as u8
    }
}

/// Whether a top-level folder of an install holds program files.
fn is_program_folder(name: &str) -> bool {
    !NOT_PROGRAM.iter().any(|n| name.eq_ignore_ascii_case(n))
        && !ASIDE_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Whether a top-level file of an install is a program file (the wizard's uninstaller is not).
fn is_program_file(name: &str) -> bool {
    !name.to_ascii_lowercase().starts_with(UNINSTALLER_PREFIX)
}

/// Every file under `dir`, relative to `root`, with forward slashes.
fn files_under(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            files_under(root, &path, out);
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// The program files of an install, as paths relative to `dir` with forward slashes, sorted.
#[must_use]
pub fn program_files(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            if is_program_folder(&name) {
                files_under(dir, &e.path(), &mut out);
            }
        } else if is_program_file(&name) {
            out.push(name);
        }
    }
    out.sort();
    out
}

/// The files of `files` (relative to `dir`) that another program holds open, which can be neither replaced nor
/// removed now.
#[must_use]
pub fn files_in_use(dir: &Path, files: &[&str]) -> Vec<String> {
    files
        .iter()
        .filter(|rel| {
            let path = rel
                .split('/')
                .fold(dir.to_path_buf(), |p, part| p.join(part));
            path.exists() && fs::OpenOptions::new().append(true).open(&path).is_err()
        })
        .map(|rel| (*rel).to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Windows' share flag that lets others read but not write, as a running exe is held.
    const FILE_SHARE_READ: u32 = 1;

    fn install(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ydbrain-setup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for rel in [
            "YDBrain.exe",
            "ydbrain-cli.exe",
            "locales/en.json",
            "unins000.exe",
            "unins000.dat",
            "vaults/Shared/Rules.md",
            "data/backup.json",
            "rollback/0.1.0/program/YDBrain.exe",
            "vaults.after-2026-12-12T09-00-00/Shared/Later.md",
        ] {
            let path = rel.split('/').fold(d.clone(), |p, part| p.join(part));
            fs::create_dir_all(path.parent().unwrap_or(&d)).ok();
            fs::write(path, rel).ok();
        }
        d
    }

    #[test]
    fn program_files_leave_out_data_restore_points_and_the_uninstaller() {
        let d = install("files");
        assert_eq!(
            program_files(&d),
            vec!["YDBrain.exe", "locales/en.json", "ydbrain-cli.exe"]
        );
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn sees_a_program_file_held_open_by_another_program() {
        let d = install("busy");
        let files = ["YDBrain.exe", "ydbrain-cli.exe"];
        assert!(files_in_use(&d, &files).is_empty());
        let mut options = fs::OpenOptions::new();
        options.read(true);
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ);
        let held = options.open(d.join(AGENT_PROGRAM));
        assert!(held.is_ok());
        assert_eq!(files_in_use(&d, &files), [AGENT_PROGRAM]);
        drop(held);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn exit_codes_are_fixed() {
        let codes: Vec<u8> = [
            Outcome::Done,
            Outcome::Usage,
            Outcome::InUse,
            Outcome::PointFailed,
            Outcome::ComponentsFailed,
            Outcome::CheckFailedRestored,
            Outcome::CheckFailedNotRestored,
        ]
        .iter()
        .map(|o| o.code())
        .collect();
        assert_eq!(codes, vec![0, 2, 10, 11, 12, 20, 21]);
    }
}
