//! Session-start hook (also after compaction): reads the hook input from stdin, finds the vault bound to the working
//! folder and returns its status as additional context, so the agent starts with the settled decisions in view.
//! Read-only: it never writes and never opens a session (the agent still calls start for its token).

use std::io::Read;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value as Json, json};
use ydbrain_core::error::Result;
use ydbrain_core::service::{self, View};
use ydbrain_core::vault;

use ydbrain_host::{self as place, Place};

/// How long to wait for the hook input before using the current folder.
const MAX_WAIT: Duration = Duration::from_secs(2);

/// Context text for a working folder.
fn context_for(place: &Place, cwd: &str) -> Result<String> {
    let found = if cwd.is_empty() {
        None
    } else {
        vault::vault_for_folder(&place.vaults, cwd)
    };
    if let Some(info) = found {
        let picked = vault::resolve_scope(&info, None, Some(cwd))?;
        let view = View {
            scope: Some(&picked.scope),
            scope_reason: Some(&picked.reason),
            budget: None,
        };
        let st = service::state(&info, &place.vaults, place::now(), &view)?;
        return Ok(format!(
            "YDBrain: this folder belongs to vault \"{}\" ({}), scope \"{}\". Call the ydbrain start tool with vault \"{}\" and cwd before any work (writes need its token) and check subjects before redoing anything.\n\n{}",
            info.name,
            info.vault_type(),
            picked.scope,
            info.name,
            st.status.text
        ));
    }
    let names: Vec<String> = vault::list_vaults(&place.vaults)
        .into_iter()
        .map(|v| v.name)
        .collect();
    let listed = if names.is_empty() {
        "none".to_string()
    } else {
        names.join(", ")
    };
    let shown = if cwd.is_empty() { "unknown" } else { cwd };
    Ok(format!(
        "YDBrain: no vault is bound to this folder ({shown}). Vaults: {listed}. Use the ydbrain tools: vault_list, then start {{vault}}; vault_open {{name, folder}} binds or creates one."
    ))
}

/// The working folder from the hook input (JSON with `cwd`), else the current folder.
pub fn working_folder() -> String {
    let current = std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = String::new();
        let _ = std::io::stdin().read_to_string(&mut input);
        let _ = send.send(input);
    });
    let Ok(input) = receive.recv_timeout(MAX_WAIT) else {
        return current;
    };
    let parsed: Json =
        serde_json::from_str(if input.is_empty() { "{}" } else { &input }).unwrap_or(Json::Null);
    parsed
        .get("cwd")
        .and_then(Json::as_str)
        .filter(|c| !c.is_empty())
        .map_or(current, str::to_string)
}

/// The hook's output for this run.
pub fn output(place: &Place) -> String {
    let cwd = working_folder();
    let text = context_for(place, &cwd)
        .unwrap_or_else(|e| format!("YDBrain: status unavailable ({}).", e.message));
    json!({"hookSpecificOutput": {"hookEventName": "SessionStart", "additionalContext": text}})
        .to_string()
}
