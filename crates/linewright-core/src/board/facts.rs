//! An item's facts as the Item screen shows them: where it stands, what it
//! waits for, the items it relates to and the run that filed it.

use crate::domain::{Number, PullState, Timestamp};
use crate::engine::{Hold, Holder, Next, Why, first_hold};
use crate::runs::{Recorded, RunId};

use super::{
    Board, Card, Column, Held, HeldBackRun, ItemSeen, Known, Work, board_of, card_of, holding_run,
};

/// What the Item screen shows of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemFacts {
    pub status: StatusFact,
    /// Each thing Linewright waits for before it acts on the item next.
    pub waiting_for: Vec<WaitFor>,
    /// The issue that it is a sub-issue of.
    pub parent: Option<Number>,
    pub sub_issues: Option<SubIssues>,
    /// The run that filed it.
    pub filed_by: Option<RunId>,
    /// The open or merged pull requests that close it, in number order.
    pub pull_requests: Vec<Related>,
    /// The issues that it closes, for a pull request, in number order.
    pub closes: Vec<Related>,
}

/// Where an item stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusFact {
    /// An item with a status that heads no lane: its status and its card.
    Card(Placed),
    /// An issue that heads a lane: its status and the card it would have on
    /// its own, if it has a status, whether it lacks the required label, and
    /// when its lane finished, if it did.
    LaneHead {
        own: Option<Placed>,
        no_required_label: bool,
        finished: Option<Timestamp>,
    },
    /// Any other item, without a status.
    LeftAlone { no_required_label: bool },
}

/// An item's status, and the card it has, or would have, in that column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub column: Column,
    pub card: Card,
}

/// An issue's sub-issues, in GitHub's order, with how many are closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubIssues {
    pub closed: usize,
    pub items: Vec<Related>,
}

/// An item that the Item lists among the items it relates to. It has a status
/// exactly when Linewright read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Related {
    /// An item that Linewright read, with where it stands, as its own Item
    /// gives it.
    Read {
        number: Number,
        title: String,
        status: StatusFact,
    },
    /// An item that Linewright has not read.
    Unread(Number),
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
            Related::Read { number, .. } | Related::Unread(number) => *number,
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
/// run record `runs`, with `also_read`, the items it relates to as read with
/// it, in place of what `work` holds of them.
pub fn item_facts(
    work: &Work,
    runs: &[Recorded],
    read: &ItemSeen,
    also_read: &[ItemSeen],
    now: Timestamp,
) -> ItemFacts {
    let number = read.number();
    let mut work = work.clone();
    for item in also_read.iter().chain([read]) {
        work.items.insert(item.number(), item.clone());
    }
    let known = Known::new(&work, runs, now);
    let board = board_of(&known);
    let status = status_fact(&known, &board, read);
    let related = |n: Number| related(&known, &board, n);
    let listed = |numbers: Vec<Number>| numbers.into_iter().map(related).collect();
    let (parent, sub_issues) = match read {
        ItemSeen::Issue(issue) => (
            issue.parent,
            (!issue.sub_issues.is_empty()).then(|| SubIssues {
                closed: issue.sub_issues.iter().filter(|sub| !sub.open).count(),
                items: listed(sub_issue_numbers(read)),
            }),
        ),
        ItemSeen::Pull(_) => (None, None),
    };
    ItemFacts {
        status,
        waiting_for: waiting_for(&known, read),
        parent,
        sub_issues,
        filed_by: known.filed_by(number).map(|run| run.id),
        pull_requests: listed(pull_request_numbers(read)),
        closes: listed(closes_numbers(read)),
    }
}

/// The items that the facts of `item` list, each once: its sub-issues, the
/// open or merged pull requests that close it, and the issues it closes.
pub fn related_numbers(item: &ItemSeen) -> Vec<Number> {
    let mut numbers: Vec<Number> = sub_issue_numbers(item)
        .into_iter()
        .chain(pull_request_numbers(item))
        .chain(closes_numbers(item))
        .collect();
    numbers.sort();
    numbers.dedup();
    numbers
}

