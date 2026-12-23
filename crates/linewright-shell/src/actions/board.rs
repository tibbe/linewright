//! The action that shows the board, and what it shows: the model that the page
//! renders and the tool returns.

use schemars::JsonSchema;
use serde::Serialize;

use crate::access::{Permit, Read};
use crate::api::{self, Sources};
use linewright_core::board::{self, Board, Card, CardStatus, Column, LaneHead, LaneHeading};
use linewright_core::domain::{Login, Number, Timestamp};
use linewright_core::phrase::Phrase;

/// The board as its screen shows it, its lanes narrowed to the person chosen,
/// if one is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct BoardScreen {
    /// The count of cards in Needs a person on the whole board, however it
    /// is narrowed.
    pub needing_a_person: usize,
    /// The person the board is narrowed to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<Login>,
    /// The people to choose from: each person some card on the whole board
    /// matches, and whoever is chosen, by login.
    pub people: Vec<Login>,
    /// The columns, left to right.
    pub columns: Vec<Column>,
    /// The unfinished lanes, latest changed first, then the finished ones,
    /// latest finished first.
    pub lanes: Vec<LaneScreen>,
}

/// A lane: its head, and its cards.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct LaneScreen {
    #[serde(flatten)]
    pub head: LaneHeadScreen,
    /// By column, left to right, and ascending by number in each.
    pub cards: Vec<CardScreen>,
}

/// What a lane's head shows: an issue with its sub-issues closed of total,
/// or the item on its own; and when the lane finished, if it did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct LaneHeadScreen {
    pub number: Number,
    pub title: String,
    /// Whether it is a pull request; an issue with sub-issues never is.
    pub pull_request: bool,
    /// For an issue with sub-issues, how many of them are closed, of all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_issues: Option<SubIssuesClosed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished: Option<Timestamp>,
}

/// How many of an issue's sub-issues are closed, of all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct SubIssuesClosed {
    pub closed: usize,
    pub total: usize,
}

impl LaneHeadScreen {
    pub fn of(heading: &LaneHeading) -> LaneHeadScreen {
        let (number, title, pull_request, sub_issues) = match &heading.head {
            LaneHead::Parent {
                number,
                title,
                sub_issues_closed,
                sub_issues,
                ..
            } => (
                *number,
                title,
                false,
                Some(SubIssuesClosed {
                    closed: *sub_issues_closed,
                    total: *sub_issues,
                }),
            ),
            LaneHead::Item {
                number,
                title,
                pull_request,
            } => (*number, title, *pull_request, None),
        };
        LaneHeadScreen {
            number,
            title: title.clone(),
            pull_request,
            sub_issues,
            finished: heading.finished,
        }
    }
}

/// A card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CardScreen {
    pub number: Number,
    pub title: String,
    pub pull_request: bool,
    /// Its item's status.
    pub column: Column,
    /// The line under its title, `None` for the title alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<Phrase>,
    /// Its card status, that of its line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<CardStatus>,
    /// For a card in Done, whether it shows as done, rather than as
    /// cancelled.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done: Option<bool>,
}

impl CardScreen {
    pub fn of(card: &Card, column: Column) -> CardScreen {
        CardScreen {
            number: card.number,
            title: card.title.clone(),
            pull_request: card.pull_request,
            column,
            line: board::status_detail(card),
            status: card.status(),
            done: card.done(),
        }
    }
}

impl BoardScreen {
    /// `board` as its screen shows it, narrowed to `person`, if set.
    pub fn of(board: &Board, person: Option<&Login>) -> BoardScreen {
        let narrowed = person.map(|person| board.narrowed(person));
        let mut people = board.people();
        if let Some(person) = person
            && !people.contains(person)
        {
            people.push(person.clone());
            people.sort();
        }
        let lanes = narrowed
            .as_ref()
            .unwrap_or(board)
            .lanes
            .iter()
            .map(|lane| LaneScreen {
                head: LaneHeadScreen::of(&lane.heading()),
                cards: Column::ALL
                    .into_iter()
                    .flat_map(|column| {
                        lane.cards(column)
                            .iter()
                            .map(move |card| CardScreen::of(card, column))
                    })
                    .collect(),
            })
            .collect();
        BoardScreen {
            needing_a_person: board.needing_a_person,
            person: person.cloned(),
            people,
            columns: Column::ALL.to_vec(),
            lanes,
        }
    }
}

/// The person the Person filter `given` chooses, none where it is empty or
/// blank.
pub fn chosen_person(given: &str) -> Option<Login> {
    let given = given.trim();
    (!given.is_empty()).then(|| Login::new(given))
}

/// The board as its screen shows it now, narrowed to `person`, if set; an
/// empty one before the first poll.
pub async fn get_board(_: &Permit<Read>, sources: &Sources, person: Option<&Login>) -> BoardScreen {
    BoardScreen::of(&board_now(sources).await, person)
}

/// The board as `serve` last saw it, with the run record as it is now.
async fn board_now(sources: &Sources) -> Board {
    let Some(view) = api::view(sources) else {
        return Board::default();
    };
    let runs = sources.runs.read_or_none().await;
    board::board(&view.work, &runs, sources.clock.now())
}
