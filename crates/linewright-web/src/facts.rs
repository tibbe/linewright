//! A page's facts about one thing.

use linewright_core::phrase::Status;

use super::html::Html;

/// A fact: its label, and its value a line at a time. `Words` is what its
/// words are made of, `Html` as the page draws them.
pub(super) struct Fact<Words = Html> {
    pub label: &'static str,
    pub lines: Vec<Vec<Piece<Words>>>,
}

/// A piece of a fact's line.
pub(super) enum Piece<Words = Html> {
    Text(Words),
    /// A status: a dot in its colour, then its icon and words.
    Status {
        status: Status,
        words: Words,
    },
    /// Markup of its own, such as a build of the environment's.
    Markup(Html),
}

impl<Words> Fact<Words> {
    /// The fact with its words drawn by `draw`, piece by piece.
    pub(super) fn map<Drawn>(self, mut draw: impl FnMut(Words) -> Drawn) -> Fact<Drawn> {
        Fact {
            label: self.label,
            lines: self
                .lines
                .into_iter()
                .map(|line| {
                    line.into_iter()
                        .map(|piece| match piece {
                            Piece::Text(words) => Piece::Text(draw(words)),
                            Piece::Status { status, words } => Piece::Status {
                                status,
                                words: draw(words),
                            },
                            Piece::Markup(markup) => Piece::Markup(markup),
                        })
                        .collect()
                })
                .collect(),
        }
    }
}
