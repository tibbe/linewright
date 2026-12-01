//! How a page names the items of its phrases: by number, linking to them on
//! GitHub, as Linewright holds no item's title between reads.

use linewright_core::domain::{ItemKind, Number};

use super::html::{self, Html};
use super::item_parts::ItemNumberLink;

/// How a page names the items of its phrases, in the repo `repo`.
#[derive(Clone, Copy)]
pub(crate) enum Naming<'a> {
    /// By number alone, linking to them on GitHub.
    Titled { repo: &'a str },
}

impl<'a> Naming<'a> {
    /// Item `number`, as [`titled_item`] names it, from `Titled`'s repo.
    pub(crate) fn item(&self, number: Number, _kind: ItemKind) -> Html {
        match *self {
            Naming::Titled { repo } => titled_item(repo, number),
        }
    }

    pub(crate) fn repo(&self) -> &'a str {
        match *self {
            Naming::Titled { repo } => repo,
        }
    }
}

/// Item `number` of the repo `repo`: its number, linking to it on GitHub.
pub(crate) fn titled_item(repo: &str, number: Number) -> Html {
    html::rendered(&ItemNumberLink::alone(number, repo))
}
