//! A screen's facts side by side, as a daisyUI `stats`.

use super::html::{self, Html};

/// A fact: its label, its value, [`ABSENT`] where the value is absent, and
/// its description, where the use gives one.
pub(super) struct Stat {
    pub(super) label: &'static str,
    pub(super) value: Html,
    pub(super) description: Option<Html>,
}

/// What a screen shows of a figure that is absent.
pub(super) const ABSENT: &str = "–";

/// [`ABSENT`], as a value.
pub(super) fn absent() -> Html {
    html::escape(ABSENT)
}
