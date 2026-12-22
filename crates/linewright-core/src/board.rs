//! The board: the items of Linewright's work as cards, in the columns of
//! their statuses and in a lane per piece of work, from the run record, the
//! events that wait and what Linewright last read of each item.

mod facts;
mod seen;
mod words;

pub use facts::{
    ItemFacts, Placed, Related, StatusFact, SubIssues, WaitFor, item_facts, related_numbers,
};
pub use seen::{ClosingSeen, IssueClosed, IssueSeen, ItemSeen, PullSeen, SubIssueSeen};
pub use words::{ends, status_description, status_detail, waiting_for_line};

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use chrono::TimeDelta;
use schemars::JsonSchema;
use serde::Serialize;

use crate::domain::{
    CheckState, IssueCloseReason, Login, Mergeability, Number, PullState, ReviewDecision,
    Timestamp, label,
};
use crate::engine::{Hold, Next, Why};
use crate::runs::{Output, Recorded, RunId, StageVisit, State};

/// A status of an item, each a column of the board, in the board's order,
/// left to right.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, serde::Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Column {
    NeedsAPerson,
    Ready,
    Working,
    InReview,
    Done,
}

impl Column {
    pub const ALL: [Column; 5] = [
        Column::NeedsAPerson,
        Column::Ready,
        Column::Working,
        Column::InReview,
        Column::Done,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Column::NeedsAPerson => "Needs a person",
            Column::Ready => "Ready",
            Column::Working => "Working",
            Column::InReview => "In review",
            Column::Done => "Done",
        }
    }
}

/// What `serve` knows of its work beside the run record: what it last read
/// of each item, the events that wait, the holds in force and the resumed
/// runs held back.
#[derive(Clone, Debug, PartialEq)]
pub struct Work {
    /// What Linewright last read of each item of its work, and of the
    /// parent issues and the pull requests that close them.
    pub items: BTreeMap<Number, ItemSeen>,
    /// The events that wait to start a run, in the order in which they
    /// happened.
    pub waiting: Vec<Waiting>,
    /// The holds in force, by rank.
    pub holds: Vec<Hold>,
    /// Each failed run that a person resumed and that waits to go on, with
    /// what holds it back, as the dispatch last decided.
    pub held_back: BTreeMap<RunId, HeldBackRun>,
    pub linewright: Login,
    pub default_branch: String,
    /// The label that `require-label` names.
    pub require_label: Option<String>,
    /// How long a finished lane stays on the board (`done-window`).
    pub done_window: TimeDelta,
}

/// An event that waits to start a run, and why, with what its run would do
/// first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    /// `None` for an event without an item.
    pub item: Option<Number>,
    /// Since when an event for its entry and item has waited.
    pub at: Timestamp,
    pub why: Why,
    pub next: Next,
}

/// What holds back a resumed run, with what it does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldBackRun {
    pub held: Held,
    pub next: Next,
}

/// The board, its lanes in the board's order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Board {
    pub lanes: Vec<Lane>,
    /// The count of cards in Needs a person.
    pub needing_a_person: usize,
}

impl Board {
    /// Each card on it, with its column: lane by lane, and in each, column by
    /// column.
    pub fn cards(&self) -> impl Iterator<Item = (Column, &Card)> {
        self.lanes.iter().flat_map(Lane::all_cards)
    }

    /// The card #`number` has on the board, and its column.
    pub fn card(&self, number: Number) -> Option<(Column, &Card)> {
        self.cards().find(|(_, card)| card.number == number)
    }

    /// It with only the cards that match `person`, and the lanes left with
    /// a card, each lane's head, finished state and place as they are on it,
    /// and the count of cards in Needs a person on the whole board.
    #[must_use]
    pub fn narrowed(&self, person: &Login) -> Board {
        Board {
            lanes: self
                .lanes
                .iter()
                .filter_map(|lane| lane.narrowed(person))
                .collect(),
            needing_a_person: self.needing_a_person,
        }
    }

    /// Each person some card on it matches, by login, each once.
    pub fn people(&self) -> Vec<Login> {
        let people: BTreeSet<Login> = self
            .lanes
            .iter()
            .flat_map(|lane| lane.columns.iter().flatten())
            .flat_map(|card| card.people.iter().cloned())
            .collect();
        people.into_iter().collect()
    }

    /// The lane that the issue #`number` heads, as a parent of sub-issues
    /// with cards.
    pub fn lane_headed_by(&self, number: Number) -> Option<&Lane> {
        self.lanes.iter().find(
            |lane| matches!(lane.head, LaneHead::Parent { number: head, .. } if head == number),
        )
    }
}

