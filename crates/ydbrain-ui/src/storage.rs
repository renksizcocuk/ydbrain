//! Settings kept between runs in the window's local storage. Each setting has its key and the key the earlier
//! window used: a value is read from the current key, else from the earlier one, and always written to the current
//! key (the earlier one is then removed).

use serde_json::Value as Json;

/// A stored setting: its key and the key it had before.
#[derive(Debug, Clone, Copy)]
pub struct Key {
    name: &'static str,
    earlier: &'static str,
}

/// The theme (`"dark"` or `"light"`).
pub const THEME: Key = Key {
    name: "ydbrain.theme",
    earlier: "yb-tema",
};
/// The panel layout.
pub const LAYOUT: Key = Key {
    name: "ydbrain.layout",
    earlier: "yb-yerlesim",
};
/// The open tabs, view mode and open folders.
pub const SESSION: Key = Key {
    name: "ydbrain.session",
    earlier: "yb-oturum",
};
/// The user's key chords.
pub const KEYS: Key = Key {
    name: "ydbrain.keys",
    earlier: "yb-kisayollar",
};
/// The last rename or move, for undo.
pub const LAST_MOVE: Key = Key {
    name: "ydbrain.last-move",
    earlier: "yb-son-tasima",
};
/// The board's display settings.
pub const BOARD: Key = Key {
    name: "ydbrain.board",
    earlier: "ydc-pano2",
};
/// The chosen interface language (plain text, not JSON).
pub const LANGUAGE: Key = Key {
    name: "ydbrain.language",
    earlier: "yb-dil",
};

fn store() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

/// A stored raw text.
pub fn text(key: Key) -> Option<String> {
    let s = store()?;
    s.get_item(key.name)
        .ok()
        .flatten()
        .or_else(|| s.get_item(key.earlier).ok().flatten())
}

/// A stored JSON value (`Null` when missing or unreadable).
pub fn json(key: Key) -> Json {
    text(key)
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Json::Null)
}

/// Stores a raw text; a window without storage keeps nothing.
pub fn set_text(key: Key, value: &str) {
    if let Some(s) = store() {
        let _ = s.set_item(key.name, value);
        let _ = s.remove_item(key.earlier);
    }
}

/// Stores a JSON value.
pub fn set_json(key: Key, value: &Json) {
    set_text(key, &value.to_string());
}
