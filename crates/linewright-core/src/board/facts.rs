//! An item's facts as the Item screen shows them: where it stands, what it
//! waits for, the items it relates to and the run that filed it.

use crate::domain::{Number, PullState, Timestamp};
use crate::engine::{Hold, Holder, Why};
use crate::runs::{Recorded, RunId};

use super::{
    Board, Card, CardStatus, Column, ItemSeen, Known, LaneHeading, Work, board, card_of,
    holding_run, parent_head,
};

/// What the Item screen shows of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemFacts {
    pub status: StatusFact,
    /// Each thing Linewright waits for before it acts on the item next.
    pub waiting_for: Vec<WaitFor>,
    pub parent: Option<Related>,
    pub sub_issues: Option<SubIssues>,
    /// The run that filed it.
    pub filed_by: Option<RunId>,
    /// The open or merged pull requests that close it.
    pub pull_requests: Vec<Related>,
    /// The issues that it closes, for a pull request.
    pub closes: Vec<Related>,
}

/// Where an item stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusFact {
    /// An item with a status that heads no lane: its status and its card.
    Card { column: Column, card: Card },
    /// An issue that heads a lane: its status, if it has one, whether it
    /// lacks the required label, and when its lane finished, if it did.
    LaneHead {
        column: Option<Column>,
        no_required_label: bool,
        finished: Option<Timestamp>,
    },
    /// Any other item, without a status.
    LeftAlone { no_required_label: bool },
}

/// An issue's sub-issues, with how many are closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubIssues {
    pub closed: usize,
    pub items: Vec<Related>,
}

/// An item that a fact lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Related {
    /// An item, with its title where Linewright read it, and its card's
    /// card status where its card shows one.
    Item {
        number: Number,
        title: Option<String>,
        pull_request: bool,
        status: Option<CardStatus>,
    },
    /// An issue that heads a lane.
    LaneHead(LaneHeading),
}

/// A thing an item waits for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaitFor {
    /// The working run that holds it.
    Run(RunId),
    /// The open issues that block it.
    Blocked(Vec<Number>),
    Hold(Hold),
    /// A place among the working runs.
    Queued,
}

impl Related {
    /// The item's number.
    pub fn number(&self) -> Number {
        match self {
            Related::Item { number, .. } => *number,
            Related::LaneHead(heading) => heading.number(),
        }
    }
}

impl ItemFacts {
    /// The facts of an item that Linewright knows nothing more of: one
    /// without a status, related to nothing.
    pub fn alone() -> ItemFacts {
        ItemFacts {
            status: StatusFact::LeftAlone {
                no_required_label: false,
            },
            waiting_for: vec![],
            parent: None,
            sub_issues: None,
            filed_by: None,
            pull_requests: vec![],
            closes: vec![],
        }
    }
}

/// The facts of `read`, the item as just read, at `now`, from `work` and the
/// run record `runs`.
pub fn item_facts(work: &Work, runs: &[Recorded], read: &ItemSeen, now: Timestamp) -> ItemFacts {
    let number = read.number();
    let mut work = work.clone();
    work.items.insert(number, read.clone());
    let board = board(&work, runs, now);
    let known = Known {
        work: &work,
        runs,
        now,
    };
    let status = status_fact(&known, &board, read);
    let related = |n: Number| related(&known, &board, n);
    let (parent, sub_issues, pull_requests, closes) = match read {
        ItemSeen::Issue(issue) => (
            issue.parent.map(related),
            (!issue.sub_issues.is_empty()).then(|| SubIssues {
                closed: issue.sub_issues.iter().filter(|sub| !sub.open).count(),
                items: issue
                    .sub_issues
                    .iter()
                    .map(|sub| related(sub.number))
                    .collect(),
            }),
            issue
                .closed_by
                .iter()
                .filter(|pull| !matches!(pull.state, PullState::Closed { .. }))
                .map(|pull| related(pull.number))
                .collect(),
            vec![],
        ),
        ItemSeen::Pull(pull) => (
            None,
            None,
            vec![],
            pull.closes.iter().map(|n| related(*n)).collect(),
        ),
    };
    ItemFacts {
        status,
        waiting_for: waiting_for(&known, read),
        parent,
        sub_issues,
        filed_by: known.filed_by(number).map(|run| run.id),
        pull_requests,
        closes,
    }
}

/// Where `item` stands on `board`, from what Linewright knows of it.
fn status_fact(known: &Known, board: &Board, item: &ItemSeen) -> StatusFact {
    let number = item.number();
    let no_required_label = known
        .work
        .require_label
        .as_deref()
        .is_some_and(|name| !item.has_label(name));
    let own = || card_of(known, number, &[]);
    match board.lane_headed_by(number) {
        Some(lane) => StatusFact::LaneHead {
            column: own().map(|(column, _)| column),
            no_required_label,
            finished: lane.finished(),
        },
        None => match board
            .card(number)
            .map(|(column, card)| (column, card.clone()))
            .or_else(own)
        {
            Some((column, card)) => StatusFact::Card { column, card },
            None => StatusFact::LeftAlone { no_required_label },
        },
    }
}

/// #`number` as a fact lists it: where its status is that it heads a lane,
/// the head of that lane, and otherwise its card's card status, if its status
/// has a card.
fn related(known: &Known, board: &Board, number: Number) -> Related {
    let item = known.item(number);
    let status = item.map(|read| status_fact(known, board, read));
    if let (Some(ItemSeen::Issue(issue)), Some(StatusFact::LaneHead { finished, .. })) =
        (item, &status)
    {
        return Related::LaneHead(LaneHeading {
            head: parent_head(issue),
            finished: *finished,
        });
    }
    Related::Item {
        number,
        title: item.map(|item| item.title().to_string()),
        pull_request: item.is_some_and(ItemSeen::is_pull),
        status: match status {
            Some(StatusFact::Card { card, .. }) => card.status(),
            Some(StatusFact::LaneHead { .. } | StatusFact::LeftAlone { .. }) | None => None,
        },
    }
}

/// What Linewright waits for before it acts on `item` next: for each event
/// that waits on it, why, with every hold in force where a hold is why.
fn waiting_for(known: &Known, item: &ItemSeen) -> Vec<WaitFor> {
    let number = item.number();
    let mut waits = vec![];
    for waiting in known.waits_on(&[number]) {
        let more = match &waiting.why {
            Why::Held(Holder::Run(run)) | Why::Turn(Holder::Run(run)) => vec![WaitFor::Run(*run)],
            Why::Held(Holder::Started(_)) | Why::Turn(Holder::Started(_)) => {
                holding_run(known, number)
                    .map(WaitFor::Run)
                    .into_iter()
                    .collect()
            }
            Why::Blocked(blockers) => vec![WaitFor::Blocked(blockers.clone())],
            Why::Hold(hold) => {
                let mut holds = known.work.holds.clone();
                holds.push(*hold);
                holds.sort();
                holds.dedup();
                holds.into_iter().map(WaitFor::Hold).collect()
            }
            Why::Queued => vec![WaitFor::Queued],
        };
        for wait in more {
            if !waits.contains(&wait) {
                waits.push(wait);
            }
        }
    }
    waits
}