/// A lane, its head, its finished state and its place on the board those of
/// the whole lane, however it is narrowed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lane {
    pub head: LaneHead,
    /// By column, each ascending by number.
    columns: [Vec<Card>; Column::ALL.len()],
    finished: Option<Timestamp>,
    place: (bool, Reverse<Timestamp>, Number),
}

impl Lane {
    pub fn cards(&self, column: Column) -> &[Card] {
        &self.columns[column as usize]
    }

    /// Each of its cards, with its column, column by column.
    pub fn all_cards(&self) -> impl Iterator<Item = (Column, &Card)> {
        Column::ALL
            .into_iter()
            .flat_map(move |column| self.cards(column).iter().map(move |card| (column, card)))
    }

    /// When it finished, once its cards are all in Done and its head's issue,
    /// where it heads sub-issues, is closed: the latest of those times.
    pub fn finished(&self) -> Option<Timestamp> {
        self.finished
    }

    pub fn heading(&self) -> LaneHeading {
        LaneHeading {
            head: self.head.clone(),
            finished: self.finished,
        }
    }

    fn narrowed(&self, person: &Login) -> Option<Lane> {
        let columns = self.columns.clone().map(|cards| {
            cards
                .into_iter()
                .filter(|card| card.people.contains(person))
                .collect::<Vec<_>>()
        });
        columns.iter().any(|cards| !cards.is_empty()).then(|| Lane {
            columns,
            ..self.clone()
        })
    }
}

/// What a lane is the work of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaneHead {
    /// An issue with sub-issues that have cards, which are the lane's cards.
    Parent {
        number: Number,
        title: String,
        sub_issues_closed: usize,
        sub_issues: usize,
        /// When the issue closed, if it is closed.
        closed_at: Option<Timestamp>,
    },
    /// An item on its own, the lane's one card.
    Item {
        number: Number,
        title: String,
        pull_request: bool,
    },
}

impl LaneHead {
    pub fn number(&self) -> Number {
        match self {
            LaneHead::Parent { number, .. } | LaneHead::Item { number, .. } => *number,
        }
    }
}

/// What a lane's head shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneHeading {
    pub head: LaneHead,
    /// When it finished, if it did.
    pub finished: Option<Timestamp>,
}

impl LaneHeading {
    pub fn number(&self) -> Number {
        self.head.number()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub number: Number,
    pub title: String,
    pub pull_request: bool,
    /// Its status detail, what its column does not say; `None` shows the
    /// title alone, or nothing but when it entered its column where it says
    /// so.
    pub detail: Option<StatusDetail>,
    /// When it entered its column, which its detail ends with: set in Needs a
    /// person and Ready alone.
    pub entered: Option<Timestamp>,
    /// When it last changed.
    pub changed: Timestamp,
    /// The people it matches.
    pub people: BTreeSet<Login>,
}

impl Card {
    /// Its card status, that of its detail.
    pub fn status(&self) -> Option<CardStatus> {
        self.detail.as_ref().and_then(StatusDetail::status)
    }

    /// In Needs a person, whether it is there because its last run failed:
    /// its detail says so, or what holds back a run of it that was resumed.
    pub fn last_run_failed(&self) -> bool {
        matches!(
            self.detail,
            Some(StatusDetail::RunFailed | StatusDetail::Held(_))
        )
    }

    /// In Done, whether it shows as done, rather than as cancelled; `None`
    /// elsewhere.
    pub fn done(&self) -> Option<bool> {
        match self.detail {
            Some(StatusDetail::Ended { ended, .. }) => Some(ended.done()),
            _ => None,
        }
    }
}

/// What distinguishes an item within its status: on a card, the line under
/// its title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StatusDetail {
    /// Its last run failed.
    RunFailed,
    /// Its assignees other than Linewright, in GitHub's order.
    AssignedTo(Vec<Login>),
    /// In Needs a person, nothing but the time.
    WaitsForAPerson,
    BlockedBy(Number),
    Held(Held),
    Running(Running),
    /// Of an item other than its pull request.
    Review {
        pull_request: Number,
        /// Who opened it, when not Linewright.
        author: Option<Login>,
        stops: Option<Stop>,
    },
    /// Of the pull request itself, what stops it merging.
    MergeStop(Stop),
    Ended {
        ended: Ended,
        /// When it entered Done.
        at: Timestamp,
    },
}

