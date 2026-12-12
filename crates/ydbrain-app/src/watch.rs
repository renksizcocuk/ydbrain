//! Watching the vaults folder: every change on disk (a note saved by another program, a new vault folder, a file an
//! agent wrote) raises a counter that the window reads through the `changes` verb, so it reloads only when something
//! changed. When the folder cannot be watched the window falls back to reloading on a slow timer.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Value as Json, json};

/// The change counter of one watched folder.
#[derive(Debug)]
pub struct Changes {
    count: Arc<AtomicU64>,
    watcher: Option<RecommendedWatcher>,
}

impl Changes {
    /// Starts watching a folder and everything below it.
    pub fn watch(dir: &Path) -> Self {
        let count = Arc::new(AtomicU64::new(0));
        let seen = Arc::clone(&count);
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            if event.is_ok_and(|e| !e.kind.is_access()) {
                seen.fetch_add(1, Ordering::Relaxed);
            }
        })
        .and_then(|mut w| w.watch(dir, RecursiveMode::Recursive).map(|()| w))
        .map_err(|e| eprintln!("YDBrain cannot watch {}: {e}", dir.display()))
        .ok();
        Self { count, watcher }
    }

    /// The `changes` reply: the counter and whether the folder is watched at all.
    pub fn reply(&self) -> Json {
        json!({"count": self.count.load(Ordering::Relaxed), "watching": self.watcher.is_some()})
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn counts_changes_below_the_folder() {
        let dir = std::env::temp_dir().join(format!("ydbrain-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Kasa")).unwrap_or_default();
        let changes = Changes::watch(&dir);
        assert_eq!(changes.reply()["watching"], true);
        std::fs::write(dir.join("Kasa").join("not.md"), "x").unwrap_or_default();
        let start = Instant::now();
        while changes.reply()["count"] == 0 && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_ne!(
            changes.reply()["count"],
            0,
            "a new file below the folder is a change"
        );
        drop(changes);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
