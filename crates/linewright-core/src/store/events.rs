//! The store's events, derived from what changed in the store against what
//! Linewright last saw of it.

use std::collections::{BTreeMap, BTreeSet};

use chrono::TimeDelta;

use crate::checks::{Check, JobId, Settled, Settlement};
use crate::domain::{ChecksRead, Item, Login, Number, Timestamp};
use crate::git::CommitId;
use crate::store::changes::{
    BranchPush, Changes, Compared, Cursor, Happened, HeadChecks, ItemRead, PushId, PushReads,
    Reviewer, StoreIssue, StorePull, StoreReads,
};
use crate::store::filters::{self, EventName};
use crate::store::json::{
    CheckSuiteJson, ChecksCompletedJson, ChecksConclusion, CommitStatusJson, EventJson,
    FailedCheckJson, PullState, PushJson, ReviewState, WorkflowRunJson,
};
use crate::workflow_run::{AttemptId, CompletedAttempt};

/// How far before a read the next read starts: the store may show a change a
/// while after it was made, and its clock may be behind Linewright's.
pub const OVERLAP: TimeDelta = TimeDelta::minutes(2);

/// How long before the cursor a workflow run's attempt that completed, a
/// push, a check suite that completed and a commit's status are remembered
/// once seen, so that one read again is not an event again.
pub const KEPT: TimeDelta = TimeDelta::days(1);

/// Who GitHub gives as the actor of what a deleted account did
/// (<https://docs.github.com/en/site-policy/other-site-policies/github-username-policy>).
pub const GHOST: &str = "ghost";

/// What Linewright last saw of the store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Observed {
    /// `None` before Linewright first saw the repository.
    pub sight: Option<Sight>,
    pub items: BTreeMap<Number, ItemObserved>,
    /// The attempts of workflow runs seen, by when they completed, those that
    /// completed within [`KEPT`] of the cursor.
    pub attempts: BTreeMap<AttemptId, Timestamp>,
    /// The pushes, the commits in the set of commits pushed in the last 24
    /// hours, the check suites and the commits' statuses seen, each by when
    /// it happened, those that happened within [`KEPT`] of the cursor.
    pub marks: BTreeMap<Mark, Timestamp>,
    /// Each optional event that an `on` entry uses, by when one started
    /// using it: a change at or before it is no such event.
    pub heeded: BTreeMap<OptionalEvent, Timestamp>,
    /// For each pull request, each of its head commits whose checks
    /// Linewright saw settled while it was open, with how they last
    /// concluded.
    pub settled: BTreeMap<Number, BTreeMap<CommitId, ChecksConclusion>>,
}

impl Observed {
    /// Where the next read of what changed starts: `None` before Linewright
    /// first saw the repository.
    pub fn cursor(&self) -> Option<Cursor> {
        self.sight.map(|sight| sight.cursor)
    }

    /// The commits in the set of commits pushed in the last 24 hours, whose
    /// check suites and statuses can still come, each by the latest push
    /// that pushed it and joined the set ([`Observed::watches_push`]).
    pub fn watched_commits(&self) -> BTreeMap<String, Timestamp> {
        self.marks
            .iter()
            .filter_map(|(mark, at)| match mark {
                Mark::CiWatched { commit } => Some((commit.clone(), *at)),
                Mark::Push(_) | Mark::Suite(_) | Mark::Status { .. } => None,
            })
            .collect()
    }

    /// Whether the commits of a push made at `at` join the set of commits
    /// pushed in the last 24 hours, for a read begun at `now` while `on`
    /// entries use `used`: only where Linewright
    /// first saw the repository before the push, and an entry used
    /// `check_suite_completed` or `commit_status` by the time of the push.
    pub fn watches_push(&self, at: Timestamp, used: &Used, now: Timestamp) -> bool {
        let Some(sight) = self.sight else {
            return false;
        };
        let ci_since = heeded(self, used, sight.first_sight, now)
            .into_iter()
            .filter(|(event, _)| {
                matches!(
                    event,
                    OptionalEvent::CheckSuiteCompleted | OptionalEvent::CommitStatus
                )
            })
            .map(|(_, since)| since)
            .min();
        at > sight.first_sight && ci_since.is_some_and(|since| at > since)
    }

    /// Whether `push`, delivered at `arrived_at`, is compared and taken in,
    /// where `used` are the optional events that `on` entries use: only
    /// where an entry uses `push` or a CI event, and the push can be an
    /// event, as one that Linewright does not remember, made in time
    /// ([`observe`]).
    pub fn takes_delivered_push(
        &self,
        push: &BranchPush,
        arrived_at: Timestamp,
        used: &Used,
    ) -> bool {
        used.store_reads().pushes == PushReads::Compared
            && self
                .sight
                .is_some_and(|sight| in_time(push.at, sight, Read::Delivered { arrived_at }))
            && !self.marks.contains_key(&Mark::Push(push.id.clone()))
    }

    /// Whether a read of what changed reads the checks on the head of every
    /// open pull request, due or not, while `used` are the optional events
    /// that `on` entries use: on the read where Linewright starts heeding
    /// `pull_request_checks_completed`, so that checks that had settled by
    /// then are none of the event.
    pub fn reads_every_head(&self, used: &Used) -> bool {
        used.checks_completed()
            && !self
                .heeded
                .contains_key(&OptionalEvent::PullRequestChecksCompleted)
    }

    /// What a read of what changed reads beside `read`, the checks on the
    /// head of the open pull request `pull`, for them to be
    /// `pull_request_checks_completed`: `None` where they are not, and else
    /// the GitHub Actions jobs of the failed checks, in the order of the
    /// checks' names, for the excerpts of their logs. They are where they
    /// have settled with a conclusion that Linewright has not last seen
    /// them settle with on that commit, once it has seen the repository and
    /// an `on` entry used the event.
    pub fn unreported_checks(&self, pull: Number, read: &ChecksRead) -> Option<Vec<JobId>> {
        let Settlement::Settled(settled) = crate::checks::settle(read) else {
            return None;
        };
        if !self.reports_checks(pull, &settled) {
            return None;
        }
        Some(match settled {
            Settled::Success { .. } => vec![],
            Settled::Failure { failed, .. } => failed.iter().filter_map(Check::job).collect(),
        })
    }

    /// Whether `settled`, the settled checks on the head of the open pull
    /// request `pull`, are `pull_request_checks_completed`, as
    /// [`Observed::unreported_checks`] says.
    fn reports_checks(&self, pull: Number, settled: &Settled) -> bool {
        let (commit, conclusion) = concluded(settled);
        self.sight.is_some()
            && self
                .heeded
                .contains_key(&OptionalEvent::PullRequestChecksCompleted)
            && self
                .settled
                .get(&pull)
                .and_then(|commits| commits.get(commit))
                != Some(&conclusion)
    }

    /// The pushes that Linewright remembers.
    pub fn pushes(&self) -> BTreeSet<PushId> {
        self.marks
            .keys()
            .filter_map(|mark| match mark {
                Mark::Push(id) => Some(id.clone()),
                Mark::CiWatched { .. } | Mark::Suite(_) | Mark::Status { .. } => None,
            })
            .collect()
    }
}

/// What the store shows beside its items, that Linewright remembers having
/// seen.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    /// A push: seen again, at whatever time, it is the same push.
    Push(PushId),
    /// A commit in the set of commits pushed in the last 24 hours: one that
    /// a push pushed after Linewright first saw the repository, while an
    /// `on` entry used a CI event, by the time of the latest such push.
    CiWatched { commit: String },
    /// A check suite, by its ID: seen again with a later completion, it ran
    /// again.
    Suite(u64),
    /// A commit's status of one name: seen again with a later time, it was
    /// given again.
    Status { commit: String, context: String },
}

/// An event that Linewright reads the store for only while an `on` entry
/// uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum OptionalEvent {
    Push,
    PullRequestSynchronized,
    CheckSuiteCompleted,
    CommitStatus,
    WorkflowRunCompleted,
    PullRequestChecksCompleted,
}

impl OptionalEvent {
    pub const ALL: [OptionalEvent; 6] = [
        OptionalEvent::Push,
        OptionalEvent::PullRequestSynchronized,
        OptionalEvent::CheckSuiteCompleted,
        OptionalEvent::CommitStatus,
        OptionalEvent::WorkflowRunCompleted,
        OptionalEvent::PullRequestChecksCompleted,
    ];

    /// The optional event named `name`: `None` for an event that
    /// Linewright always reads the store for.
    pub fn of(name: EventName) -> Option<OptionalEvent> {
        OptionalEvent::ALL
            .into_iter()
            .find(|event| event.event() == name)
    }

    pub fn event(self) -> EventName {
        match self {
            OptionalEvent::Push => EventName::Push,
            OptionalEvent::PullRequestSynchronized => EventName::PullRequestSynchronized,
            OptionalEvent::CheckSuiteCompleted => EventName::CheckSuiteCompleted,
            OptionalEvent::CommitStatus => EventName::CommitStatus,
            OptionalEvent::WorkflowRunCompleted => EventName::WorkflowRunCompleted,
            OptionalEvent::PullRequestChecksCompleted => EventName::PullRequestChecksCompleted,
        }
    }

    /// The optional event whose name, as an `on` entry gives it, is `name`.
    pub fn from_name(name: &str) -> Option<OptionalEvent> {
        EventName::from_name(name).and_then(OptionalEvent::of)
    }
}

/// The optional events that `on` entries use, and whether an entry has a
/// `limit`, and so what a read of the store reads for them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Used {
    events: BTreeSet<OptionalEvent>,
    limits: bool,
}

impl Used {
    /// The optional events among `events`, those of the `on` entries, none
    /// of which has a `limit`.
    pub fn of(events: impl IntoIterator<Item = EventName>) -> Used {
        Used {
            events: events.into_iter().filter_map(OptionalEvent::of).collect(),
            limits: false,
        }
    }

    /// As it is, where an entry has a `limit` if `limits`: then a read
    /// lists the pushes to pull requests' branches, which a person's push
    /// is among.
    #[must_use]
    pub fn with_limits(self, limits: bool) -> Used {
        Used { limits, ..self }
    }

    pub fn contains(&self, event: OptionalEvent) -> bool {
        self.events.contains(&event)
    }

    /// Whether an event that a read of CI gives is used:
    /// `check_suite_completed`, `commit_status` or
    /// `pull_request_checks_completed`.
    pub fn ci(&self) -> bool {
        self.commits_ci() || self.checks_completed()
    }

    /// Whether an event of the check suites and statuses of commits is
    /// used: `check_suite_completed` or `commit_status`.
    pub fn commits_ci(&self) -> bool {
        self.contains(OptionalEvent::CheckSuiteCompleted)
            || self.contains(OptionalEvent::CommitStatus)
    }

    /// Whether `pull_request_checks_completed` is used.
    pub fn checks_completed(&self) -> bool {
        self.contains(OptionalEvent::PullRequestChecksCompleted)
    }

    /// What a read of what changed reads of the pushes and the workflow
    /// runs: the pushes where `push`, `check_suite_completed` or
    /// `commit_status` is used, and listed alone where only
    /// `pull_request_synchronized` is, or an entry has a `limit`; the
    /// workflow runs where
    /// `workflow_run_completed` or a CI event is used.
    pub fn store_reads(&self) -> StoreReads {
        let pushes = if self.contains(OptionalEvent::Push) || self.commits_ci() {
            PushReads::Compared
        } else if self.contains(OptionalEvent::PullRequestSynchronized) || self.limits {
            PushReads::Listed
        } else {
            PushReads::Skipped
        };
        StoreReads {
            pushes,
            attempts: self.contains(OptionalEvent::WorkflowRunCompleted) || self.ci(),
        }
    }
}

/// When Linewright first saw the repository, and where its next read of what
/// changed starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sight {
    pub first_sight: Timestamp,
    pub cursor: Cursor,
}

/// What Linewright last saw of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemObserved {
    /// The time of the latest change to the item that Linewright saw: a change
    /// before it is no event.
    pub through: Timestamp,
    /// What tells apart each change made at `through` that Linewright saw:
    /// the store stamps changes to the second, so another can come at the
    /// same time.
    pub at_through: BTreeSet<String>,
    /// For a pull request, each pair of its head commit and its base
    /// branch's commit that Linewright saw in conflict.
    pub conflicts: BTreeSet<Conflict>,
}

/// A pull request's head commit, and the commit of its base branch, that
/// conflict.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Conflict {
    pub head: String,
    pub base: String,
}

/// What [`observe`] derives events with, beside what it read.
#[derive(Clone, Copy, Debug)]
pub struct Observing<'a> {
    /// Linewright's own account.
    pub linewright: &'a Login,
    /// When the read of what changed began, by Linewright's clock.
    pub now: Timestamp,
    pub read: Read,
    /// The optional events that `on` entries use as the read begins.
    pub used: &'a Used,
}

/// What a read of the store covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    /// Everything that changed since the cursor, as [`Store::changes`] reads
    /// it: the next read starts after it.
    ///
    /// [`Store::changes`]: crate::store::Store::changes
    SinceCursor,
    /// What webhook deliveries that arrived at `arrived_at` show: the next
    /// read starts where it would have, and a change made more than
    /// [`KEPT`] before `arrived_at` is no event. Before Linewright first saw
    /// the repository, it sees nothing.
    Delivered { arrived_at: Timestamp },
}

/// Something that happened in the store, which can start a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The item that it is about: for a workflow run, the pull request that
    /// the store links to it where it links exactly one.
    pub item: Option<Item>,
    /// When it happened, or for a conflict when Linewright saw it.
    pub at: Timestamp,
    pub json: EventJson,
    pub facts: EventFacts,
}

impl Event {
    pub fn name(&self) -> EventName {
        EventName::of(&self.json)
    }
}

/// What an event says beside its JSON, that a filter reads: who caused it,
/// and what of its item it is about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventFacts {
    /// Who caused it: `None` for what no one did, such as a conflict.
    pub actor: Option<Actor>,
    /// The state of its item when Linewright read the change: `None` for an
    /// event without an item.
    pub state: Option<ItemState>,
    /// The branch that its pull request is to merge into.
    pub base: Option<String>,
    /// The paths of the files that its pull request, or its push, changes.
    pub paths: Vec<String>,
    /// The text that it adds: the title and body of an item opened, or the
    /// body of a comment or a review.
    pub new_text: Option<String>,
    /// The state of the review that it posts.
    pub review_state: Option<ReviewState>,
    /// The accounts and teams that the review it asks for is asked of.
    pub reviewers: Vec<Reviewer>,
    /// The head commit of its pull request that it reports on, for an event
    /// about one head commit, such as a conflict.
    pub head: Option<CommitId>,
}

impl EventFacts {
    /// Whether Linewright's own account caused it.
    pub fn by_linewright(&self) -> bool {
        self.actor
            .as_ref()
            .is_some_and(|actor| actor.kind == ActorKind::Linewright)
    }
}

/// Whether an item is open: an issue not closed, a pull request neither
/// merged nor closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemState {
    Open,
    Closed,
}