impl StatusDetail {
    /// Its card status, if it has one.
    pub fn status(&self) -> Option<CardStatus> {
        match self {
            StatusDetail::RunFailed => Some(CardStatus::Failed),
            StatusDetail::AssignedTo(_) | StatusDetail::WaitsForAPerson => {
                Some(CardStatus::WaitingForAPerson)
            }
            StatusDetail::Held(held) => Some(held.status()),
            StatusDetail::Running(_) => Some(CardStatus::InFlight),
            StatusDetail::Review { stops, .. } => stops.as_ref().and_then(Stop::status),
            StatusDetail::MergeStop(stop) => stop.status(),
            StatusDetail::BlockedBy(_) | StatusDetail::Ended { .. } => None,
        }
    }
}

/// What holds back the run that would start on an item, or the resumed run
/// that would go on: a hold, or the working runs at `max-runs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Paused(Hold),
    Queued,
}

impl Held {
    pub fn status(self) -> CardStatus {
        CardStatus::PausedOrQueued
    }
}

/// How pressing what a status detail reports is, most pressing first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CardStatus {
    Failed,
    WaitingForAPerson,
    InFlight,
    PausedOrQueued,
}

/// A working run: the stage it is at, and since when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    /// `None` while it does the actions of its entry, before any stage.
    pub stage: Option<String>,
    pub since: Timestamp,
    pub seconds: u64,
}

/// What stops a pull request merging.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stop {
    Held(Held),
    ChecksFailed,
    ChecksRunning,
    Conflicts,
    /// Behind the default branch, `branch`.
    Behind {
        branch: String,
    },
    Draft,
    ChangesRequested,
    ReviewRequired,
    Approved,
}

impl Stop {
    pub fn status(&self) -> Option<CardStatus> {
        match self {
            Stop::ChecksFailed | Stop::Conflicts => Some(CardStatus::Failed),
            Stop::ChecksRunning => Some(CardStatus::InFlight),
            Stop::Held(held) => Some(held.status()),
            Stop::ChangesRequested | Stop::ReviewRequired => Some(CardStatus::WaitingForAPerson),
            Stop::Behind { .. } | Stop::Draft | Stop::Approved => None,
        }
    }
}

/// How an item in Done ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    /// An issue that the merge of this pull request closed.
    ClosedIn(Number),
    /// An issue closed otherwise, with GitHub's reason where known.
    Closed(Option<IssueCloseReason>),
    Merged,
    ClosedUnmerged,
}

impl Ended {
    /// Whether it shows as done, rather than as cancelled: where it merged
    /// or a merged pull request closed it.
    pub fn done(self) -> bool {
        matches!(self, Ended::ClosedIn(_) | Ended::Merged)
    }
}

/// What the board and its cards are made from: the work, the run record and
/// the time.
struct Known<'a> {
    work: &'a Work,
    runs: &'a [Recorded],
    now: Timestamp,
    /// The pull requests that close each issue, by their own read.
    closing: BTreeMap<Number, Vec<Number>>,
}

