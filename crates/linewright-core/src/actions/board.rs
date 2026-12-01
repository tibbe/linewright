//! The action that shows the board, and what it shows: the model that the page
//! renders and the tool returns.

use schemars::JsonSchema;
use serde::Serialize;

use crate::access::{Permit, Read};
use crate::api::Sources;
use crate::board::Column;
use crate::domain::Login;

/// The board as its screen shows it, narrowed to the person chosen, if one
/// is. It has no cards yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct BoardScreen {
    /// The count of cards in Needs a person on the whole board.
    pub needing_a_person: usize,
    /// The person the board is narrowed to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<Login>,
    /// The people to choose from: whoever is chosen, as no card matches
    /// anyone yet.
    pub people: Vec<Login>,
    /// The columns, left to right.
    pub columns: Vec<Column>,
}

impl BoardScreen {
    /// The board, narrowed to `person`, if set.
    pub fn of(person: Option<&Login>) -> BoardScreen {
        BoardScreen {
            needing_a_person: 0,
            person: person.cloned(),
            people: person.into_iter().cloned().collect(),
            columns: Column::ALL.to_vec(),
        }
    }
}

/// The person the Person filter `given` chooses, none where it is empty or
/// blank.
pub fn chosen_person(given: &str) -> Option<Login> {
    let given = given.trim();
    (!given.is_empty()).then(|| Login::new(given))
}

/// The board as its screen shows it now, narrowed to `person`, if set.
pub fn get_board(_: &Permit<Read>, _: &Sources, person: Option<&Login>) -> BoardScreen {
    BoardScreen::of(person)
}
