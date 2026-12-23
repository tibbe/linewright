//! Which event starts which run, which waits and why, and which runs go on.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use crate::domain::{ItemKind, Login, Number, Openness, Timestamp};
use crate::git::CommitId;
use crate::harness::HarnessKind;
use crate::pipeline::{Entry, EntryKey, Overlap, Pipeline, Trigger};
use crate::runs::RunId;
use crate::store::events::EventFacts;
use crate::store::filters::{EventName, Facts, ItemFacts};
use crate::store::json::EventJson;

use super::{Event, Observed, RunState};

/// What the store shows of an item, as an event's start reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemObserved {
    pub kind: ObservedKind,
    pub openness: Openness,
    pub labels: Vec<String>,
    pub assignees: Vec<Login>,
    /// The open issues that block it.
    pub open_blockers: Vec<Number>,
    /// Who opened it.
    pub author: Login,
}

/// Whether an item is an issue or a pull request, with what the store shows
/// of a pull request alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ObservedKind {
    Issue,
    PullRequest {
        /// Its head commit.
        head: CommitId,
    },
}

impl ObservedKind {
    pub fn item_kind(&self) -> ItemKind {
        match self {
            ObservedKind::Issue => ItemKind::Issue,
            ObservedKind::PullRequest { .. } => ItemKind::PullRequest,
        }
    }

    /// Its head commit, where it is a pull request.
    pub fn head(&self) -> Option<&CommitId> {
        match self {
            ObservedKind::Issue => None,
            ObservedKind::PullRequest { head } => Some(head),
        }
    }
}

/// A hold, ranked as the variants are listed, the usage limits by their
/// harnesses' names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Hold {
    Drain,
    /// The usage limit of `harness`, which holds only the runs whose next
    /// session is on it.
    UsageLimit {
        harness: HarnessKind,
        resets_at: Option<Timestamp>,
    },
    /// The day's cost has reached `max-daily-cost`, until the next day
    /// begins at `until`.
    DailyCost {
        until: Timestamp,
    },
    Environment,
    /// The repository has never had files that Linewright could use.
    Files,
}

impl Hold {
    /// Whether it keeps a run from going on after a wait or a resume, and
    /// not only from starting.
    pub fn holds_going_on(self) -> bool {
        !matches!(self, Hold::DailyCost { .. } | Hold::Files)
    }

    /// Whether it holds a run whose next step is `next`.
    pub fn applies(self, next: Next) -> bool {
        match self {
            Hold::UsageLimit { harness, .. } => next == Next::Session(harness),
            Hold::Drain | Hold::DailyCost { .. } | Hold::Environment | Hold::Files => true,
        }
    }
}

/// What a run's next step is, as far as the holds go: a session, which
/// starts or goes on, on a harness, or a step that starts no session, such
/// as a wait, the run's end or outputs to make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    Session(HarnessKind),
    NoSession,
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

/// What the entries' limits count on each item.
pub type Limits = BTreeMap<Number, LimitCounts>;

/// What the entries' limits count on an item: the runs started on it and
/// the events refused on it, against when a person last acted on it, all by
/// Linewright's clock.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LimitCounts {
    /// When Linewright last saw a person act on it, `None` where it never
    /// did.
    pub acted: Option<Timestamp>,
    /// Each run started on it, by the key of the entry that started it, and
    /// when it started.
    pub runs: Vec<(EntryKey, Timestamp)>,
    /// When Linewright last refused an event through each entry on it.
    pub refused: BTreeMap<EntryKey, Timestamp>,
}

impl LimitCounts {
    /// Whether `at` is no earlier than when Linewright last saw a person act
    /// on the item.
    fn since_acted(&self, at: Timestamp) -> bool {
        self.acted.is_none_or(|acted| at >= acted)
    }

    /// Whether the entry `key` has started `limit` runs or more on the item
    /// since a person last acted on it.
    fn reached(&self, key: &EntryKey, limit: NonZeroU32) -> bool {
        let runs = self
            .runs
            .iter()
            .filter(|(of, at)| of == key && self.since_acted(*at))
            .count();
        runs >= limit.get() as usize
    }

    /// Whether an event through the entry `key` was refused on the item
    /// since a person last acted on it.
    fn refused_since_acted(&self, key: &EntryKey) -> bool {
        self.refused
            .get(key)
            .is_some_and(|at| self.since_acted(*at))
    }
}