/// The sub-issues of `item`, in GitHub's order.
fn sub_issue_numbers(item: &ItemSeen) -> Vec<Number> {
    match item {
        ItemSeen::Issue(issue) => issue.sub_issues.iter().map(|sub| sub.number).collect(),
        ItemSeen::Pull(_) => vec![],
    }
}

/// The open or merged pull requests that close `item`, in number order.
fn pull_request_numbers(item: &ItemSeen) -> Vec<Number> {
    match item {
        ItemSeen::Issue(issue) => by_number(
            issue
                .closed_by
                .iter()
                .filter(|pull| !matches!(pull.state, PullState::Closed { .. }))
                .map(|pull| pull.number),
        ),
        ItemSeen::Pull(_) => vec![],
    }
}

/// The issues that `item` closes, in number order.
fn closes_numbers(item: &ItemSeen) -> Vec<Number> {
    match item {
        ItemSeen::Issue(_) => vec![],
        ItemSeen::Pull(pull) => by_number(pull.closes.iter().copied()),
    }
}

/// `numbers` in number order, each once.
fn by_number(numbers: impl Iterator<Item = Number>) -> Vec<Number> {
    let mut numbers: Vec<Number> = numbers.collect();
    numbers.sort();
    numbers.dedup();
    numbers
}

/// Where `item` stands on `board`, from what Linewright knows of it: by the
/// lane it heads, else its card on the board, else the card it would have
/// alone, else left alone.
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
            own: own().map(|(column, card)| Placed { column, card }),
            no_required_label,
            finished: lane.finished(),
        },
        None => match board
            .card(number)
            .map(|(column, card)| (column, card.clone()))
            .or_else(own)
        {
            Some((column, card)) => StatusFact::Card(Placed { column, card }),
            None => StatusFact::LeftAlone { no_required_label },
        },
    }
}

/// #`number` as a related item: with its title and its status where
/// Linewright read it.
fn related(known: &Known, board: &Board, number: Number) -> Related {
    match known.item(number) {
        Some(item) => Related::Read {
            number,
            title: item.title().to_string(),
            status: status_fact(known, board, item),
        },
        None => Related::Unread(number),
    }
}

/// What Linewright waits for before it acts on `item` next: for each event
/// that waits on it, why, with every hold in force that holds its run where
/// a hold is why; and for each of its runs that was resumed and is held back,
/// every hold in force that keeps it from going on, or a place among the
/// working runs.
fn waiting_for(known: &Known, item: &ItemSeen) -> Vec<WaitFor> {
    let number = item.number();
    let holds_with = |hold: Hold, going_on: bool, next: Next| {
        let mut holds: Vec<Hold> = known
            .work
            .holds
            .iter()
            .copied()
            .filter(|held| first_hold(&[*held], next, going_on).is_some())
            .collect();
        holds.push(hold);
        holds.sort();
        holds.dedup();
        holds.into_iter().map(WaitFor::Hold).collect::<Vec<_>>()
    };
    let mut waits = vec![];
    let mut add = |more: Vec<WaitFor>| {
        for wait in more {
            if !waits.contains(&wait) {
                waits.push(wait);
            }
        }
    };
    for waiting in known.waits_on(&[number]) {
        add(match &waiting.why {
            Why::Held(Holder::Run(run)) | Why::Turn(Holder::Run(run)) => vec![WaitFor::Run(*run)],
            Why::Held(Holder::Started(_)) | Why::Turn(Holder::Started(_)) => {
                holding_run(known, number)
                    .map(WaitFor::Run)
                    .into_iter()
                    .collect()
            }
            Why::Blocked(blockers) => vec![WaitFor::Blocked(blockers.clone())],
            Why::Hold(hold) => holds_with(*hold, false, waiting.next),
            Why::Queued => vec![WaitFor::Queued],
        });
    }
    for run in known.runs_of(number) {
        add(match known.work.held_back.get(&run.id) {
            Some(HeldBackRun {
                held: Held::Paused(hold),
                next,
            }) => holds_with(*hold, true, *next),
            Some(HeldBackRun {
                held: Held::Queued, ..
            }) => vec![WaitFor::Queued],
            None => vec![],
        });
    }
    waits
}
