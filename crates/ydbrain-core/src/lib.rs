//! YDBrain vault engine.
//!
//! Plain Markdown vaults for a human owner and AI coding agents: decisions, facts, lessons, handoffs, logs and task
//! boards, read and written through one engine that both the app and the MCP server call. This crate is synchronous
//! and has no UI or async runtime; the shells wrap it.

pub mod backup;
pub mod board;
pub mod board_line;
pub mod clock;
pub mod connect;
pub mod error;
pub mod files;
pub mod frontmatter;
pub mod guide;
pub mod health;
pub mod lessons;
pub mod lock;
pub mod markdown;
pub mod moves;
pub mod note_index;
pub mod notes;
pub mod paths;
pub mod practices;
pub mod preview;
pub mod query;
pub mod ranking;
pub mod records;
pub mod relocate;
pub mod schema;
pub mod scope;
pub mod service;
pub mod sessions;
pub mod shared;
pub mod snapshot_cache;
pub mod starter;
pub mod status;
pub mod subjects;
mod text_rules;
pub mod update;
pub mod vault;
pub mod verbs;

/// Version of this engine, shown by the shells.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_is_set() {
        assert!(!VERSION.is_empty());
    }
}
