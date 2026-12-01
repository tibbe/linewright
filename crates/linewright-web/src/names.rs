//! How a page names the items of its phrases: by number, linking to them on
//! GitHub, and in a card's line with a pull request's icon.

use linewright_core::domain::{ItemKind, Number};

use super::html::{self, Html};
use super::item_parts::{CardLineNumber, ItemNumberLink};

/// How a page names the items of its phrases, in the repo `repo`.
#[derive(Clone, Copy)]
pub(crate) enum Naming<'a> {
    /// By number alone, linking to them on GitHub.
    Titled { repo: &'a str },
    /// As a card's line names them: by number alone, a pull request's with
    /// its icon.
    CardLine { repo: &'a str },
}

impl<'a> Naming<'a> {
    /// Item `number`, of `kind`, as [`titled_item`] names it, or in a card's
    /// line with a pull request's icon before it.
    pub(crate) fn item(&self, number: Number, kind: ItemKind) -> Html {
        match *self {
            Naming::Titled { repo } => titled_item(repo, number),
            Naming::CardLine { repo } => html::rendered(&CardLineNumber { number, repo, kind }),
        }
    }

    pub(crate) fn repo(&self) -> &'a str {
        match *self {
            Naming::Titled { repo } | Naming::CardLine { repo } => repo,
        }
    }
}

/// Item `number` of the repo `repo`: its number, linking to it on GitHub.
pub(crate) fn titled_item(repo: &str, number: Number) -> Html {
    html::rendered(&ItemNumberLink::alone(number, repo))
}
