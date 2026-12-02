//! Which event starts which run, which waits and why, and which runs go on.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use chrono::TimeDelta;

use crate::domain::{ItemKind, Number, Timestamp};
use crate::pipeline::{Entry, Overlap, Pipeline, Starter};
use crate::runs::RunId;
use crate::store::events::{Actor, ActorKind, EventFacts, ItemState};
use crate::store::filters::{EventName, Facts};
use crate::store::json::{CommentJson, EventJson, NonEmpty, ThreadJson};

use super::{Event, Observed, RunState};

/// How long after Linewright opened an issue a label of its own is one that
/// the issue was opened with: the store may stamp the labels a moment after
/// the issue.
pub const OPENED_WITH: TimeDelta = TimeDelta::seconds(10);

/// What the store shows of an item, as an event's start reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemObserved {
    pub kind: ItemKind,
    pub open: bool,
    pub labels: Vec<String>,
    /// The open issues that block it.
    pub open_blockers: Vec<Number>,
    /// Who opened it, and when.
    pub author: Actor,
    pub opened_at: Timestamp,
}

/// The feedback that runs that ended done were given: for each pull request,
/// the time of the latest feedback given. Feedback up to it is not new.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answered(pub BTreeMap<Number, Timestamp>);

/// A hold, ranked as the variants are listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hold {
    Drain,
    UsageLimit {
        resets_at: Option<Timestamp>,
    },
    Environment,
    /// The repository has never had files that Linewright could use.
    Files,
}

impl Hold {
    /// Whether it keeps a run from going on after a wait or a resume, and
    /// not only from starting.
    pub fn holds_going_on(self) -> bool {
        !matches!(self, Hold::Files)
    }
}

/// A schedule of the pipeline: the entry of `on`, from 1, with its cron
/// expression. A changed expression is a new schedule.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScheduleKey {
    pub entry: NonZeroU32,
    pub schedule: String,
}

/// Each schedule's last time.
pub type LastTimes = BTreeMap<ScheduleKey, Timestamp>;

/// A run that is about to go on: at a wait that ended, or failed and asked
/// to resume, since `at`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ready {
    pub run: RunId,
    pub at: Timestamp,
}

/// What a dispatch decides from.
#[derive(Clone, Copy, Debug)]
pub struct Dispatching<'a> {
    pub pipeline: &'a Pipeline,
    /// The events new since the last dispatch.
    pub new: &'a [Event],
    /// The events that waited after the last dispatch.
    pub waiting: &'a [Event],
    /// The runs in flight, and each failed run of `ready`.
    pub runs: &'a [RunState],
    /// The runs that are about to go on, each one of `runs`.
    pub ready: &'a [Ready],
    /// What the store shows of each item of an event. An event whose item
    /// it lacks starts nothing.
    pub observed: &'a Observed,
    /// The holds in force.
    pub holds: &'a [Hold],
    /// The label that `require-label` names.
    pub require_label: Option<&'a str>,
    /// The repository's default branch.
    pub default_branch: &'a str,
    pub answered: &'a Answered,
    pub max_runs: usize,
    pub schedules: &'a LastTimes,
    pub now: Timestamp,
}

/// What a dispatch decides.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dispatched {
    /// The runs to start, in order.
    pub start: Vec<Start>,
    /// The runs of `ready` that go on now, in order.
    pub go_on: Vec<RunId>,
    /// The runs to cancel, each at a wait, for a run of `start` on its item.
    pub cancel: Vec<RunId>,
    /// Every event that waits now, in the order in which they happened.
    pub wait: Vec<Waits>,
    /// Each schedule's last time, where it changed.
    pub schedules: LastTimes,
}

/// A run to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    pub event: Event,
    /// The entry of `on`, from 1.
    pub entry: NonZeroU32,
    pub item: Option<Number>,
    pub pull: Option<Number>,
}

/// An event that waits, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waits {
    pub event: Event,
    pub why: Why,
}

/// Why an event waits: the first of these, in the order listed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// A working run holds its item.
    Held(Holder),
    /// A run that its entry started without an item is in flight.
    Turn(Holder),
    /// These open issues block its item.
    Blocked(Vec<Number>),
    /// The first hold in force, by rank.
    Hold(Hold),
    /// `max-runs` runs work.
    Queued,
}