impl<'a> Known<'a> {
    fn new(work: &'a Work, runs: &'a [Recorded], now: Timestamp) -> Known<'a> {
        let mut closing: BTreeMap<Number, Vec<Number>> = BTreeMap::new();
        for pull in work.items.values().filter_map(ItemSeen::pull) {
            for &issue in &pull.closes {
                closing.entry(issue).or_default().push(pull.number);
            }
        }
        Known {
            work,
            runs,
            now,
            closing,
        }
    }

    fn item(&self, number: Number) -> Option<&'a ItemSeen> {
        self.work.items.get(&number)
    }

    /// Whether #`number` is Linewright's work: a run was on it or filed it, or
    /// an event waits to start a run on it.
    fn is_work(&self, number: Number) -> bool {
        self.runs.iter().any(|run| {
            run.on(number)
                || run
                    .stages
                    .leaves()
                    .any(|visit| visit.outputs().contains(&Output::PullRequest(number.0)))
        }) || self.filed_by(number).is_some()
            || self.waits_on(&[number]).next().is_some()
    }

    /// The run that filed #`number`.
    fn filed_by(&self, number: Number) -> Option<&'a Recorded> {
        self.runs.iter().find(|run| {
            run.stages
                .leaves()
                .flat_map(StageVisit::outputs)
                .any(|output| output == Output::Issue(number.0))
        })
    }

    /// The pull requests that close the issue #`issue`, by their own read.
    fn closing(&self, issue: Number) -> &[Number] {
        self.closing.get(&issue).map_or(&[], Vec::as_slice)
    }

    /// The runs of #`number`: those that held it, and for an issue, those
    /// that held a pull request that closes it, but for those that started
    /// while that pull request stood closed or merged.
    fn runs_of(&self, number: Number) -> impl Iterator<Item = &'a Recorded> + '_ {
        let closing = self.closing(number);
        self.runs.iter().filter(move |run| {
            run.on(number)
                || closing
                    .iter()
                    .any(|&pull| run.on(pull) && !self.started_closed(pull, run))
        })
    }

    /// Whether the pull request #`pull` has a card of its own for its runs:
    /// one of them started while it stood closed or merged.
    fn card_of_its_own(&self, pull: Number) -> bool {
        self.runs
            .iter()
            .any(|run| run.on(pull) && self.started_closed(pull, run))
    }

    /// Whether `run` started while the pull request #`pull` stood closed or
    /// merged, as Linewright last read it; one it has not read counts as
    /// open.
    fn started_closed(&self, pull: Number, run: &Recorded) -> bool {
        self.item(pull)
            .and_then(ItemSeen::pull)
            .is_some_and(|pull| pull.stood_closed(run.started_at))
    }

    /// The events that wait to start a run on any of `on`.
    fn waits_on<'b>(&'b self, on: &'b [Number]) -> impl Iterator<Item = &'a Waiting> + 'b {
        self.work
            .waiting
            .iter()
            .filter(|waiting| waiting.item.is_some_and(|item| on.contains(&item)))
    }

    /// The people party to #`number` alone: who opened it, is assigned to
    /// it or reviews it, Linewright aside.
    fn party_to(&self, number: Number) -> BTreeSet<Login> {
        let Some(item) = self.item(number) else {
            return BTreeSet::new();
        };
        let mut people = self.openers(number);
        people.extend(item.assignees().iter().cloned());
        if let Some(pull) = item.pull() {
            people.extend(pull.reviewers.iter().cloned());
        }
        people.remove(&self.work.linewright);
        people
    }

    /// Who opened #`number`: for an issue that a run filed, who opened that
    /// run's item, followed back to an account other than Linewright's.
    fn openers(&self, number: Number) -> BTreeSet<Login> {
        let mut followed = BTreeSet::new();
        let mut next = Some(number);
        while let Some(n) = next.take() {
            if !followed.insert(n) {
                break;
            }
            let Some(item) = self.item(n) else {
                break;
            };
            if item.author() != &self.work.linewright {
                return BTreeSet::from([item.author().clone()]);
            }
            next = self.filed_by(n).and_then(Recorded::item_number);
        }
        BTreeSet::new()
    }
}

/// The board at `now`, from `work` and the run record `runs`. A pull request
/// shows on the card of each issue that it closes and that has a card, and
/// has a card of its own otherwise, or where one of its runs started while
/// it stood closed or merged. An issue whose sub-issues have cards
/// heads their lane and has no card of its own. A lane that finished before
/// the Done window opened is left off.
pub fn board(work: &Work, runs: &[Recorded], now: Timestamp) -> Board {
    board_of(&Known::new(work, runs, now))
}

/// The board of what `known` holds.
fn board_of(known: &Known) -> Board {
    let (work, now) = (known.work, known.now);
    let numbers = work_numbers(known);
    let mut issues: Vec<((Column, Card), Vec<Number>)> = vec![];
    for &n in &numbers {
        let Some(ItemSeen::Issue(issue)) = known.item(n) else {
            continue;
        };
        let folded: Vec<Number> = known
            .closing(issue.number)
            .iter()
            .copied()
            .filter(|&pull| numbers.contains(&pull) && !known.card_of_its_own(pull))
            .collect();
        if let Some(card) = card_of(known, n, &folded) {
            issues.push((card, folded));
        }
    }
    let parents = lane_heads(known, issues.iter().map(|((_, card), _)| card.number));
    let mut cards: Vec<(Column, Card)> = vec![];
    let mut folded_on_a_card: BTreeSet<Number> = BTreeSet::new();
    let mut unfinished_heads: BTreeSet<Number> = BTreeSet::new();
    for (card, folded) in issues {
        if parents.contains(&card.1.number) {
            if card.0 != Column::Done {
                unfinished_heads.insert(card.1.number);
            }
            continue;
        }
        folded_on_a_card.extend(folded);
        cards.push(card);
    }
    let pulls = numbers
        .iter()
        .filter(|&&n| known.item(n).is_some_and(ItemSeen::is_pull));
    for &pull in pulls {
        if folded_on_a_card.contains(&pull) {
            continue;
        }
        if let Some(card) = card_of(known, pull, &[]) {
            cards.push(card);
        }
    }
    cards.sort_by_key(|(_, card)| card.number);

    let mut lanes: BTreeMap<Number, (LaneHead, [Vec<Card>; Column::ALL.len()])> = BTreeMap::new();
    for (column, mut card) in cards {
        let head = match parent_of(known, card.number) {
            Some(parent) => {
                card.people.extend(known.party_to(parent.number));
                parent_head(parent)
            }
            None => LaneHead::Item {
                number: card.number,
                title: card.title.clone(),
                pull_request: card.pull_request,
            },
        };
        lanes
            .entry(head.number())
            .or_insert_with(|| (head, Default::default()))
            .1[column as usize]
            .push(card);
    }
    let done_opened = now - work.done_window;
    let mut lanes: Vec<Lane> = lanes
        .into_values()
        .map(|(head, columns)| {
            let head_unfinished = unfinished_heads.contains(&head.number());
            lane_of(head, head_unfinished, columns)
        })
        .filter(|lane| lane.finished.is_none_or(|at| at >= done_opened))
        .collect();
    lanes.sort_by_key(|lane| lane.place);
    let needing_a_person = lanes
        .iter()
        .map(|lane| lane.cards(Column::NeedsAPerson).len())
        .sum();
    Board {
        lanes,
        needing_a_person,
    }
}