/// A run that is about to go on: at a wait that ended, or failed and asked
/// to resume, since `at`, to `next`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ready {
    pub run: RunId,
    pub at: Timestamp,
    pub next: Next,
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
    pub waiting: &'a [WaitedEvent],
    /// The runs in flight, and each failed run of `ready`.
    pub runs: &'a [RunState],
    /// The runs that are about to go on, each one of `runs`.
    pub ready: &'a [Ready],
    /// What the store shows of each item of an event. An event whose item
    /// it lacks starts nothing.
    pub observed: &'a Observed,
    /// The holds in force.
    pub holds: &'a [Hold],
    /// What a run of each entry of `on`, from 1, does first. A run of an
    /// entry it lacks starts no session first.
    pub first_steps: &'a BTreeMap<NonZeroU32, Next>,
    /// The label that `require-label` names.
    pub require_label: Option<&'a str>,
    pub max_runs: usize,
    pub schedules: &'a LastTimes,
    /// What the entries' limits count on the items of the events. An item
    /// it lacks has no runs and no refusals to count.
    pub limits: &'a Limits,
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
    /// Every event that waits now, in the order in which they happened: of
    /// the events for one entry on one item, or for one entry without an
    /// item, only the newest.
    pub wait: Vec<Waits>,
    /// Each event that would start a run but for its entry's limit, in the
    /// order in which they happened.
    pub refused: Vec<Refusal>,
    /// Each schedule's last time, where it changed.
    pub schedules: LastTimes,
}

/// An event that starts no run, as its entry has started as many runs on
/// its item as the entry's limit since a person last acted on the item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub entry: EntryKey,
    pub item: Number,
    /// What Linewright says on the item, with `ready-for-human`, where it is
    /// the first refusal through the entry on the item since a person last
    /// acted on it: `None` otherwise.
    pub comment: Option<String>,
}

/// Why a run that a person asked to resume does not go on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeldBack {
    /// The first hold in force, by rank, that keeps the run from going on.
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
    pub entry_key: EntryKey,
    pub item: Option<Number>,
    pub pull: Option<Number>,
}

/// An event that waited after the last dispatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitedEvent {
    pub event: Event,
    /// Since when an event for its entry and item has waited.
    pub since: Timestamp,
}

impl From<Event> for WaitedEvent {
    /// The event, which waits since it happened.
    fn from(event: Event) -> WaitedEvent {
        WaitedEvent {
            since: event.at,
            event,
        }
    }
}

impl From<Waits> for WaitedEvent {
    fn from(waits: Waits) -> WaitedEvent {
        WaitedEvent {
            event: waits.event,
            since: waits.since,
        }
    }
}