impl ItemState {
    pub fn from_name(name: &str) -> Option<ItemState> {
        match name {
            "open" => Some(ItemState::Open),
            "closed" => Some(ItemState::Closed),
            _ => None,
        }
    }
}

/// An account that caused an event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Actor {
    login: Login,
    kind: ActorKind,
}

/// The kind of account that caused an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActorKind {
    /// Linewright's own account, whatever its type.
    Linewright,
    /// An account whose type the store gives as a bot, which its login shows
    /// ([`Login::is_bot`]).
    Bot,
    Person,
}

impl Actor {
    /// The account `login`, given that Linewright's own is `linewright`.
    pub fn of(login: Login, linewright: &Login) -> Actor {
        let kind = if login == *linewright {
            ActorKind::Linewright
        } else if login.is_bot() {
            ActorKind::Bot
        } else {
            ActorKind::Person
        };
        Actor { login, kind }
    }

    pub fn login(&self) -> &Login {
        &self.login
    }

    pub fn kind(&self) -> ActorKind {
        self.kind
    }
}

/// What [`observe`] derives from a read of what changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    /// What Linewright has seen of the store with the read.
    pub observed: Observed,
    /// The events, in the order in which they happened.
    pub events: Vec<Event>,
    /// The items on which a person caused an issue or pull request event,
    /// whether or not an `on` entry uses the event.
    pub acted: BTreeSet<Number>,
}

/// The events that `read`, what changed in the store, shows against `seen`,
/// what Linewright last saw of it, in the order in which they happened, and
/// what Linewright has seen of the store with `read`.
///
/// An event counts when it happened after Linewright last saw its item, and
/// what it did still holds: so what is there when Linewright first sees the
/// repository is no event, a change undone before the read is none, and a
/// change read twice is one. Every such change is an event, whoever made it
/// and whatever the state of its item.
pub fn observe(seen: &Observed, read: Changes, observing: Observing<'_>) -> Observation {
    let sight = match (seen.sight, observing.read) {
        (Some(sight), Read::Delivered { .. }) => sight,
        (Some(sight), Read::SinceCursor) => Sight {
            cursor: Cursor(observing.now - OVERLAP),
            ..sight
        },
        (None, Read::Delivered { .. }) => {
            return Observation {
                observed: seen.clone(),
                events: vec![],
                acted: BTreeSet::new(),
            };
        }
        (None, Read::SinceCursor) => Sight {
            first_sight: observing.now,
            cursor: Cursor(observing.now - OVERLAP),
        },
    };
    let in_time = |at: Timestamp, before: Sight| in_time(at, before, observing.read);
    let heeded = heeded(seen, observing.used, sight.first_sight, observing.now);
    let mut observed = Observed {
        sight: Some(sight),
        items: seen.items.clone(),
        attempts: seen.attempts.clone(),
        marks: seen.marks.clone(),
        heeded,
        settled: seen.settled.clone(),
    };
    let mut events = vec![];
    for checks in &read.head_checks {
        let Settlement::Settled(settled) = crate::checks::settle(&checks.read) else {
            continue;
        };
        let pull = read.pull(checks.pull);
        if pull.is_some_and(|pull| {
            pull.json.state != PullState::Open || pull.head_commit != checks.read.head().as_str()
        }) {
            continue;
        }
        if let Some(pull) = pull
            && seen.reports_checks(checks.pull, &settled)
        {
            events.push(checks_completed(pull, &settled, checks, observing.now));
        }
        let (commit, conclusion) = concluded(&settled);
        observed
            .settled
            .entry(checks.pull)
            .or_default()
            .insert(commit.clone(), conclusion);
    }
    for item in read.items {
        let before = seen.items.get(&item.number());
        let since = SeenItem {
            through: before.map_or(sight.first_sight, |b| b.through),
            at_through: before.map(|b| &b.at_through),
        };
        let state = if item.is_open() {
            ItemState::Open
        } else {
            ItemState::Closed
        };
        let mut conflicts = before.map(|b| b.conflicts.clone()).unwrap_or_default();
        match &item {
            ItemRead::Issue(issue) => {
                if seen.sight.is_some() {
                    events.extend(issue_events(issue, state, &since, observing));
                }
            }
            ItemRead::Pull(pull) => {
                if seen.sight.is_some() {
                    events.extend(pull_events(pull, state, &since, observing));
                }
                if let Some(conflict) = conflict(pull) {
                    let seen_before = before.is_some() || pull.created_at > sight.first_sight;
                    if seen.sight.is_some() && seen_before && !conflicts.contains(&conflict) {
                        events.push(pull_event(
                            pull,
                            state,
                            observing.now,
                            None,
                            EventJson::PullRequestConflicted,
                            EventFacts {
                                head: Some(CommitId::from(conflict.head.as_str())),
                                ..EventFacts::default()
                            },
                        ));
                    }
                    conflicts.insert(conflict);
                }
            }
        }
        let (through, at_through) = seen_again(&item, &since);
        observed.items.insert(
            item.number(),
            ItemObserved {
                through,
                at_through,
                conflicts,
            },
        );
    }
    let remembered_since = sight.cursor.0 - KEPT;
    for attempt in read.attempts {
        let is_new = seen.sight.is_some_and(|before| {
            !observed.attempts.contains_key(&attempt.id) && in_time(attempt.completed_at, before)
        });
        if is_new {
            events.push(attempt_event(&attempt, observing.linewright));
        }
        observed.attempts.insert(attempt.id, attempt.completed_at);
    }
    observed
        .attempts
        .retain(|_, completed_at| *completed_at >= remembered_since);
    let mut marked = |mark: Mark, at: Timestamp| {
        let is_new = seen.sight.is_some_and(|before| {
            in_time(at, before)
                && match (&mark, observed.marks.get(&mark)) {
                    (_, None) => true,
                    (Mark::Push(_), Some(_)) => false,
                    (
                        Mark::CiWatched { .. } | Mark::Suite(_) | Mark::Status { .. },
                        Some(seen_at),
                    ) => at > *seen_at,
                }
        });
        let latest = observed.marks.entry(mark).or_insert(at);
        *latest = (*latest).max(at);
        is_new
    };
    let actor = |by: Option<&Login>| Actor::of(login(by), observing.linewright);
    for push in read.pushes {
        if seen.watches_push(push.at, observing.used, observing.now) {
            for commit in push.commits() {
                let commit = commit.clone();
                marked(Mark::CiWatched { commit }, push.at);
            }
        }
        let mark = Mark::Push(push.id.clone());
        let paths = match push.compared {
            Compared::New { paths, .. } => paths,
            Compared::Known => vec![],
        };
        if marked(mark, push.at) {
            let by = actor(push.by.as_ref());
            events.push(Event {
                item: None,
                at: push.at,
                json: EventJson::Push(PushJson {
                    branch: push.id.branch,
                    commit: push.id.after,
                    actor: by.login().clone(),
                }),
                facts: EventFacts {
                    actor: Some(by),
                    paths,
                    ..EventFacts::default()
                },
            });
        }
    }
    for suite in read.suites {
        if marked(Mark::Suite(suite.id), suite.completed_at) {
            let by = actor(suite.by.as_ref());
            events.push(Event {
                item: linked_pull(&suite.pulls),
                at: suite.completed_at,
                json: EventJson::CheckSuiteCompleted(CheckSuiteJson {
                    conclusion: suite.conclusion,
                    commit: suite.commit,
                    branch: suite.branch,
                    actor: by.login().clone(),
                }),
                facts: EventFacts {
                    actor: Some(by),
                    ..EventFacts::default()
                },
            });
        }
    }
    for status in read.statuses {
        let mark = Mark::Status {
            commit: status.commit.clone(),
            context: status.context.clone(),
        };
        if marked(mark, status.at) {
            let by = actor(status.by.as_ref());
            events.push(Event {
                item: None,
                at: status.at,
                json: EventJson::CommitStatus(CommitStatusJson {
                    state: status.state,
                    context: status.context,
                    commit: status.commit,
                    actor: by.login().clone(),
                }),
                facts: EventFacts {
                    actor: Some(by),
                    ..EventFacts::default()
                },
            });
        }
    }
    observed.marks.retain(|_, at| *at >= remembered_since);
    let acted = persons_actions(&events);
    events.retain(|event| {
        OptionalEvent::of(event.name()).is_none_or(|optional| {
            observed
                .heeded
                .get(&optional)
                .is_some_and(|since| event.at > *since)
        })
    });
    events.sort_by_key(|event| (event.at, event.item.map(Item::number)));
    Observation {
        observed,
        events,
        acted,
    }
}

/// The items on which a person caused one of `events` that is an issue or
/// pull request event.
fn persons_actions(events: &[Event]) -> BTreeSet<Number> {
    events
        .iter()
        .filter(|event| {
            matches!(
                event.name().item(),
                filters::ItemOf::Issue | filters::ItemOf::Pull
            )
        })
        .filter(|event| {
            event
                .facts
                .actor
                .as_ref()
                .is_some_and(|actor| actor.kind == ActorKind::Person)
        })
        .filter_map(|event| event.item.map(Item::number))
        .collect()
}

/// Whether a change made at `at`, that `read` shows, can be an event, given
/// `before`, what Linewright had seen of the repository: it was made after
/// Linewright first saw it, within [`KEPT`] of the cursor and, delivered,
/// within [`KEPT`] of its arrival.
fn in_time(at: Timestamp, before: Sight, read: Read) -> bool {
    at > before.first_sight
        && at >= before.cursor.0 - KEPT
        && match read {
            Read::Delivered { arrived_at } => at >= arrived_at - KEPT,
            Read::SinceCursor => true,
        }
}

/// Each optional event of `used`, by when an `on` entry started using it:
/// as `seen` has it, or for one that no entry used before, `now`, or
/// `first_sight` where Linewright had not seen the repository.
fn heeded(
    seen: &Observed,
    used: &Used,
    first_sight: Timestamp,
    now: Timestamp,
) -> BTreeMap<OptionalEvent, Timestamp> {
    let started = if seen.sight.is_some() {
        now
    } else {
        first_sight
    };
    used.events
        .iter()
        .map(|event| (*event, seen.heeded.get(event).copied().unwrap_or(started)))
        .collect()
}

/// The commit that `settled` checks are on, and how they concluded.
fn concluded(settled: &Settled) -> (&CommitId, ChecksConclusion) {
    match settled {
        Settled::Success { commit } => (commit, ChecksConclusion::Success),
        Settled::Failure { commit, .. } => (commit, ChecksConclusion::Failure),
    }
}

/// The `pull_request_checks_completed` of `pull`, the open pull request
/// whose head `checks` are on, which have `settled`, seen at `now`: each
/// failed check with the excerpt of its job's log, where it was read.
fn checks_completed(
    pull: &StorePull,
    settled: &Settled,
    checks: &HeadChecks,
    now: Timestamp,
) -> Event {
    let json = match settled {
        Settled::Success { commit } => ChecksCompletedJson::success(commit.clone()),
        Settled::Failure { commit, failed } => {
            let with_log = |check: &Check| {
                let log = check.job().and_then(|job| checks.logs.get(&job)).cloned();
                FailedCheckJson::new(check, log)
            };
            ChecksCompletedJson::failure(commit.clone(), failed.map(with_log))
        }
    };
    let head = json.commit().clone();
    pull_event(
        pull,
        ItemState::Open,
        now,
        None,
        EventJson::PullRequestChecksCompleted(json),
        EventFacts {
            head: Some(head),
            ..EventFacts::default()
        },
    )
}

/// The pair of `pull`'s head and its base's commit, where the store shows
/// them in conflict.
fn conflict(pull: &StorePull) -> Option<Conflict> {
    if pull.json.state != PullState::Open || pull.conflicting() != Some(true) {
        return None;
    }
    Some(Conflict {
        head: pull.head_commit.clone(),
        base: pull.base_commit.clone()?,
    })
}

/// What tells a change to an item apart from its other changes made at the
/// same time.
struct ChangeKey;

impl ChangeKey {
    const CREATED: &str = "created";
    const CLOSED: &str = "closed";
    const MERGED: &str = "merged";
    const REOPENED: &str = "reopened";
    const READY: &str = "ready";
    const ENQUEUED: &str = "enqueued";
    const DEQUEUED: &str = "dequeued";

    fn labeled(label: &str) -> String {
        format!("labeled {label}")
    }

    fn assigned(assignee: &Login) -> String {
        format!("assigned {assignee}")
    }

    fn comment(id: &str) -> String {
        format!("comment {id}")
    }

    fn review(id: &str) -> String {
        format!("review {id}")
    }

    fn happened(happened: &Happened) -> String {
        match happened {
            Happened::Labeled { label, .. } => ChangeKey::labeled(label),
            Happened::Assigned { assignee, .. } => ChangeKey::assigned(assignee),
            Happened::Closed { .. } => ChangeKey::CLOSED.to_string(),
            Happened::Reopened { .. } => ChangeKey::REOPENED.to_string(),
            Happened::ReadyForReview { .. } => ChangeKey::READY.to_string(),
            Happened::ReviewRequested {
                reviewer: Reviewer::Account(login),
                ..
            } => format!("review requested {login}"),
            Happened::ReviewRequested {
                reviewer: Reviewer::Team(team),
                ..
            } => format!("review requested team {team}"),
            Happened::Enqueued { .. } => ChangeKey::ENQUEUED.to_string(),
            Happened::Dequeued { .. } => ChangeKey::DEQUEUED.to_string(),
            Happened::HeadPushed { commit, .. } => format!("pushed {commit}"),
        }
    }
}

/// What Linewright saw of an item up to the read, or for an item it never
/// read, up to when it first saw the repository.
struct SeenItem<'a> {
    through: Timestamp,
    at_through: Option<&'a BTreeSet<String>>,
}

impl SeenItem<'_> {
    /// Whether the change `key`, made at `at`, is one that Linewright has not
    /// seen.
    fn is_new(&self, at: Timestamp, key: &str) -> bool {
        at > self.through
            || at == self.through && self.at_through.is_some_and(|seen| !seen.contains(key))
    }
}

/// Each change that `item` shows, with when it was made.
fn changes(item: &ItemRead) -> Vec<(Timestamp, String)> {
    match item {
        ItemRead::Issue(issue) => issue
            .timeline
            .iter()
            .map(|happened| (happened.at(), ChangeKey::happened(happened)))
            .chain([(issue.created_at, ChangeKey::CREATED.to_string())])
            .chain(
                issue
                    .json
                    .comments
                    .iter()
                    .map(|c| (c.created_at, ChangeKey::comment(&c.id))),
            )
            .collect(),
        ItemRead::Pull(pull) => pull
            .timeline
            .iter()
            .map(|happened| (happened.at(), ChangeKey::happened(happened)))
            .chain([(pull.created_at, ChangeKey::CREATED.to_string())])
            .chain(
                pull.json
                    .comments
                    .iter()
                    .map(|c| (c.created_at, ChangeKey::comment(&c.id))),
            )
            .chain(
                pull.json
                    .reviews
                    .iter()
                    .map(|r| (r.created_at, ChangeKey::review(&r.id))),
            )
            .chain(
                pull.merged
                    .as_ref()
                    .map(|m| (m.at, ChangeKey::MERGED.to_string())),
            )
            .collect(),
    }
}