/// The items of Linewright's work: each that a run in `runs` held or filed,
/// and each that an event of `waiting` waits on.
/// The card of each item whose status is Needs a person, by number: those
/// on the board, and those of the issues that head a lane.
pub fn needing_a_person(work: &Work, runs: &[Recorded], now: Timestamp) -> Vec<Card> {
    let known = Known::new(work, runs, now);
    let board = board_of(&known);
    let heads = board.lanes.iter().filter_map(|lane| match lane.head {
        LaneHead::Parent { number, .. } => card_of(&known, number, &[]),
        LaneHead::Item { .. } => None,
    });
    let mut cards: Vec<Card> = board
        .cards()
        .map(|(column, card)| (column, card.clone()))
        .chain(heads)
        .filter(|(column, _)| *column == Column::NeedsAPerson)
        .map(|(_, card)| card)
        .collect();
    cards.sort_by_key(|card| card.number);
    cards
}

pub fn work_items(runs: &[Recorded], waiting: &[Waiting]) -> BTreeSet<Number> {
    let mut numbers: BTreeSet<Number> = BTreeSet::new();
    for run in runs {
        numbers.extend(run.item_number());
        numbers.extend(run.pull);
        numbers.extend(
            run.stages
                .leaves()
                .flat_map(StageVisit::outputs)
                .map(Output::number),
        );
    }
    numbers.extend(waiting.iter().filter_map(|waiting| waiting.item));
    numbers
}

/// What the board last read of each item of Linewright's work and of the
/// items read with them, and which of those changed in the store since.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoardItems {
    items: BTreeMap<Number, ReadItem>,
}

/// An item as the board last read it, `stale` where it changed in the store
/// since, or its last read failed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ReadItem {
    pub(crate) seen: ItemSeen,
    pub(crate) stale: bool,
}

impl BoardItems {
    /// The board's items as kept, each under its own number.
    pub(crate) fn kept(items: impl IntoIterator<Item = ReadItem>) -> BoardItems {
        BoardItems {
            items: items
                .into_iter()
                .map(|item| (item.seen.number(), item))
                .collect(),
        }
    }

    /// Marks each of `numbers` that the board has read as changed in the
    /// store, so that it is read again. A number it never read is ignored.
    pub fn changed(&mut self, numbers: impl IntoIterator<Item = Number>) {
        for n in numbers {
            if let Some(item) = self.items.get_mut(&n) {
                item.stale = true;
            }
        }
    }

    /// Which items to read for the board, ascending: each of `work` not read
    /// yet, each read item that changed, and each open pull request, whose
    /// checks change without a change of the pull request.
    pub fn to_read(&self, work: &BTreeSet<Number>) -> Vec<Number> {
        let unread = work.iter().filter(|n| !self.items.contains_key(n));
        let again = self
            .items
            .iter()
            .filter(|(_, item)| item.stale || (item.seen.is_pull() && item.seen.is_open()))
            .map(|(n, _)| n);
        let numbers: BTreeSet<Number> = unread.chain(again).copied().collect();
        numbers.into_iter().collect()
    }

    /// Keeps `seen` as what the board read of #`n`, or forgets #`n` where the
    /// store no longer has it.
    pub fn read(&mut self, n: Number, seen: Option<ItemSeen>) {
        match seen {
            Some(seen) => {
                self.items.insert(n, ReadItem { seen, stale: false });
            }
            None => {
                self.items.remove(&n);
            }
        }
    }