/// An event that waits, and why, with what its run would do first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waits {
    pub event: Event,
    /// Since when an event for its entry and item has waited: when the
    /// first of the events that it replaced happened, or else it.
    pub since: Timestamp,
    /// The entry of `on`, from 1, whose run it would start: `None` while
    /// there is no pipeline.
    pub entry: Option<NonZeroU32>,
    pub why: Why,
    pub next: Next,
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
    /// The first hold in force, by rank, that holds its run.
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
    let hold_start = |next| first_hold(input.holds, next, false);
    let hold_going_on = |next| first_hold(input.holds, next, true);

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
        let held_back = match hold_going_on(ready.next) {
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

    let mut events: Vec<(Option<Timestamp>, Event)> = input
        .waiting
        .iter()
        .map(|waited| (Some(waited.since), waited.event.clone()))
        .chain(input.new.iter().map(|event| (None, event.clone())))
        .filter(|(_, event)| on_its_head(input.observed, event))
        .collect();
    let Some(pipeline) = input.pipeline else {
        events.sort_by_key(|(_, event)| event.at);
        out.wait = events
            .into_iter()
            .map(|(since, event)| Waits {
                since: since.unwrap_or(event.at),
                event,
                entry: None,
                why: Why::Hold(Hold::Files),
                next: Next::NoSession,
            })
            .collect();
        return out;
    };
    events.extend(
        due(input, pipeline, &mut out.schedules)
            .into_iter()
            .map(|event| (None, event)),
    );
    events.sort_by_key(|(_, event)| event.at);
    let fitted: Vec<(Option<Timestamp>, Event, Fitting<'_>)> = events
        .into_iter()
        .filter_map(|(since, event)| {
            let fitting = entry_for(input, pipeline, &event)?;
            Some((since, event, fitting))
        })
        .collect();
    let keys: Vec<(NonZeroU32, Option<Number>)> =
        fitted.iter().map(|(_, _, fitting)| fitting.key()).collect();
    let mut waiting_since: BTreeMap<(NonZeroU32, Option<Number>), Timestamp> = BTreeMap::new();
    let mut refused: BTreeSet<(EntryKey, Number)> = BTreeSet::new();

    for (i, (since, event, fitting)) in fitted.into_iter().enumerate() {
        let key = keys[i];
        if let Some(since) = since
            && keys[i + 1..].contains(&key)
        {
            let earliest = waiting_since
                .get(&key)
                .map_or(since, |&other| other.min(since));
            waiting_since.insert(key, earliest);
            continue;
        }
        let since = since.into_iter().chain(waiting_since.remove(&key)).min();
        let Fitting {
            n: entry,
            entry: on,
            item,
        } = fitting;
        let holder = match item {
            Some((n, _)) => counted.iter().find(|c| c.holds(n)),
            None => counted
                .iter()
                .find(|c| c.holding() && c.item.is_none() && c.entry == entry),
        };
        let next = input
            .first_steps
            .get(&entry)
            .copied()
            .unwrap_or(Next::NoSession);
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
                if observed.kind == ObservedKind::Issue && !observed.open_blockers.is_empty() =>
            {
                Some(Why::Blocked(observed.open_blockers.clone()))
            }
            Some(_) | None => None,
        }
        .or_else(|| hold_start(next).map(Why::Hold))
        .or_else(|| {
            let working = counted.iter().filter(|c| c.working()).count();
            (working >= input.max_runs).then_some(Why::Queued)
        });
        if let Some(why) = held.or(kept) {
            let replaced = out
                .wait
                .iter()
                .position(|older| older.entry == Some(entry) && older.event.item == event.item)
                .map(|n| out.wait.remove(n).since);
            out.wait.push(Waits {
                since: since.into_iter().chain(replaced).min().unwrap_or(event.at),
                event,
                entry: Some(entry),
                why,
                next,
            });
            continue;
        }
        if let (Some(limit), Some((n, observed))) = (on.limit(), item)
            && let Some(counts) = input.limits.get(&n)
            && counts.reached(on.key(), limit)
        {
            let entry_key = on.key();
            let first =
                !counts.refused_since_acted(entry_key) && refused.insert((entry_key.clone(), n));
            out.refused.push(Refusal {
                entry: entry_key.clone(),
                item: n,
                comment: first.then(|| limit_comment(limit, observed.kind.item_kind(), on.event())),
            });
            continue;
        }
        let (number, pull) = match item {
            Some((n, observed)) => (
                Some(n),
                (observed.kind.item_kind() == ItemKind::PullRequest).then_some(n),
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
            entry_key: on.key().clone(),
            item: number,
            pull,
        });
    }
    out
}

/// What Linewright says on an item of `kind` where an entry for `event`,
/// whose limit is `limit`, refuses an event.
fn limit_comment(limit: NonZeroU32, kind: ItemKind, event: EventName) -> String {
    let runs = match limit.get() {
        1 => "1 run".to_string(),
        n => format!("{n} runs"),
    };
    let item = match kind {
        ItemKind::Issue => "issue",
        ItemKind::PullRequest => "pull request",
    };
    let event = event.name();
    format!(
        "Linewright started {runs} on this {item} from `{event}`, which is the pipeline's \
         limit. It starts no more runs from `{event}` until a person acts on the {item}, such \
         as by commenting."
    )
}

/// Whether `event` is about no head commit, or about its pull request's
/// head commit as `observed` shows it: once another commit is the head, an
/// event about the head that it replaced starts no run.
fn on_its_head(observed: &Observed, event: &Event) -> bool {
    let (Some(head), Some(item)) = (&event.facts.head, event.item) else {
        return true;
    };
    observed
        .get(&item)
        .is_some_and(|item| item.kind.head() == Some(head))
}

/// The first by rank of `holds` that holds a run whose next step is `next`:
/// from going on after a wait, a resume or a restart where `going_on`, and
/// from starting otherwise.
pub fn first_hold(holds: &[Hold], next: Next, going_on: bool) -> Option<Hold> {
    holds
        .iter()
        .copied()
        .filter(|hold| (!going_on || hold.holds_going_on()) && hold.applies(next))
        .min()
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

impl Fitting<'_> {
    /// What at most one waiting event has: its entry, with its item where it
    /// has one.
    fn key(&self) -> (NonZeroU32, Option<Number>) {
        (self.n, self.item.map(|(n, _)| n))
    }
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

/// The events of `pipeline`'s schedules that came due by `input.now`, each
/// schedule's new last time put in `times`.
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
