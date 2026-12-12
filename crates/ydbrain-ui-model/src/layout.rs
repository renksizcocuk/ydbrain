//! The side panels: open or closed and their widths, kept between runs in the old window's storage format
//! (`{"side": {"w": 260, "open": true}, "props": {...}}`; layouts stored with `acik` for `open` still read).

use serde_json::{Value as Json, json};

/// Width limits of a panel, in pixels.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Default width.
    pub default: i64,
    /// Narrowest width.
    pub min: i64,
    /// Widest width.
    pub max: i64,
}

/// The left panel (files).
pub const SIDE: Limits = Limits {
    default: 260,
    min: 180,
    max: 560,
};
/// The right panel (properties).
pub const PROPS: Limits = Limits {
    default: 250,
    min: 200,
    max: 560,
};

/// One panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Panel {
    /// Width when open.
    pub width: i64,
    /// Whether it is shown.
    pub open: bool,
}

impl Panel {
    /// A width kept within the limits.
    #[must_use]
    pub fn clamp(limits: Limits, width: i64) -> i64 {
        width.clamp(limits.min, limits.max)
    }

    /// The panel read from its stored form (missing or broken values fall back to the defaults).
    #[must_use]
    pub fn read(limits: Limits, stored: &Json) -> Self {
        let width = stored["w"].as_f64().map_or(limits.default, |w| {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a pixel width, rounded and then clamped"
            )]
            let rounded = w.round() as i64;
            rounded
        });
        Self {
            width: Self::clamp(limits, width),
            open: stored.get("open").or_else(|| stored.get("acik")) != Some(&Json::Bool(false)),
        }
    }

    /// The width it takes on screen.
    #[must_use]
    pub fn shown_width(self) -> i64 {
        if self.open { self.width } else { 0 }
    }
}

/// Both panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// The left panel.
    pub side: Panel,
    /// The right panel.
    pub props: Panel,
}

impl Layout {
    /// The layout from its stored JSON (anything unreadable gives the defaults).
    #[must_use]
    pub fn read(stored: &Json) -> Self {
        Self {
            side: Panel::read(SIDE, &stored["side"]),
            props: Panel::read(PROPS, &stored["props"]),
        }
    }

    /// The stored JSON form.
    #[must_use]
    pub fn to_json(self) -> Json {
        json!({"side": {"w": self.side.width, "open": self.side.open}, "props": {"w": self.props.width, "open": self.props.open}})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_clamps_and_writes_the_stored_form() {
        let l = Layout::read(&json!({"side": {"w": 900.4, "acik": false}, "props": "broken"}));
        assert_eq!(
            l.side,
            Panel {
                width: 560,
                open: false
            }
        );
        assert_eq!(
            l.props,
            Panel {
                width: 250,
                open: true
            }
        );
        assert_eq!(l.side.shown_width(), 0);
        assert_eq!(Layout::read(&l.to_json()), l);
        assert_eq!(Layout::read(&Json::Null).side.width, 260);
    }
}