    /// Marks #`n`, whose read failed, to be read again. A number the board
    /// never read is ignored: it is not kept until a read succeeds.
    pub fn failed(&mut self, n: Number) {
        self.changed([n]);
    }

    /// Each item the board read, ascending, with whether it is stale.
    pub(crate) fn read_items(&self) -> &BTreeMap<Number, ReadItem> {
        &self.items
    }

    /// What the board last read of each item, ascending.
    pub fn seen(&self) -> impl Iterator<Item = (Number, &ItemSeen)> {
        self.items.iter().map(|(n, item)| (*n, &item.seen))
    }
}

/// What to read with `item` for the board: an issue's parent, and the open
/// pull requests that close it.
pub fn read_with(item: &ItemSeen) -> Vec<Number> {
    match item {
        ItemSeen::Issue(issue) => issue
            .parent
            .into_iter()
            .chain(issue.open_closing().map(|pull| pull.number))
            .collect(),
        ItemSeen::Pull(_) => vec![],
    }
}

/// The items of Linewright's work that Linewright has read, ascending.
fn work_numbers(known: &Known) -> Vec<Number> {
    work_items(known.runs, &known.work.waiting)
        .into_iter()
        .filter(|n| known.item(*n).is_some())
        .collect()
}

/// The issues that head lanes, of the issues `carded` that have cards: the
/// parents of those cards that head no lane themselves.
fn lane_heads(known: &Known, carded: impl Iterator<Item = Number>) -> BTreeSet<Number> {
    let carded: Vec<Number> = carded.collect();
    let parents_of = |heads: &BTreeSet<Number>| -> BTreeSet<Number> {
        carded
            .iter()
            .filter(|n| !heads.contains(n))
            .filter_map(|n| parent_of(known, *n).map(|parent| parent.number))
            .collect()
    };
    let mut heads = BTreeSet::new();
    for _ in 0..=carded.len() {
        let next = parents_of(&heads);
        if next == heads {
            break;
        }
        heads = next;
    }
    heads
}

/// The issue that the issue #`number` is a sub-issue of, where Linewright
/// read it.
fn parent_of<'a>(known: &Known<'a>, number: Number) -> Option<&'a IssueSeen> {
    let parent = known.item(number)?.issue()?.parent?;
    known.item(parent)?.issue()
}

fn parent_head(issue: &IssueSeen) -> LaneHead {
    LaneHead::Parent {
        number: issue.number,
        title: issue.title.clone(),
        sub_issues_closed: issue.sub_issues.iter().filter(|sub| !sub.open).count(),
        sub_issues: issue.sub_issues.len(),
        closed_at: issue.closed_at(),
    }
}

/// The lane headed by `head`, of the cards `columns`: finished once its cards
/// are all in Done, unless `head_unfinished` says that the head's own issue
/// has a status other than Done.
fn lane_of(head: LaneHead, head_unfinished: bool, columns: [Vec<Card>; Column::ALL.len()]) -> Lane {
    let open = head_unfinished
        || Column::ALL
            .into_iter()
            .filter(|&column| column != Column::Done)
            .any(|column| !columns[column as usize].is_empty());
    let finished = if open {
        None
    } else {
        let done = columns[Column::Done as usize]
            .iter()
            .filter_map(|card| match card.detail {
                Some(StatusDetail::Ended { at, .. }) => Some(at),
                _ => None,
            })
            .max();
        match head {
            LaneHead::Parent {
                closed_at: None, ..
            } => None,
            LaneHead::Parent { closed_at, .. } => done.max(closed_at),
            LaneHead::Item { .. } => done,
        }
    };
    let changed = columns
        .iter()
        .flatten()
        .map(|card| card.changed)
        .max()
        .unwrap_or_default();
    Lane {
        place: (
            finished.is_some(),
            Reverse(finished.unwrap_or(changed)),
            head.number(),
        ),
        finished,
        head,
        columns,
    }
}

/// The card of #`number`, with the pull requests `folded` on it, and its
/// column; `None` where it has no status. Its runs are those of #`number`.
/// The labels and the waits of `folded` count for it, and the people and
/// GitHub's changes of `folded` and of the pull requests that the issue's
/// own read says close it.
fn card_of(known: &Known, number: Number, folded: &[Number]) -> Option<(Column, Card)> {
    if !known.is_work(number) {
        return None;
    }
    let item = known.item(number)?;
    let mut on = vec![number];
    on.extend_from_slice(folded);
    let (column, detail, entered) = standing(known, item, &on)?;
    let closed_by: Vec<Number> = item
        .issue()
        .into_iter()
        .flat_map(|issue| issue.closed_by.iter().map(|pull| pull.number))
        .chain(folded.iter().copied())
        .collect();
    let mut people = known.party_to(number);
    for &pull in &closed_by {
        people.extend(known.party_to(pull));
    }
    let mut changed_on = on.clone();
    changed_on.extend(closed_by);
    Some((
        column,
        Card {
            number,
            title: item.title().to_string(),
            pull_request: item.is_pull(),
            detail,
            entered,
            changed: last_change(known, &on, &changed_on),
            people,
        },
    ))
}

