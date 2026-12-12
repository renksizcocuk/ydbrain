//! The vaults a new install starts with, so the first window is not empty: the shared vault every other vault reads,
//! and a getting-started vault with a welcome note and first tasks, written in the interface language. They are made
//! once; a marker in the data folder keeps them from coming back after the owner archives or moves them.

use std::path::Path;

use serde_json::{Value as Json, json};
use ydbrain_i18n::Translator;

use crate::board::{self, BoardPlace};
use crate::board_line::NewTask;
use crate::error::Result;
use crate::records::atomic_write;
use crate::schema::{NOTES_FOLDER, OWNER, SHARED, SHARED_VAULT};
use crate::service::{self, Clock, Ctx, Env};
use crate::vault;

/// The marker under the data folder that says the starter vaults were made.
const MARKER: &str = "starter.json";
/// Type of the getting-started vault: lasting, with no goal to finish.
const STARTER_TYPE: &str = "ongoing";
/// Language pack keys of the first tasks.
const TASK_KEYS: [&str; 3] = [
    "starter.task_connect",
    "starter.task_vault",
    "starter.task_note",
];

/// Makes the starter vaults when the install has no vault yet and never had them. Returns the welcome note it wrote,
/// or `None` when it made nothing.
///
/// # Errors
/// A vault, note or board that cannot be written.
pub fn create(
    vaults_root: &Path,
    data_root: &Path,
    t: &Translator,
    clock: Clock,
) -> Result<Option<std::path::PathBuf>> {
    let marker = data_root.join(MARKER);
    if marker.exists() || !vault::list_vaults(vaults_root).is_empty() {
        return Ok(None);
    }
    let env = Env {
        vaults_root,
        data_root,
    };
    let ctx = Ctx {
        actor: OWNER,
        token: None,
        clock,
        budget: None,
    };
    let none = Json::Null;
    service::vault_open(
        env,
        &json!({"name": SHARED_VAULT, "type": SHARED, "description": t.t("starter.shared_description", &none)}),
        &ctx,
    )?;
    let name = t.t("starter.vault", &none);
    service::vault_open(
        env,
        &json!({"name": name, "type": STARTER_TYPE, "description": t.t("starter.vault_description", &none)}),
        &ctx,
    )?;
    let dir = vault::resolve_vault(vaults_root, &name)?.dir;
    let note = t.t("starter.note", &none);
    let welcome = dir.join(NOTES_FOLDER).join(format!("{note}.md"));
    atomic_write(&welcome, &t.t("starter.note_body", &none))?;
    let file = board::board_file(&dir, None);
    if !file.exists() {
        atomic_write(&file, &board::initial_board(&name, &clock.now.date()))?;
    }
    let place = BoardPlace {
        vaults_root,
        data_root,
        now: clock.now,
    };
    for key in TASK_KEYS {
        let text = t.t(key, &json!({"note": note}));
        let task = NewTask {
            text: &text,
            tags: &[],
            size: None,
            due: None,
            indent: 0,
        };
        board::write_add(&place, &file, &task, None)?;
    }
    atomic_write(&marker, &json!({"created": clock.now.stamp()}).to_string())?;
    Ok(Some(welcome))
}