/// What Linewright has seen of `item`, which it saw up to `since`: the time
/// of its latest change, and the keys of the changes made then.
fn seen_again(item: &ItemRead, since: &SeenItem<'_>) -> (Timestamp, BTreeSet<String>) {
    let changes = changes(item);
    let through = changes
        .iter()
        .map(|(at, _)| *at)
        .chain([since.through])
        .max()
        .expect("there is the time seen through");
    let mut at_through: BTreeSet<String> = match since.at_through {
        Some(seen) if since.through == through => seen.clone(),
        Some(_) | None => BTreeSet::new(),
    };
    at_through.extend(
        changes
            .into_iter()
            .filter(|(at, _)| *at == through)
            .map(|(_, key)| key),
    );
    (through, at_through)
}

fn login(by: Option<&Login>) -> Login {
    by.cloned().unwrap_or_else(|| Login::new(GHOST))
}

/// The latest of `timeline`'s changes that `matching` picks.
fn latest(timeline: &[Happened], matching: impl Fn(&Happened) -> bool) -> Option<&Happened> {
    timeline.iter().rev().find(|happened| matching(happened))
}

/// The title and body of an item, as the text that opening it adds.
fn opened_text(title: &str, body: &str) -> String {
    format!("{title}\n\n{body}")
}

fn issue_events(
    issue: &StoreIssue,
    state: ItemState,
    since: &SeenItem<'_>,
    observing: Observing<'_>,
) -> Vec<Event> {
    let json = &issue.json;
    let linewright = observing.linewright;
    let event = |at, by: Login, new_text: Option<String>, event| Event {
        item: Some(Item::Issue(json.number)),
        at,
        json: event,
        facts: EventFacts {
            actor: Some(Actor::of(by, linewright)),
            state: Some(state),
            new_text,
            ..EventFacts::default()
        },
    };
    let mut events = vec![];
    let mentioned = |at, by: &Login, text: &str| {
        mentions_any(text).then(|| {
            event(
                at,
                by.clone(),
                Some(text.to_string()),
                EventJson::IssueMentioned { actor: by.clone() },
            )
        })
    };
    if since.is_new(issue.created_at, ChangeKey::CREATED) {
        let text = opened_text(&json.title, &json.body);
        events.push(event(
            issue.created_at,
            json.author.clone(),
            Some(text.clone()),
            EventJson::IssueCreated {
                actor: json.author.clone(),
            },
        ));
        events.extend(mentioned(issue.created_at, &json.author, &text));
    }
    for label in &json.labels {
        let labeling = latest(&issue.timeline, |happened| {
            matches!(happened, Happened::Labeled { label: given, .. }
                if given.eq_ignore_ascii_case(label))
        });
        let Some(happened) = labeling else {
            continue;
        };
        if since.is_new(happened.at(), &ChangeKey::happened(happened)) {
            let by = login(happened.by());
            events.push(event(
                happened.at(),
                by.clone(),
                None,
                EventJson::IssueLabeled {
                    label: label.clone(),
                    actor: by,
                },
            ));
        }
    }
    for assignee in &issue.assignees {
        let assignment = latest(
            &issue.timeline,
            |happened| matches!(happened, Happened::Assigned { assignee: given, .. } if given == assignee),
        );
        if let Some(happened) = assignment
            && since.is_new(happened.at(), &ChangeKey::happened(happened))
        {
            let by = login(happened.by());
            events.push(event(
                happened.at(),
                by.clone(),
                None,
                EventJson::IssueAssigned { actor: by },
            ));
        }
    }
    for comment in &json.comments {
        if since.is_new(comment.created_at, &ChangeKey::comment(&comment.id)) {
            events.push(event(
                comment.created_at,
                comment.author.clone(),
                Some(comment.body.clone()),
                EventJson::IssueCommented {
                    actor: comment.author.clone(),
                },
            ));
            events.extend(mentioned(
                comment.created_at,
                &comment.author,
                &comment.body,
            ));
        }
    }
    if state == ItemState::Closed
        && let Some(closing) = latest(&issue.timeline, |h| matches!(h, Happened::Closed { .. }))
        && since.is_new(closing.at(), ChangeKey::CLOSED)
    {
        let by = login(closing.by());
        events.push(event(
            closing.at(),
            by.clone(),
            None,
            EventJson::IssueClosed { actor: by },
        ));
    }
    events
}

/// The event `json` on `pull`, in `state`, at `at`, that `by` caused, with
/// `facts` beside the pull request's own.
fn pull_event(
    pull: &StorePull,
    state: ItemState,
    at: Timestamp,
    by: Option<Actor>,
    json: EventJson,
    facts: EventFacts,
) -> Event {
    Event {
        item: Some(Item::Pull(pull.json.number)),
        at,
        json,
        facts: EventFacts {
            actor: by,
            state: Some(state),
            base: Some(pull.json.base.clone()),
            paths: pull.paths.clone(),
            ..facts
        },
    }
}

/// The events derived of one pull request, as they are found.
struct PullEvents<'a> {
    pull: &'a StorePull,
    state: ItemState,
    linewright: &'a Login,
    events: Vec<Event>,
}

impl PullEvents<'_> {
    /// Adds the event `json` at `at`, that `by` caused, with `facts`.
    fn add(&mut self, at: Timestamp, by: &Login, json: EventJson, facts: EventFacts) {
        let actor = Some(Actor::of(by.clone(), self.linewright));
        self.events
            .push(pull_event(self.pull, self.state, at, actor, json, facts));
    }

    /// Adds the event that `json_of` gives who made `happened`, a change of
    /// the pull request's timeline, with `facts`.
    fn happened(
        &mut self,
        happened: &Happened,
        json_of: fn(Login) -> EventJson,
        facts: EventFacts,
    ) {
        let by = login(happened.by());
        self.add(happened.at(), &by, json_of(by.clone()), facts);
    }

    /// Adds `pull_request_mentioned`, where `text`, which `by` added at `at`,
    /// mentions an account or a team.
    fn mentioned(&mut self, at: Timestamp, by: &Login, text: &str) {
        if mentions_any(text) {
            let json = EventJson::PullRequestMentioned { actor: by.clone() };
            self.add(at, by, json, text_facts(text));
        }
    }
}

/// What an event that adds `text` says of it.
fn text_facts(text: &str) -> EventFacts {
    EventFacts {
        new_text: Some(text.to_string()),
        ..EventFacts::default()
    }
}

