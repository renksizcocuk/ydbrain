//! The window's commands: one table that the command palette, the keyboard and the settings page all use. Each
//! command has an id (also its language pack key `cmd.<id>`), an optional default key chord, and the user may assign
//! their own chord. User chords are kept as `{id: chord}` (the old window's format); an empty map means defaults.

use serde_json::{Map, Value as Json};

/// A command of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    /// Open the command palette.
    Palette,
    /// Show the key bindings in the settings.
    Shortcuts,
    /// Open or close the files panel.
    ToggleSide,
    /// Open or close the properties panel.
    ToggleProps,
    /// Create a note.
    NewNote,
    /// Create a vault.
    NewVault,
    /// Open a note in the side pane.
    OpenSide,
    /// Close the side pane.
    CloseSide,
    /// Show the active note's neighbourhood graph.
    LocalGraph,
    /// Create a folder.
    NewFolder,
    /// Undo the last rename or move.
    UndoMove,
    /// Open the brain view.
    ViewBrain,
    /// Open the board.
    ViewBoard,
    /// Open the vaults graph.
    ViewGraph,
    /// Open the settings.
    ViewSettings,
    /// Pick a note by name.
    QuickSwitch,
    /// Search all vaults.
    SearchAll,
    /// Open the brain view (old shortcut).
    VaultsTreeGraph,
    /// Save the active note now.
    Save,
    /// Cycle edit, split and view.
    CycleMode,
    /// Go to the next tab.
    NextTab,
    /// Close the active tab.
    CloseTab,
    /// Text only.
    ModeEdit,
    /// Text and preview.
    ModeSplit,
    /// Preview only.
    ModeView,
    /// Dark or light.
    ToggleTheme,
    /// Read the vaults again.
    Rescan,
    /// Open the vaults folder in the file manager.
    OpenVaultsFolder,
}

/// Every command, in palette order.
pub const ALL: [Command; 28] = [
    Command::Palette,
    Command::Shortcuts,
    Command::ToggleSide,
    Command::ToggleProps,
    Command::NewNote,
    Command::NewVault,
    Command::OpenSide,
    Command::CloseSide,
    Command::LocalGraph,
    Command::NewFolder,
    Command::UndoMove,
    Command::ViewBrain,
    Command::ViewBoard,
    Command::ViewGraph,
    Command::ViewSettings,
    Command::QuickSwitch,
    Command::SearchAll,
    Command::VaultsTreeGraph,
    Command::Save,
    Command::CycleMode,
    Command::NextTab,
    Command::CloseTab,
    Command::ModeEdit,
    Command::ModeSplit,
    Command::ModeView,
    Command::ToggleTheme,
    Command::Rescan,
    Command::OpenVaultsFolder,
];

impl Command {
    /// The stored id and language pack key suffix.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Palette => "palette",
            Self::Shortcuts => "shortcuts",
            Self::ToggleSide => "toggle_side",
            Self::ToggleProps => "toggle_props",
            Self::NewNote => "new_note",
            Self::NewVault => "new_vault",
            Self::OpenSide => "open_side",
            Self::CloseSide => "close_side",
            Self::LocalGraph => "local_graph",
            Self::NewFolder => "new_folder",
            Self::UndoMove => "undo_move",
            Self::ViewBrain => "view_brain",
            Self::ViewBoard => "view_board",
            Self::ViewGraph => "view_graph",
            Self::ViewSettings => "view_settings",
            Self::QuickSwitch => "quick_switch",
            Self::SearchAll => "search_all",
            Self::VaultsTreeGraph => "vaults_tree_graph",
            Self::Save => "save",
            Self::CycleMode => "cycle_mode",
            Self::NextTab => "next_tab",
            Self::CloseTab => "close_tab",
            Self::ModeEdit => "mode_edit",
            Self::ModeSplit => "mode_split",
            Self::ModeView => "mode_view",
            Self::ToggleTheme => "toggle_theme",
            Self::Rescan => "rescan",
            Self::OpenVaultsFolder => "open_vaults_folder",
        }
    }

    /// The built-in chord, if any.
    #[must_use]
    pub fn default_chord(self) -> Option<&'static str> {
        Some(match self {
            Self::Palette => "Ctrl+P",
            Self::ToggleSide => "Ctrl+B",
            Self::ToggleProps => "Ctrl+Alt+B",
            Self::NewNote => "Ctrl+N",
            Self::QuickSwitch => "Ctrl+O",
            Self::SearchAll => "Ctrl+Shift+F",
            Self::VaultsTreeGraph => "Ctrl+Shift+E",
            Self::Save => "Ctrl+S",
            Self::CycleMode => "Ctrl+E",
            Self::NextTab => "Ctrl+Tab",
            Self::CloseTab => "Ctrl+W",
            _ => return None,
        })
    }

    /// The command with a stored id.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        ALL.into_iter().find(|c| c.id() == id)
    }
}

/// Modifier keys held during a key press.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers(u8);

impl Modifiers {
    /// Ctrl (or Command).
    pub const CTRL: Self = Self(1);
    /// Alt.
    pub const ALT: Self = Self(2);
    /// Shift.
    pub const SHIFT: Self = Self(4);