/// A run that an event waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holder {
    Run(RunId),
    /// The run of [`Dispatched::start`] at this index, from 0.
    Started(usize),
}

/// A run as a dispatch counts it.
struct Counted {
    id: Holder,
    entry: NonZeroU32,
    item: Option<Number>,
    pull: Option<Number>,
    standing: Standing,
}

/// How a run that a dispatch counts stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// It works, and counts toward `max-runs`.
    Working,
    /// It waits at a wait: an event on what it holds cancels it.
    Waiting,
    /// A resumed run that waits for its place: it counts toward no
    /// `max-runs`, but an event on what it holds waits for it.
    Queued,
}

impl Counted {
    fn of(run: &RunState, standing: Standing) -> Counted {
        Counted {
            id: Holder::Run(run.id),
            entry: run.entry,
            item: run.item,
            pull: run.pull,
            standing,
        }
    }

    fn holds(&self, item: Number) -> bool {
        self.item == Some(item) || self.pull == Some(item)
    }

    fn working(&self) -> bool {
        self.standing == Standing::Working
    }
}

/// The run of `runs`, other than `run`, that holds one of `held`, with the
/// item of `held` that it holds: the run that keeps a failed run that held
/// `held` from being resumed.
pub fn holder(runs: &[RunState], run: RunId, held: &[Number]) -> Option<(RunId, Number)> {
    runs.iter()
        .filter(|other| other.id != run)
        .find_map(|other| Some((other.id, other.held().find(|n| held.contains(n))?)))
}

/// What happens to the runs and events of `input`.
pub fn dispatch(input: &Dispatching<'_>) -> Dispatched {
    let mut out = Dispatched::default();
    let hold_start = first_hold(input.holds.iter().copied());
    let hold_going_on = first_hold(input.holds.iter().copied().filter(|h| h.holds_going_on()));

    let mut counted: Vec<Counted> = input
        .runs
        .iter()
        .filter(|run| !run.failed)
        .map(|run| {
            let standing = if run.waiting() {
                Standing::Waiting
            } else {
                Standing::Working
            };
            Counted::of(run, standing)
        })
        .collect();

    let mut readied = input.ready.to_vec();
    readied.sort_by_key(|ready| ready.at);
    for ready in readied {
        let Some(run) = input.runs.iter().find(|run| run.id == ready.run) else {
            continue;
        };
        let working = counted.iter().filter(|c| c.working()).count();
        let held_by_another = counted.iter().any(|c| {
            c.id != Holder::Run(run.id)
                && [run.item, run.pull]
                    .into_iter()
                    .flatten()
                    .any(|n| c.holds(n))
        });
        if hold_going_on.is_some() || working >= input.max_runs || held_by_another {
            if run.failed && !held_by_another {
                counted.push(Counted::of(run, Standing::Queued));
            }
            continue;
        }
        out.go_on.push(run.id);
        match counted.iter_mut().find(|c| c.id == Holder::Run(run.id)) {
            Some(c) => c.standing = Standing::Working,
            None => counted.push(Counted::of(run, Standing::Working)),
        }
    }

    let mut events: Vec<Event> = input.waiting.to_vec();
    events.extend(input.new.iter().cloned());
    events.extend(due(input, &mut out.schedules));
    events.sort_by_key(|event| event.at);

    for event in events {
        let Some(event) = unanswered(event, input.answered) else {
            continue;
        };
        let Some(Fitting {
            n: entry,
            entry: on,
            item,
        }) = entry_for(input, &event)
        else {
            continue;
        };
        let why = if let Some((n, observed)) = item {
            let held = counted
                .iter()
                .find(|c| c.holds(n))
                .map(|c| (c, on_held(on.overlap(), c.standing)));
            if let Some((run, OnHeld::Wait)) = held {
                Some(Why::Held(run.id))
            } else if observed.kind == ItemKind::Issue && !observed.open_blockers.is_empty() {
                Some(Why::Blocked(observed.open_blockers.clone()))
            } else {
                None
            }
        } else {
            counted
                .iter()
                .find(|c| c.item.is_none() && c.entry == entry)
                .map(|c| Why::Turn(c.id))
        };
        let why = why.or_else(|| hold_start.map(Why::Hold)).or_else(|| {
            (counted.iter().filter(|c| c.working()).count() >= input.max_runs)
                .then_some(Why::Queued)
        });
        if let Some(why) = why {
            out.wait.push(Waits { event, why });
            continue;
        }
        let (number, pull) = match item {
            Some((n, observed)) => (
                Some(n),
                (observed.kind == ItemKind::PullRequest).then_some(n),
            ),
            None => (None, None),
        };
        if let Some(n) = number
            && let Some(i) = counted.iter().position(|c| c.holds(n))
            && let Holder::Run(id) = counted.remove(i).id
        {
            out.cancel.push(id);
        }
        counted.push(Counted {
            id: Holder::Started(out.start.len()),
            entry,
            item: number,
            pull,
            standing: Standing::Working,
        });
        out.start.push(Start {
            event,
            entry,
            item: number,
            pull,
        });
    }
    out
}

