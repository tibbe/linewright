//! Which event starts which run, which waits and why, and which runs go on.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use crate::domain::{ItemKind, Login, Number, Openness, Timestamp};
use crate::pipeline::{Entry, Overlap, Pipeline, Trigger};
use crate::runs::RunId;
use crate::store::events::EventFacts;
use crate::store::filters::{Facts, ItemFacts};
use crate::store::json::EventJson;

use super::{Event, Observed, RunState};

/// What the store shows of an item, as an event's start reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemObserved {
    pub kind: ItemKind,
    pub openness: Openness,
    pub labels: Vec<String>,
    pub assignees: Vec<Login>,
    /// The open issues that block it.
    pub open_blockers: Vec<Number>,
    /// Who opened it.
    pub author: Login,
}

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
    /// The pipeline, `None` while the repository has never had files that
    /// Linewright could use: then every event waits for the files hold, and
    /// only the runs of `ready` go on.
    pub pipeline: Option<&'a Pipeline>,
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
    /// Each run of `ready` that a person asked to resume and that does not
    /// go on, in order, with why: a hold or `max-runs`. A run that another
    /// run holds back is not one of them.
    pub held_back: Vec<(RunId, HeldBack)>,
    /// Every event that waits now, in the order in which they happened.
    pub wait: Vec<Waits>,
    /// Each schedule's last time, where it changed.
    pub schedules: LastTimes,
}

/// Why a run that a person asked to resume does not go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldBack {
    /// The first hold in force, by rank, that keeps a run from going on.
    Hold(Hold),
    /// `max-runs` runs work.
    Queued,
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
    /// A run in flight holds its item.
    Held(Holder),
    /// A run that its entry started without an item works.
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
    /// What it is on, which it holds unless it waits.
    on: Vec<Number>,
    standing: Standing,
}

/// How a run that a dispatch counts stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// It works, and counts toward `max-runs`.
    Working,
    /// It waits at a wait, and holds nothing.
    Waiting,
    /// A resumed run that waits for its place: it holds what it is on, and
    /// counts toward no `max-runs`.
    Queued,
}

impl Counted {
    fn of(run: &RunState, standing: Standing) -> Counted {
        Counted {
            id: Holder::Run(run.id),
            entry: run.entry,
            item: run.item,
            on: run.on().collect(),
            standing,
        }
    }

    fn holding(&self) -> bool {
        self.standing != Standing::Waiting
    }

    fn holds(&self, item: Number) -> bool {
        self.holding() && self.on.contains(&item)
    }

    fn working(&self) -> bool {
        self.standing == Standing::Working
    }
}

/// The run of `runs`, other than `run`, that holds one of `held`, with the
/// item of `held` that it holds: the run that keeps a failed run that was
/// on `held` from being resumed. A waiting run holds nothing.
pub fn holder(runs: &[RunState], run: RunId, held: &[Number]) -> Option<(RunId, Number)> {
    runs.iter()
        .filter(|other| other.id != run)
        .find_map(|other| Some((other.id, other.holds().find(|n| held.contains(n))?)))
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
        let held_back = match hold_going_on {
            Some(hold) => Some(HeldBack::Hold(hold)),
            None => (working >= input.max_runs).then_some(HeldBack::Queued),
        };
        if held_by_another {
            continue;
        }
        if let Some(why) = held_back {
            if run.failed {
                counted.push(Counted::of(run, Standing::Queued));
                out.held_back.push((run.id, why));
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
    let Some(pipeline) = input.pipeline else {
        events.sort_by_key(|event| event.at);
        out.wait = events
            .into_iter()
            .map(|event| Waits {
                event,
                why: Why::Hold(Hold::Files),
            })
            .collect();
        return out;
    };
    events.extend(due(input, pipeline, &mut out.schedules));
    events.sort_by_key(|event| event.at);

    for event in events {
        let Some(Fitting {
            n: entry,
            entry: on,
            item,
        }) = entry_for(input, pipeline, &event)
        else {
            continue;
        };
        let holder = match item {
            Some((n, _)) => counted.iter().find(|c| c.holds(n)),
            None => counted
                .iter()
                .find(|c| c.holding() && c.item.is_none() && c.entry == entry),
        };
        let waits_for = |id| match item {
            Some(_) => Why::Held(id),
            None => Why::Turn(id),
        };
        let held = match (holder, on.overlap()) {
            (None, _) => None,
            (Some(_), Overlap::Skip) => continue,
            (Some(holder), Overlap::Queue) => Some(waits_for(holder.id)),
        };
        let kept = match item {
            Some((_, observed))
                if observed.kind == ItemKind::Issue && !observed.open_blockers.is_empty() =>
            {
                Some(Why::Blocked(observed.open_blockers.clone()))
            }
            Some(_) | None => None,
        }
        .or_else(|| hold_start.map(Why::Hold))
        .or_else(|| {
            let working = counted.iter().filter(|c| c.working()).count();
            (working >= input.max_runs).then_some(Why::Queued)
        });
        if let Some(why) = held.or(kept) {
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
        counted.push(Counted {
            id: Holder::Started(out.start.len()),
            entry,
            item: number,
            on: number.into_iter().collect(),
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

/// The entry of `pipeline`'s `on` that `event` starts a run of, with its item, or
/// `None` where it starts none.
fn entry_for<'a>(
    input: &Dispatching<'a>,
    pipeline: &'a Pipeline,
    event: &Event,
) -> Option<Fitting<'a>> {
    let observed = match event.item {
        Some(n) => Some((n, input.observed.get(&n)?)),
        None => None,
    };
    let (n_entry, entry) = first_entry(pipeline, event, observed)?;
    let Some((n, item)) = observed else {
        return Some(Fitting {
            n: n_entry,
            entry,
            item: None,
        });
    };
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

/// The first entry of `pipeline`'s `on`, from 1, whose event and filter fit
/// `event`, about `item`, its number and what the store shows of it.
pub fn first_entry<'a>(
    pipeline: &'a Pipeline,
    event: &Event,
    item: Option<(Number, &ItemObserved)>,
) -> Option<(NonZeroU32, &'a Entry)> {
    let facts = Facts {
        json: &event.json,
        event: &event.facts,
        item: item.map(|(number, item)| ItemFacts {
            number,
            labels: &item.labels,
            assignees: &item.assignees,
            author: &item.author,
        }),
    };
    entries(pipeline).find(|(n, entry)| match (entry.trigger(), &event.json) {
        (Trigger::Cron(schedule), EventJson::CronFired { schedule: text, .. }) => {
            event.schedule == Some(*n) && schedule.text() == text
        }
        (Trigger::Cron(_), _) => false,
        (Trigger::Event(filter), _) => filter.fits(&facts),
    })
}

fn entries(pipeline: &Pipeline) -> impl Iterator<Item = (NonZeroU32, &Entry)> {
    (1..)
        .zip(pipeline.on())
        .filter_map(|(n, entry)| Some((NonZeroU32::new(n)?, entry)))
}

/// The events of `pipeline`'s schedules that came due by `input.now`, but for one
/// whose event still waits, each schedule's new last time put in `times`.
fn due(input: &Dispatching<'_>, pipeline: &Pipeline, times: &mut LastTimes) -> Vec<Event> {
    let mut events = Vec::new();
    for (entry, on) in entries(pipeline) {
        let Trigger::Cron(schedule) = on.trigger() else {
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
            json: EventJson::CronFired {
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