/// The status of `item`, from its runs and from the labels and the waits of
/// the items `on` its card, its status detail, and when it entered its column where
/// its detail says so.
fn standing(
    known: &Known,
    item: &ItemSeen,
    on: &[Number],
) -> Option<(Column, Option<StatusDetail>, Option<Timestamp>)> {
    let runs: Vec<&Recorded> = known.runs_of(item.number()).collect();
    let working = runs
        .iter()
        .filter(|run| matches!(run.state, State::Working { .. }))
        .max_by_key(|run| (run.started_at, run.id));
    let last = runs.iter().max_by_key(|run| (run.started_at, run.id));
    if let Some(ended) = ended(item)
        && working.is_none()
    {
        let at = item.ended_at().unwrap_or_else(|| item.updated_at());
        return Some((Column::Done, Some(StatusDetail::Ended { ended, at }), None));
    }
    if let Some(run) = working {
        return Some((
            Column::Working,
            Some(StatusDetail::Running(running(run, known.now))),
            None,
        ));
    }
    let failed = last.and_then(|run| match run.state {
        State::Failed { at, .. } => Some(at),
        State::Working { .. } | State::Waiting | State::Done { .. } | State::Cancelled { .. } => {
            None
        }
    });
    let held_back = runs.iter().find_map(|run| {
        known
            .work
            .held_back
            .get(&run.id)
            .map(|held_back| held_back.held)
    });
    let labeled = on
        .iter()
        .filter_map(|&n| known.item(n))
        .any(|held| held.has_label(label::READY_FOR_HUMAN));
    if failed.is_some() || labeled {
        let assignees: Vec<Login> = item
            .assignees()
            .iter()
            .filter(|login| **login != known.work.linewright)
            .cloned()
            .collect();
        let detail = if let (Some(_), Some(held)) = (failed, held_back) {
            StatusDetail::Held(held)
        } else if failed.is_some() {
            StatusDetail::RunFailed
        } else if !assignees.is_empty() {
            StatusDetail::AssignedTo(assignees)
        } else {
            StatusDetail::WaitsForAPerson
        };
        let entered = failed
            .or_else(|| {
                on.iter()
                    .filter_map(|&n| known.item(n)?.ready_for_human_since())
                    .max()
            })
            .unwrap_or_else(|| item.created_at());
        return Some((Column::NeedsAPerson, Some(detail), Some(entered)));
    }
    let waiting_run = runs.iter().find(|run| run.state == State::Waiting);
    let open_closing = item.issue().and_then(IssueSeen::open_closing);
    if item.is_pull() || open_closing.is_some() || waiting_run.is_some() {
        return Some((
            Column::InReview,
            review_detail(known, item, on, waiting_run.copied()),
            None,
        ));
    }
    let waits: Vec<&Waiting> = known.waits_on(on).collect();
    let first = waits.iter().map(|waiting| waiting.at).min()?;
    let blocker = item
        .issue()
        .into_iter()
        .flat_map(|issue| issue.open_blockers.iter().copied())
        .chain(waits.iter().flat_map(|waiting| match &waiting.why {
            Why::Blocked(blockers) => blockers.clone(),
            Why::Held(_) | Why::Turn(_) | Why::Hold(_) | Why::Queued => vec![],
        }))
        .min();
    let detail = match blocker {
        Some(blocker) => Some(StatusDetail::BlockedBy(blocker)),
        None => held(&waits).map(StatusDetail::Held),
    };
    Some((Column::Ready, detail, Some(first)))
}

/// How `item` ended, while it is closed or merged.
fn ended(item: &ItemSeen) -> Option<Ended> {
    match item {
        ItemSeen::Issue(issue) => {
            let closed = issue.closed?;
            Some(match closed.merged_in {
                Some(pull) => Ended::ClosedIn(pull),
                None => Ended::Closed(closed.reason),
            })
        }
        ItemSeen::Pull(pull) => match pull.state {
            PullState::Open { .. } => None,
            PullState::Merged { .. } => Some(Ended::Merged),
            PullState::Closed { .. } => Some(Ended::ClosedUnmerged),
        },
    }
}

