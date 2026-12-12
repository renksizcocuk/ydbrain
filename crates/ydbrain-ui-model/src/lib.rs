//! The window's logic that needs no DOM, so it is tested with `cargo test`: the shapes of the engine replies the
//! window reads, the quick switcher's ranking, the tab list and path helpers.

pub mod board;
pub mod commands;
pub mod graph;
pub mod layout;
pub mod paths;
pub mod switcher;
pub mod tabs;
pub mod types;
