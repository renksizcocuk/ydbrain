//! `ydbrain-setup-helper`: the safety steps the installer wizard runs, each ending with an exit code from
//! [`Outcome`] that the wizard turns into a message in the chosen language.
//!
//! - `prepare <install folder> <new version>`: before any file is replaced. Over an installed version it refuses while
//!   a program file is in use, then makes the restore point (the old program, a checked image of every vault, the
//!   program data), writes a second image into the owner's backup folder when one is chosen, and keeps a copy of
//!   itself as the restore program.
//! - `components`: installs the Windows components the programs need when one is missing.
//! - `verify <install folder>`: after the copy. The new program reports its version and checks the vaults against the
//!   restore point; a failed check puts the old program back.
//! - `rollback [<language>]`: the restore program ("YDBrain - Restore previous version"), run from the install's
//!   `rollback` folder. It asks, then brings back the program, vaults and data from before the update.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::{Map, Value as Json, json};
use ydbrain_core::{backup, update};
use ydbrain_host::components;
use ydbrain_host::shell::{self, Answer, MessageKind};
use ydbrain_i18n::{Packs, SOURCE_LANGUAGE, Translator};
use ydbrain_setup::{AGENT_PROGRAM, APP, APPS_ENTRY, Outcome, files_in_use, program_files};

include!(concat!(env!("OUT_DIR"), "/locales.rs"));

const TITLE: &str = "YDBrain";
/// The copy of this helper kept with the restore points.
const RESTORE_PROGRAM: &str = "YDBrain-restore.exe";
/// The version recorded when an installed program cannot report its own.
const UNKNOWN_VERSION: &str = "previous";
/// The programs that must not be running while their files are replaced.
const RUNNING_PROGRAMS: [&str; 2] = [APP, AGENT_PROGRAM];

/// Messages in the chosen language (Windows' language when none is given).
struct Messages(Translator);

impl Messages {
    fn new(lang: Option<&str>) -> Self {
        let bundled = LOCALES
            .iter()
            .filter_map(|(tag, text)| {
                let pack: Map<String, Json> = serde_json::from_str(text).ok()?;
                Some(((*tag).to_string(), pack))
            })
            .collect();
        let packs = Packs {
            bundled,
            user: std::collections::BTreeMap::new(),
        };
        let wanted = lang
            .map(str::to_string)
            .or_else(shell::ui_language)
            .unwrap_or_else(|| SOURCE_LANGUAGE.to_string());
        Self(Translator::new(&packs, &packs.pick(&wanted)))
    }

    fn tell(&self, key: &str, params: &Json, kind: MessageKind) {
        let _ = shell::message(TITLE, &self.0.t(key, params), kind);
    }

    fn ask(&self, key: &str, params: &Json) -> bool {
        shell::message(TITLE, &self.0.t(key, params), MessageKind::Question) == Answer::Yes
    }
}

/// The version of the program installed in `dir`, if one is.
fn installed_version(dir: &Path) -> Option<String> {
    if !dir.join(APP).is_file() {
        return None;
    }
    let reported = Command::new(dir.join(AGENT_PROGRAM))
        .arg("version")
        .output()
        .ok()
        .and_then(|out| {
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .strip_prefix("ydbrain-cli ")
                .map(str::to_string)
        });
    Some(reported.unwrap_or_else(|| UNKNOWN_VERSION.to_string()))
}

fn prepare(dir: &Path, new_version: &str) -> Outcome {
    let Some(from) = installed_version(dir) else {
        return Outcome::Done;
    };
    if !files_in_use(dir, &RUNNING_PROGRAMS).is_empty() {
        return Outcome::InUse;
    }
    let files = program_files(dir);
    let names: Vec<&str> = files.iter().map(String::as_str).collect();
    let now = ydbrain_host::now().now;
    if let Err(e) = update::prepare(dir, &names, &from, new_version, now) {
        eprintln!("restore point: {}: {}", e.code, e.message);
        return Outcome::PointFailed;
    }
    let (vaults, data) = (dir.join("vaults"), dir.join("data"));
    if !backup::settings(&data).folder.is_empty() {
        // the install disk may be what fails: a second image goes where the owner keeps backups
        let _ = backup::create_image(&vaults, &data, now, &backup::this_host(), &from);
    }
    let copied = std::env::current_exe()
        .and_then(|me| std::fs::copy(me, dir.join(update::ROLLBACK_DIR).join(RESTORE_PROGRAM)));
    if copied.is_err() {
        return Outcome::PointFailed;
    }
    Outcome::Done
}

