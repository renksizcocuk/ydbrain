//! Keeping the program where agents expect it. Agents start `ydbrain-cli.exe` by its full path, so a folder that moves
//! leaves them pointing at nothing. On the first start of a portable copy outside the standard folder, the owner is
//! offered to move it there once; whenever the program runs from another folder than last time, the agent settings
//! files and the shortcuts are pointed at the new folder and the owner is told.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use ydbrain_core::relocate::{self, Place};
use ydbrain_core::verbs::Install;
use ydbrain_host::shell::{self, Answer, Folder, MessageKind};
use ydbrain_i18n::Translator;

/// The app's file name and the name of its shortcuts.
const APP_FILE: &str = "YDBrain.exe";
const SHORTCUT: &str = "YDBrain";
/// The installer wizard leaves its uninstaller (`unins000.exe`) in the install folder: its presence means the owner
/// chose this folder when installing, so a copy here is never offered a move.
const UNINSTALLER_PREFIX: &str = "unins";
const PROGRAM_EXTENSION: &str = ".exe";
/// A folder under the data folder that the web view holds and that never moves with a copy.
const WEB_VIEW_DATA: &str = "webview";

/// What the window does after the place is settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Open the window here.
    Open,
    /// Stop: another copy was started in the standard folder.
    Quit,
}

/// Whether the installer wizard put the program in `root` (its uninstaller is there).
fn installed_by_wizard(root: &Path) -> bool {
    fs::read_dir(root).into_iter().flatten().flatten().any(|e| {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        name.starts_with(UNINSTALLER_PREFIX) && name.ends_with(PROGRAM_EXTENSION)
    })
}

/// Copies a folder tree, leaving out the web view's data.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            if entry.file_name() == WEB_VIEW_DATA {
                continue;
            }
            copy_tree(&path, &target)?;
        } else {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

/// Starts the app in `dir` and reports whether it started.
fn start_in(dir: &Path) -> bool {
    std::process::Command::new(dir.join(APP_FILE))
        .current_dir(dir)
        .spawn()
        .is_ok()
}

/// Offers once to move a portable copy into the standard folder. Returns `Quit` when the copy in the standard folder
/// was started instead.
fn offer_standard_folder(root: &Path, standard: &Path, t: &Translator) -> Next {
    let params =
        json!({"here": root.display().to_string(), "standard": standard.display().to_string()});
    if standard.join(APP_FILE).is_file() {
        let ask = t.t("place.open_installed", &params);
        if shell::message("YDBrain", &ask, MessageKind::Question) == Answer::Yes
            && start_in(standard)
        {
            return Next::Quit;
        }
        return Next::Open;
    }
    let ask = t.t("place.offer", &params);
    if shell::message("YDBrain", &ask, MessageKind::Question) != Answer::Yes {
        return Next::Open;
    }
    if let Err(error) = copy_tree(root, standard) {
        // a half copy would be found as an install later: the standard folder did not exist, so it goes again
        let _ = fs::remove_dir_all(standard);
        let text = t.t("place.offer_failed", &json!({"error": error.to_string()}));
        let _ = shell::message("YDBrain", &text, MessageKind::Error);
        return Next::Open;
    }
    // the shortcut is a convenience: the move stands without it
    let _ = shell::create_shortcut(Folder::StartMenu, SHORTCUT, &standard.join(APP_FILE), "");
    if !start_in(standard) {
        return Next::Open;
    }
    let done = t.t("place.offer_done", &params);
    let _ = shell::message("YDBrain", &done, MessageKind::Info);
    Next::Quit
}

/// Points the shortcuts that exist at the program in its new folder.
fn retarget_shortcuts(root: &Path) -> usize {
    [Folder::StartMenu, Folder::Desktop]
        .into_iter()
        .filter(|f| shell::shortcut_exists(*f, SHORTCUT))
        .filter(|f| shell::create_shortcut(*f, SHORTCUT, &root.join(APP_FILE), "").is_ok())
        .count()
}

/// Follows a move: the agent settings files and the shortcuts now name the new folder; the owner is told.
fn follow_move(install: &Install, old: &Path, t: &Translator) {
    let home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_default();
    let files = relocate::agent_files(&home);
    let changed = relocate::rewrite_agent_files(
        &files,
        old,
        &install.root,
        &install.data,
        ydbrain_host::now().now,
    );
    let shortcuts = retarget_shortcuts(&install.root);
    let text = t.t(
        "place.moved",
        &json!({
            "from": old.display().to_string(), "to": install.root.display().to_string(),
            "agents": changed.len(), "shortcuts": shortcuts,
        }),
    );
    let _ = shell::message("YDBrain", &text, MessageKind::Info);
}

/// Settles the program's place before the window opens: the one-time offer to move a portable copy into the
/// standard folder, and following a move since the last start.
pub fn settle(install: &Install, t: &Translator) -> Next {
    let root = &install.root;
    let remembered = relocate::remembered(&install.data);
    let mut next = Next::Open;
    match &remembered {
        None => {
            if let Some(standard) = ydbrain_host::standard_dir()
                && !relocate::same_folder(root, &standard)
                && !installed_by_wizard(root)
            {
                next = offer_standard_folder(root, &standard, t);
            }
        }
        Some(place) if !relocate::same_folder(Path::new(&place.folder), root) => {
            follow_move(install, Path::new(&place.folder), t);
        }
        Some(_) => {}
    }
    if next == Next::Open {
        let _ = relocate::remember(
            &install.data,
            &Place {
                folder: root.to_string_lossy().into_owned(),
            },
        );
    }
    next
}
