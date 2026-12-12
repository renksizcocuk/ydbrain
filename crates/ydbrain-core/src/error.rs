//! The engine's error: a machine code, a plain message and an optional hint about what to do instead. The codes are
//! part of the agent protocol (the MCP server returns them).

use std::fmt;

/// An error from the vault engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultError {
    /// Machine code, e.g. `bad_transition`.
    pub code: &'static str,
    /// Plain message for people and agents.
    pub message: String,
    /// What to do instead, when there is something to say.
    pub hint: Option<String>,
    /// A fresh session token, when the error hands one out (decisions changed meanwhile).
    pub token: Option<String>,
    /// Values for the placeholders of a translated message (the code is then a language pack key).
    pub params: Option<Box<serde_json::Value>>,
}

impl VaultError {
    /// An error without a hint.
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            token: None,
            params: None,
        }
    }

    /// An error with a hint.
    pub fn with_hint(
        code: &'static str,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            hint: Some(hint.into()),
            token: None,
            params: None,
        }
    }

    /// The same error carrying a fresh session token.
    #[must_use]
    pub fn with_token(mut self, token: String) -> Self {
        self.token = Some(token);
        self
    }

    /// An error whose code is a language pack key, with its English message and the values for its placeholders.
    /// The same error with values for the placeholders of its language pack text (`error.<code>`).
    #[must_use]
    pub fn with_params(mut self, params: serde_json::Value) -> Self {
        self.params = Some(Box::new(params));
        self
    }

    /// An error whose code is a language pack key and whose `params` fill its placeholders.
    pub fn translated(
        code: &'static str,
        message: impl Into<String>,
        params: serde_json::Value,
    ) -> Self {
        Self {
            params: Some(Box::new(params)),
            ..Self::new(code, message)
        }
    }

    /// A file system failure, reported with the path it concerns.
    pub fn io(path: &std::path::Path, err: &std::io::Error) -> Self {
        Self::new("io", format!("{}: {err}", path.display()))
    }
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for VaultError {}

/// Result type of the engine.
pub type Result<T> = std::result::Result<T, VaultError>;