/// The text of a review: its `body`, then its `comments`' bodies, each on
/// lines of its own, a blank one left out.
fn review_text(body: &str, comments: &[String]) -> String {
    let parts = std::iter::once(body).chain(comments.iter().map(String::as_str));
    parts
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn pull_events(
    pull: &StorePull,
    state: ItemState,
    since: &SeenItem<'_>,
    observing: Observing<'_>,
) -> Vec<Event> {
    let json = &pull.json;
    let mut found = PullEvents {
        pull,
        state,
        linewright: observing.linewright,
        events: vec![],
    };
    let opened = opened_text(&json.title, &json.body);
    if since.is_new(pull.created_at, ChangeKey::CREATED) {
        let author = &json.author;
        let opening = EventJson::PullRequestOpened {
            actor: author.clone(),
        };
        found.add(pull.created_at, author, opening, text_facts(&opened));
        found.mentioned(pull.created_at, author, &opened);
    }
    for comment in &json.comments {
        if since.is_new(comment.created_at, &ChangeKey::comment(&comment.id)) {
            let commented = EventJson::PullRequestCommented {
                actor: comment.author.clone(),
            };
            let facts = text_facts(&comment.body);
            found.add(comment.created_at, &comment.author, commented, facts);
            found.mentioned(comment.created_at, &comment.author, &comment.body);
        }
    }
    for review in &json.reviews {
        if since.is_new(review.created_at, &ChangeKey::review(&review.id)) {
            let reviewed = EventJson::PullRequestReviewSubmitted {
                actor: review.author.clone(),
            };
            let text = review_text(
                &review.body,
                pull.review_comments
                    .get(&review.id)
                    .map_or(&[], Vec::as_slice),
            );
            let facts = EventFacts {
                review_state: Some(review.state),
                ..text_facts(&text)
            };
            found.add(review.created_at, &review.author, reviewed, facts);
            found.mentioned(review.created_at, &review.author, &text);
        }
    }
    let is_new = |happened: &&Happened| since.is_new(happened.at(), &ChangeKey::happened(happened));
    for label in &pull.labels {
        let labeling = latest(&pull.timeline, |happened| {
            matches!(happened, Happened::Labeled { label: given, .. }
                if given.eq_ignore_ascii_case(label))
        });
        if let Some(happened) = labeling.filter(is_new) {
            let by = login(happened.by());
            let labeled = EventJson::PullRequestLabeled {
                label: label.clone(),
                actor: by.clone(),
            };
            found.add(happened.at(), &by, labeled, EventFacts::default());
        }
    }
    for assignee in &pull.assignees {
        let assignment = latest(
            &pull.timeline,
            |happened| matches!(happened, Happened::Assigned { assignee: given, .. } if given == assignee),
        );
        if let Some(happened) = assignment.filter(is_new) {
            let assigned = |actor| EventJson::PullRequestAssigned { actor };
            found.happened(happened, assigned, EventFacts::default());
        }
    }
    let open = json.state == PullState::Open;
    let reopening = latest(&pull.timeline, |h| matches!(h, Happened::Reopened { .. }));
    if open && let Some(happened) = reopening.filter(is_new) {
        let reopened = |actor| EventJson::PullRequestReopened { actor };
        found.happened(happened, reopened, text_facts(&opened));
    }
    let readying = latest(&pull.timeline, |h| {
        matches!(h, Happened::ReadyForReview { .. })
    });
    if open
        && !json.is_draft
        && let Some(happened) = readying.filter(is_new)
    {
        let ready = |actor| EventJson::PullRequestReady { actor };
        found.happened(happened, ready, text_facts(&opened));
    }
    let ended_at = match (&pull.merged, json.state) {
        (_, PullState::Open) => None,
        (Some(merged), _) => Some(merged.at),
        (None, _) => {
            latest(&pull.timeline, |h| matches!(h, Happened::Closed { .. })).map(Happened::at)
        }
    };
    for happened in pull.timeline.iter().filter(is_new) {
        match happened {
            Happened::HeadPushed { at, .. } if ended_at.is_none_or(|ended| *at <= ended) => {
                let synchronized = |actor| EventJson::PullRequestSynchronized { actor };
                found.happened(happened, synchronized, EventFacts::default());
            }
            Happened::ReviewRequested { reviewer, at, .. }
                if request_holds(pull, reviewer, *at) =>
            {
                let facts = EventFacts {
                    reviewers: vec![reviewer.clone()],
                    ..EventFacts::default()
                };
                let requested = |actor| EventJson::PullRequestReviewRequested { actor };
                found.happened(happened, requested, facts);
            }
            Happened::ReviewRequested { .. }
            | Happened::HeadPushed { .. }
            | Happened::Labeled { .. }
            | Happened::Assigned { .. }
            | Happened::Closed { .. }
            | Happened::Reopened { .. }
            | Happened::ReadyForReview { .. }
            | Happened::Enqueued { .. }
            | Happened::Dequeued { .. } => {}
        }
    }
    let queued = latest(&pull.timeline, |h| {
        matches!(h, Happened::Enqueued { .. } | Happened::Dequeued { .. })
    });
    if let Some(happened) = queued.filter(is_new) {
        let of: fn(Login) -> EventJson = if matches!(happened, Happened::Enqueued { .. }) {
            |actor| EventJson::PullRequestEnqueued { actor }
        } else {
            |actor| EventJson::PullRequestDequeued { actor }
        };
        found.happened(happened, of, EventFacts::default());
    }
    if let Some(merged) = &pull.merged
        && since.is_new(merged.at, ChangeKey::MERGED)
    {
        let by = login(merged.by.as_ref());
        let merging = EventJson::PullRequestMerged { actor: by.clone() };
        found.add(merged.at, &by, merging, EventFacts::default());
    }
    let closing = latest(&pull.timeline, |h| matches!(h, Happened::Closed { .. }));
    if json.state == PullState::Closed
        && let Some(happened) = closing.filter(is_new)
    {
        let closed = |actor| EventJson::PullRequestClosed { actor };
        found.happened(happened, closed, EventFacts::default());
    }
    found.events
}

/// The pull request that the store links to a check suite or a workflow
/// run, where it links exactly one.
fn linked_pull(pulls: &[Number]) -> Option<Item> {
    match pulls {
        [one] => Some(Item::Pull(*one)),
        _ => None,
    }
}

/// Whether the review asked of `reviewer` at `at` holds: it is the latest
/// asked of `reviewer`, and is still asked or the account has reviewed since.
fn request_holds(pull: &StorePull, reviewer: &Reviewer, at: Timestamp) -> bool {
    let asked_again = pull.timeline.iter().any(|happened| {
        matches!(happened, Happened::ReviewRequested { reviewer: again, at: then, .. }
            if again == reviewer && *then > at)
    });
    let answered = matches!(reviewer, Reviewer::Account(login)
        if pull.json.reviews.iter().any(|r| r.author == *login && r.created_at >= at));
    !asked_again && (pull.requested.contains(reviewer) || answered)
}

/// Whether `text` mentions an account or a team.
fn mentions_any(text: &str) -> bool {
    !filters::mentions(text).is_empty()
}

fn attempt_event(attempt: &CompletedAttempt, linewright: &Login) -> Event {
    Event {
        item: linked_pull(&attempt.pulls),
        at: attempt.completed_at,
        json: EventJson::WorkflowRunCompleted(WorkflowRunJson {
            workflow: attempt.workflow.clone(),
            attempt: attempt.id.attempt,
            conclusion: attempt.conclusion.clone(),
            commit: attempt.commit.clone(),
            url: attempt.link.clone(),
            branch: attempt.branch.clone(),
            actor: attempt.actor.clone(),
        }),
        facts: EventFacts {
            actor: Some(Actor::of(attempt.actor.clone(), linewright)),
            ..EventFacts::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use chrono::TimeZone as _;
    use serde_json::json;

    use super::*;
    use crate::checks::{Check, JobId};
    use crate::domain::Openness;
    use crate::domain::{CheckState, ChecksRead, Required};
    use crate::store::changes::{MergeState, Mergeable, Merged, PushRead, StatusRead, SuiteRead};
    use crate::store::json::{
        CommentJson, IssueJson, IssueState, NonEmpty, PullFieldsJson, ReviewJson, StatusState,
        ThreadJson,
    };
    use crate::store::schemas;
    use crate::testing::job_check;
    use crate::workflow_run::{AttemptConclusion, Conclusion, WorkflowRunId};

    const LINEWRIGHT: &str = "linewright";
    const HEAD: &str = "5ff00348cb5a392276a772be09ca518186fc4e3e";
    const BASE: &str = "0123456789abcdef0123456789abcdef01234567";

    fn at(hour: u32, minute: u32) -> Timestamp {
        chrono::Utc
            .with_ymd_and_hms(2026, 12, 1, hour, minute, 0)
            .unwrap()
    }

    fn login(name: &str) -> Login {
        Login::new(name)
    }

    fn comment(id: &str, author: &str, time: Timestamp) -> CommentJson {
        CommentJson {
            id: id.into(),
            url: format!("https://github.com/owner/widgets/issues/42#issuecomment-{id}"),
            author: login(author),
            body: format!("Comment {id}."),
            created_at: time,
        }
    }

    /// Issue #42, opened by alice at 8:00 and last updated then.
    fn issue() -> StoreIssue {
        StoreIssue {
            json: IssueJson {
                number: Number(42),
                url: "https://github.com/owner/widgets/issues/42".into(),
                state: IssueState::Open,
                title: "Export fails".into(),
                body: "Exporting a large report fails.".into(),
                author: login("alice"),
                labels: vec![],
                parent: None,
                comments: vec![],
            },
            created_at: at(8, 0),
            updated_at: at(8, 0),
            openness: Openness::Open,
            assignees: vec![],
            timeline: vec![],
        }
    }

    fn labeled(mut issue: StoreIssue, label: &str, by: &str, time: Timestamp) -> StoreIssue {
        issue.json.labels.push(label.into());
        issue.timeline.push(Happened::Labeled {
            label: label.into(),
            by: Some(login(by)),
            at: time,
        });
        issue.updated_at = issue.updated_at.max(time);
        issue
    }

    fn unlabeled(mut issue: StoreIssue, label: &str, time: Timestamp) -> StoreIssue {
        issue.json.labels.retain(|l| l != label);
        issue.updated_at = issue.updated_at.max(time);
        issue
    }

    fn assigned(mut issue: StoreIssue, assignee: &str, by: &str, time: Timestamp) -> StoreIssue {
        issue.assignees.push(login(assignee));
        issue.timeline.push(Happened::Assigned {
            assignee: login(assignee),
            by: Some(login(by)),
            at: time,
        });
        issue.updated_at = issue.updated_at.max(time);
        issue
    }

    fn commented(mut issue: StoreIssue, id: &str, by: &str, time: Timestamp) -> StoreIssue {
        issue.json.comments.push(comment(id, by, time));
        issue.updated_at = issue.updated_at.max(time);
        issue
    }

    /// Linewright's pull request #50, opened at 9:00, open and mergeable.
    fn pull() -> StorePull {
        StorePull {
            json: PullFieldsJson {
                number: Number(50),
                url: "https://github.com/owner/widgets/pull/50".into(),
                state: PullState::Open,
                is_draft: false,
                title: "Stream the export".into(),
                body: "It streams the report.".into(),
                author: login(LINEWRIGHT),
                head: "linewright/42-export-fails".into(),
                base: "main".into(),
                comments: vec![],
                reviews: vec![],
                threads: vec![],
            },
            created_at: at(9, 0),
            updated_at: at(9, 0),
            openness: Openness::Open,
            assignees: vec![login(LINEWRIGHT)],
            labels: vec![],
            head_commit: HEAD.into(),
            base_commit: Some(BASE.into()),
            paths: vec!["docs/specs/store.md".into(), "src/export.rs".into()],
            timeline: vec![],
            merged: None,
            mergeable: Mergeable::Mergeable,
            merge_state: MergeState::Clean,
            approvals: vec![],
            review_threads: vec![],
            review_comments: BTreeMap::new(),
            requested: vec![],
        }
    }

    fn review(id: &str, by: &str, state: ReviewState, body: &str, time: Timestamp) -> ReviewJson {
        ReviewJson {
            id: id.into(),
            author: login(by),
            state,
            body: body.into(),
            created_at: time,
        }
    }

    fn thread(id: &str, comments: Vec<CommentJson>) -> ThreadJson {
        ThreadJson {
            id: id.into(),
            path: "src/export.rs".into(),
            line: NonZeroU32::new(12),
            outdated: false,
            comments: NonEmpty::from_vec(comments).unwrap(),
        }
    }

    fn conflicting(mut pull: StorePull) -> StorePull {
        pull.mergeable = Mergeable::Conflicting;
        pull.merge_state = MergeState::Dirty;
        pull
    }

    fn issue_read(issue: StoreIssue) -> ItemRead {
        ItemRead::Issue(Box::new(issue))
    }

    fn pull_read(pull: StorePull) -> ItemRead {
        ItemRead::Pull(Box::new(pull))
    }

    fn items(items: Vec<ItemRead>) -> Changes {
        Changes {
            items,
            ..Changes::default()
        }
    }

    fn attempt(run: u64, attempt: u32, completed_at: Timestamp) -> CompletedAttempt {
        CompletedAttempt {
            id: AttemptId {
                run: WorkflowRunId(run),
                attempt: NonZeroU32::new(attempt).unwrap(),
            },
            workflow: "CI".into(),
            run_created_at: at(8, 0),
            completed_at,
            conclusion: AttemptConclusion::Known(Conclusion::Failure),
            branch: Some("main".into()),
            commit: "5ff00348cb5a392276a772be09ca518186fc4e3e".into(),
            link: format!("https://github.com/owner/widgets/actions/runs/{run}/attempts/{attempt}"),
            actor: login("alice"),
            pulls: vec![],
        }
    }

    /// Linewright and what it has seen, which polls the store one read after
    /// another.
    struct Linewright {
        seen: Observed,
        used: Used,
        /// What the last read showed of the people's actions.
        acted: BTreeSet<Number>,
    }

    impl Linewright {
        fn new() -> Linewright {
            Linewright {
                seen: Observed::default(),
                used: Used::of(OptionalEvent::ALL.map(OptionalEvent::event)),
                acted: BTreeSet::new(),
            }
        }

        /// The first poll, which reads `read` at 10:00.
        fn first_sight(read: Changes) -> Linewright {
            let mut linewright = Linewright::new();
            let events = linewright.poll(at(10, 0), read);
            assert_eq!(events, [], "first sight gives no event");
            linewright
        }

        fn poll(&mut self, now: Timestamp, read: Changes) -> Vec<Event> {
            self.read(now, read, Read::SinceCursor)
        }

        /// Takes in `read`, what a delivery that arrived at `arrived_at`
        /// shows, a minute after it arrived.
        fn deliver(&mut self, arrived_at: Timestamp, read: Changes) -> Vec<Event> {
            self.read(
                arrived_at + TimeDelta::minutes(1),
                read,
                Read::Delivered { arrived_at },
            )
        }

        fn read(&mut self, now: Timestamp, read: Changes, scope: Read) -> Vec<Event> {
            let linewright = login(LINEWRIGHT);
            let Observation {
                observed: seen,
                events,
                acted,
            } = observe(
                &self.seen,
                read,
                Observing {
                    linewright: &linewright,
                    now,
                    read: scope,
                    used: &self.used,
                },
            );
            self.seen = seen;
            self.acted = acted;
            for event in &events {
                assert_valid(&event.json);
            }
            events
        }
    }

    /// Asserts that `event` matches `store/event.schema.json`.
    fn assert_valid(event: &EventJson) {
        let validator = schemas::validator(&json!({"$ref": "linewright:event"})).unwrap();
        let value = serde_json::to_value(event).unwrap();
        let errors: Vec<String> = validator
            .iter_errors(&value)
            .map(|e| e.to_string())
            .collect();
        assert!(errors.is_empty(), "{errors:?}\n{value}");
    }

    fn actors(events: &[Event]) -> Vec<Option<(&str, ActorKind)>> {
        events
            .iter()
            .map(|e| {
                e.facts
                    .actor
                    .as_ref()
                    .map(|actor| (actor.login().as_str(), actor.kind()))
            })
            .collect()
    }

    fn jsons(events: &[Event]) -> Vec<serde_json::Value> {
        events
            .iter()
            .map(|e| serde_json::to_value(&e.json).unwrap())
            .collect()
    }

    #[test_log::test]
    fn what_is_there_at_first_sight_is_no_event() {
        let there = labeled(issue(), "ready-for-agent", "alice", at(9, 0));
        let there = commented(there, "1", "bob", at(9, 30));
        let mut linewright = Linewright::first_sight(items(vec![issue_read(there.clone())]));

        let events = linewright.poll(at(10, 5), items(vec![issue_read(there)]));

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn a_label_given_after_first_sight_is_issue_labeled_with_its_label_and_actor() {
        let mut linewright = Linewright::first_sight(items(vec![issue_read(issue())]));
        let read = labeled(issue(), "ready-for-agent", "alice", at(10, 2));

        let events = linewright.poll(at(10, 5), items(vec![issue_read(read)]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "issue_labeled", "label": "ready-for-agent", "actor": "alice"})]
        );
        assert_eq!(events[0].item, Some(Item::Issue(Number(42))));
        assert_eq!(events[0].at, at(10, 2));
        assert_eq!(actors(&events), [Some(("alice", ActorKind::Person))]);
    }

    #[test_log::test]
    fn a_label_added_and_removed_between_polls_is_no_event() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let read = unlabeled(
            labeled(issue(), "ready-for-agent", "alice", at(10, 2)),
            "ready-for-agent",
            at(10, 3),
        );

        let events = linewright.poll(at(10, 5), items(vec![issue_read(read)]));

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn the_same_change_read_twice_is_one_event() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let read = labeled(issue(), "ready-for-agent", "alice", at(10, 2));

        let first = linewright.poll(at(10, 5), items(vec![issue_read(read.clone())]));
        let again = linewright.poll(at(10, 6), items(vec![issue_read(read)]));

        assert_eq!(
            jsons(&first),
            [json!({"event": "issue_labeled", "label": "ready-for-agent", "actor": "alice"})]
        );
        assert_eq!(again, []);
    }

    #[test_log::test]
    fn a_label_given_again_after_its_removal_is_an_event_again() {
        let had = labeled(issue(), "ready-for-agent", "alice", at(9, 0));
        let mut linewright = Linewright::first_sight(items(vec![issue_read(had.clone())]));
        let again = labeled(
            unlabeled(had, "ready-for-agent", at(10, 1)),
            "ready-for-agent",
            "bob",
            at(10, 2),
        );

        let events = linewright.poll(at(10, 5), items(vec![issue_read(again)]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "issue_labeled", "label": "ready-for-agent", "actor": "bob"})]
        );
    }

    #[test_log::test]
    fn linewrights_own_changes_are_events_with_linewright_as_their_actor() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let labeled_by_linewright = labeled(issue(), "ready-for-human", LINEWRIGHT, at(10, 1));
        let mut assigned_itself = assigned(issue(), LINEWRIGHT, LINEWRIGHT, at(10, 2));
        assigned_itself.json.number = Number(43);
        let mut commented_itself = commented(issue(), "1", LINEWRIGHT, at(10, 3));
        commented_itself.json.number = Number(44);

        let events = linewright.poll(
            at(10, 5),
            items(vec![
                issue_read(labeled_by_linewright),
                issue_read(assigned_itself),
                issue_read(commented_itself),
            ]),
        );

        let names: Vec<EventName> = events.iter().map(Event::name).collect();
        assert_eq!(
            names,
            [
                EventName::IssueLabeled,
                EventName::IssueAssigned,
                EventName::IssueCommented,
            ]
        );
        assert_eq!(
            actors(&events),
            [Some((LINEWRIGHT, ActorKind::Linewright)); 3]
        );
    }

    #[test_log::test]
    fn an_issue_opened_after_first_sight_is_issue_created_by_its_author_with_its_text() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let mut opened = labeled(issue(), "needs-triage", "alice", at(10, 2));
        opened.created_at = at(10, 2);

        let events = linewright.poll(at(10, 5), items(vec![issue_read(opened)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "issue_created", "actor": "alice"}),
                json!({"event": "issue_labeled", "label": "needs-triage", "actor": "alice"}),
            ]
        );
        assert_eq!(
            events[0].facts.new_text.as_deref(),
            Some("Export fails\n\nExporting a large report fails.")
        );
        assert_eq!(events[0].facts.state, Some(ItemState::Open));
    }

    #[test_log::test]
    fn an_assignment_of_any_account_is_issue_assigned_with_who_assigned_it() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let by_alice = assigned(issue(), LINEWRIGHT, "alice", at(10, 2));
        let mut someone_else = assigned(issue(), "bob", "carol", at(10, 3));
        someone_else.json.number = Number(44);

        let events = linewright.poll(
            at(10, 5),
            items(vec![issue_read(by_alice), issue_read(someone_else)]),
        );

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "issue_assigned", "actor": "alice"}),
                json!({"event": "issue_assigned", "actor": "carol"}),
            ]
        );
        assert_eq!(events[0].item, Some(Item::Issue(Number(42))));
        assert_eq!(events[1].item, Some(Item::Issue(Number(44))));
    }

    #[test_log::test]
    fn an_assignment_undone_before_the_poll_is_no_event() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let mut undone = assigned(issue(), LINEWRIGHT, "alice", at(10, 2));
        undone.assignees.clear();

        let events = linewright.poll(at(10, 5), items(vec![issue_read(undone)]));

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn each_new_comment_is_issue_commented_by_its_author_with_its_body() {
        let old = commented(issue(), "1", "bob", at(9, 0));
        let mut linewright = Linewright::first_sight(items(vec![issue_read(old.clone())]));
        let read = commented(old, "2", LINEWRIGHT, at(10, 1));
        let read = commented(read, "3", "carol", at(10, 2));

        let events = linewright.poll(at(10, 5), items(vec![issue_read(read)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "issue_commented", "actor": "linewright"}),
                json!({"event": "issue_commented", "actor": "carol"}),
            ]
        );
        assert_eq!(events[1].facts.new_text.as_deref(), Some("Comment 3."));
        assert_eq!(
            actors(&events),
            [
                Some((LINEWRIGHT, ActorKind::Linewright)),
                Some(("carol", ActorKind::Person)),
            ]
        );
    }

    fn closed(mut issue: StoreIssue, by: &str, time: Timestamp) -> StoreIssue {
        issue.json.state = IssueState::Closed;
        issue.openness = Openness::Closed { at: time };
        issue.timeline.push(Happened::Closed {
            by: Some(login(by)),
            at: time,
        });
        issue.updated_at = issue.updated_at.max(time);
        issue
    }

    #[test_log::test]
    fn an_issue_closed_is_issue_closed_by_who_closed_it_and_one_opened_again_is_none() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let mut reopened = closed(issue(), "bob", at(10, 1));
        reopened.json.number = Number(43);
        reopened.json.state = IssueState::Open;
        reopened.openness = Openness::Open;

        let events = linewright.poll(
            at(10, 5),
            items(vec![
                issue_read(closed(issue(), "alice", at(10, 2))),
                issue_read(reopened),
            ]),
        );

        assert_eq!(
            jsons(&events),
            [json!({"event": "issue_closed", "actor": "alice"})]
        );
        assert_eq!(events[0].item, Some(Item::Issue(Number(42))));
        assert_eq!(events[0].facts.state, Some(ItemState::Closed));
    }

    #[test_log::test]
    fn a_change_to_a_closed_issue_is_an_event_with_who_made_it() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let mut closed = commented(issue(), "1", "bob", at(10, 2));
        closed.json.state = IssueState::Closed;
        closed.openness = Openness::Closed {
            at: closed.updated_at,
        };
        let closed = labeled(closed, "ready-for-agent", "alice", at(10, 3));

        let events = linewright.poll(at(10, 5), items(vec![issue_read(closed)]));

        let names: Vec<EventName> = events.iter().map(Event::name).collect();
        assert_eq!(names, [EventName::IssueCommented, EventName::IssueLabeled]);
        assert_eq!(
            actors(&events),
            [
                Some(("bob", ActorKind::Person)),
                Some(("alice", ActorKind::Person)),
            ]
        );
        let states: Vec<Option<ItemState>> = events.iter().map(|e| e.facts.state).collect();
        assert_eq!(states, [Some(ItemState::Closed); 2]);
    }

    fn merged(mut pull: StorePull, by: &str, time: Timestamp) -> StorePull {
        pull.json.state = PullState::Merged;
        pull.openness = Openness::Closed { at: time };
        pull.merged = Some(Merged {
            at: time,
            by: Some(login(by)),
        });
        pull.updated_at = time;
        pull
    }

    #[test_log::test]
    fn a_merge_is_pull_request_merged_with_its_base_its_paths_and_who_merged_it() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut peoples = merged(pull(), "alice", at(10, 2));
        peoples.json.number = Number(51);
        peoples.json.author = login("alice");
        let mut elsewhere = merged(pull(), "alice", at(10, 2));
        elsewhere.json.number = Number(52);
        elsewhere.json.base = "release".into();

        let events = linewright.poll(
            at(10, 5),
            items(vec![
                pull_read(merged(pull(), LINEWRIGHT, at(10, 1))),
                pull_read(peoples),
                pull_read(elsewhere),
            ]),
        );

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_merged", "actor": "linewright"}),
                json!({"event": "pull_request_merged", "actor": "alice"}),
                json!({"event": "pull_request_merged", "actor": "alice"}),
            ]
        );
        assert_eq!(events[0].item, Some(Item::Pull(Number(50))));
        assert_eq!(
            events[1].facts.paths,
            ["docs/specs/store.md", "src/export.rs"]
        );
        assert_eq!(events[1].facts.state, Some(ItemState::Closed));
        let bases: Vec<Option<&str>> = events.iter().map(|e| e.facts.base.as_deref()).collect();
        assert_eq!(bases, [Some("main"), Some("main"), Some("release")]);
    }

    #[test_log::test]
    fn a_pull_request_opened_is_pull_request_opened_and_one_closed_is_pull_request_closed() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut opened = pull();
        opened.json.number = Number(51);
        opened.json.author = login("alice");
        opened.created_at = at(10, 1);
        let mut closed = pull();
        closed.json.state = PullState::Closed;
        closed.openness = Openness::Closed {
            at: closed.updated_at,
        };
        closed.timeline = vec![Happened::Closed {
            by: Some(login("bob")),
            at: at(10, 2),
        }];

        let events = linewright.poll(at(10, 5), items(vec![pull_read(opened), pull_read(closed)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_opened", "actor": "alice"}),
                json!({"event": "pull_request_closed", "actor": "bob"}),
            ]
        );
        assert_eq!(
            events[0].facts.new_text.as_deref(),
            Some("Stream the export\n\nIt streams the report.")
        );
        assert_eq!(
            events[0].facts.paths,
            ["docs/specs/store.md", "src/export.rs"]
        );
        assert_eq!(events[1].facts.state, Some(ItemState::Closed));
    }

    #[test_log::test]
    fn each_new_comment_and_review_on_a_pull_request_is_an_event_of_its_own() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut read = pull();
        read.json.comments.push(comment("2", LINEWRIGHT, at(10, 1)));
        read.json.reviews = vec![
            review(
                "R1",
                "carol",
                ReviewState::ChangesRequested,
                "A few things.",
                at(10, 3),
            ),
            review("R2", "dave", ReviewState::Approved, "", at(10, 4)),
        ];
        read.json.threads = vec![thread("T1", vec![comment("4", "carol", at(10, 3))])];
        read.updated_at = at(10, 4);

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_commented", "actor": "linewright"}),
                json!({"event": "pull_request_review_submitted", "actor": "carol"}),
                json!({"event": "pull_request_review_submitted", "actor": "dave"}),
            ],
            "a comment of a review is no comment of its own"
        );
        assert_eq!(events[0].facts.new_text.as_deref(), Some("Comment 2."));
        let reviews: Vec<(Option<ReviewState>, Option<&str>)> = events[1..]
            .iter()
            .map(|e| (e.facts.review_state, e.facts.new_text.as_deref()))
            .collect();
        assert_eq!(
            reviews,
            [
                (Some(ReviewState::ChangesRequested), Some("A few things.")),
                (Some(ReviewState::Approved), Some("")),
            ]
        );
    }

    #[test_log::test]
    fn a_pull_request_that_comes_to_conflict_is_pull_request_conflicted_once_for_the_pair() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut unknown = pull();
        unknown.mergeable = Mergeable::Unknown;
        unknown.merge_state = MergeState::Unknown;
        assert_eq!(
            linewright.poll(at(10, 5), items(vec![pull_read(unknown)])),
            []
        );

        let events = linewright.poll(at(10, 6), items(vec![pull_read(conflicting(pull()))]));
        let again = linewright.poll(at(10, 7), items(vec![pull_read(conflicting(pull()))]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "pull_request_conflicted"})]
        );
        assert_eq!(events[0].item, Some(Item::Pull(Number(50))));
        assert_eq!(events[0].at, at(10, 6));
        assert_eq!(actors(&events), [None]);
        assert_eq!(again, []);
    }

    #[test_log::test]
    fn a_new_head_or_base_that_conflicts_again_is_pull_request_conflicted_again() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        linewright.poll(at(10, 1), items(vec![pull_read(conflicting(pull()))]));
        let mut new_head = conflicting(pull());
        new_head.head_commit = "1111111111111111111111111111111111111111".into();
        let mut new_base = new_head.clone();
        new_base.base_commit = Some("2222222222222222222222222222222222222222".into());

        let on_head = linewright.poll(at(10, 2), items(vec![pull_read(new_head.clone())]));
        let on_base = linewright.poll(at(10, 3), items(vec![pull_read(new_base)]));
        let back = linewright.poll(at(10, 4), items(vec![pull_read(new_head)]));

        assert_eq!(
            jsons(&on_head),
            [json!({"event": "pull_request_conflicted"})]
        );
        assert_eq!(
            jsons(&on_base),
            [json!({"event": "pull_request_conflicted"})]
        );
        assert_eq!(back, [], "a pair seen in conflict is none again");
        let heads: Vec<_> = [&on_head, &on_base]
            .into_iter()
            .flatten()
            .map(|event| event.facts.head.as_deref())
            .collect();
        assert_eq!(
            heads,
            [Some("1111111111111111111111111111111111111111"); 2],
            "each reports on the head commit"
        );
    }

    /// #50's head checks, `checks` on [`HEAD`], with `required` required,
    /// and the excerpts of the jobs' logs `logs`.
    fn head_checks(checks: Vec<Check>, required: &[&str], logs: &[(u64, &str)]) -> HeadChecks {
        HeadChecks {
            pull: Number(50),
            read: ChecksRead {
                checks: crate::testing::checks_on(HEAD, checks),
                required: Required::Read(required.iter().map(ToString::to_string).collect()),
                unfinished: vec![],
            },
            logs: logs
                .iter()
                .map(|(job, log)| {
                    (
                        JobId(std::num::NonZeroU64::new(*job).unwrap()),
                        (*log).to_string(),
                    )
                })
                .collect(),
        }
    }

    /// A read of #50, `pull`, with its head checks `checks`.
    fn with_checks(pull: StorePull, checks: HeadChecks) -> Changes {
        Changes {
            items: vec![pull_read(pull)],
            head_checks: vec![checks],
            ..Changes::default()
        }
    }

    fn failed() -> HeadChecks {
        head_checks(
            vec![
                job_check("test", 8, CheckState::Failed),
                job_check("build", 7, CheckState::Passed),
                job_check("lint", 9, CheckState::Failed),
            ],
            &[],
            &[(8, "error: 2 tests failed"), (9, "error: unused import")],
        )
    }

    fn passed() -> HeadChecks {
        head_checks(
            vec![
                job_check("test", 10, CheckState::Passed),
                job_check("build", 7, CheckState::Passed),
                job_check("lint", 11, CheckState::Passed),
            ],
            &[],
            &[],
        )
    }

    #[test_log::test]
    fn settled_checks_on_a_head_are_pull_request_checks_completed_once_with_the_failed_checks() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));

        let events = linewright.poll(at(10, 5), with_checks(pull(), failed()));
        let again = linewright.poll(at(10, 6), with_checks(pull(), failed()));

        assert_eq!(
            jsons(&events),
            [json!({
                "event": "pull_request_checks_completed",
                "commit": HEAD,
                "conclusion": "failure",
                "failed_checks": [
                    {"name": "lint", "job": 9, "log": "error: unused import"},
                    {"name": "test", "job": 8, "log": "error: 2 tests failed"},
                ],
            })]
        );
        assert_eq!(events[0].item, Some(Item::Pull(Number(50))));
        assert_eq!(
            events[0].facts.head.as_deref(),
            Some(HEAD),
            "it reports on the head"
        );
        assert_eq!(events[0].facts.actor, None, "no one caused it");
        assert_eq!(
            again,
            [],
            "the same commit settled the same way is no event again"
        );
    }

    #[test_log::test]
    fn a_failed_check_whose_log_was_not_read_has_no_excerpt() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let unread = head_checks(vec![job_check("test", 8, CheckState::Failed)], &[], &[]);

        let events = linewright.poll(at(10, 5), with_checks(pull(), unread));

        assert_eq!(
            jsons(&events)[0]["failed_checks"],
            json!([{"name": "test", "job": 8}])
        );
    }

    #[test_log::test]
    fn the_same_commit_settling_another_way_after_a_re_run_is_pull_request_checks_completed_again()
    {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        linewright.poll(at(10, 5), with_checks(pull(), failed()));

        let re_run = linewright.poll(at(10, 20), with_checks(pull(), passed()));
        let failed_again = linewright.poll(at(10, 40), with_checks(pull(), failed()));

        assert_eq!(
            jsons(&re_run),
            [json!({
                "event": "pull_request_checks_completed",
                "commit": HEAD,
                "conclusion": "success",
                "failed_checks": [],
            })]
        );
        assert_eq!(
            jsons(&failed_again)[0]["conclusion"],
            json!("failure"),
            "it changed its conclusion again"
        );
    }

    #[test_log::test]
    fn a_new_head_whose_checks_settle_is_pull_request_checks_completed_for_it() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        linewright.poll(at(10, 5), with_checks(pull(), passed()));
        let new_head = "1111111111111111111111111111111111111111";
        let mut pushed = pull();
        pushed.head_commit = new_head.into();
        let mut checks = passed();
        checks.read.checks =
            crate::testing::checks_on(new_head, checks.read.checks.iter().cloned());

        let events = linewright.poll(at(10, 20), with_checks(pushed, checks));

        assert_eq!(jsons(&events)[0]["commit"], json!(new_head));
    }

    #[test_log::test]
    fn settled_checks_on_a_closed_pull_request_are_no_event() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut closed = pull();
        closed.json.state = PullState::Closed;
        closed.openness = Openness::Closed { at: at(10, 4) };

        let events = linewright.poll(at(10, 5), with_checks(closed, failed()));

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn checks_are_no_event_until_every_required_check_has_reported() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let build = || job_check("build", 7, CheckState::Passed);
        let deploy = || job_check("deploy", 12, CheckState::Passed);

        let before = linewright.poll(
            at(10, 5),
            with_checks(
                pull(),
                head_checks(vec![build()], &["build", "deploy"], &[]),
            ),
        );
        let after = linewright.poll(
            at(10, 6),
            with_checks(
                pull(),
                head_checks(vec![build(), deploy()], &["build", "deploy"], &[]),
            ),
        );

        assert_eq!(before, []);
        assert_eq!(jsons(&after)[0]["conclusion"], json!("success"));
    }

    #[test_log::test]
    fn checks_settled_when_an_entry_starts_using_the_event_are_no_event_then_or_later() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        linewright.used = Used::default();
        linewright.poll(at(10, 2), items(vec![]));
        linewright.used = used(&[EventName::PullRequestChecksCompleted]);

        let first = linewright.poll(at(10, 5), with_checks(pull(), failed()));
        let later = linewright.poll(at(10, 6), with_checks(pull(), failed()));

        assert_eq!((first, later), (vec![], vec![]));
    }

    #[test_log::test]
    fn checks_settled_at_first_sight_are_no_event_then_or_later() {
        let mut linewright = Linewright::new();
        let first = linewright.poll(at(10, 0), with_checks(pull(), failed()));

        let later = linewright.poll(at(10, 5), with_checks(pull(), failed()));

        assert_eq!((first, later), (vec![], vec![]));
    }

    #[test_log::test]
    fn unreported_settled_checks_are_read_with_the_jobs_of_their_failed_checks() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let job = |job: u64| JobId(std::num::NonZeroU64::new(job).unwrap());

        let before = linewright
            .seen
            .unreported_checks(Number(50), &failed().read);
        linewright.poll(at(10, 5), with_checks(pull(), failed()));

        assert_eq!(
            before,
            Some(vec![job(9), job(8)]),
            "lint's job, then test's"
        );
        assert_eq!(
            linewright
                .seen
                .unreported_checks(Number(50), &failed().read),
            None,
            "reported"
        );
        assert_eq!(
            linewright
                .seen
                .unreported_checks(Number(50), &passed().read),
            Some(vec![]),
            "settled another way"
        );
        let running = head_checks(vec![job_check("test", 8, CheckState::Running)], &[], &[]);
        assert_eq!(
            linewright.seen.unreported_checks(Number(50), &running.read),
            None,
            "not settled"
        );
        assert_eq!(
            Observed::default().unreported_checks(Number(50), &failed().read),
            None,
            "before Linewright first sees the repository"
        );
    }

    #[test_log::test]
    fn every_head_is_read_on_the_read_that_starts_heeding_settled_checks_and_not_after() {
        let checks = used(&[EventName::PullRequestChecksCompleted]);
        let mut linewright = Linewright::new();
        linewright.used = used(&[EventName::Push]);
        linewright.poll(at(10, 0), items(vec![]));

        let before = linewright.seen.reads_every_head(&checks);
        linewright.used = checks.clone();
        linewright.poll(at(10, 5), items(vec![]));

        assert!(before);
        assert!(!linewright.seen.reads_every_head(&checks));
        assert!(!linewright.seen.reads_every_head(&used(&[EventName::Push])));
        assert!(
            Observed::default().reads_every_head(&checks),
            "at first sight"
        );
    }

    #[test_log::test]
    fn checks_read_of_a_head_that_the_pull_request_no_longer_has_are_no_event() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut pushed = pull();
        pushed.head_commit = "1111111111111111111111111111111111111111".into();

        let events = linewright.poll(at(10, 5), with_checks(pushed, failed()));

        assert_eq!(events, []);
        assert_eq!(
            linewright
                .seen
                .unreported_checks(Number(50), &failed().read),
            Some(vec![
                JobId(std::num::NonZeroU64::new(9).unwrap()),
                JobId(std::num::NonZeroU64::new(8).unwrap())
            ]),
            "nothing was reported"
        );
    }

    #[test_log::test]
    fn a_pull_request_reopened_on_a_head_whose_checks_were_reported_is_not_reported_again() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        linewright.poll(at(10, 5), with_checks(pull(), failed()));
        let mut closed = pull();
        closed.json.state = PullState::Closed;
        closed.openness = Openness::Closed { at: at(10, 6) };
        linewright.poll(at(10, 7), items(vec![pull_read(closed)]));

        let reopened = linewright.poll(at(10, 9), with_checks(pull(), failed()));

        assert_eq!(reopened, []);
    }

    #[test_log::test]
    fn a_pull_request_in_conflict_at_first_sight_is_no_event() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(conflicting(pull()))]));

        let events = linewright.poll(at(10, 6), items(vec![pull_read(conflicting(pull()))]));

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn a_completed_attempt_is_workflow_run_completed_with_its_attempt_branch_and_actor_once() {
        let mut linewright = Linewright::first_sight(Changes {
            attempts: vec![attempt(7, 1, at(9, 0))],
            ..Changes::default()
        });
        let read = Changes {
            attempts: vec![attempt(7, 1, at(9, 0)), attempt(7, 2, at(10, 2))],
            ..Changes::default()
        };

        let events = linewright.poll(at(10, 5), read.clone());
        let again = linewright.poll(at(10, 6), read);

        assert_eq!(
            jsons(&events),
            [json!({
                "event": "workflow_run_completed",
                "workflow": "CI",
                "attempt": 2,
                "conclusion": "failure",
                "commit": "5ff00348cb5a392276a772be09ca518186fc4e3e",
                "url": "https://github.com/owner/widgets/actions/runs/7/attempts/2",
                "branch": "main",
                "actor": "alice",
            })]
        );
        assert_eq!(events[0].item, None);
        assert_eq!(actors(&events), [Some(("alice", ActorKind::Person))]);
        assert_eq!(again, []);
    }

    #[test_log::test]
    fn a_workflow_run_is_about_its_pull_request_where_the_store_links_exactly_one() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let mut one = attempt(7, 1, at(10, 1));
        one.pulls = vec![Number(50)];
        let mut two = attempt(8, 1, at(10, 2));
        two.pulls = vec![Number(50), Number(51)];

        let events = linewright.poll(
            at(10, 5),
            Changes {
                attempts: vec![one, two],
                ..Changes::default()
            },
        );

        let items: Vec<Option<Item>> = events.iter().map(|e| e.item).collect();
        assert_eq!(items, [Some(Item::Pull(Number(50))), None]);
    }

    #[test_log::test]
    fn a_change_read_after_another_made_in_the_same_second_is_an_event() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let first = commented(issue(), "1", "bob", at(10, 2));
        linewright.poll(at(10, 3), items(vec![issue_read(first.clone())]));
        let second = commented(first, "2", "carol", at(10, 2));

        let events = linewright.poll(at(10, 4), items(vec![issue_read(second.clone())]));
        let again = linewright.poll(at(10, 5), items(vec![issue_read(second)]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "issue_commented", "actor": "carol"})]
        );
        assert_eq!(again, []);
    }

    #[test_log::test]
    fn a_new_pull_request_whose_conflict_was_unknown_at_first_is_conflicted_when_it_conflicts() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let mut opened = pull();
        opened.created_at = at(10, 1);
        let mut unknown = opened.clone();
        unknown.mergeable = Mergeable::Unknown;
        unknown.merge_state = MergeState::Unknown;
        linewright.poll(at(10, 2), items(vec![pull_read(unknown)]));

        let events = linewright.poll(at(10, 3), items(vec![pull_read(conflicting(opened))]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "pull_request_conflicted"})]
        );
    }

    #[test_log::test]
    fn a_pull_request_into_another_branch_than_the_default_is_conflicted_with_its_base() {
        let mut elsewhere = pull();
        elsewhere.json.base = "release".into();
        let mut linewright = Linewright::first_sight(items(vec![pull_read(elsewhere.clone())]));

        let events = linewright.poll(at(10, 6), items(vec![pull_read(conflicting(elsewhere))]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "pull_request_conflicted"})]
        );
        assert_eq!(events[0].facts.base.as_deref(), Some("release"));
    }

    #[test_log::test]
    fn an_item_delivered_is_read_as_a_poll_would_and_leaves_the_cursor_where_it_was() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let cursor = linewright.seen.cursor();

        let events = linewright.deliver(
            at(10, 4),
            items(vec![issue_read(labeled(
                issue(),
                "needs-triage",
                "alice",
                at(10, 2),
            ))]),
        );

        assert_eq!(names(&events), [EventName::IssueLabeled]);
        assert_eq!(linewright.seen.cursor(), cursor);
    }

    #[test_log::test]
    fn events_come_in_the_order_in_which_they_happened() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let later = commented(issue(), "1", "bob", at(10, 3));
        let mut earlier = labeled(issue(), "needs-triage", "alice", at(10, 1));
        earlier.json.number = Number(43);

        let events = linewright.poll(
            at(10, 5),
            items(vec![issue_read(later), issue_read(earlier)]),
        );

        let names: Vec<EventName> = events.iter().map(Event::name).collect();
        assert_eq!(names, [EventName::IssueLabeled, EventName::IssueCommented]);
    }

    /// `pull` with `happened` on its timeline, and updated then.
    fn happened(mut pull: StorePull, happened: Happened) -> StorePull {
        pull.updated_at = pull.updated_at.max(happened.at());
        pull.timeline.push(happened);
        pull
    }

    fn names(events: &[Event]) -> Vec<EventName> {
        events.iter().map(Event::name).collect()
    }

    #[test_log::test]
    fn a_mention_in_a_new_issue_or_comment_is_issue_mentioned_with_its_text() {
        let mut linewright = Linewright::first_sight(items(vec![issue_read(issue())]));
        let mut opened = issue();
        opened.json.number = Number(43);
        opened.json.body = "@linewright, can you look at this?".into();
        opened.created_at = at(10, 1);
        let mut read = issue();
        let mut mentioning = comment("2", "carol", at(10, 2));
        mentioning.body = "cc @acme/reviewers".into();
        read.json.comments = vec![mentioning, comment("3", "dave", at(10, 3))];
        read.updated_at = at(10, 3);

        let events = linewright.poll(at(10, 5), items(vec![issue_read(opened), issue_read(read)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "issue_created", "actor": "alice"}),
                json!({"event": "issue_mentioned", "actor": "alice"}),
                json!({"event": "issue_commented", "actor": "carol"}),
                json!({"event": "issue_mentioned", "actor": "carol"}),
                json!({"event": "issue_commented", "actor": "dave"}),
            ],
            "a comment that mentions no one is no mention"
        );
        assert_eq!(
            events[3].facts.new_text.as_deref(),
            Some("cc @acme/reviewers")
        );
    }

    #[test_log::test]
    fn a_mention_in_a_new_pull_request_or_comment_on_it_is_pull_request_mentioned() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut read = pull();
        let mut mentioning = comment("2", "carol", at(10, 2));
        mentioning.body = "@linewright please rebase".into();
        read.json.comments = vec![mentioning];
        read.updated_at = at(10, 2);

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_commented", "actor": "carol"}),
                json!({"event": "pull_request_mentioned", "actor": "carol"}),
            ]
        );
        assert_eq!(events[1].item, Some(Item::Pull(Number(50))));
        assert_eq!(events[1].facts.base.as_deref(), Some("main"));
    }

    /// `pull` reviewed in `review`, with comments of `bodies`.
    fn reviewed(mut pull: StorePull, review: ReviewJson, bodies: &[&str]) -> StorePull {
        pull.updated_at = pull.updated_at.max(review.created_at);
        let bodies = bodies.iter().map(|b| (*b).to_string()).collect();
        pull.review_comments.insert(review.id.clone(), bodies);
        pull.json.reviews.push(review);
        pull
    }

    #[test_log::test]
    fn a_review_whose_comments_mention_is_pull_request_mentioned_once() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let review = review(
            "R1",
            "carol",
            ReviewState::Commented,
            "Two things.",
            at(10, 3),
        );
        let read = reviewed(
            pull(),
            review,
            &["@dave look here", "and @acme/reviewers here"],
        );

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_review_submitted", "actor": "carol"}),
                json!({"event": "pull_request_mentioned", "actor": "carol"}),
            ]
        );
        let text = "Two things.\n@dave look here\nand @acme/reviewers here";
        assert_eq!(events[0].facts.new_text.as_deref(), Some(text));
        assert_eq!(events[1].facts.new_text.as_deref(), Some(text));
    }

    #[test_log::test]
    fn a_reply_in_a_thread_that_mentions_is_a_review_and_one_mention_and_no_comment() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let reply = review("R2", "carol", ReviewState::Commented, "", at(10, 3));
        let read = reviewed(pull(), reply, &["@linewright see above"]);

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_review_submitted", "actor": "carol"}),
                json!({"event": "pull_request_mentioned", "actor": "carol"}),
            ]
        );
        assert_eq!(events[0].facts.review_state, Some(ReviewState::Commented));
        assert_eq!(
            events[0].facts.new_text.as_deref(),
            Some("@linewright see above"),
            "an empty body adds no line"
        );
    }

    #[test_log::test]
    fn an_edit_that_adds_a_mention_to_a_review_or_its_comment_is_no_event() {
        let first = reviewed(
            pull(),
            review(
                "R1",
                "carol",
                ReviewState::Commented,
                "Looks odd.",
                at(10, 3),
            ),
            &["Why this?"],
        );
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let posted = linewright.poll(at(10, 5), items(vec![pull_read(first)]));
        assert_eq!(posted.len(), 1, "{posted:?}");
        let mut edited = reviewed(
            pull(),
            review(
                "R1",
                "carol",
                ReviewState::Commented,
                "Looks odd, @dave.",
                at(10, 3),
            ),
            &["Why this, @linewright?"],
        );
        edited.updated_at = at(10, 7);

        let events = linewright.poll(at(10, 8), items(vec![pull_read(edited)]));

        assert_eq!(jsons(&events), Vec::<serde_json::Value>::new());
    }

    #[test_log::test]
    fn a_label_or_an_assignment_on_a_pull_request_is_an_event_while_it_holds() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut read = happened(
            pull(),
            Happened::Labeled {
                label: "needs-review".into(),
                by: Some(login("alice")),
                at: at(10, 1),
            },
        );
        read.labels = vec!["needs-review".into()];
        let read = happened(
            read,
            Happened::Labeled {
                label: "wip".into(),
                by: Some(login("alice")),
                at: at(10, 1),
            },
        );
        let mut read = happened(
            read,
            Happened::Assigned {
                assignee: login("bob"),
                by: Some(login("carol")),
                at: at(10, 2),
            },
        );
        read.assignees.push(login("bob"));

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_labeled", "label": "needs-review", "actor": "alice"}),
                json!({"event": "pull_request_assigned", "actor": "carol"}),
            ],
            "a label removed since is none"
        );
    }

    #[test_log::test]
    fn a_pull_request_marked_ready_or_reopened_is_an_event_while_it_holds() {
        let mut draft = pull();
        draft.json.is_draft = true;
        let mut linewright = Linewright::first_sight(items(vec![pull_read(draft.clone())]));
        let ready = happened(
            pull(),
            Happened::ReadyForReview {
                by: Some(login("alice")),
                at: at(10, 1),
            },
        );
        let mut back_to_draft = happened(
            draft,
            Happened::ReadyForReview {
                by: Some(login("alice")),
                at: at(10, 1),
            },
        );
        back_to_draft.json.number = Number(51);
        let mut reopened = happened(
            pull(),
            Happened::Reopened {
                by: Some(login(LINEWRIGHT)),
                at: at(10, 2),
            },
        );
        reopened.json.number = Number(52);
        let mut closed_again = happened(
            reopened.clone(),
            Happened::Closed {
                by: Some(login("bob")),
                at: at(10, 3),
            },
        );
        closed_again.json.number = Number(53);
        closed_again.json.state = PullState::Closed;
        closed_again.openness = Openness::Closed {
            at: closed_again.updated_at,
        };

        let events = linewright.poll(
            at(10, 5),
            items(vec![
                pull_read(ready),
                pull_read(back_to_draft),
                pull_read(reopened),
                pull_read(closed_again),
            ]),
        );

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_ready", "actor": "alice"}),
                json!({"event": "pull_request_reopened", "actor": "linewright"}),
                json!({"event": "pull_request_closed", "actor": "bob"}),
            ]
        );
        assert_eq!(events[1].item, Some(Item::Pull(Number(52))));
        assert_eq!(
            events[0].facts.new_text.as_deref(),
            Some("Stream the export\n\nIt streams the report.")
        );
    }

    #[test_log::test]
    fn each_push_to_a_pull_requests_branch_is_pull_request_synchronized_by_its_pusher() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let read = happened(
            pull(),
            Happened::HeadPushed {
                commit: "1111111111111111111111111111111111111111".into(),
                by: Some(login("alice")),
                at: at(10, 1),
            },
        );
        let read = happened(
            read,
            Happened::HeadPushed {
                commit: HEAD.into(),
                by: Some(login("renovate[bot]")),
                at: at(10, 1),
            },
        );

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read.clone())]));
        let again = linewright.poll(at(10, 6), items(vec![pull_read(read)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_synchronized", "actor": "alice"}),
                json!({"event": "pull_request_synchronized", "actor": "renovate[bot]"}),
            ]
        );
        assert_eq!(actors(&events)[1], Some(("renovate[bot]", ActorKind::Bot)));
        assert_eq!(
            events[0].facts.paths,
            ["docs/specs/store.md", "src/export.rs"]
        );
        assert_eq!(again, []);
    }

    #[test_log::test]
    fn a_person_acts_on_an_item_by_an_event_on_it_whether_or_not_an_entry_uses_the_event() {
        let mut linewright =
            Linewright::first_sight(items(vec![issue_read(issue()), pull_read(pull())]));
        linewright.used = Used::of([]);
        let issue = labeled(issue(), "bug", "renovate[bot]", at(10, 1));
        let issue = commented(issue, "1", "alice", at(10, 2));
        let issue = commented(issue, "2", LINEWRIGHT, at(10, 3));
        let pull = happened(
            pull(),
            Happened::HeadPushed {
                commit: "1111111111111111111111111111111111111111".into(),
                by: Some(login("bob")),
                at: at(10, 4),
            },
        );
        let pull = happened(
            pull,
            Happened::HeadPushed {
                commit: HEAD.into(),
                by: Some(login(LINEWRIGHT)),
                at: at(10, 5),
            },
        );

        let events = linewright.poll(at(10, 6), items(vec![issue_read(issue), pull_read(pull)]));

        assert_eq!(events.len(), 3, "{events:?}");
        assert_eq!(linewright.acted, BTreeSet::from([Number(42), Number(50)]));
    }

    #[test_log::test]
    fn a_limit_reads_the_pushes_to_pull_requests_branches() {
        assert_eq!(
            Used::of([]).with_limits(true).store_reads().pushes,
            PushReads::Listed
        );
        assert_eq!(
            Used::of([EventName::Push])
                .with_limits(true)
                .store_reads()
                .pushes,
            PushReads::Compared
        );
        assert_eq!(
            Used::of([]).with_limits(false).store_reads().pushes,
            PushReads::Skipped
        );
    }

    #[test_log::test]
    fn a_review_request_is_an_event_with_whom_it_asks_while_it_stands_or_was_answered() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let asked = |pull, reviewer, minute| {
            happened(
                pull,
                Happened::ReviewRequested {
                    reviewer,
                    by: Some(login("alice")),
                    at: at(10, minute),
                },
            )
        };
        let read = asked(pull(), Reviewer::Account(login("bob")), 1);
        let read = asked(read, Reviewer::Team("reviewers".into()), 1);
        let read = asked(read, Reviewer::Account(login("carol")), 2);
        let mut read = asked(read, Reviewer::Account(login("dave")), 2);
        read.requested = vec![
            Reviewer::Account(login("bob")),
            Reviewer::Team("reviewers".into()),
        ];
        read.json.reviews = vec![review("R1", "carol", ReviewState::Approved, "", at(10, 3))];
        read.updated_at = at(10, 3);

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read)]));

        assert_eq!(
            names(&events),
            [
                EventName::PullRequestReviewRequested,
                EventName::PullRequestReviewRequested,
                EventName::PullRequestReviewRequested,
                EventName::PullRequestReviewSubmitted,
            ],
            "dave's request was withdrawn"
        );
        let whom: Vec<Vec<Reviewer>> = events[..3]
            .iter()
            .map(|e| e.facts.reviewers.clone())
            .collect();
        assert_eq!(
            whom,
            [
                vec![Reviewer::Account(login("bob"))],
                vec![Reviewer::Team("reviewers".into())],
                vec![Reviewer::Account(login("carol"))],
            ]
        );
        assert_eq!(
            jsons(&events)[0],
            json!({"event": "pull_request_review_requested", "actor": "alice"})
        );
    }

    #[test_log::test]
    fn the_latest_of_a_pull_requests_merge_queue_entry_and_exit_is_an_event() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let enqueued = happened(
            pull(),
            Happened::Enqueued {
                by: Some(login("alice")),
                at: at(10, 1),
            },
        );
        let mut dequeued = happened(
            enqueued.clone(),
            Happened::Dequeued {
                by: Some(login("github-merge-queue[bot]")),
                at: at(10, 2),
            },
        );
        dequeued.json.number = Number(51);

        let events = linewright.poll(
            at(10, 5),
            items(vec![pull_read(enqueued), pull_read(dequeued)]),
        );

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_enqueued", "actor": "alice"}),
                json!({"event": "pull_request_dequeued", "actor": "github-merge-queue[bot]"}),
            ]
        );
        assert_eq!(events[1].item, Some(Item::Pull(Number(51))));
    }

    #[test_log::test]
    fn entering_the_merge_queue_and_merging_between_two_reads_is_enqueued_and_merged() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let enqueued = happened(
            pull(),
            Happened::Enqueued {
                by: Some(login("alice")),
                at: at(10, 1),
            },
        );
        let merged = merged(enqueued, "github-merge-queue[bot]", at(10, 2));

        let events = linewright.poll(at(10, 5), items(vec![pull_read(merged)]));

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pull_request_enqueued", "actor": "alice"}),
                json!({"event": "pull_request_merged", "actor": "github-merge-queue[bot]"}),
            ]
        );
    }

    #[test_log::test]
    fn closing_and_reopening_a_pull_request_between_two_reads_is_pull_request_reopened_alone() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let closed = happened(
            pull(),
            Happened::Closed {
                by: Some(login("alice")),
                at: at(10, 1),
            },
        );
        let reopened = happened(
            closed,
            Happened::Reopened {
                by: Some(login("bob")),
                at: at(10, 2),
            },
        );

        let events = linewright.poll(at(10, 5), items(vec![pull_read(reopened)]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "pull_request_reopened", "actor": "bob"})]
        );
    }

    /// `by`'s push to `branch`, from [`BASE`] to [`HEAD`], at `time`.
    fn push(branch: &str, by: &str, time: Timestamp) -> PushRead {
        PushRead {
            id: PushId {
                branch: branch.into(),
                before: Some(BASE.into()),
                after: HEAD.into(),
            },
            by: Some(login(by)),
            at: time,
            compared: Compared::New {
                paths: vec!["src/export.rs".into()],
                commits: vec![HEAD.into()],
            },
        }
    }

    #[test_log::test]
    fn a_push_after_first_sight_is_push_with_its_branch_commit_pusher_and_paths_once() {
        let mut linewright = Linewright::first_sight(Changes {
            pushes: vec![push("main", "alice", at(9, 0))],
            ..Changes::default()
        });
        let read = Changes {
            pushes: vec![
                push("main", "alice", at(9, 0)),
                push("feature", "dependabot[bot]", at(10, 2)),
            ],
            ..Changes::default()
        };

        let events = linewright.poll(at(10, 5), read.clone());
        let again = linewright.poll(at(10, 6), read);

        assert_eq!(
            jsons(&events),
            [json!({
                "event": "push",
                "branch": "feature",
                "commit": HEAD,
                "actor": "dependabot[bot]",
            })]
        );
        assert_eq!(events[0].item, None);
        assert_eq!(events[0].facts.paths, ["src/export.rs"]);
        assert_eq!(actors(&events), [Some(("dependabot[bot]", ActorKind::Bot))]);
        assert_eq!(again, []);
        assert_eq!(
            linewright.seen.watched_commits(),
            [(HEAD.to_string(), at(10, 2))].into(),
            "its commit's check suites and statuses are read from its push after first sight"
        );
    }

    fn suite(id: u64, pulls: Vec<Number>, completed_at: Timestamp) -> SuiteRead {
        SuiteRead {
            id,
            commit: HEAD.into(),
            branch: Some("linewright/42-export-fails".into()),
            conclusion: AttemptConclusion::Known(Conclusion::Failure),
            completed_at,
            by: Some(login(LINEWRIGHT)),
            pulls,
        }
    }

    #[test_log::test]
    fn a_completed_check_suite_is_about_its_one_pull_request_and_once_for_each_completion() {
        let mut linewright = Linewright::first_sight(Changes {
            suites: vec![suite(1, vec![], at(9, 0))],
            ..Changes::default()
        });
        let read = Changes {
            suites: vec![
                suite(1, vec![], at(9, 0)),
                suite(2, vec![Number(50)], at(10, 1)),
                suite(3, vec![Number(50), Number(51)], at(10, 2)),
            ],
            ..Changes::default()
        };

        let events = linewright.poll(at(10, 5), read.clone());
        let again = linewright.poll(at(10, 6), read);
        let re_run = linewright.poll(
            at(10, 9),
            Changes {
                suites: vec![suite(2, vec![Number(50)], at(10, 8))],
                ..Changes::default()
            },
        );

        assert_eq!(
            jsons(&events)[0],
            json!({
                "event": "check_suite_completed",
                "conclusion": "failure",
                "commit": HEAD,
                "branch": "linewright/42-export-fails",
                "actor": "linewright",
            })
        );
        let items: Vec<Option<Item>> = events.iter().map(|e| e.item).collect();
        assert_eq!(items, [Some(Item::Pull(Number(50))), None]);
        assert_eq!(again, []);
        assert_eq!(names(&re_run), [EventName::CheckSuiteCompleted]);
    }

    fn status(context: &str, state: StatusState, time: Timestamp) -> StatusRead {
        StatusRead {
            commit: HEAD.into(),
            context: context.into(),
            state,
            at: time,
            by: Some(login("circleci[bot]")),
        }
    }

    #[test_log::test]
    fn a_commits_status_is_commit_status_once_each_time_it_is_given() {
        let mut linewright = Linewright::first_sight(Changes {
            statuses: vec![status("ci/build", StatusState::Success, at(9, 0))],
            ..Changes::default()
        });
        let read = Changes {
            statuses: vec![
                status("ci/build", StatusState::Success, at(9, 0)),
                status("ci/lint", StatusState::Failure, at(10, 1)),
            ],
            ..Changes::default()
        };

        let events = linewright.poll(at(10, 5), read.clone());
        let again = linewright.poll(at(10, 6), read);
        let given_again = linewright.poll(
            at(10, 9),
            Changes {
                statuses: vec![status("ci/build", StatusState::Error, at(10, 8))],
                ..Changes::default()
            },
        );

        assert_eq!(
            jsons(&events),
            [json!({
                "event": "commit_status",
                "state": "failure",
                "context": "ci/lint",
                "commit": HEAD,
                "actor": "circleci[bot]",
            })]
        );
        assert_eq!(events[0].item, None);
        assert_eq!(again, []);
        assert_eq!(
            jsons(&given_again),
            [json!({
                "event": "commit_status",
                "state": "error",
                "context": "ci/build",
                "commit": HEAD,
                "actor": "circleci[bot]",
            })]
        );
    }

    #[test_log::test]
    fn a_push_to_a_pull_requests_branch_after_it_closed_is_no_synchronization() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut closed = happened(
            pull(),
            Happened::Closed {
                by: Some(login("bob")),
                at: at(10, 1),
            },
        );
        closed.json.state = PullState::Closed;
        closed.openness = Openness::Closed {
            at: closed.updated_at,
        };
        let read = happened(
            closed,
            Happened::HeadPushed {
                commit: HEAD.into(),
                by: Some(login("alice")),
                at: at(10, 2),
            },
        );

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read)]));

        assert_eq!(names(&events), [EventName::PullRequestClosed]);
    }

    #[test_log::test]
    fn a_review_asked_again_after_it_was_withdrawn_is_one_request() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let asked = |pull, minute| {
            happened(
                pull,
                Happened::ReviewRequested {
                    reviewer: Reviewer::Account(login("bob")),
                    by: Some(login("alice")),
                    at: at(10, minute),
                },
            )
        };
        let mut read = asked(asked(pull(), 1), 3);
        read.requested = vec![Reviewer::Account(login("bob"))];

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read)]));

        assert_eq!(names(&events), [EventName::PullRequestReviewRequested]);
        assert_eq!(events[0].at, at(10, 3));
    }

    #[test_log::test]
    fn a_push_read_twice_in_one_read_is_one_event() {
        let mut linewright = Linewright::first_sight(Changes::default());

        let events = linewright.poll(
            at(10, 5),
            Changes {
                pushes: vec![
                    push("main", "alice", at(10, 2)),
                    push("main", "alice", at(10, 2)),
                ],
                ..Changes::default()
            },
        );

        assert_eq!(names(&events), [EventName::Push]);
    }

    #[test_log::test]
    fn each_commit_of_a_new_push_has_its_check_suites_and_statuses_read_for_a_day() {
        let inside = "1111111111111111111111111111111111111111";
        let known_head = "2222222222222222222222222222222222222222";
        let mut linewright = Linewright::first_sight(Changes::default());
        let mut pushed = push("feature", "alice", at(10, 2));
        pushed.compared = Compared::New {
            paths: vec!["src/export.rs".into()],
            commits: vec![inside.into(), HEAD.into()],
        };
        let mut known = push("other", "alice", at(10, 3));
        known.id.after = known_head.into();
        known.compared = Compared::Known;

        let events = linewright.poll(
            at(10, 5),
            Changes {
                pushes: vec![pushed, known],
                ..Changes::default()
            },
        );
        let watched = linewright.seen.watched_commits();
        linewright.poll(at(10, 2) + KEPT + TimeDelta::minutes(5), Changes::default());

        assert_eq!(events[1].facts.paths, Vec::<String>::new(), "{events:?}");
        assert_eq!(
            watched,
            [
                (inside.to_string(), at(10, 2)),
                (HEAD.to_string(), at(10, 2)),
                (known_head.to_string(), at(10, 3)),
            ]
            .into(),
            "each commit of the new push, and the head of the one read before, by when it was pushed"
        );
        assert_eq!(linewright.seen.watched_commits(), BTreeMap::new());
    }

    fn used(events: &[EventName]) -> Used {
        Used::of(events.iter().copied())
    }

    /// A push to `branch` at `time` that pushes `head` alone.
    fn push_of_one(branch: &str, head: &str, time: Timestamp) -> PushRead {
        let mut pushed = push(branch, "alice", time);
        pushed.id.after = head.into();
        pushed.compared = Compared::New {
            paths: vec!["src/export.rs".into()],
            commits: vec![head.into()],
        };
        pushed
    }

    fn pushes(pushes: Vec<PushRead>) -> Changes {
        Changes {
            pushes,
            ..Changes::default()
        }
    }

    #[test_log::test]
    fn a_push_before_first_sight_is_not_watched_for_ci_even_read_later() {
        let early = "1111111111111111111111111111111111111111";
        let overlap = "2222222222222222222222222222222222222222";
        let mut linewright =
            Linewright::first_sight(pushes(vec![push_of_one("main", early, at(9, 0))]));

        linewright.poll(
            at(10, 5),
            pushes(vec![
                push_of_one("main", early, at(9, 0)),
                push_of_one("feature", overlap, at(9, 59)),
            ]),
        );

        assert_eq!(linewright.seen.watched_commits(), BTreeMap::new());
    }

    #[test_log::test]
    fn a_push_made_while_no_entry_used_a_ci_event_is_not_watched_once_one_does() {
        let mut linewright = Linewright::first_sight(Changes::default());
        linewright.used = used(&[EventName::Push]);
        linewright.poll(at(10, 5), pushes(vec![push("main", "alice", at(10, 2))]));
        linewright.used = used(&[EventName::Push, EventName::CheckSuiteCompleted]);

        linewright.poll(at(10, 10), Changes::default());

        assert_eq!(linewright.seen.watched_commits(), BTreeMap::new());
    }

    #[test_log::test]
    fn only_a_push_after_the_read_that_first_sees_a_ci_entry_is_watched() {
        let before_entry = "1111111111111111111111111111111111111111";
        let after_entry = "2222222222222222222222222222222222222222";
        let mut linewright = Linewright::first_sight(Changes::default());
        linewright.used = used(&[EventName::Push]);
        linewright.poll(at(10, 5), Changes::default());
        linewright.used = used(&[EventName::Push, EventName::CommitStatus]);

        linewright.poll(
            at(10, 10),
            pushes(vec![push_of_one("main", before_entry, at(10, 8))]),
        );
        let first = linewright.seen.watched_commits();
        linewright.poll(
            at(10, 15),
            pushes(vec![
                push_of_one("main", before_entry, at(10, 8)),
                push_of_one("feature", after_entry, at(10, 12)),
            ]),
        );

        assert_eq!(first, BTreeMap::new(), "pushed before the entry was seen");
        assert_eq!(
            linewright.seen.watched_commits(),
            [(after_entry.to_string(), at(10, 12))].into()
        );
    }

    #[test_log::test]
    fn a_commit_pushed_while_a_ci_event_was_used_stays_watched_after_the_entry_is_dropped_and_another_added()
     {
        let mut linewright = Linewright::first_sight(Changes::default());
        linewright.used = used(&[EventName::CheckSuiteCompleted]);
        linewright.poll(at(10, 5), pushes(vec![push("main", "alice", at(10, 2))]));
        linewright.used = used(&[EventName::Push]);
        linewright.poll(at(10, 10), Changes::default());
        linewright.used = used(&[EventName::CommitStatus]);

        linewright.poll(at(10, 15), Changes::default());

        assert_eq!(
            linewright.seen.watched_commits(),
            [(HEAD.to_string(), at(10, 2))].into()
        );
    }

    #[test_log::test]
    fn a_delivered_push_is_watched_by_the_same_rule_as_a_polled_one() {
        let early = "1111111111111111111111111111111111111111";
        let unwatched = "2222222222222222222222222222222222222222";
        let later = "3333333333333333333333333333333333333333";
        let mut linewright = Linewright::first_sight(Changes::default());

        linewright.deliver(
            at(10, 1),
            pushes(vec![push_of_one("main", early, at(9, 59))]),
        );
        linewright.used = used(&[EventName::Push]);
        linewright.deliver(
            at(10, 3),
            pushes(vec![push_of_one("main", unwatched, at(10, 2))]),
        );
        linewright.used = used(&[EventName::Push, EventName::CheckSuiteCompleted]);
        linewright.poll(at(10, 5), Changes::default());
        linewright.deliver(
            at(10, 7),
            pushes(vec![push_of_one("main", later, at(10, 6))]),
        );

        assert_eq!(
            linewright.seen.watched_commits(),
            [(later.to_string(), at(10, 6))].into(),
            "neither the push before first sight nor the one while no entry used a CI event"
        );
    }

    #[test_log::test]
    fn a_commit_pushed_again_stays_watched_for_a_day_after_its_latest_push() {
        let mut linewright = Linewright::first_sight(Changes::default());
        linewright.poll(at(10, 5), pushes(vec![push("main", "alice", at(10, 2))]));
        let again = at(10, 2) + TimeDelta::hours(20);
        linewright.poll(
            again + TimeDelta::minutes(3),
            pushes(vec![push("feature", "alice", again)]),
        );

        linewright.poll(at(10, 2) + KEPT + TimeDelta::minutes(5), Changes::default());

        assert_eq!(
            linewright.seen.watched_commits(),
            [(HEAD.to_string(), again)].into()
        );
    }

    #[test_log::test]
    fn the_head_of_a_push_whose_heads_cannot_be_compared_is_watched() {
        let mut linewright = Linewright::first_sight(Changes::default());
        let mut pushed = push("orphan", "alice", at(10, 2));
        pushed.compared = Compared::uncomparable();

        linewright.poll(at(10, 5), pushes(vec![pushed]));

        assert_eq!(
            linewright.seen.watched_commits(),
            [(HEAD.to_string(), at(10, 2))].into()
        );
    }

    #[test_log::test]
    fn an_optional_event_that_no_entry_uses_is_no_event() {
        let mut linewright = Linewright::first_sight(Changes::default());
        linewright.used = used(&[EventName::IssueLabeled]);

        let events = linewright.poll(
            at(10, 5),
            Changes {
                pushes: vec![push("main", "alice", at(10, 2))],
                attempts: vec![attempt(7, 1, at(10, 3))],
                ..Changes::default()
            },
        );

        assert_eq!(names(&events), []);
        assert_eq!(linewright.seen.heeded, BTreeMap::new());
    }

    #[test_log::test]
    fn an_event_that_an_entry_starts_using_is_one_only_for_what_happens_after_the_read_that_saw_the_entry()
     {
        let mut linewright = Linewright::first_sight(Changes::default());
        linewright.used = used(&[]);
        linewright.poll(at(10, 5), Changes::default());
        linewright.used = used(&[EventName::WorkflowRunCompleted]);

        let first = linewright.poll(
            at(10, 10),
            Changes {
                attempts: vec![attempt(7, 1, at(10, 8))],
                ..Changes::default()
            },
        );
        let later = linewright.poll(
            at(10, 15),
            Changes {
                attempts: vec![attempt(7, 1, at(10, 8)), attempt(8, 1, at(10, 12))],
                ..Changes::default()
            },
        );

        assert_eq!(
            names(&first),
            [],
            "the attempt completed before the entry was seen"
        );
        assert_eq!(
            later.iter().map(|event| event.at).collect::<Vec<_>>(),
            [at(10, 12)]
        );
        assert_eq!(
            linewright.seen.heeded,
            [(OptionalEvent::WorkflowRunCompleted, at(10, 10))].into()
        );
    }

    #[test_log::test]
    fn an_event_used_from_first_sight_is_heeded_since_it_and_one_no_longer_used_is_forgotten() {
        let mut linewright = Linewright::new();
        linewright.used = used(&[EventName::Push, EventName::CommitStatus]);
        linewright.poll(at(10, 0), Changes::default());
        let first = linewright.seen.heeded.clone();
        linewright.used = used(&[EventName::Push]);
        linewright.poll(at(10, 5), Changes::default());

        assert_eq!(
            first,
            [
                (OptionalEvent::Push, at(10, 0)),
                (OptionalEvent::CommitStatus, at(10, 0)),
            ]
            .into()
        );
        assert_eq!(
            linewright.seen.heeded,
            [(OptionalEvent::Push, at(10, 0))].into()
        );
    }

    #[test_log::test]
    fn the_reads_of_pushes_workflow_runs_and_ci_follow_the_events_that_entries_use() {
        let reads = |events: &[EventName]| {
            let used = used(events);
            let reads = used.store_reads();
            (
                reads.pushes,
                reads.attempts,
                used.commits_ci(),
                used.checks_completed(),
            )
        };

        assert_eq!(
            [
                reads(&[EventName::IssueLabeled, EventName::CronFired]),
                reads(&[EventName::Push]),
                reads(&[EventName::PullRequestSynchronized]),
                reads(&[EventName::WorkflowRunCompleted]),
                reads(&[EventName::CheckSuiteCompleted]),
                reads(&[EventName::CommitStatus]),
                reads(&[EventName::PullRequestChecksCompleted]),
            ],
            [
                (PushReads::Skipped, false, false, false),
                (PushReads::Compared, false, false, false),
                (PushReads::Listed, false, false, false),
                (PushReads::Skipped, true, false, false),
                (PushReads::Compared, true, true, false),
                (PushReads::Compared, true, true, false),
                (PushReads::Skipped, true, false, true),
            ]
        );
    }

    fn suites(suites: Vec<SuiteRead>) -> Changes {
        Changes {
            suites,
            ..Changes::default()
        }
    }

    fn statuses(statuses: Vec<StatusRead>) -> Changes {
        Changes {
            statuses,
            ..Changes::default()
        }
    }

    #[test_log::test]
    fn a_change_delivered_twice_or_delivered_and_polled_is_one_event() {
        let mut linewright = Linewright::first_sight(Changes::default());
        let delivered = Changes {
            pushes: vec![push("main", "alice", at(10, 1))],
            suites: vec![suite(1, vec![], at(10, 1))],
            statuses: vec![status("ci/lint", StatusState::Failure, at(10, 1))],
            attempts: vec![attempt(7, 1, at(10, 1))],
            ..Changes::default()
        };

        let first = linewright.deliver(at(10, 2), delivered.clone());
        let duplicate = linewright.deliver(at(10, 3), delivered.clone());
        let polled = linewright.poll(at(10, 5), delivered);

        assert_eq!(
            names(&first),
            [
                EventName::WorkflowRunCompleted,
                EventName::Push,
                EventName::CheckSuiteCompleted,
                EventName::CommitStatus,
            ]
        );
        assert_eq!(duplicate, []);
        assert_eq!(polled, []);
    }

    #[test_log::test]
    fn a_polled_change_delivered_after_is_no_event() {
        let mut linewright = Linewright::first_sight(Changes::default());
        let read = Changes {
            pushes: vec![push("main", "alice", at(10, 1))],
            suites: vec![suite(1, vec![], at(10, 1))],
            statuses: vec![status("ci/lint", StatusState::Failure, at(10, 1))],
            attempts: vec![attempt(7, 1, at(10, 1))],
            ..Changes::default()
        };

        let polled = linewright.poll(at(10, 5), read.clone());
        let delivered = linewright.deliver(at(10, 6), read);

        assert_eq!(polled.len(), 4);
        assert_eq!(delivered, []);
    }

    #[test_log::test]
    fn an_earlier_completion_or_status_delivered_after_a_later_one_is_no_event() {
        let mut linewright = Linewright::first_sight(Changes::default());
        let later = linewright.deliver(
            at(10, 4),
            Changes {
                suites: vec![suite(1, vec![], at(10, 3))],
                statuses: vec![status("ci/lint", StatusState::Success, at(10, 3))],
                ..Changes::default()
            },
        );

        let earlier_suite =
            linewright.deliver(at(10, 5), suites(vec![suite(1, vec![], at(10, 1))]));
        let earlier_status = linewright.deliver(
            at(10, 5),
            statuses(vec![status("ci/lint", StatusState::Failure, at(10, 1))]),
        );
        let other_name = linewright.deliver(
            at(10, 5),
            statuses(vec![status("ci/build", StatusState::Failure, at(10, 1))]),
        );

        assert_eq!(later.len(), 2);
        assert_eq!(earlier_suite, []);
        assert_eq!(earlier_status, []);
        assert_eq!(names(&other_name), [EventName::CommitStatus]);
    }

    #[test_log::test]
    fn a_change_delivered_more_than_a_day_after_it_happened_is_no_event() {
        let mut linewright = Linewright::first_sight(Changes::default());
        let day = TimeDelta::days(1);
        let arrived_at = at(11, 0) + day;
        let late = Changes {
            pushes: vec![push("main", "alice", at(10, 59))],
            suites: vec![suite(1, vec![], at(10, 59))],
            statuses: vec![status("ci/lint", StatusState::Failure, at(10, 59))],
            attempts: vec![attempt(7, 1, at(10, 59))],
            ..Changes::default()
        };
        let in_time = Changes {
            pushes: vec![push("feature", "alice", at(11, 1))],
            suites: vec![suite(2, vec![], at(11, 1))],
            statuses: vec![status("ci/build", StatusState::Failure, at(11, 1))],
            attempts: vec![attempt(8, 1, at(11, 1))],
            ..Changes::default()
        };

        let from_late = linewright.deliver(arrived_at, late);
        let from_in_time = linewright.deliver(arrived_at, in_time);

        assert_eq!(from_late, []);
        assert_eq!(from_in_time.len(), 4);
    }

    #[test_log::test]
    fn a_delivered_push_is_taken_in_only_where_an_entry_needs_it_and_it_can_be_an_event() {
        let mut linewright = Linewright::first_sight(Changes::default());
        linewright.poll(
            at(10, 5),
            Changes {
                pushes: vec![push("main", "alice", at(10, 2))],
                ..Changes::default()
            },
        );
        let delivered = |branch: &str, time: Timestamp| BranchPush {
            id: push(branch, "alice", time).id,
            by: Some(login("alice")),
            at: time,
        };
        let arrived_at = at(10, 6);
        let takes = |push: BranchPush, events: &[EventName]| {
            linewright
                .seen
                .takes_delivered_push(&push, arrived_at, &used(events))
        };

        assert!(takes(delivered("feature", at(10, 5)), &[EventName::Push]));
        assert!(takes(
            delivered("feature", at(10, 5)),
            &[EventName::CommitStatus]
        ));
        assert!(
            !takes(
                delivered("feature", at(10, 5)),
                &[EventName::PullRequestSynchronized]
            ),
            "no entry needs it compared"
        );
        assert!(
            !takes(delivered("main", at(10, 2)), &[EventName::Push]),
            "polled before"
        );
        assert!(
            !takes(delivered("feature", at(9, 0)), &[EventName::Push]),
            "made before Linewright first saw the repository"
        );
        assert!(
            !Linewright::new().seen.takes_delivered_push(
                &delivered("feature", at(10, 5)),
                arrived_at,
                &used(&[EventName::Push])
            ),
            "delivered before Linewright first saw the repository"
        );
    }

    #[test_log::test]
    fn a_delivered_push_more_than_a_day_late_is_not_taken_in() {
        let mut linewright = Linewright::first_sight(Changes::default());
        let made = at(10, 2);
        let arrived_at = made + TimeDelta::days(1) + TimeDelta::minutes(1);
        linewright.poll(arrived_at - TimeDelta::hours(1), Changes::default());
        let push = BranchPush {
            id: push("feature", "alice", made).id,
            by: Some(login("alice")),
            at: made,
        };

        assert!(!linewright.seen.takes_delivered_push(
            &push,
            arrived_at,
            &used(&[EventName::Push])
        ));
    }

    #[test_log::test]
    fn a_push_seen_again_with_a_time_a_second_later_is_no_event() {
        let mut linewright = Linewright::first_sight(Changes::default());
        let polled = Changes {
            pushes: vec![push("main", "alice", at(10, 1))],
            ..Changes::default()
        };
        let mut delivered = polled.clone();
        delivered.pushes[0].at += TimeDelta::seconds(1);
        delivered.pushes[0].compared = Compared::Known;

        let first = linewright.poll(at(10, 5), polled);
        let again = linewright.deliver(at(10, 6), delivered);

        assert_eq!(names(&first), [EventName::Push]);
        assert_eq!(again, []);
    }

    #[test_log::test]
    fn a_delivery_before_first_sight_is_no_event_and_no_sight() {
        let mut linewright = Linewright::new();

        let events = linewright.deliver(
            at(9, 0),
            Changes {
                pushes: vec![push("main", "alice", at(8, 59))],
                suites: vec![suite(1, vec![], at(8, 59))],
                ..Changes::default()
            },
        );

        assert_eq!(events, []);
        assert_eq!(linewright.seen, Observed::default());
    }

    #[test_log::test]
    fn a_ci_delivery_leaves_the_cursor_where_it_was() {
        let mut linewright = Linewright::first_sight(Changes::default());
        let cursor = linewright.seen.cursor();

        linewright.deliver(at(10, 30), suites(vec![suite(1, vec![], at(10, 29))]));

        assert_eq!(linewright.seen.cursor(), cursor);
    }
}