fn first_hold(holds: impl Iterator<Item = Hold>) -> Option<Hold> {
    holds.min()
}

/// What an event does on an item that a run holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OnHeld {
    /// It waits for the run.
    Wait,
    /// It cancels the run, and starts its own.
    Cancel,
}

/// What an event of an entry whose overlap is `overlap` does on an item that
/// a run standing as `standing` holds.
fn on_held(overlap: Overlap, standing: Standing) -> OnHeld {
    match (overlap, standing) {
        (Overlap::WaitOrCancelWaiting, Standing::Waiting) => OnHeld::Cancel,
        (Overlap::WaitOrCancelWaiting, Standing::Working | Standing::Queued) => OnHeld::Wait,
    }
}

/// `event` with only the feedback that is new by `answered`, or `None` for
/// feedback of which none is.
fn unanswered(event: Event, answered: &Answered) -> Option<Event> {
    let answered = event.item.and_then(|n| answered.0.get(&n).copied());
    let (
        Some(answered),
        EventJson::PrFeedback {
            comments,
            reviews,
            threads,
        },
    ) = (answered, &event.json)
    else {
        return Some(event);
    };
    let new = |c: &&CommentJson| c.created_at > answered;
    let comments: Vec<CommentJson> = comments.iter().filter(new).cloned().collect();
    let reviews: Vec<_> = reviews
        .iter()
        .filter(|r| r.created_at > answered)
        .cloned()
        .collect();
    let threads: Vec<ThreadJson> = threads
        .iter()
        .filter_map(|t| {
            let kept = t.comments.iter().filter(new).cloned().collect();
            Some(ThreadJson {
                comments: NonEmpty::from_vec(kept)?,
                ..t.clone()
            })
        })
        .collect();
    if comments.is_empty() && reviews.is_empty() && threads.is_empty() {
        return None;
    }
    Some(Event {
        json: EventJson::PrFeedback {
            comments,
            reviews,
            threads,
        },
        ..event
    })
}

/// Whether `event`, about `item` as the store shows it, is one that may start
/// a run where the repository's default branch is `default_branch`:
///
/// - none on an item that was closed, but a merge;
/// - none of Linewright's own, but a merge and the labels of an issue that
///   it opened;
/// - feedback and conflicts only on Linewright's pull requests;
/// - only on pull requests into the default branch.
pub fn may_start(event: &Event, item: Option<&ItemObserved>, default_branch: &str) -> bool {
    let name = EventName::of(&event.json);
    let merge = name == Some(EventName::PrMerged);
    let facts = &event.facts;
    let into_another_branch = facts
        .base
        .as_ref()
        .is_some_and(|base| base != default_branch);
    let on_a_closed_item = facts.state == Some(ItemState::Closed) && !merge;
    let linewrights_item = item.is_some_and(|item| item.author.kind() == ActorKind::Linewright);
    let opened_with = name == Some(EventName::WorkitemLabeled)
        && linewrights_item
        && item.is_some_and(|item| event.at <= item.opened_at + OPENED_WITH);
    let own = facts.by_linewright() && !merge && !opened_with;
    let on_anothers_pull =
        matches!(name, Some(EventName::PrFeedback | EventName::PrConflict)) && !linewrights_item;
    !(into_another_branch || on_a_closed_item || own || on_anothers_pull)
}

