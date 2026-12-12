//! Host helpers shared by the YDBrain programs: where an install keeps its vaults and data, and the local time. The
//! programs only see their own folder: vaults in `<root>/vaults`, program data in `<root>/data`. The root is the folder
//! of the executable; tests point `YDBRAIN_ROOT` at a temporary copy.

pub mod components;
pub mod shell;

use std::path::{Path, PathBuf};

use chrono::{Datelike, Local, Offset, Timelike};
use ydbrain_core::clock::LocalTime;
use ydbrain_core::service::Clock;

/// Environment variable that points the program at another root (tests).
pub const ROOT_ENV: &str = "YDBRAIN_ROOT";
/// Seconds in a minute.
const SECONDS_PER_MINUTE: i32 = 60;
/// The program's folder name under the user's programs folder.
pub const PROGRAM_FOLDER: &str = "YDBrain";

/// The standard place of the program, where the installer puts it and where a portable copy offers to move itself:
/// `%LOCALAPPDATA%\Programs\YDBrain`. It never moves, so the paths agents keep to the program stay valid.
#[must_use]
pub fn standard_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join("Programs").join(PROGRAM_FOLDER))
}

/// The folders of an install.
#[derive(Debug, Clone)]
pub struct Place {
    /// The vaults root.
    pub vaults: PathBuf,
    /// The data root.
    pub data: PathBuf,
}

/// The install root: `YDBRAIN_ROOT` when set, else the executable's folder.
pub fn root() -> PathBuf {
    if let Some(r) = std::env::var_os(ROOT_ENV).filter(|r| !r.is_empty()) {
        return PathBuf::from(ydbrain_core::paths::resolve(&r.to_string_lossy()));
    }
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// The folders of this install.
pub fn place() -> Place {
    let root = root();
    Place {
        vaults: root.join("vaults"),
        data: root.join("data"),
    }
}

fn small(n: u32) -> u8 {
    u8::try_from(n).unwrap_or(u8::MAX)
}

/// The current local time and its offset from UTC.
pub fn now() -> Clock {
    let t = Local::now();
    let local = LocalTime::new(
        t.year(),
        small(t.month()),
        small(t.day()),
        small(t.hour()),
        small(t.minute()),
        small(t.second()),
    );
    Clock {
        now: local,
        utc_offset_minutes: t.offset().fix().local_minus_utc() / SECONDS_PER_MINUTE,
    }
}