    /// These modifiers plus `other`.
    #[must_use]
    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn has(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
}

/// The chord of a key press, as the old window wrote it (`Ctrl+Alt+Y`, `F5`); `None` for a lone modifier key.
#[must_use]
pub fn chord(key: &str, held: Modifiers) -> Option<String> {
    let (ctrl, alt, shift) = (
        held.has(Modifiers::CTRL),
        held.has(Modifiers::ALT),
        held.has(Modifiers::SHIFT),
    );
    if key.is_empty() || matches!(key, "Control" | "Shift" | "Alt" | "Meta") {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if ctrl {
        parts.push("Ctrl".into());
    }
    if alt {
        parts.push("Alt".into());
    }
    if shift {
        parts.push("Shift".into());
    }
    parts.push(if key.chars().count() == 1 {
        key.to_uppercase()
    } else {
        key.to_string()
    });
    Some(parts.join("+"))
}

/// Why a chord cannot be assigned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Without Ctrl or Alt (or an F key) it would break typing.
    NeedsModifier,
    /// Another command already has it.
    Taken(Command),
}

/// The user's chords over the defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keymap {
    user: Map<String, Json>,
}

fn is_function_key(chord: &str) -> bool {
    chord
        .strip_prefix('F')
        .is_some_and(|n| (1..=2).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

impl Keymap {
    /// The keymap from its stored form (anything else means defaults only).
    #[must_use]
    pub fn read(stored: &Json) -> Self {
        Self {
            user: stored.as_object().cloned().unwrap_or_default(),
        }
    }

    /// The stored form.
    #[must_use]
    pub fn to_json(&self) -> Json {
        Json::Object(self.user.clone())
    }

    /// The chord the user assigned to a command, if any.
    #[must_use]
    pub fn user_chord(&self, command: Command) -> Option<&str> {
        self.user
            .get(command.id())
            .and_then(Json::as_str)
            .filter(|c| !c.is_empty())
    }

    /// The chord that runs a command: the user's, else the default.
    #[must_use]
    pub fn chord_of(&self, command: Command) -> Option<&str> {
        self.user_chord(command).or_else(|| command.default_chord())
    }

    /// The command a chord runs. A user chord wins; a default chord counts only for commands without a user chord.
    #[must_use]
    pub fn command_for(&self, pressed: &str) -> Option<Command> {
        ALL.into_iter()
            .find(|c| self.user_chord(*c) == Some(pressed))
            .or_else(|| {
                ALL.into_iter()
                    .find(|c| self.user_chord(*c).is_none() && c.default_chord() == Some(pressed))
            })
    }

    /// Assigns a chord to a command; an empty chord clears the user's chord.
    ///
    /// # Errors
    /// [`Refusal`] when the chord would break typing or belongs to another command.
    pub fn assign(&mut self, command: Command, chord: &str) -> Result<(), Refusal> {
        if chord.is_empty() {
            self.user.remove(command.id());
            return Ok(());
        }
        let has_modifier =
            chord.starts_with("Ctrl+") || chord.starts_with("Alt+") || chord.contains("+Alt+");
        if !has_modifier && !is_function_key(chord) {
            return Err(Refusal::NeedsModifier);
        }
        if let Some(other) = ALL
            .into_iter()
            .find(|c| *c != command && self.chord_of(*c) == Some(chord))
        {
            return Err(Refusal::Taken(other));
        }
        self.user
            .insert(command.id().to_string(), Json::String(chord.to_string()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn ids_are_unique_and_round_trip() {
        for c in ALL {
            assert_eq!(Command::from_id(c.id()), Some(c));
        }
    }

    #[test]
    fn writes_chords_like_the_old_window() {
        let ctrl = Modifiers::default().with(Modifiers::CTRL);
        assert_eq!(
            chord("y", ctrl.with(Modifiers::ALT)).as_deref(),
            Some("Ctrl+Alt+Y")
        );
        assert_eq!(
            chord("Tab", ctrl.with(Modifiers::SHIFT)).as_deref(),
            Some("Ctrl+Shift+Tab")
        );
        assert_eq!(chord("Control", ctrl), None);
    }

    #[test]
    fn assigns_checks_and_resolves_chords() {
        let mut k = Keymap::read(&json!({"toggle_theme": "Ctrl+Alt+Y"}));
        assert_eq!(k.command_for("Ctrl+Alt+Y"), Some(Command::ToggleTheme));
        assert_eq!(k.command_for("Ctrl+O"), Some(Command::QuickSwitch));
        assert_eq!(k.assign(Command::Rescan, "K"), Err(Refusal::NeedsModifier));
        assert_eq!(
            k.assign(Command::Rescan, "Ctrl+S"),
            Err(Refusal::Taken(Command::Save))
        );
        assert_eq!(k.assign(Command::Rescan, "F5"), Ok(()));
        assert_eq!(k.assign(Command::QuickSwitch, "Ctrl+Shift+O"), Ok(()));
        assert_eq!(
            k.command_for("Ctrl+O"),
            None,
            "a default chord is free once its command has a user chord"
        );
        assert_eq!(k.assign(Command::ToggleTheme, ""), Ok(()));
        assert_eq!(k.command_for("Ctrl+Alt+Y"), None);
        assert_eq!(Keymap::read(&k.to_json()), k);
    }
}
