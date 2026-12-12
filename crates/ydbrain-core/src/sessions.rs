//! Sessions: `start` hands out a token bound to the vault's settled-state revision. Every write must carry it; when
//! decisions changed since the token was issued, the write is refused with the changes and a fresh token, so nobody
//! writes on top of decisions they have not seen.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value as Json, json};

use crate::clock::{self, SECONDS_PER_DAY};
use crate::error::{Result, VaultError};
use crate::health::json_truthy;
use crate::query::Snapshot;
use crate::records::atomic_write;
use crate::service::Clock;
use crate::text_rules;

/// Sessions older than this are removed.
const SESSION_MAX_AGE_DAYS: i64 = 7;
/// Hex digits of a token.
const TOKEN_DIGITS: usize = 16;
/// Session folder under the data root.
const SESSIONS_FOLDER: &str = "sessions";

fn dir(data_root: &Path) -> PathBuf {
    data_root.join(SESSIONS_FOLDER)
}

fn file(data_root: &Path, token: &str) -> PathBuf {
    dir(data_root).join(format!("{token}.json"))
}

fn is_token(token: &str) -> bool {
    token.len() == TOKEN_DIGITS
        && token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Decision states as id -> "status/verdict/confirmed" for change reports.
fn state_of(snap: &Snapshot) -> Map<String, Json> {
    snap.decisions
        .iter()
        .map(|d| {
            let verdict = d
                .get("verdict")
                .filter(|v| json_truthy(v))
                .map_or_else(|| "-".into(), text_rules::json_string);
            let confirmed = if d.get("confirmed") == Some(&Json::Bool(false)) {
                "waiting"
            } else {
                "confirmed"
            };
            let status = d
                .get("status")
                .map_or_else(|| "undefined".into(), text_rules::json_string);
            (
                d.id().to_string(),
                json!(format!("{status}/{verdict}/{confirmed}")),
            )
        })
        .collect()
}

/// A new random token (process-seeded hashing of the time and a counter; tokens only need to be unguessable locally).
fn new_token() -> String {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    format!("{:016x}", hasher.finish())
}

/// UTC time of a local clock reading.
fn utc_of(c: Clock) -> SystemTime {
    let seconds = c.now.wall_seconds() - i64::from(c.utc_offset_minutes) * 60;
    u64::try_from(seconds).map_or(UNIX_EPOCH, |s| UNIX_EPOCH + Duration::from_secs(s))
}

/// Removes sessions older than the maximum age.
fn prune(data_root: &Path, c: Clock) {
    let Ok(entries) = fs::read_dir(dir(data_root)) else {
        return;
    };
    let max_age = Duration::from_secs(
        u64::try_from(SESSION_MAX_AGE_DAYS * SECONDS_PER_DAY).unwrap_or(u64::MAX),
    );
    let now = utc_of(c);
    for e in entries.filter_map(std::result::Result::ok) {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > max_age);
        if old {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// Issues a token for an actor on a vault and removes old sessions.
pub fn open(
    data_root: &Path,
    vault: &str,
    actor: &str,
    revision: &str,
    snap: &Snapshot,
    scope: Option<&str>,
    c: Clock,
) -> Result<String> {
    prune(data_root, c);
    let token = new_token();
    let session = json!({
        "vault": vault, "actor": actor, "scope": scope, "revision": revision, "decisions": state_of(snap),
        "started_at": clock::iso_utc(utc_of(c)),
    });
    atomic_write(&file(data_root, &token), &session.to_string())?;
    Ok(token)
}

fn read(data_root: &Path, token: &str) -> Option<Map<String, Json>> {
    let text = fs::read_to_string(file(data_root, token)).ok()?;
    match serde_json::from_str(&text).ok()? {
        Json::Object(m) => Some(m),
        _ => None,
    }
}

/// A session as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    /// The scope it writes to, when not the default.
    pub scope: Option<String>,
}

/// Checks a token before a write: `no_session` without a valid token, `wrong_vault` for another vault's token and
/// `decisions_changed` (with the changes and a fresh token) when the settled state moved on since it was issued.
pub fn verify(
    data_root: &Path,
    token: Option<&str>,
    vault: &str,
    actor: &str,
    revision: &str,
    snap: &Snapshot,
    c: Clock,
) -> Result<Session> {
    let hint = format!("start {{vault: \"{vault}\"}}");
    let token = token.filter(|t| is_token(t)).ok_or_else(|| {
        VaultError::with_hint(
            "no_session",
            "call start first: writes need the session token it returns",
            hint.clone(),
        )
    })?;
    let s = read(data_root, token).ok_or_else(|| {
        VaultError::with_hint(
            "no_session",
            "session expired or unknown; call start again",
            hint.clone(),
        )
    })?;
    let owner = s
        .get("vault")
        .map(text_rules::json_string)
        .unwrap_or_default();
    if owner != vault {
        return Err(VaultError::with_hint(
            "wrong_vault",
            format!("this session belongs to vault \"{owner}\""),
            hint,
        ));
    }
    let scope = s.get("scope").and_then(Json::as_str).map(str::to_string);
    if s.get("revision").and_then(Json::as_str) != Some(revision) {
        let now = state_of(snap);
        let was = s
            .get("decisions")
            .and_then(Json::as_object)
            .cloned()
            .unwrap_or_default();
        let mut ids: Vec<&String> = now.keys().collect();
        ids.extend(was.keys().filter(|k| !now.contains_key(*k)));
        let text = |m: &Map<String, Json>, id: &str| {
            m.get(id)
                .filter(|v| json_truthy(v))
                .map_or_else(|| "none".into(), text_rules::json_string)
        };
        let changed: Vec<String> = ids
            .into_iter()
            .filter(|id| now.get(*id) != was.get(*id))
            .map(|id| format!("{id} {} -> {}", text(&was, id), text(&now, id)))
            .collect();
        let fresh = open(data_root, vault, actor, revision, snap, scope.as_deref(), c)?;
        let message = format!(
            "decisions changed since your session started: {}. Read them, then retry with the new token.",
            changed.join("; ")
        );
        return Err(
            VaultError::with_hint("decisions_changed", message, format!("token: {fresh}"))
                .with_token(fresh),
        );
    }
    Ok(Session { scope })
}

fn update(
    data_root: &Path,
    token: &str,
    change: impl FnOnce(&mut Map<String, Json>),
) -> Result<()> {
    let Some(mut s) = read(data_root, token) else {
        return Ok(());
    };
    change(&mut s);
    atomic_write(&file(data_root, token), &Json::Object(s).to_string())
}

/// Moves a session to the new revision after its own write, so the writer is not refused for its own change.
pub fn advance(
    data_root: &Path,
    token: Option<&str>,
    revision: &str,
    snap: &Snapshot,
) -> Result<()> {
    let Some(token) = token.filter(|t| is_token(t)) else {
        return Ok(());
    };
    update(data_root, token, |s| {
        s.insert("revision".into(), json!(revision));
        s.insert("decisions".into(), Json::Object(state_of(snap)));
    })
}

fn written_count(s: &Map<String, Json>) -> f64 {
    s.get("cards_written").and_then(Json::as_f64).unwrap_or(0.0)
}

/// New lessons written in a session so far (for the per-session limit).
pub fn lessons_written(data_root: &Path, token: Option<&str>) -> f64 {
    token
        .filter(|t| is_token(t))
        .and_then(|t| read(data_root, t))
        .map_or(0.0, |s| written_count(&s))
}

/// Counts new lessons written in a session.
pub fn add_lessons_written(data_root: &Path, token: Option<&str>, n: usize) -> Result<()> {
    let Some(token) = token.filter(|t| is_token(t)) else {
        return Ok(());
    };
    #[expect(clippy::cast_precision_loss, reason = "lesson counts are small")]
    let added = n as f64;
    update(data_root, token, |s| {
        let total = written_count(s) + added;
        s.insert(
            "cards_written".into(),
            crate::vault::value_json(&crate::frontmatter::Value::Number(total)),
        );
    })
}

#[cfg(test)]
mod tests {
    use super::{add_lessons_written, advance, lessons_written, open, verify};
    use crate::clock::LocalTime;
    use crate::query::Snapshot;
    use crate::service::Clock;

    fn empty() -> Snapshot {
        Snapshot::default()
    }

    #[test]
    fn tokens_follow_the_revision() {
        let root =
            std::env::temp_dir().join(format!("ydbrain-rust-sessions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let c = Clock {
            now: LocalTime::new(2026, 12, 11, 12, 0, 0),
            utc_offset_minutes: 180,
        };
        let snap = empty();
        let token = open(&root, "Film", "agent", "rev1", &snap, Some("video"), c).expect("open");
        assert_eq!(token.len(), 16);
        let s = verify(&root, Some(&token), "Film", "agent", "rev1", &snap, c).expect("verify");
        assert_eq!(s.scope.as_deref(), Some("video"));
        assert_eq!(
            verify(&root, None, "Film", "agent", "rev1", &snap, c).map_err(|e| e.code),
            Err("no_session")
        );
        assert_eq!(
            verify(&root, Some(&token), "Other", "agent", "rev1", &snap, c).map_err(|e| e.code),
            Err("wrong_vault")
        );
        let changed =
            verify(&root, Some(&token), "Film", "agent", "rev2", &snap, c).expect_err("changed");
        assert_eq!(changed.code, "decisions_changed");
        assert!(changed.token.is_some_and(|t| t != token));
        advance(&root, Some(&token), "rev2", &snap).expect("advance");
        assert!(verify(&root, Some(&token), "Film", "agent", "rev2", &snap, c).is_ok());
        add_lessons_written(&root, Some(&token), 2).expect("count");
        assert!((lessons_written(&root, Some(&token)) - 2.0).abs() < f64::EPSILON);
        let _ = std::fs::remove_dir_all(&root);
    }
}