fn install_components() -> Outcome {
    let work = components::work_dir();
    let all = components::missing()
        .into_iter()
        .all(|c| c.install(&work).is_ok());
    let _ = std::fs::remove_dir(&work);
    if all {
        Outcome::Done
    } else {
        Outcome::ComponentsFailed
    }
}

fn verify(dir: &Path, expected: &str) -> Outcome {
    let data = dir.join("data");
    if !update::interrupted(&data) {
        // a first install: there is nothing to check against
        return Outcome::Done;
    }
    let now = ydbrain_host::now().now;
    let version_ok = installed_version(dir).as_deref() == Some(expected);
    let checked = Command::new(dir.join(AGENT_PROGRAM))
        .args(["update", "verify"])
        .status()
        .is_ok_and(|s| s.success());
    if version_ok && checked {
        let _ = update::set_state(&data, update::State::Committed, now);
        return Outcome::Done;
    }
    let restored = update::restore_program(dir);
    let _ = update::set_state(&data, update::State::RolledBack, now);
    match restored {
        Ok(version) => {
            let _ = shell::set_app_version(APPS_ENTRY, &version);
            Outcome::CheckFailedRestored
        }
        Err(_) => Outcome::CheckFailedNotRestored,
    }
}

/// Brings the newest restore point back after asking; `dir` is the install folder.
fn rollback(dir: &Path, m: &Messages) -> Outcome {
    let Some(point) = update::points(dir).into_iter().next() else {
        m.tell("update.no_point", &Json::Null, MessageKind::Info);
        return Outcome::Done;
    };
    if !m.ask("update.ask_rollback", &json!({"version": point.version})) {
        return Outcome::Done;
    }
    let busy = files_in_use(dir, &RUNNING_PROGRAMS);
    if !busy.is_empty() {
        m.tell(
            "update.close_first",
            &json!({"files": busy.join(", ")}),
            MessageKind::Error,
        );
        return Outcome::InUse;
    }
    match update::rollback(dir, ydbrain_host::now().now) {
        Ok(back) => {
            let _ = shell::set_app_version(APPS_ENTRY, &back.version);
            m.tell(
                "update.rolled_back",
                &json!({"version": back.version, "aside": back.vaults_aside.display().to_string()}),
                MessageKind::Info,
            );
            let _ = Command::new(dir.join(APP)).current_dir(dir).spawn();
            Outcome::Done
        }
        Err(e) => {
            m.tell(
                "update.rollback_failed",
                &json!({"error": e.message}),
                MessageKind::Error,
            );
            Outcome::CheckFailedNotRestored
        }
    }
}

/// The install folder the restore program belongs to: it sits in the install's `rollback` folder.
fn install_of_restore_program() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.parent()?.parent().map(Path::to_path_buf)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args.get(i).map(String::as_str);
    let outcome = match (arg(0), arg(1), arg(2)) {
        (Some("prepare"), Some(dir), Some(version)) => prepare(Path::new(dir), version),
        (Some("components"), _, _) => install_components(),
        (Some("verify"), Some(dir), Some(version)) => verify(Path::new(dir), version),
        (Some("rollback"), lang, _) => match install_of_restore_program() {
            Some(dir) => rollback(&dir, &Messages::new(lang)),
            None => Outcome::Usage,
        },
        _ => Outcome::Usage,
    };
    ExitCode::from(outcome.code())
}
