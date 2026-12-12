//! Cross-process write lock per vault: the app and any number of agent servers may write the same vault, so every
//! read-modify-write runs inside `with_lock`. A lock older than `STALE` (a crashed writer) is taken over. The lock
//! file format is a file named after the vault holding the writer's process id.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime};

use crate::error::{Result, VaultError};

const WAIT: Duration = Duration::from_secs(10);
const STALE: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_millis(25);

/// Percent-encoding of a vault name for its lock file (letters, digits and -_.!~*'() stay).
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn age(file: &Path) -> Option<Duration> {
    let modified = fs::metadata(file).ok()?.modified().ok()?;
    SystemTime::now().duration_since(modified).ok()
}

/// Runs `work` while holding the vault's lock file; the lock is always released.
pub fn with_lock<T>(lock_dir: &Path, name: &str, work: impl FnOnce() -> Result<T>) -> Result<T> {
    with_lock_waiting(lock_dir, name, WAIT, work)
}

/// `with_lock` with a chosen longest wait for a busy vault.
fn with_lock_waiting<T>(
    lock_dir: &Path,
    name: &str,
    wait: Duration,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    fs::create_dir_all(lock_dir).map_err(|e| VaultError::io(lock_dir, &e))?;
    let file = lock_dir.join(format!("{}.lock", encode_uri_component(name)));
    let deadline = Instant::now() + wait;
    let mut handle = loop {
        match OpenOptions::new().write(true).create_new(true).open(&file) {
            Ok(handle) => break handle,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if age(&file).is_some_and(|a| a > STALE) {
                    let _ = fs::remove_file(&file);
                    continue;
                }
                if Instant::now() > deadline {
                    return Err(VaultError::new("busy", format!("vault is busy: {name}")));
                }
                sleep(RETRY);
            }
            Err(e) => return Err(VaultError::io(&file, &e)),
        }
    };
    let result = handle
        .write_all(std::process::id().to_string().as_bytes())
        .map_err(|e| VaultError::io(&file, &e))
        .and_then(|()| work());
    drop(handle);
    let _ = fs::remove_file(&file);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_reserved_characters() {
        assert_eq!(
            encode_uri_component("Film Projesi/ç?"),
            "Film%20Projesi%2F%C3%A7%3F"
        );
        assert_eq!(
            encode_uri_component("a-b_c.d!e~f*g'h(i)"),
            "a-b_c.d!e~f*g'h(i)"
        );
    }

    #[test]
    fn releases_the_lock_and_reports_a_busy_vault() {
        let dir = std::env::temp_dir().join(format!("ydbrain-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(with_lock(&dir, "Vault", || Ok(7)).unwrap(), 7);
        assert!(!dir.join("Vault.lock").exists(), "lock released");
        fs::write(dir.join("Busy.lock"), "123").unwrap();
        let start = Instant::now();
        let short = Duration::from_millis(200);
        let err = with_lock_waiting(&dir, "Busy", short, || Ok(())).unwrap_err();
        assert_eq!(err.code, "busy");
        assert!(start.elapsed() >= short);
        let _ = fs::remove_dir_all(&dir);
    }
}