/// The entry of `on` that `event` starts a run of, with its item, or
/// `None` where it starts none.
fn entry_for<'a>(input: &Dispatching<'a>, event: &Event) -> Option<Fitting<'a>> {
    let observed = match event.item {
        Some(n) => Some((n, input.observed.get(&n)?)),
        None => None,
    };
    let (n_entry, entry) = first_entry(
        input.pipeline,
        event,
        observed.map(|(_, item)| item),
        input.default_branch,
    )?;
    let Some((n, item)) = observed else {
        return Some(Fitting {
            n: n_entry,
            entry,
            item: None,
        });
    };
    if !item.open && EventName::of(&event.json) != Some(EventName::PrMerged) {
        return None;
    }
    if let Some(label) = input.require_label
        && !item
            .labels
            .iter()
            .any(|had| had.eq_ignore_ascii_case(label))
    {
        return None;
    }
    Some(Fitting {
        n: n_entry,
        entry,
        item: Some((n, item)),
    })
}

/// The entry of `on` that an event starts a run of.
struct Fitting<'a> {
    /// Its place in `on`, from 1.
    n: NonZeroU32,
    entry: &'a Entry,
    /// The event's item, with what the store shows of it.
    item: Option<(Number, &'a ItemObserved)>,
}

/// The first entry of `pipeline`'s `on`, from 1, whose event and filters fit
/// `event`, about `item` as the store shows it, where `event` may start a run
/// ([`may_start`]).
pub fn first_entry<'a>(
    pipeline: &'a Pipeline,
    event: &Event,
    item: Option<&ItemObserved>,
    default_branch: &str,
) -> Option<(NonZeroU32, &'a Entry)> {
    if !may_start(event, item, default_branch) {
        return None;
    }
    let facts = Facts {
        labels: item.map_or(&[], |item| &item.labels),
        changed: &event.facts.paths,
    };
    entries(pipeline).find(|(n, entry)| match (entry.starter(), &event.json) {
        (Starter::Schedule(schedule), EventJson::Schedule { schedule: text, .. }) => {
            event.schedule == Some(*n) && schedule.text() == text
        }
        (Starter::Events(filters), json) => filters.iter().any(|f| f.fits(json, facts)),
        (Starter::Schedule(_), _) => false,
    })
}

fn entries(pipeline: &Pipeline) -> impl Iterator<Item = (NonZeroU32, &Entry)> {
    (1..)
        .zip(pipeline.on())
        .filter_map(|(n, entry)| Some((NonZeroU32::new(n)?, entry)))
}

/// The events of the schedules that came due by `input.now`, but for one
/// whose event still waits, each schedule's new last time put in `times`.
fn due(input: &Dispatching<'_>, times: &mut LastTimes) -> Vec<Event> {
    let mut events = Vec::new();
    for (entry, on) in entries(input.pipeline) {
        let Starter::Schedule(schedule) = on.starter() else {
            continue;
        };
        let key = ScheduleKey {
            entry,
            schedule: schedule.text().to_string(),
        };
        let Some(last) = input.schedules.get(&key) else {
            times.insert(key, input.now);
            continue;
        };
        let passed = schedule
            .cron()
            .find_next_occurrence(last, false)
            .is_ok_and(|next| next <= input.now);
        if !passed {
            continue;
        }
        let Ok(time) = schedule.cron().find_previous_occurrence(&input.now, true) else {
            continue;
        };
        times.insert(key, time);
        if input
            .waiting
            .iter()
            .any(|event| event.schedule == Some(entry))
        {
            continue;
        }
        events.push(Event {
            json: EventJson::Schedule {
                schedule: schedule.text().to_string(),
                time,
            },
            item: None,
            schedule: Some(entry),
            at: time,
            facts: EventFacts::default(),
        });
    }
    events
}