/// The run's stage that `run` is at, and since when as of `now`: where it
/// is inside groups, the outermost of them, since the run entered it.
fn running(run: &Recorded, now: Timestamp) -> Running {
    let visit = run
        .stages
        .top()
        .last()
        .filter(|visit| visit.ended_at.is_none());
    let since = visit.map_or(run.started_at, |visit| visit.started_at);
    Running {
        stage: visit.map(|visit| visit.stage.clone()),
        since,
        seconds: u64::try_from((now - since).num_seconds()).unwrap_or(0),
    }
}

/// The first hold by rank that `waits` wait for, or else the working runs at
/// `max-runs`.
fn held(waits: &[&Waiting]) -> Option<Held> {
    let hold = waits
        .iter()
        .filter_map(|waiting| match waiting.why {
            Why::Hold(hold) => Some(hold),
            Why::Held(_) | Why::Turn(_) | Why::Blocked(_) | Why::Queued => None,
        })
        .min();
    match hold {
        Some(hold) => Some(Held::Paused(hold)),
        None => waits
            .iter()
            .any(|waiting| waiting.why == Why::Queued)
            .then_some(Held::Queued),
    }
}

/// The status detail in In review: of a pull request, what stops it
/// merging; of an issue, its pull request, then what stops that merging.
fn review_detail(
    known: &Known,
    item: &ItemSeen,
    on: &[Number],
    waiting_run: Option<&Recorded>,
) -> Option<StatusDetail> {
    let waits: Vec<&Waiting> = known.waits_on(on).collect();
    if let Some(pull) = item.pull() {
        return merge_stop(known, pull.number, &waits).map(StatusDetail::MergeStop);
    }
    let issue = item.issue()?;
    let open = issue.open_closing();
    let pull_request = open
        .map(|pull| pull.number)
        .or(waiting_run.and_then(|run| run.pull))?;
    let author = open
        .map(|pull| pull.author.clone())
        .or_else(|| known.item(pull_request).map(|pull| pull.author().clone()))
        .filter(|author| *author != known.work.linewright);
    Some(StatusDetail::Review {
        pull_request,
        author,
        stops: merge_stop(known, pull_request, &waits),
    })
}

/// What stops #`pull_request` merging, the first that holds, with `waits`
/// the events that wait on its card.
fn merge_stop(known: &Known, pull_request: Number, waits: &[&Waiting]) -> Option<Stop> {
    if let Some(held) = held(waits) {
        return Some(Stop::Held(held));
    }
    let pull = known.item(pull_request)?.pull()?;
    let checks = |state: CheckState| pull.checks.iter().any(|check| check.state == state);
    [
        checks(CheckState::Failed).then_some(Stop::ChecksFailed),
        checks(CheckState::Running).then_some(Stop::ChecksRunning),
        matches!(pull.mergeability, Mergeability::Conflicting).then_some(Stop::Conflicts),
        matches!(pull.mergeability, Mergeability::Behind).then(|| Stop::Behind {
            branch: known.work.default_branch.clone(),
        }),
        matches!(pull.state, PullState::Open { draft: true }).then_some(Stop::Draft),
        (pull.review_decision == Some(ReviewDecision::ChangesRequested))
            .then_some(Stop::ChangesRequested),
        pull.review_required.then_some(Stop::ReviewRequired),
        (pull.review_decision == Some(ReviewDecision::Approved)).then_some(Stop::Approved),
    ]
    .into_iter()
    .flatten()
    .next()
}

/// When anything last happened to a card of the items `on`: as GitHub last
/// updated the items `updated`, and as the runs of the items `on` started
/// and ended. A run in flight is happening now.
fn last_change(known: &Known, on: &[Number], updated: &[Number]) -> Timestamp {
    let updated_at = updated
        .iter()
        .filter_map(|&n| known.item(n))
        .map(ItemSeen::updated_at);
    let runs = on.iter().flat_map(|&n| known.runs_of(n)).flat_map(|run| {
        let end = if run.outcome().in_flight() {
            Some(known.now)
        } else {
            run.state.ended_at()
        };
        [Some(run.started_at), end].into_iter().flatten()
    });
    updated_at.chain(runs).max().unwrap_or_default()
}

/// The working run that holds #`number`.
fn holding_run(known: &Known, number: Number) -> Option<RunId> {
    known
        .runs
        .iter()
        .find(|run| run.on(number) && matches!(run.state, State::Working { .. }))
        .map(|run| run.id)
}
