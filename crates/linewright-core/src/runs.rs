//! Linewright's record of its runs: each run by its number, what started
//! it, the stages it went through, the journal of its writes, each worker's
//! session, the files it started from and how it ended; and beside the runs,
//! the events that wait and each schedule's last time.

pub mod files;
mod rows;

#[cfg(feature = "test-utils")]
pub(crate) use rows::keep_operator_env;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{NaiveDate, TimeDelta};
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::cost::{Figures, Money, RunCost, SessionCost, SessionSpend, TurnDollars};
use crate::daily_cost::{self, Limit};
use crate::database::Database;
use crate::domain::{Number, Openness, Repo, Timestamp};
use crate::engine::{self, LastTimes, Limits, Moved, ScheduleKey};
use crate::git::CommitId;
use crate::harness::Reported;
use crate::input::Input;
use crate::layer::Layer;
use crate::phrase::{Phrase, Status};
use crate::pipeline::{EntryKey, StageName};
use crate::session::{Earlier, SessionOrigin};
use crate::session_env::OperatorEnv;
use crate::status::{DayCostShown, Paint};
use crate::transcript::Live;
use crate::work_settings::{Effort, SessionSettings, Setting, TimeoutSetting};

/// A run's ID: a number that Linewright gives the run as it starts, from 1,
/// which never changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunId(u64);

impl RunId {
    /// The run ID `n`, `None` for 0, which no run has.
    pub fn new(n: u64) -> Option<RunId> {
        (n > 0).then_some(RunId(n))
    }

    pub fn get(self) -> u64 {
        self.0
    }

    /// As the database keeps it.
    pub(crate) fn row(self) -> Result<i64> {
        i64::try_from(self.0).with_context(|| format!("the run {self} is beyond the database"))
    }

    pub(crate) fn of_row(id: i64) -> Result<RunId> {
        u64::try_from(id)
            .ok()
            .and_then(RunId::new)
            .with_context(|| format!("{id} is not a run ID"))
    }
}

/// Only digits, as `Display` writes them: not 0, and with no leading 0;
/// `"X" is not a run ID` otherwise.
impl std::str::FromStr for RunId {
    type Err = String;

    fn from_str(id: &str) -> Result<RunId, String> {
        let not_one = || not_a_run_id(id);
        if id.starts_with('0') || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(not_one());
        }
        id.parse().ok().and_then(RunId::new).ok_or_else(not_one)
    }
}

/// `schedule` as its row of the record keeps it: its entry, a space, and
/// its cron expression.
fn schedule_row(schedule: &ScheduleKey) -> String {
    format!("{} {}", schedule.entry, schedule.schedule)
}

/// The schedule whose row of the record is `row`.
fn schedule_of_row(row: &str) -> Result<ScheduleKey> {
    let (entry, schedule) = row
        .split_once(' ')
        .with_context(|| format!("the schedule `{row}` names no entry"))?;
    Ok(ScheduleKey {
        entry: entry.parse().with_context(|| {
            format!("the schedule `{row}` names `{entry}`, which is not an entry of `on`")
        })?,
        schedule: schedule.to_string(),
    })
}

/// Why `value` is refused as a run ID, the value as it was given.
pub fn not_a_run_id(value: impl fmt::Display) -> String {
    format!("\"{value}\" is not a run ID")
}

impl fmt::Display for RunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A number in JSON.
impl Serialize for RunId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.0)
    }
}

/// From a number, or from its text, such as a query string gives it.
impl<'de> Deserialize<'de> for RunId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<RunId, D::Error> {
        struct Visitor;

        impl serde::de::Visitor<'_> for Visitor {
            type Value = RunId;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a run ID, a number from 1")
            }

            fn visit_u64<E: serde::de::Error>(self, n: u64) -> Result<RunId, E> {
                RunId::new(n).ok_or_else(|| E::custom(not_a_run_id(n)))
            }

            fn visit_i64<E: serde::de::Error>(self, n: i64) -> Result<RunId, E> {
                u64::try_from(n)
                    .ok()
                    .and_then(RunId::new)
                    .ok_or_else(|| E::custom(not_a_run_id(n)))
            }

            fn visit_str<E: serde::de::Error>(self, id: &str) -> Result<RunId, E> {
                id.parse().map_err(E::custom)
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

impl schemars::JsonSchema for RunId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "RunId".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "A run ID: a number from 1.",
            "type": "integer",
            "minimum": 1,
        })
    }
}

/// How a run ended, or that it is in flight: working, or at a wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Done,
    Failed,
    Cancelled,
    Working,
    Waiting,
}

impl Outcome {
    pub const ALL: [Outcome; 5] = [
        Outcome::Done,
        Outcome::Failed,
        Outcome::Cancelled,
        Outcome::Working,
        Outcome::Waiting,
    ];

    /// Its name, as in JSON.
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::Failed => "failed",
            Outcome::Cancelled => "cancelled",
            Outcome::Working => "working",
            Outcome::Waiting => "waiting",
        }
    }

    /// The status it shows as.
    pub fn status(self) -> Status {
        match self {
            Outcome::Done => Status::Done,
            Outcome::Failed => Status::Failed,
            Outcome::Cancelled => Status::Cancelled,
            Outcome::Working => Status::InFlight,
            Outcome::Waiting => Status::Paused,
        }
    }

    /// Whether the run has not ended.
    pub fn in_flight(self) -> bool {
        matches!(self, Outcome::Working | Outcome::Waiting)
    }

    fn parse(name: &str) -> Result<Outcome> {
        Outcome::ALL
            .into_iter()
            .find(|outcome| outcome.name() == name)
            .with_context(|| format!("{name:?} is not a run's outcome"))
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Where a run stands: in flight, working or at a wait, or how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Working {
        /// The session its stage works in, from 1 among its sessions;
        /// `None` before the session starts, or where the record does not
        /// say.
        session: Option<usize>,
    },
    Waiting,
    Done {
        at: Timestamp,
    },
    Cancelled {
        at: Timestamp,
    },
    Failed {
        at: Timestamp,
        reason: String,
        then: AfterFailing,
    },
}

/// What follows a run's failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterFailing {
    /// It waits for a person to resume or discard it.
    Kept,
    /// A person resumed it at `since`, and it goes on once it can.
    Resuming { since: Timestamp },
    /// A person discarded it, or its item closed: it never goes on.
    Discarded,
}

impl AfterFailing {
    /// What follows a failure where the record says whether the run was
    /// discarded, and since when it is resuming, if it is.
    ///
    /// # Errors
    ///
    /// Where the run is both discarded and resuming.
    pub fn of_parts(discarded: bool, resuming_since: Option<Timestamp>) -> Result<AfterFailing> {
        match (discarded, resuming_since) {
            (false, None) => Ok(AfterFailing::Kept),
            (false, Some(since)) => Ok(AfterFailing::Resuming { since }),
            (true, None) => Ok(AfterFailing::Discarded),
            (true, Some(_)) => anyhow::bail!("a discarded run is not resuming"),
        }
    }
}

impl State {
    /// The state that a record's outcome, end, reason and what followed a
    /// failure make, or why they make none: a working run works in the
    /// session `working`, from 1, if any, and a run of any other outcome in
    /// none.
    ///
    /// # Errors
    ///
    /// When they do not go together, such as a reason for a run that did
    /// not fail.
    pub fn of_parts(
        outcome: Outcome,
        ended_at: Option<Timestamp>,
        reason: Option<String>,
        then: AfterFailing,
        working: Option<usize>,
    ) -> Result<State> {
        let state = match (outcome, ended_at, reason, then) {
            (Outcome::Working, None, None, AfterFailing::Kept) => {
                State::Working { session: working }
            }
            (Outcome::Waiting, None, None, AfterFailing::Kept) => State::Waiting,
            (Outcome::Done, Some(at), None, AfterFailing::Kept) => State::Done { at },
            (Outcome::Cancelled, Some(at), None, AfterFailing::Kept) => State::Cancelled { at },
            (Outcome::Failed, Some(at), Some(reason), then) => State::Failed { at, reason, then },
            (outcome, ..) => {
                anyhow::bail!(
                    "a {outcome} run's end, reason and what followed a failure do not go together"
                )
            }
        };
        Ok(state)
    }

    pub fn outcome(&self) -> Outcome {
        match self {
            State::Working { .. } => Outcome::Working,
            State::Waiting => Outcome::Waiting,
            State::Done { .. } => Outcome::Done,
            State::Cancelled { .. } => Outcome::Cancelled,
            State::Failed { .. } => Outcome::Failed,
        }
    }

    /// The time from `started_at` to the run's end, or for a run in flight,
    /// as of `now`.
    pub fn lasted(&self, started_at: Timestamp, now: Timestamp) -> TimeDelta {
        self.ended_at().unwrap_or(now) - started_at
    }

    /// When the run ended; `None` in flight.
    pub fn ended_at(&self) -> Option<Timestamp> {
        match self {
            State::Working { .. } | State::Waiting => None,
            State::Done { at } | State::Cancelled { at } | State::Failed { at, .. } => Some(*at),
        }
    }

    /// Why the run failed.
    pub fn reason(&self) -> Option<&str> {
        match self {
            State::Failed { reason, .. } => Some(reason),
            State::Working { .. }
            | State::Waiting
            | State::Done { .. }
            | State::Cancelled { .. } => None,
        }
    }

    /// Whether the run failed and was not discarded, kept or resuming.
    pub fn failed_not_discarded(&self) -> bool {
        matches!(
            self,
            State::Failed {
                then: AfterFailing::Kept | AfterFailing::Resuming { .. },
                ..
            }
        )
    }

    /// Whether the failed run was discarded.
    pub fn discarded(&self) -> bool {
        matches!(
            self,
            State::Failed {
                then: AfterFailing::Discarded,
                ..
            }
        )
    }
}

/// What started a run: the event, or the time of a schedule, as its JSON
/// gives it, and the entry of the pipeline's `on` that it fitted, from 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StartedBy {
    pub event: serde_json::Value,
    pub entry: NonZeroU32,
}

impl StartedBy {
    /// The event's name, such as `issue_labeled` or `cron_fired`, as its
    /// JSON gives it.
    pub fn event_name(&self) -> Option<&str> {
        self.event["event"].as_str()
    }
}

/// How a run's item stood when the run started, as Linewright last read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum AtStart {
    Open,
    Closed { at: Timestamp },
}

impl AtStart {
    /// How the item of a run stood at its start, as Linewright last read it
    /// then.
    pub fn of(read: Openness) -> AtStart {
        match read {
            Openness::Open => AtStart::Open,
            Openness::Closed { at } => AtStart::Closed { at },
        }
    }

    /// How an item that stood as this at a run's start stands now, as `now`.
    /// An item closed by the close it was closed by at the start was closed
    /// before the start; one closed by another close, after a reopening, was
    /// closed since.
    fn closing(self, now: Openness) -> Closing {
        match (self, now) {
            (_, Openness::Open) => Closing::Open,
            (AtStart::Closed { at: then }, Openness::Closed { at }) if then == at => {
                Closing::BeforeStart
            }
            (AtStart::Open | AtStart::Closed { .. }, Openness::Closed { .. }) => {
                Closing::SinceStart
            }
        }
    }
}

/// How an item that a run holds stands now, against the run's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closing {
    Open,
    /// Closed or merged since the run started: the run's start saw it open,
    /// or closed by an earlier close.
    SinceStart,
    /// Closed or merged by the close that it was closed by when the run
    /// started.
    BeforeStart,
}

/// How an item stands now against the start of a run that holds it: the
/// run's item `item`, which stood as `at_start` at its start, or another,
/// such as its pull request, taken as open at the start.
fn closing(item: Option<StartedItem>, number: Number, now: Openness) -> Closing {
    match item {
        Some(item) if item.number == number => item.at_start.closing(now),
        Some(_) | None => AtStart::Open.closing(now),
    }
}

/// A run's item, with how it stood when the run started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartedItem {
    pub number: Number,
    pub at_start: AtStart,
}

/// The files a run started from, as the database keeps them once for every
/// run that started from the same: by their paths under `.linewright/`.
pub type Files = BTreeMap<String, String>;

/// Where the database keeps the files of a run.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(transparent)]
pub struct FilesId(i64);

/// What a run begins with.
#[derive(Clone, Debug, PartialEq)]
pub struct Begin {
    pub started_by: StartedBy,
    /// The key of the entry of `on` that started it, which its limit
    /// counts it by: `None` for a run that no limit counts.
    pub entry_key: Option<EntryKey>,
    pub item: Option<StartedItem>,
    pub pull: Option<Number>,
    pub branch: Option<String>,
    pub files: FilesId,
    /// The operator's `session-env` and `session-pass-env` as the run
    /// starts, which its sessions' variables are made from whatever they
    /// are later.
    pub operator_env: OperatorEnv,
    pub at: Timestamp,
}

/// Where a run in flight is: the stage, the groups around it, and whether
/// it waits there or works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub stage: String,
    /// The groups around the stage, outermost first, each with the round
    /// that the run is in there.
    pub frames: engine::Frames,
    pub standing: Standing,
}

/// Whether a run works at a stage, or waits there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    Working,
    /// At a wait about this commit, the head of the run's pull request when
    /// it came there.
    Waiting(CommitId),
}

/// A run that came to a stage: the visit of the stage, and those of the
/// groups that it entered on the way, outermost first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrived {
    pub visit: Visit,
    pub entered: Vec<Visit>,
}

/// A run that came to a wait: the visits of the wait and of the groups that
/// it entered on the way, and the runs that waited on its pull request,
/// which its coming cancelled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameToWait {
    pub arrived: Arrived,
    pub cancelled: Vec<RunId>,
}

/// One time that a run came to a stage, by its place among them, from 1.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(transparent)]
pub struct Visit(NonZeroU32);

impl Visit {
    pub fn new(n: u32) -> Option<Visit> {
        NonZeroU32::new(n).map(Visit)
    }

    pub fn get(self) -> u32 {
        self.0.get()
    }
}

/// An issue or a pull request that the outputs of a stage's result made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Output {
    Issue(u64),
    PullRequest(u64),
}

impl Output {
    pub fn number(self) -> Number {
        match self {
            Output::Issue(n) | Output::PullRequest(n) => Number(n),
        }
    }
}

/// A stage that a run came to, as the record keeps it: an agent stage, a
/// wait, or a group with the visits of its own stages.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StageVisit {
    pub stage: String,
    /// The round of the loop around it, from 1; 1 outside a loop.
    pub round: NonZeroU32,
    #[serde(flatten)]
    pub kind: VisitKind,
    /// The stage's outcome, by its name in the pipeline; `None` until it
    /// ends, for the stage that the run's end ended, failed or cancelled,
    /// which ends with no outcome of its own, and for a group that a failed
    /// or cancelled run left open.
    pub outcome: Option<String>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

/// What kind of stage a visit is to, with what the visit holds of its own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VisitKind {
    Agent {
        /// What the outputs of its result made, in order.
        outputs: Vec<Output>,
        /// What its turns cost; `None` where the harness gave no figures.
        #[schemars(with = "Option<BTreeMap<String, serde_json::Value>>")]
        cost: Option<Figures>,
    },
    Wait,
    Group {
        /// The visits to its own stages, in order.
        stages: StageVisits,
    },
}

impl StageVisit {
    /// Whether it is a visit to a group.
    pub fn is_group(&self) -> bool {
        matches!(self.kind, VisitKind::Group { .. })
    }

    /// Whether it is a visit to a wait.
    pub fn is_wait(&self) -> bool {
        matches!(self.kind, VisitKind::Wait)
    }

    /// What its turns cost, or for a group, the turns of every agent stage
    /// under it; `None` where that is not known, and for a wait, which has
    /// none.
    pub fn cost(&self) -> Option<Figures> {
        match &self.kind {
            VisitKind::Agent { cost, .. } => cost.clone(),
            VisitKind::Wait => None,
            VisitKind::Group { stages } => stages
                .0
                .iter()
                .filter(|visit| !visit.is_wait())
                .try_fold(Figures::default(), |all, visit| {
                    Some(all.plus(&visit.cost()?))
                }),
        }
    }

    /// What the outputs of its result made, in order, or for a group, those
    /// of every agent stage under it.
    pub fn outputs(&self) -> Vec<Output> {
        match &self.kind {
            VisitKind::Agent { outputs, .. } => outputs.clone(),
            VisitKind::Wait => vec![],
            VisitKind::Group { stages } => stages.0.iter().flat_map(StageVisit::outputs).collect(),
        }
    }
}

/// The stages that a run came to, as a tree: the visits at the top, each
/// visit to a group holding those to its own stages. A visit's [`Visit`] is
/// its place in the tree's rows, from 1.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct StageVisits(#[schemars(with = "Vec<serde_json::Value>")] Vec<StageVisit>);

impl StageVisits {
    /// The visits `visits`, at the top.
    pub fn new(visits: Vec<StageVisit>) -> StageVisits {
        StageVisits(visits)
    }

    /// The visits at the top, in order.
    pub fn top(&self) -> &[StageVisit] {
        &self.0
    }

    /// Every visit, each with its depth, 0 at the top: each visit to a group
    /// before those to its own stages.
    pub fn rows(&self) -> impl Iterator<Item = (usize, &StageVisit)> {
        let mut rows = vec![];
        push_rows(&self.0, 0, &mut rows);
        rows.into_iter()
    }

    /// The visits to agent stages and waits, in order, without the groups'.
    pub fn leaves(&self) -> impl Iterator<Item = &StageVisit> {
        self.rows()
            .map(|(_, visit)| visit)
            .filter(|visit| !visit.is_group())
    }

    /// The last visit at the top, and in each visit to a group on the way,
    /// its last: where the run is, or where it ended, outermost first.
    pub fn current(&self) -> Vec<&StageVisit> {
        let mut chain = vec![];
        let mut visits = &self.0;
        while let Some(last) = visits.last() {
            chain.push(last);
            match &last.kind {
                VisitKind::Group { stages } => visits = &stages.0,
                VisitKind::Agent { .. } | VisitKind::Wait => break,
            }
        }
        chain
    }

    /// The last visit to an agent stage or a wait, with its [`Visit`].
    pub fn last_leaf(&self) -> Option<(Visit, &StageVisit)> {
        self.numbered()
            .filter(|(_, visit)| !visit.is_group())
            .last()
    }

    /// Whether the run went through `stage`, at any depth.
    pub fn went_through(&self, stage: &str) -> bool {
        self.rows().any(|(_, visit)| visit.stage == stage)
    }

    /// The first visit to `stage`, at any depth, with its [`Visit`].
    pub fn first(&self, stage: &str) -> Option<(Visit, &StageVisit)> {
        self.numbered().find(|(_, visit)| visit.stage == stage)
    }

    /// Every visit, in the order of [`StageVisits::rows`], with its
    /// [`Visit`].
    pub fn numbered(&self) -> impl Iterator<Item = (Visit, &StageVisit)> {
        self.rows()
            .zip(1..)
            .filter_map(|((_, visit), n)| Some((Visit::new(n)?, visit)))
    }
}

/// Pushes onto `rows` each of `visits` at `depth`, each visit to a group
/// followed by those to its own stages.
fn push_rows<'a>(visits: &'a [StageVisit], depth: usize, rows: &mut Vec<(usize, &'a StageVisit)>) {
    for visit in visits {
        rows.push((depth, visit));
        if let VisitKind::Group { stages } = &visit.kind {
            push_rows(&stages.0, depth + 1, rows);
        }
    }
}

/// A write of a run: the write at `write`, from 0, of the output at
/// `output`, from 0 in the result's `outputs`, of the result of `visit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WriteKey {
    pub run: RunId,
    pub visit: Visit,
    pub output: u32,
    pub write: u32,
}

impl WriteKey {
    pub fn output(&self) -> OutputKey {
        OutputKey {
            run: self.run,
            visit: self.visit,
            output: self.output,
        }
    }
}

/// An output of a run: the output at `output`, from 0 in the `outputs` of
/// the result of `visit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputKey {
    pub run: RunId,
    pub visit: Visit,
    pub output: u32,
}

/// How an output ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "end", rename_all = "kebab-case")]
pub enum End {
    /// It was made, with these warnings.
    Done {
        warnings: Vec<String>,
    },
    /// It was not made, for this reason, and has not failed.
    Skipped {
        why: String,
    },
    Failed {
        error: crate::outputs::OutputError,
    },
}

/// A write as the journal keeps it: what it was to write, as it began, and
/// what it wrote, once it was done.
#[derive(Clone, Debug, PartialEq)]
pub struct Journalled {
    pub key: WriteKey,
    pub intent: serde_json::Value,
    pub begun_at: Timestamp,
    /// `None` while it is in doubt: begun, and not known to be done.
    pub written: Option<(serde_json::Value, Timestamp)>,
}

/// A worker's session in a run, as the record keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkerSession {
    pub worker: String,
    /// The harness's own ID of the session, which resumes it.
    pub harness: String,
    /// Where its record is.
    pub record: PathBuf,
    /// The time that its timeout has counted across its stages.
    pub counted: Duration,
    /// What it ran with, and where each setting came from.
    pub ran: Ran,
    pub cost: SessionCost,
    /// Where it started from.
    pub origin: SessionOrigin,
}

/// A session's number in its run, which names it in the run's record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionNumber(pub(crate) i64);

/// A session of a run: the run, and the session's number there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionOf {
    pub run: RunId,
    pub number: SessionNumber,
}

/// A worker's session in a run, with its number there.
#[derive(Clone, Debug, PartialEq)]
pub struct NumberedSession {
    pub number: SessionNumber,
    pub session: WorkerSession,
}

/// The session that a stage's visit works in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StageSession<'a> {
    /// A session that starts as the stage's: no later stage goes on in it
    /// until it is kept so ([`Next::GoesOnInIt`]).
    New(&'a WorkerSession),
    /// The run's session of this number, which the stage goes on in.
    GoesOn(SessionNumber),
}

/// What follows a session that a stage is done with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// The worker's later stages, and the stage itself when it starts
    /// again, go on in it.
    GoesOnInIt,
    /// The stage, when it starts again, starts a new session after it,
    /// unless a later stage already goes on in it.
    StartsAnew,
}

/// A run in flight, as the record has it.
#[derive(Clone, Debug, PartialEq)]
pub struct InFlight {
    pub id: RunId,
    pub started_by: StartedBy,
    pub item: Option<StartedItem>,
    pub pull: Option<Number>,
    pub branch: Option<String>,
    pub files: FilesId,
    /// The operator's `session-env` and `session-pass-env` as it started.
    pub operator_env: OperatorEnv,
    /// Its stage, the time it came to it, and the stage's visit; `None`
    /// before its first.
    pub at: Option<(Visit, Position, Timestamp)>,
    /// The outcome of its stage, once the stage has ended: its outputs are
    /// made.
    pub stage_outcome: Option<String>,
    /// What the turns of its stage cost, as far as the record keeps it.
    pub stage_cost: Option<Figures>,
    /// The result of its stage, once accepted, whose outputs a restart
    /// makes.
    pub result: Option<serde_json::Value>,
    /// Its clone, by its name under `clones`.
    pub clone: Option<String>,
    /// The head of its branch in the store when it last took or pushed it.
    pub taken: Option<CommitId>,
}

/// What the record keeps of a run in flight beside its row and its stages.
struct Beside {
    files: FilesId,
    result: Option<serde_json::Value>,
    /// The commit of its last stage, where that is a wait.
    wait_commit: Option<CommitId>,
    clone: Option<String>,
    taken: Option<CommitId>,
    operator_env: OperatorEnv,
}

impl InFlight {
    /// How `number`, which it holds, stands now, as `now`, against its
    /// start.
    pub fn closing(&self, number: Number, now: Openness) -> Closing {
        closing(self.item, number, now)
    }

    /// `run`, with what the record keeps `beside` it, as it goes on from
    /// where it is.
    fn of(run: Recorded, beside: Beside) -> Result<InFlight> {
        let chain = run.stages.current();
        let at = match (chain.split_last(), run.stages.last_leaf()) {
            (Some((last, _)), Some((visit, _))) => Some((
                visit,
                Position {
                    stage: last.stage.clone(),
                    frames: frames_of(&chain)?,
                    standing: if last.is_wait() {
                        Standing::Waiting(beside.wait_commit.with_context(|| {
                            format!("the wait of the run {} has no commit", run.id)
                        })?)
                    } else {
                        Standing::Working
                    },
                },
                last.started_at,
            )),
            _ => None,
        };
        let last = chain.last().filter(|last| !last.is_group());
        Ok(InFlight {
            stage_outcome: last.and_then(|last| last.outcome.clone()),
            stage_cost: last.and_then(|last| last.cost()),
            id: run.id,
            item: run.item,
            started_by: run.started_by,
            pull: run.pull,
            branch: run.branch,
            files: beside.files,
            operator_env: beside.operator_env,
            at,
            result: beside.result,
            clone: beside.clone,
            taken: beside.taken,
        })
    }
}

/// The frames of the groups of `chain`, a chain of visits from the top
/// that [`StageVisits::current`] gives: each group's with the round of the
/// visit inside it, which is the round that the run is in there.
fn frames_of(chain: &[&StageVisit]) -> Result<engine::Frames> {
    chain
        .windows(2)
        .map(|pair| {
            let [group, inner] = pair else {
                unreachable!("a window of two");
            };
            Ok(engine::Frame {
                group: StageName::new(&group.stage)
                    .with_context(|| format!("`{}` is not a group's name", group.stage))?,
                round: inner.round,
            })
        })
        .collect::<Result<_>>()
        .map(engine::Frames::new)
}

/// Where the record keeps an event that waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WaitingEventId(i64);

/// An event that waits to be handled, as the record keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct WaitingEvent {
    pub id: WaitingEventId,
    pub item: Option<Number>,
    pub at: Timestamp,
    pub event: serde_json::Value,
}

/// Why a failed run cannot be resumed or discarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum NotFailed {
    #[error("there is no such run")]
    NoSuchRun,
    #[error("the run is not failed")]
    NotFailed,
    #[error("the run was discarded")]
    Discarded,
}

/// Why a run does not go on: it is not a failed run that a person resumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the run is not resuming")]
pub struct NotResuming;

/// How a trial's run ended, as benchmark runs keep it: the outcome of a run
/// of the pipeline, other than working.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Ending {
    Done,
    Cancelled,
    Failed,
    /// Its run came to a wait.
    Waiting,
}

/// The outcome of a trial's run, as benchmark runs keep it, by its name in
/// JSON: how it ended, or that a stop interrupted it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum OutcomeName {
    Ended(Ending),
    Unended(Unended),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Unended {
    Interrupted,
}

impl OutcomeName {
    /// Whether the run failed at its work, as opposed to being stopped.
    pub fn failed(self) -> bool {
        matches!(self, OutcomeName::Ended(Ending::Failed))
    }

    /// Its words.
    pub fn word(self) -> &'static str {
        match self {
            OutcomeName::Ended(ending) => match ending {
                Ending::Done => "done",
                Ending::Cancelled => "cancelled",
                Ending::Failed => "failed",
                Ending::Waiting => "waiting",
            },
            OutcomeName::Unended(Unended::Interrupted) => "interrupted",
        }
    }

    /// The status it shows as.
    pub fn status(self) -> Status {
        match self {
            OutcomeName::Ended(ending) => match ending {
                Ending::Done => Status::Done,
                Ending::Failed => Status::Failed,
                Ending::Cancelled => Status::Cancelled,
                Ending::Waiting => Outcome::Waiting.status(),
            },
            OutcomeName::Unended(Unended::Interrupted) => Status::Cancelled,
        }
    }
}

/// Why a session ended unexpectedly, other than its agent giving up.
/// `Display` gives the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnexpectedEnd {
    /// It reached its timeout, `after`, which `setting` gives.
    TimedOut {
        after: std::time::Duration,
        setting: TimeoutSetting,
    },
    /// Its last result was still not accepted, `why` being each reason
    /// that result failed for, joined by "; ".
    NotAccepted { why: String },
    /// It failed on its infrastructure, and again on the retry, with `error`.
    Infrastructure { error: String },
    /// The harness ended it with the error `kind`.
    HarnessError { kind: String },
    /// The harness stopped without a result.
    NoResult,
}

impl fmt::Display for UnexpectedEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UnexpectedEnd::TimedOut { after, .. } => write!(
                f,
                "it timed out after {}",
                Phrase::default().duration(after.as_secs(), None)
            ),
            UnexpectedEnd::NotAccepted { why } => write!(f, "its result was not accepted: {why}"),
            UnexpectedEnd::Infrastructure { error } => {
                write!(f, "it failed on its infrastructure: {error}")
            }
            UnexpectedEnd::HarnessError { kind } => write!(f, "the harness ended it with `{kind}`"),
            UnexpectedEnd::NoResult => f.write_str("the harness stopped without a result"),
        }
    }
}

/// A session of a run: where its records are, its worker, what it ran
/// with and what it cost.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionEntry {
    pub dir: PathBuf,
    pub worker: String,
    pub ran: Ran,
    pub cost: SessionCost,
}

/// What the reports of a session make of what it ran with and what it
/// cost: the last model reported wins, its spend is as its turns' reports
/// make it, and its time is the one its end reports.
#[derive(Debug)]
pub(crate) struct SessionReports {
    ran: Ran,
    spend: SessionSpend,
    time: Option<std::time::Duration>,
}

impl SessionReports {
    /// A session that runs with `ran`, before any report.
    pub(crate) fn new(ran: Ran) -> SessionReports {
        SessionReports {
            ran,
            spend: SessionSpend::new(),
            time: None,
        }
    }

    /// A session that goes on with `ran` from what it cost so far, `cost`.
    pub(crate) fn resumed(ran: Ran, cost: SessionCost) -> SessionReports {
        SessionReports {
            ran,
            spend: SessionSpend::resumed(cost.spend),
            time: cost.time,
        }
    }

    pub(crate) fn reported(&mut self, reported: Reported) {
        match reported {
            Reported::Model(model) => self.ran.reported_model = Some(model),
            Reported::TurnStarted => self.spend.turn_started(),
            Reported::TurnEnded(turn) => self.spend.turn_ended(turn),
        }
    }

    /// The session ended, its session timeout having counted `time`.
    pub(crate) fn ended(&mut self, time: std::time::Duration) {
        self.time = Some(time);
    }

    pub(crate) fn ran(&self) -> &Ran {
        &self.ran
    }

    pub(crate) fn cost(&self) -> SessionCost {
        SessionCost {
            time: self.time,
            spend: self.spend.figures().cloned(),
        }
    }
}

/// What a session ran with: its model and effort as Linewright set them,
/// the model as the harness reported it ran, and where each of its settings
/// and brief files came from. The effort is `None` for a model without one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Ran {
    pub model: String,
    /// `None` until the harness reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    pub layers: Layers,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Layers {
    pub settings: BTreeMap<Setting, Layer>,
    /// By the file's path under `briefs/`, such as `prompts/triage.md` or
    /// `plugin/skills/tdd/SKILL.md`.
    pub briefs: BTreeMap<String, Layer>,
}

impl Ran {
    /// What a session ran with `settings`, its program given `effort`.
    pub fn new(settings: &SessionSettings, effort: Option<Effort>) -> Ran {
        Ran {
            model: settings.model.value.to_string(),
            reported_model: None,
            effort,
            layers: Layers {
                settings: settings.sources(),
                briefs: BTreeMap::new(),
            },
        }
    }

    /// ", effort EFFORT", or nothing for a model without effort.
    pub fn effort_suffix(&self) -> String {
        self.effort
            .map(|effort| format!(", effort {effort}"))
            .unwrap_or_default()
    }

    /// The model the harness reported the session ran, else the one set.
    pub fn model_ran(&self) -> &str {
        self.reported_model.as_deref().unwrap_or(&self.model)
    }
}

/// The work directory's record of runs, in its database.
#[derive(Clone)]
pub struct Runs {
    db: Database,
}

impl Runs {
    pub fn new(db: Database) -> Runs {
        Runs { db }
    }

    fn work_dir(&self) -> &Path {
        self.db.work_dir()
    }

    /// The database the runs are kept in.
    pub fn database(&self) -> &Database {
        &self.db
    }

    /// Keeps `files`, once whatever how many runs start from them.
    pub async fn keep_files(&self, files: &Files) -> Result<FilesId> {
        rows::keep_files(self.db.pool(), files).await
    }

    /// The files kept as `id`.
    pub async fn files(&self, id: FilesId) -> Result<Option<Files>> {
        rows::files(self.db.pool(), id).await
    }

    /// Records a run that begins, working, at no stage yet, and gives it its
    /// ID.
    pub async fn begin(&self, begin: &Begin) -> Result<RunId> {
        rows::begin(self.db.pool(), begin).await
    }

    /// What the entries' limits count on each of `items`: the runs that
    /// entries started on it, when a person last acted on it, and when
    /// Linewright last refused an event through each entry on it.
    pub async fn limits(&self, items: &BTreeSet<Number>) -> Result<Limits> {
        rows::limits(self.db.pool(), items).await
    }

    /// Records that a person acted on `item` at `at`, unless one is
    /// recorded to have acted on it later.
    pub async fn person_acted(&self, item: Number, at: Timestamp) -> Result<()> {
        rows::person_acted(self.db.pool(), item, at).await
    }

    /// Records that Linewright refused an event through the entry `entry`
    /// on `item` at `at`, for its limit.
    pub async fn limit_refused(&self, entry: &EntryKey, item: Number, at: Timestamp) -> Result<()> {
        rows::limit_refused(self.db.pool(), entry, item, at).await
    }

    /// Records that run `run` came to the agent stage at `to`, at `at`,
    /// working there, having moved there by `moved`: it ends the groups
    /// that `moved` ends, with the outcome of the stage that ended them, and
    /// enters those it enters, all at once. A run comes to a wait by
    /// [`Runs::come_to_wait`].
    ///
    /// # Errors
    ///
    /// Where `run` is not in flight, the groups open in its record are not
    /// those around `to` once `moved` is applied, or the record cannot be
    /// written.
    pub async fn arrive(
        &self,
        run: RunId,
        moved: &Moved,
        to: &engine::Position,
        at: Timestamp,
    ) -> Result<Arrived> {
        rows::arrive(self.db.pool(), run, moved, to, at).await
    }

    /// Records that the stage of `visit` ended at `at` with `outcome`, the
    /// outputs of whose result made `outputs`, its turns having cost `cost`, or
    /// what [`Runs::accepted`] recorded where `cost` is `None`.
    pub async fn stage_ended(
        &self,
        run: RunId,
        visit: Visit,
        outcome: &str,
        outputs: &[Output],
        cost: Option<&Figures>,
        at: Timestamp,
    ) -> Result<()> {
        rows::stage_ended(self.db.pool(), run, visit, outcome, outputs, cost, at).await
    }

    /// Records that the turns of the stage of `visit` have cost `cost`,
    /// `None` where that is not known.
    pub async fn stage_cost(&self, run: RunId, visit: Visit, cost: Option<&Figures>) -> Result<()> {
        rows::stage_cost(self.db.pool(), run, visit, cost).await
    }

    /// Records that run `run` came to the wait at `to`, about `commit`, at
    /// `at`, having moved there by `moved` as [`Runs::arrive`] says, and, in
    /// the same transaction, that every other run waiting on its pull
    /// request was cancelled at `at`.
    ///
    /// # Errors
    ///
    /// Where `run` is not in flight, its open groups do not fit `moved` and
    /// `to`, or the record cannot be written.
    pub async fn come_to_wait(
        &self,
        run: RunId,
        moved: &Moved,
        to: &engine::Position,
        commit: &CommitId,
        at: Timestamp,
    ) -> Result<CameToWait> {
        rows::come_to_wait(self.db.pool(), run, moved, to, commit, at).await
    }

    /// Records that run `run` holds the pull request `pull`.
    pub async fn hold_pull(&self, run: RunId, pull: Number) -> Result<()> {
        rows::hold_pull(self.db.pool(), run, pull).await
    }

    /// Records, before it is made, that the write `key` begins to write
    /// `intent`.
    pub async fn write_begun(
        &self,
        key: &WriteKey,
        intent: &serde_json::Value,
        at: Timestamp,
    ) -> Result<()> {
        rows::write_begun(self.db.pool(), key, intent, at).await
    }

    /// Records that the write `key` is done, having written `written`.
    pub async fn write_done(
        &self,
        key: &WriteKey,
        written: &serde_json::Value,
        at: Timestamp,
    ) -> Result<()> {
        rows::write_done(self.db.pool(), key, written, at).await
    }

    /// Forgets the journal of the writes and the ends of the outputs of the
    /// result of `visit` of run `run`, and that result, which went back to
    /// its session: those of the result that replaces it are journalled
    /// from the first.
    pub async fn forget_writes(&self, run: RunId, visit: Visit) -> Result<()> {
        rows::forget_writes(self.db.pool(), run, visit).await
    }

    /// Records that the stage of `visit` ended with `result`, accepted, its
    /// turns having cost `cost`, before the outputs of its result.
    pub async fn accepted(
        &self,
        run: RunId,
        visit: Visit,
        result: &serde_json::Value,
        cost: Option<&Figures>,
    ) -> Result<()> {
        rows::accepted(self.db.pool(), run, visit, result, cost).await
    }

    /// Records `clone`, by its name under `clones`, as run `run`'s clone, or
    /// that it has none.
    pub async fn keep_clone(&self, run: RunId, clone: Option<&str>) -> Result<()> {
        rows::keep_clone(self.db.pool(), run, clone).await
    }

    /// Run `run`'s clone, by its name under `clones`, if the record keeps
    /// one.
    pub async fn clone_of(&self, run: RunId) -> Result<Option<String>> {
        rows::clone_of(self.db.pool(), run).await
    }

    /// Records `head` as the head of run `run`'s branch in the store when it
    /// last took or pushed it.
    pub async fn took(&self, run: RunId, head: &CommitId) -> Result<()> {
        rows::took(self.db.pool(), run, head).await
    }

    /// The clones that runs keep, by their names under `clones`: those of
    /// the runs in flight and of the failed runs not discarded.
    pub async fn clones(&self) -> Result<Vec<String>> {
        rows::clones(self.db.pool()).await
    }

    /// The journal of run `run`'s writes, in the order of their keys.
    pub async fn writes(&self, run: RunId) -> Result<Vec<Journalled>> {
        rows::writes(self.db.pool(), run).await
    }

    /// Forgets the write `key`, begun, so that it is made again as if never
    /// begun.
    pub async fn forget_write(&self, key: &WriteKey) -> Result<()> {
        rows::forget_write(self.db.pool(), key).await
    }

    /// Records that the output `key` ended as `end`.
    pub async fn output_ended(&self, key: &OutputKey, end: &End) -> Result<()> {
        rows::output_ended(self.db.pool(), key, end).await
    }

    /// The ends of run `run`'s outputs.
    pub async fn ends(&self, run: RunId) -> Result<BTreeMap<OutputKey, End>> {
        rows::ends(self.db.pool(), run).await
    }

    /// Forgets the ends of the outputs `outputs` of the result of `visit`,
    /// so that they are made again.
    pub async fn clear_ends(&self, run: RunId, visit: Visit, outputs: &[u32]) -> Result<()> {
        rows::clear_ends(self.db.pool(), run, visit, outputs).await
    }

    /// Keeps `session`, as it is now, as the session of its number in run
    /// `run`, with `next` saying whether later stages go on in it.
    ///
    /// # Errors
    ///
    /// When the run has no session of that number, or the database fails.
    pub async fn keep_session(
        &self,
        run: RunId,
        session: &NumberedSession,
        next: Next,
    ) -> Result<()> {
        rows::keep_session(self.db.pool(), self.work_dir(), run, session, next).await
    }

    /// Records that the stage's `visit` of run `run` works in `session`,
    /// adding it to the run's sessions where it is new, and gives its
    /// number.
    ///
    /// # Errors
    ///
    /// When the run has no such visit or session, or the database fails.
    pub async fn stage_session(
        &self,
        run: RunId,
        visit: Visit,
        session: StageSession<'_>,
    ) -> Result<SessionNumber> {
        rows::stage_session(self.db.pool(), self.work_dir(), run, visit, session).await
    }

    /// The session of `worker` that a session of the worker in run
    /// `before` continues: the most recently started of the worker's
    /// sessions of the runs before it that held `item`, whatever their
    /// outcomes, leaving out each that no turn of started.
    ///
    /// # Errors
    ///
    /// When the database fails or the session's row cannot be read.
    pub async fn earlier_session(
        &self,
        item: Number,
        worker: &str,
        before: RunId,
    ) -> Result<Option<Earlier>> {
        rows::earlier_session(self.db.pool(), self.work_dir(), item, worker, before).await
    }

    /// The files that run `run` started from, if it is kept.
    ///
    /// # Errors
    ///
    /// When the database fails or the files cannot be read.
    pub async fn run_files(&self, run: RunId) -> Result<Option<Files>> {
        rows::run_files(self.db.pool(), run).await
    }

    /// The workers, by name, of the sessions of run `run` that worked at
    /// the visits of `stage` or at the visits within them, at any depth.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn workers_within(&self, run: RunId, stage: &StageName) -> Result<Vec<String>> {
        rows::workers_within(self.db.pool(), run, stage).await
    }

    /// Each worker, by name, whose latest session in run `run` to work at
    /// the visit `from` or a later one continued an earlier session, with
    /// that earlier session, in the order the run started them.
    ///
    /// # Errors
    ///
    /// When the database fails or a session's row cannot be read.
    pub async fn continued_sessions(
        &self,
        run: RunId,
        from: Visit,
    ) -> Result<Vec<(String, Earlier)>> {
        rows::continued_sessions(self.db.pool(), self.work_dir(), run, from).await
    }

    /// Where the latest session of `worker` in run `run` started from,
    /// whether or not later stages go on in it, if the run has one.
    ///
    /// # Errors
    ///
    /// When the database fails or the session's row cannot be read.
    pub async fn interrupted_origin(
        &self,
        run: RunId,
        worker: &str,
    ) -> Result<Option<SessionOrigin>> {
        rows::interrupted_origin(self.db.pool(), self.work_dir(), run, worker).await
    }

    /// Records that a turn of the session `number` of run `run` started at
    /// `at`: its first, where none started before, and the last time it
    /// worked, unless it worked later.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn turn_started(
        &self,
        run: RunId,
        number: SessionNumber,
        at: Timestamp,
    ) -> Result<()> {
        rows::turn_started(self.db.pool(), run, number, at).await
    }

    /// Records that the session `number` of run `run`, once a turn of it
    /// started, last worked at `at`, unless it worked later.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn worked(&self, run: RunId, number: SessionNumber, at: Timestamp) -> Result<()> {
        rows::worked(self.db.pool(), run, number, at).await
    }

    /// Records that a turn of the session `number` of run `run` ended at
    /// `at`, having given `dollars` of its cost: the turn's own cost, beyond
    /// what the record has of the session's turns before it where `dollars`
    /// are the session's so far.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn turn_cost(
        &self,
        run: RunId,
        number: SessionNumber,
        at: Timestamp,
        dollars: TurnDollars,
    ) -> Result<()> {
        let before = match dollars {
            TurnDollars::OfTurn(_) => Money::ZERO,
            TurnDollars::OfSessionSoFar(_) => {
                rows::session_turn_costs(self.db.pool(), run, number).await?
            }
        };
        rows::turn_cost(self.db.pool(), run, number, at, dollars.cost(before)).await
    }

    /// The day's cost of `day`: the sum of the dollar costs of the turns of
    /// runs' sessions that ended in it.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn day_cost(&self, day: NaiveDate) -> Result<Money> {
        let start = daily_cost::start_of(day);
        rows::cost_between(self.db.pool(), start, daily_cost::start_of_next_day(start)).await
    }

    /// The day's cost as of `now`, out of `limit`.
    ///
    /// # Errors
    ///
    /// When the database fails.
    pub async fn day_cost_of(&self, limit: Limit, now: Timestamp) -> Result<DayCostShown> {
        let spent = self.day_cost(daily_cost::day_of(now)).await?;
        Ok(DayCostShown::of(spent, limit, now))
    }

    /// The latest session of `worker` in run `run` that later stages go on
    /// in, with its number, if it has one.
    ///
    /// # Errors
    ///
    /// When the database fails or the session's row cannot be read.
    pub async fn session(&self, run: RunId, worker: &str) -> Result<Option<NumberedSession>> {
        rows::session(self.db.pool(), self.work_dir(), run, worker).await
    }

    /// Records that run `run` ended done at `at`, ending each group whose
    /// visit is still open with the outcome of its last stage. A run that
    /// fails or is cancelled leaves its groups open.
    pub async fn done(&self, run: RunId, at: Timestamp) -> Result<()> {
        rows::end(self.db.pool(), run, Outcome::Done, None, at).await
    }

    /// Records that run `run` failed at `at`, for `reason`.
    pub async fn fail(&self, run: RunId, reason: &impl fmt::Display, at: Timestamp) -> Result<()> {
        rows::end(
            self.db.pool(),
            run,
            Outcome::Failed,
            Some(&reason.to_string()),
            at,
        )
        .await
    }

    /// Records that run `run` was cancelled at `at`.
    pub async fn cancel(&self, run: RunId, at: Timestamp) -> Result<()> {
        rows::end(self.db.pool(), run, Outcome::Cancelled, None, at).await
    }

    /// Records that a person asked at `at` to resume the failed run `run`:
    /// it is resuming from then until it goes on or is discarded. Where it
    /// is resuming already, it stays as it is. Gives the time since which
    /// it is resuming.
    pub async fn ask_resume(
        &self,
        run: RunId,
        at: Timestamp,
    ) -> Result<Result<Timestamp, NotFailed>> {
        rows::ask_resume(self.db.pool(), run, at).await
    }

    /// Records that the resuming run `run` is kept failed, no longer
    /// resuming, as it cannot be taken up to go on.
    pub async fn keep_failed(&self, run: RunId) -> Result<()> {
        rows::keep_failed(self.db.pool(), run).await
    }

    /// The failed runs that are resuming, by ID, each with when a person
    /// asked to resume it.
    pub async fn resuming(&self) -> Result<Vec<(RunId, Timestamp)>> {
        rows::resuming(self.db.pool()).await
    }

    /// Records that the resuming run `run` goes on at `at`, working, or
    /// waiting where it failed at a wait. A run that goes on at a wait comes
    /// to it as [`Runs::come_to_wait`] says, and the runs that this cancels
    /// are given.
    pub async fn resume(
        &self,
        run: RunId,
        at: Timestamp,
    ) -> Result<Result<Vec<RunId>, NotResuming>> {
        rows::resume(self.db.pool(), run, at).await
    }

    /// Records that the failed run `run`, kept or resuming, was discarded.
    pub async fn discard(&self, run: RunId) -> Result<Result<(), NotFailed>> {
        rows::discard(self.db.pool(), run).await
    }

    /// Run `run` as it goes on, whatever its outcome, such as a failed run
    /// about to be resumed; `None` where there is no such run.
    pub async fn as_it_goes_on(&self, run: RunId) -> Result<Option<InFlight>> {
        rows::as_it_goes_on(self.db.pool(), self.work_dir(), run).await
    }

    /// How many runs are in flight and not at a wait.
    pub async fn working(&self) -> Result<usize> {
        rows::working(self.db.pool()).await
    }

    /// The runs in flight, by ID.
    pub async fn in_flight(&self) -> Result<Vec<InFlight>> {
        rows::in_flight(self.db.pool(), self.work_dir()).await
    }

    /// Keeps `event`, on `item`, which happened at `at`, as an event that
    /// waits.
    pub async fn wait_event(
        &self,
        item: Option<Number>,
        at: Timestamp,
        event: &serde_json::Value,
    ) -> Result<WaitingEventId> {
        rows::wait_event(self.db.pool(), item, at, event).await
    }

    /// The events that wait, in the order in which they happened.
    pub async fn waiting_events(&self) -> Result<Vec<WaitingEvent>> {
        rows::waiting_events(self.db.pool()).await
    }

    /// Forgets the event that waits as `id`, once it is handled.
    pub async fn event_handled(&self, id: WaitingEventId) -> Result<()> {
        rows::event_handled(self.db.pool(), id).await
    }

    /// Records `at` as the last time of `schedule`.
    pub async fn schedule_ran(&self, schedule: &ScheduleKey, at: Timestamp) -> Result<()> {
        rows::schedule_ran(self.db.pool(), &schedule_row(schedule), at).await
    }

    /// The last time of each schedule, leaving out, with a warning, a row
    /// that names no schedule.
    pub async fn schedules(&self) -> Result<LastTimes> {
        Ok(rows::schedules(self.db.pool())
            .await?
            .into_iter()
            .filter_map(|(row, at)| match schedule_of_row(&row) {
                Ok(schedule) => Some((schedule, at)),
                Err(error) => {
                    warn!(
                        error = format!("{error:#}"),
                        "a schedule's last time is left out"
                    );
                    None
                }
            })
            .collect())
    }

    /// The runs `query` asks for, newest first, and how many of them its
    /// limit left out.
    pub async fn list(&self, query: &Query) -> Result<(Vec<Recorded>, usize)> {
        rows::list(self.db.pool(), self.work_dir(), query).await
    }

    /// The input run `id` recorded at its start, `None` when it recorded
    /// none.
    pub async fn read_input(&self, id: RunId) -> Result<Option<Input>> {
        rows::read_input(self.db.pool(), id).await
    }

    /// Records `input` as what run `id` was given at its start, in place of
    /// any it recorded before.
    pub async fn record_input(&self, id: RunId, input: &Input) -> Result<()> {
        rows::record_input(self.db.pool(), id, None, input).await
    }

    /// Records `input` as what run `id` was given as the stage of `visit`
    /// started, in place of any it recorded before.
    pub async fn record_stage_input(&self, id: RunId, visit: Visit, input: &Input) -> Result<()> {
        rows::record_input(self.db.pool(), id, Some(visit), input).await
    }

    /// The input run `id` recorded as the stage of `visit` started, `None`
    /// when it recorded none.
    pub async fn read_stage_input(&self, id: RunId, visit: Visit) -> Result<Option<Input>> {
        rows::read_stage_input(self.db.pool(), id, visit).await
    }

    /// A record that does not read is logged and taken as missing.
    pub async fn read_run(&self, id: RunId) -> Option<Recorded> {
        self.get(id)
            .await
            .inspect_err(|e| warn!(run = %id, error = format!("{e:#}"), "ignoring a run's record"))
            .ok()
            .flatten()
    }

    /// Run `id`, `None` if it is not kept; a record that does not read
    /// fails.
    pub async fn get(&self, id: RunId) -> Result<Option<Recorded>> {
        rows::get(self.db.pool(), self.work_dir(), id).await
    }

    /// When each session of run `id` started, in the order the run started
    /// them, as [`Recorded::sessions`] lists them: the earliest start of
    /// the stage visits that worked in it, `None` for one that none did.
    pub async fn session_starts(&self, id: RunId) -> Result<Vec<Option<Timestamp>>> {
        rows::session_starts(self.db.pool(), id).await
    }

    /// As [`Runs::read`], with a failure to read logged and taken as no
    /// runs.
    pub async fn read_or_none(&self) -> Vec<Recorded> {
        self.read().await.unwrap_or_else(|e| {
            warn!(error = format!("{e:#}"), "reading the runs' records failed");
            vec![]
        })
    }

    /// Every run, newest first.
    pub async fn read(&self) -> Result<Vec<Recorded>> {
        Ok(self.list(&Query::default()).await?.0)
    }

    /// The names of the stages that runs went through, in the order of the
    /// names.
    pub async fn stages(&self) -> Result<Vec<String>> {
        rows::stages(self.db.pool()).await
    }
}

/// The directory of a work directory that keeps the records of the
/// sessions of its runs.
pub(crate) const SESSIONS: &str = "sessions";

/// A run, as the record keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct Recorded {
    pub id: RunId,
    pub started_at: Timestamp,
    pub started_by: StartedBy,
    /// Its item, with how it stood when it started.
    pub item: Option<StartedItem>,
    pub pull: Option<Number>,
    pub branch: Option<String>,
    pub state: State,
    /// The stages it came to, as a tree of the visits of its groups.
    pub stages: StageVisits,
    /// In the order it started them.
    pub sessions: Vec<SessionEntry>,
}

impl Recorded {
    /// A run with no item, no stage and no session, that `started_by`
    /// started at `started_at` and stands as `state`.
    pub fn new(id: RunId, started_by: StartedBy, started_at: Timestamp, state: State) -> Recorded {
        Recorded {
            id,
            started_at,
            started_by,
            item: None,
            pull: None,
            branch: None,
            state,
            stages: StageVisits::default(),
            sessions: vec![],
        }
    }

    /// The number of its item.
    pub fn item_number(&self) -> Option<Number> {
        self.item.map(|item| item.number)
    }

    /// How `number`, which it holds, stands now, as `now`, against its
    /// start.
    pub fn closing(&self, number: Number, now: Openness) -> Closing {
        closing(self.item, number, now)
    }

    pub fn outcome(&self) -> Outcome {
        self.state.outcome()
    }

    /// Whether it has ended, and while it is in flight, which of its
    /// sessions its stage works in.
    pub fn live(&self) -> Live {
        match self.state {
            State::Working { session } => Live::InFlight { working: session },
            State::Waiting => Live::InFlight { working: None },
            State::Done { .. } | State::Cancelled { .. } | State::Failed { .. } => Live::Ended,
        }
    }

    /// Whether it is, or was, on `item`: its item, or its pull request.
    pub fn on(&self, item: Number) -> bool {
        self.item_number() == Some(item) || self.pull == Some(item)
    }

    /// The run's stage: the stage it is at, or for a run that ended, the
    /// last it was at; where that is inside groups, the outermost of them.
    pub fn stage(&self) -> Option<&str> {
        self.stages.top().last().map(|visit| visit.stage.as_str())
    }

    /// What it holds, or held: its item and its pull request.
    pub fn held(&self) -> Vec<Number> {
        [self.item_number(), self.pull]
            .into_iter()
            .flatten()
            .collect()
    }

    /// Whether a person can resume it, among `all` the runs: it failed, was
    /// not discarded, and no run in flight holds what it held.
    pub fn resumable(&self, all: &[Recorded]) -> bool {
        let held = self.held();
        self.state.failed_not_discarded()
            && !all
                .iter()
                .any(|other| other.outcome().in_flight() && held.iter().any(|&n| other.on(n)))
    }

    /// Whether it went through `stage`.
    pub fn went_through(&self, stage: &str) -> bool {
        self.stages.went_through(stage)
    }

    /// The time from its start to its end, or for a run in flight, as of
    /// `now`.
    pub fn duration(&self, now: Timestamp) -> TimeDelta {
        self.state.lasted(self.started_at, now)
    }

    /// What the run cost: the sum of its sessions' costs.
    pub fn cost(&self) -> RunCost {
        RunCost::of(self.sessions.iter().map(|session| &session.cost))
    }

    /// As a list of runs shows it, as of `now`, with its sessions where
    /// `sessions`.
    pub fn listed(self, now: Timestamp, sessions: bool) -> Run {
        let duration_seconds = self.duration(now).num_seconds();
        let item = self.item_number();
        let stage = self.stage().map(str::to_owned);
        Run {
            id: self.id,
            outcome: self.state.outcome(),
            discarded: self.state.discarded(),
            reason: self.state.reason().map(str::to_owned),
            item,
            pull: self.pull,
            stage,
            started_at: self.started_at,
            duration_seconds,
            stages: StageListed::all(self.stages.top()),
            sessions: sessions.then(|| {
                self.sessions
                    .into_iter()
                    .map(|session| SessionListed {
                        worker: session.worker,
                        ran: session.ran,
                    })
                    .collect()
            }),
        }
    }
}

/// What a list of runs narrows to: the runs that held an item, that went
/// through a stage and that started since a time, at most a number of them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub item: Option<Number>,
    pub stage: Option<String>,
    pub since: Option<Timestamp>,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Listing {
    /// Newest first.
    pub runs: Vec<Run>,
    pub left_out: usize,
}

/// A run as a list of runs gives it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Run {
    pub id: RunId,
    pub outcome: Outcome,
    /// Whether the failed run was discarded.
    pub discarded: bool,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub item: Option<Number>,
    pub pull: Option<Number>,
    /// The run's stage: the stage it is at, or that it was last at, or
    /// where that is inside groups, the outermost of them.
    pub stage: Option<String>,
    pub started_at: Timestamp,
    /// From its start to its end, waits included, or so far.
    pub duration_seconds: i64,
    /// The stages it went through, in order.
    pub stages: Vec<StageListed>,
    /// Its sessions, in a list of one item's runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<Vec<SessionListed>>,
}

/// A session as a list of one item's runs gives it: its worker, what it ran
/// with and where each setting came from, and its cost.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SessionListed {
    pub worker: String,
    #[serde(flatten)]
    pub ran: Ran,
}

/// A stage that a run came to, as a list of runs gives it: without what it
/// cost, which no list of runs shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StageListed {
    pub stage: String,
    pub round: NonZeroU32,
    #[serde(flatten)]
    pub kind: ListedKind,
    pub outcome: Option<String>,
    /// What the outputs of its result made, or for a group, those of every
    /// agent stage under it, in order.
    pub outputs: Vec<Output>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

/// What kind of stage a listed stage is, with what a list of runs gives of
/// a group's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ListedKind {
    Agent,
    Wait,
    Group {
        /// The stages under it that the run came to, in order.
        stages: Vec<StageListed>,
    },
}

impl StageListed {
    /// `visits`, each a group's with those under it, as a list of runs
    /// gives them.
    fn all(visits: &[StageVisit]) -> Vec<StageListed> {
        visits.iter().map(StageListed::of).collect()
    }

    /// `visit` as a list of runs gives it.
    fn of(visit: &StageVisit) -> StageListed {
        StageListed {
            stage: visit.stage.clone(),
            round: visit.round,
            kind: match &visit.kind {
                VisitKind::Agent { .. } => ListedKind::Agent,
                VisitKind::Wait => ListedKind::Wait,
                VisitKind::Group { stages } => ListedKind::Group {
                    stages: StageListed::all(stages.top()),
                },
            },
            outcome: visit.outcome.clone(),
            outputs: visit.outputs(),
            started_at: visit.started_at,
            ended_at: visit.ended_at,
        }
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0} has no runs")]
pub struct NoRuns(pub Number);

/// The runs `query` asks for of `runs`, as of `now`. Asking for an item's
/// runs when it has none is an error, however the rest of the query narrows
/// them.
///
/// # Errors
///
/// [`ListError::NoRuns`] as above, and when the runs cannot be read.
pub async fn list(runs: &Runs, query: &Query, now: Timestamp) -> Result<Listing, ListError> {
    if let Some(item) = query.item {
        let held = Query {
            item: Some(item),
            limit: Some(1),
            ..Query::default()
        };
        if runs.list(&held).await?.0.is_empty() {
            return Err(NoRuns(item).into());
        }
    }
    let (recorded, left_out) = runs.list(query).await?;
    let sessions = query.item.is_some();
    Ok(Listing {
        runs: recorded
            .into_iter()
            .map(|run| run.listed(now, sessions))
            .collect(),
        left_out,
    })
}

/// `listing` as `lw runs` writes it, coloured where `colour`.
pub fn render(listing: &Listing, colour: bool) -> String {
    let paint = Paint(colour);
    let mut text = String::new();
    for run in &listing.runs {
        let _ = writeln!(text, "{}", render_run(run, paint));
        for session in run.sessions.iter().flatten() {
            let _ = writeln!(text, " {}: {}", session.worker, describe_ran(&session.ran));
        }
    }
    if listing.left_out > 0 {
        let shown = listing.runs.len() + listing.left_out;
        let _ = writeln!(
            text,
            "{}",
            render_left_out(listing.left_out, &format!("--limit {shown}"))
        );
    }
    text
}

/// A session's model, as the harness reported it ran or else as set, and
/// its effort as set, where its model has one.
pub fn describe_ran(ran: &Ran) -> String {
    format!("model {}{}", ran.model_ran(), ran.effort_suffix())
}

pub(crate) fn render_left_out(left_out: usize, how: &str) -> String {
    format!("left out: {}", left_out_phrase(left_out, how))
}

/// How many earlier runs a list left out, and the command that shows them.
pub(crate) fn left_out_phrase(left_out: usize, how: &str) -> Phrase {
    format!("{}; show them with {how}", earlier_runs(left_out)).into()
}

/// How many earlier runs a list left out.
pub fn earlier_runs(left_out: usize) -> String {
    let runs = if left_out == 1 { "run" } else { "runs" };
    format!("{left_out} earlier {runs}")
}

/// `runs` newest first: by when they started, then by ID.
pub fn newest_first(runs: &mut [&Recorded]) {
    runs.sort_by_key(|run| std::cmp::Reverse((run.started_at, run.id)));
}

/// The runs in flight among `recorded` that are on `item`: those that work
/// on it, then those that wait on it, each newest first.
pub fn in_flight_on(recorded: &[Recorded], item: Number) -> Vec<&Recorded> {
    let mut runs: Vec<&Recorded> = recorded
        .iter()
        .filter(|run| run.on(item) && run.outcome().in_flight())
        .collect();
    newest_first(&mut runs);
    let waits = |run: &&Recorded| run.outcome() == Outcome::Waiting;
    runs.sort_by_key(waits);
    runs
}

/// A run's line: "ID: OUTCOME — WHERE, started TIME, ran DURATION", its
/// outcome red where it failed and bold where it works.
pub(crate) fn render_run(run: &Run, paint: Paint) -> String {
    let word = run.outcome.name();
    let outcome = match run.outcome {
        Outcome::Failed => paint.red(word),
        Outcome::Working => paint.bold(word),
        Outcome::Done | Outcome::Cancelled | Outcome::Waiting => word.into(),
    };
    format!("{}: {outcome} — {}", run.id, describe_run(run))
}

/// Where a run is, when it started and how long it ran, after its outcome.
pub fn describe_run(run: &Run) -> Phrase {
    describe_where(run)
        .text(", started ")
        .time(run.started_at)
        .text(", ran ")
        .then(duration(run))
}

/// The run's item, or "no item", then its stage where it has one.
pub fn describe_where(run: &Run) -> Phrase {
    let item = match run.item {
        Some(item) if run.pull == Some(item) => Phrase::default().pull_request(item),
        Some(item) => Phrase::default().issue(item),
        None => "no item".into(),
    };
    match &run.stage {
        Some(stage) => item.text(format!(" {stage}")),
        None => item,
    }
}

/// How long a run ran, running on while it is in flight.
pub fn duration(run: &Run) -> Phrase {
    let span = TimeDelta::seconds(run.duration_seconds);
    let since = run.outcome.in_flight().then_some(run.started_at);
    Phrase::default().span(span, since)
}

#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error(transparent)]
    NoRuns(#[from] NoRuns),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// The runs `query` asks for, of `runs`, or of none where there is no
/// database.
pub async fn answer(
    runs: Option<&Runs>,
    query: &Query,
    now: Timestamp,
) -> Result<Listing, ListError> {
    match runs {
        Some(runs) => list(runs, query, now).await,
        None => match query.item {
            Some(item) => Err(NoRuns(item).into()),
            None => Ok(Listing {
                runs: vec![],
                left_out: 0,
            }),
        },
    }
}

#[derive(Clone, Debug)]
pub struct RepoWorkDir {
    pub base: PathBuf,
    pub repo: Repo,
}

impl RepoWorkDir {
    /// The work directory `base/owner/name` when it exists; else one whose
    /// owner and name match those ignoring ASCII case, as GitHub names
    /// repositories case-insensitively; else `base/owner/name`. It is looked
    /// up afresh on every call.
    pub fn resolve(&self) -> PathBuf {
        work_dir(&self.base, &self.repo)
    }
}

fn work_dir(base: &Path, repo: &Repo) -> PathBuf {
    let exact = base.join(&**repo);
    if exact.exists() {
        return exact;
    }
    let spelled = |dir: &Path, name: &str| {
        entries(dir).unwrap_or_default().into_iter().find(|path| {
            path.file_name()
                .and_then(|found| found.to_str())
                .is_some_and(|found| found.eq_ignore_ascii_case(name))
        })
    };
    spelled(base, repo.owner())
        .and_then(|owner| spelled(&owner, repo.name()))
        .unwrap_or(exact)
}

fn entries(dir: &Path) -> Result<Vec<PathBuf>> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| Ok(entry?.path()))
            .collect::<std::io::Result<_>>()
            .with_context(|| format!("reading {}", dir.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e).with_context(|| format!("reading {}", dir.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cost::{Spend, Tokens, Usd};
    use crate::testing::at;
    use crate::testing::runs::{
        at_top, begun, come_to, come_to_wait, in_groups, labeled, moving, ran,
    };

    async fn runs_in(work_dir: &Path) -> Runs {
        Runs::new(
            Database::upgrade(work_dir, &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap_or_else(|e| panic!("opening the database: {e:#}")),
        )
    }

    /// The commit that a wait in these tests is about.
    fn wait_commit() -> CommitId {
        CommitId::from("31859654f564891332c6299a483b8e11c0be1484")
    }

    fn figures() -> Figures {
        Figures(BTreeMap::from([(
            "claude-opus-5-5".to_owned(),
            Spend {
                tokens: Some(Tokens {
                    input: 1,
                    output: 2,
                    cache_write: 3,
                    cache_read: 4,
                }),
                usd: Usd::new(0.25),
            },
        )]))
    }

    /// A visit to `stage` from 12:00 to 12:01, of `kind`.
    fn visit_of(stage: &str, kind: VisitKind) -> StageVisit {
        StageVisit {
            stage: stage.to_owned(),
            round: NonZeroU32::MIN,
            kind,
            outcome: Some("done".to_owned()),
            started_at: at("2026-10-14T12:00:00Z"),
            ended_at: Some(at("2026-10-14T12:01:00Z")),
        }
    }

    #[test_log::test]
    fn a_group_with_no_agent_stage_costs_nothing() {
        let waits = visit_of(
            "checking",
            VisitKind::Group {
                stages: StageVisits::new(vec![visit_of("checks", VisitKind::Wait)]),
            },
        );

        assert_eq!(waits.cost().map(|cost| cost.all()), Some(Spend::ZERO));
    }

    #[test_log::test]
    fn a_run_id_is_a_number_from_1_and_nothing_else() {
        assert_eq!("1234".parse::<RunId>().map(RunId::get), Ok(1234));
        for not_one in [
            "43/implement-1",
            "abc",
            "0",
            "",
            "+5",
            "-1",
            " 5",
            "5x",
            "012",
            "a\"b",
        ] {
            assert_eq!(
                not_one.parse::<RunId>(),
                Err(format!("\"{not_one}\" is not a run ID")),
            );
        }
        assert_eq!(
            serde_json::from_value::<RunId>(serde_json::json!("12")).unwrap(),
            RunId(12)
        );
        assert_eq!(
            serde_json::to_value(RunId(12)).unwrap(),
            serde_json::json!(12)
        );
        assert!(serde_json::from_value::<RunId>(serde_json::json!(0)).is_err());
    }

    #[test_log::test(tokio::test)]
    async fn a_stages_accepted_result_is_kept_until_it_goes_back_with_its_writes_and_ends() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let run = begun(&runs, Some(42), "2026-10-14T12:00:00Z").await;
        let design = come_to(&runs, run, "design", at("2026-10-14T12:00:01Z"))
            .await
            .unwrap();
        let result = serde_json::json!({"outcome": "designed", "comment": "Stream it."});
        let key = WriteKey {
            run,
            visit: design,
            output: 0,
            write: 0,
        };

        runs.accepted(run, design, &result, Some(&figures()))
            .await
            .unwrap();
        runs.write_begun(
            &key,
            &serde_json::json!({"write": "comment"}),
            at("2026-10-14T12:01:00Z"),
        )
        .await
        .unwrap();
        runs.output_ended(&key.output(), &End::Done { warnings: vec![] })
            .await
            .unwrap();

        let [in_flight] = &runs.in_flight().await.unwrap()[..] else {
            panic!("one run in flight");
        };
        assert_eq!(in_flight.result, Some(result));
        runs.forget_writes(run, design).await.unwrap();
        assert_eq!(runs.in_flight().await.unwrap()[0].result, None);
        assert_eq!(runs.writes(run).await.unwrap(), []);
        assert_eq!(runs.ends(run).await.unwrap(), BTreeMap::new());
        runs.stage_ended(
            run,
            design,
            "designed",
            &[],
            None,
            at("2026-10-14T12:02:00Z"),
        )
        .await
        .unwrap();
        assert_eq!(
            runs.get(run).await.unwrap().unwrap().stages.top()[0].cost(),
            Some(figures()),
            "the cost recorded with the result stays"
        );
    }

    /// Starts the session of `worker` in run `run`, at a stage it came to
    /// at `at`, running on `model` and starting from `origin`, and gives
    /// its number; its first turn starts at `turned`, if any.
    async fn session_of(
        runs: &Runs,
        (run, worker, at_time): (RunId, &str, &str),
        model: &str,
        origin: SessionOrigin,
        turned: Option<&str>,
    ) -> SessionNumber {
        let visit = come_to(runs, run, worker, at(at_time)).await.unwrap();
        let session = WorkerSession {
            ran: ran(model, None, None),
            origin,
            ..worker_session(runs.work_dir(), &format!("{worker}-{run}"))
        };
        let session = WorkerSession {
            worker: worker.to_owned(),
            ..session
        };
        let number = runs
            .stage_session(run, visit, StageSession::New(&session))
            .await
            .unwrap();
        if let Some(turned) = turned {
            runs.turn_started(run, number, at(turned)).await.unwrap();
        }
        number
    }

    #[test_log::test(tokio::test)]
    async fn a_workers_earlier_session_is_its_latest_started_of_the_runs_before_on_the_item_or_its_pull_request()
     {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let first = begun(&runs, Some(43), "2026-12-01T09:00:00Z").await;
        runs.hold_pull(first, Number(50)).await.unwrap();
        let opened = (first, "implement", "2026-12-01T09:00:00Z");
        session_of(
            &runs,
            opened,
            "claude/opus",
            SessionOrigin::Fresh(None),
            Some("2026-12-01T09:01:00Z"),
        )
        .await;
        runs.fail(first, &"it failed", at("2026-12-01T09:30:00Z"))
            .await
            .unwrap();
        let second = begun(&runs, Some(50), "2026-12-02T09:00:00Z").await;
        let reviewed = (second, "implement", "2026-12-02T09:00:00Z");
        let latest = session_of(
            &runs,
            reviewed,
            "claude/opus",
            SessionOrigin::Fresh(None),
            Some("2026-12-02T09:01:00Z"),
        )
        .await;
        runs.worked(second, latest, at("2026-12-02T09:20:00Z"))
            .await
            .unwrap();
        let never_turned = (second, "implement", "2026-12-02T09:30:00Z");
        session_of(
            &runs,
            never_turned,
            "claude/opus",
            SessionOrigin::Fresh(None),
            None,
        )
        .await;
        runs.done(second, at("2026-12-02T09:40:00Z")).await.unwrap();
        let elsewhere = begun(&runs, Some(51), "2026-12-03T09:00:00Z").await;
        let other_item = (elsewhere, "implement", "2026-12-03T09:00:00Z");
        session_of(
            &runs,
            other_item,
            "claude/opus",
            SessionOrigin::Fresh(None),
            Some("2026-12-03T09:01:00Z"),
        )
        .await;
        runs.done(elsewhere, at("2026-12-03T09:40:00Z"))
            .await
            .unwrap();
        let third = begun(&runs, Some(50), "2026-12-04T09:00:00Z").await;

        let earlier = runs
            .earlier_session(Number(50), "implement", third)
            .await
            .unwrap();

        assert_eq!(
            earlier,
            Some(Earlier {
                from: crate::session::EarlierFrom::Run {
                    session: SessionOf {
                        run: second,
                        number: latest,
                    },
                    harness: crate::harness::HarnessKind::Claude,
                    last_worked: at("2026-12-02T09:20:00Z"),
                },
                record: work_dir.path().join(format!(
                    "sessions/issue-42/implement-{second}/transcript.jsonl"
                )),
            }),
            "the latest session whose turn started, not the one that never turned"
        );
        assert_eq!(
            runs.earlier_session(Number(50), "implement", second)
                .await
                .unwrap()
                .map(|before| before.from),
            Some(crate::session::EarlierFrom::Run {
                session: SessionOf {
                    run: first,
                    number: SessionNumber(0),
                },
                harness: crate::harness::HarnessKind::Claude,
                last_worked: at("2026-12-01T09:01:00Z"),
            }),
            "the run on the issue held the pull request, and failed"
        );
        assert_eq!(
            runs.earlier_session(Number(50), "review", third)
                .await
                .unwrap(),
            None
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_sessions_origin_is_kept_and_read_back_as_it_started() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let first = begun(&runs, Some(43), "2026-12-01T09:00:00Z").await;
        let opened = (first, "implement", "2026-12-01T09:00:00Z");
        session_of(
            &runs,
            opened,
            "claude/opus",
            SessionOrigin::Fresh(None),
            Some("2026-12-01T09:01:00Z"),
        )
        .await;
        runs.done(first, at("2026-12-01T09:30:00Z")).await.unwrap();
        let second = begun(&runs, Some(43), "2026-12-02T09:00:00Z").await;
        let earlier = runs
            .earlier_session(Number(43), "implement", second)
            .await
            .unwrap()
            .unwrap();
        let continuing = SessionOrigin::Continues(earlier);
        let stale = SessionOrigin::Fresh(Some(crate::session::FreshReason::Stale {
            run: first,
            after: TimeDelta::days(14),
        }));
        let other = SessionOrigin::Fresh(Some(crate::session::FreshReason::OtherHarness {
            run: first,
            harness: crate::harness::HarnessKind::Antigravity,
        }));
        let refused = SessionOrigin::Fresh(Some(crate::session::FreshReason::CannotContinue {
            run: first,
            error: "No conversation found".to_owned(),
        }));

        for (worker, origin) in [
            ("implement", &continuing),
            ("design", &stale),
            ("review", &other),
            ("triage", &refused),
        ] {
            let at_time = (second, worker, "2026-12-02T09:00:00Z");
            session_of(&runs, at_time, "claude/opus", origin.clone(), None).await;

            assert_eq!(
                runs.interrupted_origin(second, worker)
                    .await
                    .unwrap()
                    .as_ref(),
                Some(origin),
                "{worker}"
            );
        }
    }

    /// Starts the session of `worker` in run `run` at its visit `visit`,
    /// starting from `origin`, and starts its first turn at `turned`.
    async fn session_at(
        runs: &Runs,
        (run, visit): (RunId, Visit),
        worker: &str,
        origin: SessionOrigin,
        turned: &str,
    ) {
        let session = WorkerSession {
            worker: worker.to_owned(),
            ran: ran("claude/opus", None, None),
            origin,
            ..worker_session(runs.work_dir(), &format!("{worker}-{run}"))
        };
        let number = runs
            .stage_session(run, visit, StageSession::New(&session))
            .await
            .unwrap();
        runs.turn_started(run, number, at(turned)).await.unwrap();
    }

    #[test_log::test(tokio::test)]
    async fn a_run_continued_the_earlier_session_of_each_worker_whose_latest_session_from_a_visit_did()
     {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let first = begun(&runs, Some(43), "2026-12-01T09:00:00Z").await;
        for worker in ["fixer", "announcer", "reviewer"] {
            let visit = come_to(&runs, first, worker, at("2026-12-01T09:00:00Z"))
                .await
                .unwrap();
            let fresh = SessionOrigin::Fresh(None);
            session_at(&runs, (first, visit), worker, fresh, "2026-12-01T09:01:00Z").await;
        }
        runs.done(first, at("2026-12-01T09:30:00Z")).await.unwrap();
        let second = begun(&runs, Some(43), "2026-12-02T09:00:00Z").await;
        let earlier = async |worker| {
            runs.earlier_session(Number(43), worker, second)
                .await
                .unwrap()
                .unwrap()
        };
        let (fixed, announced) = (earlier("fixer").await, earlier("announcer").await);
        let at_visit = async |moved: &engine::Moved, to: &engine::Position, time: &str| {
            runs.arrive(second, moved, to, at(time))
                .await
                .unwrap()
                .visit
        };
        let into_loop = (moving(0, &["loop"]), in_groups("fix", &[("loop", 1)]));
        let fix = at_visit(&into_loop.0, &into_loop.1, "2026-12-02T09:00:00Z").await;
        let fixing = SessionOrigin::Continues(fixed.clone());
        session_at(
            &runs,
            (second, fix),
            "fixer",
            fixing,
            "2026-12-02T09:01:00Z",
        )
        .await;
        let announce = at_visit(&moving(1, &[]), &at_top("announce"), "2026-12-02T09:10:00Z").await;
        let announcing = SessionOrigin::Continues(announced.clone());
        session_at(
            &runs,
            (second, announce),
            "announcer",
            announcing,
            "2026-12-02T09:11:00Z",
        )
        .await;
        let review = come_to(&runs, second, "review", at("2026-12-02T09:20:00Z"))
            .await
            .unwrap();
        let fresh = SessionOrigin::Fresh(None);
        session_at(
            &runs,
            (second, review),
            "reviewer",
            fresh,
            "2026-12-02T09:21:00Z",
        )
        .await;

        assert_eq!(
            runs.continued_sessions(second, fix).await.unwrap(),
            [
                ("fixer".to_owned(), fixed.clone()),
                ("announcer".to_owned(), announced.clone())
            ],
            "the reviewer's session started fresh"
        );
        assert_eq!(
            runs.continued_sessions(second, announce).await.unwrap(),
            [("announcer".to_owned(), announced.clone())],
            "the fixer's session worked only before"
        );
        assert_eq!(
            runs.workers_within(second, &StageName::new("loop").unwrap())
                .await
                .unwrap(),
            ["fixer"]
        );

        let again = come_to(&runs, second, "fix", at("2026-12-02T09:30:00Z"))
            .await
            .unwrap();
        let refused = SessionOrigin::Fresh(Some(crate::session::FreshReason::CannotContinue {
            run: first,
            error: "No conversation found".to_owned(),
        }));
        session_at(
            &runs,
            (second, again),
            "fixer",
            refused,
            "2026-12-02T09:31:00Z",
        )
        .await;

        assert_eq!(
            runs.continued_sessions(second, fix).await.unwrap(),
            [("announcer".to_owned(), announced)],
            "the fixer's latest session started fresh"
        );
    }

    /// A worker's session, kept in `work_dir`'s record as `worker`'s.
    fn worker_session(work_dir: &Path, worker: &str) -> WorkerSession {
        WorkerSession {
            worker: worker.to_owned(),
            harness: format!("{worker}-session"),
            record: work_dir.join(format!("sessions/issue-42/{worker}")),
            counted: Duration::from_secs(60),
            ran: ran("opus", Some("claude-opus-5-5"), Some(Effort::High)),
            cost: SessionCost::default(),
            origin: SessionOrigin::Fresh(None),
        }
    }

    /// Starts `session` as the session of run `run`'s stage at `visit`,
    /// and keeps it as one that later stages go on in.
    async fn kept_as_it_goes_on(
        runs: &Runs,
        run: RunId,
        visit: Visit,
        session: &WorkerSession,
    ) -> NumberedSession {
        let number = runs
            .stage_session(run, visit, StageSession::New(session))
            .await
            .unwrap();
        let numbered = NumberedSession {
            number,
            session: session.clone(),
        };
        runs.keep_session(run, &numbered, Next::GoesOnInIt)
            .await
            .unwrap();
        numbered
    }

    #[test_log::test(tokio::test)]
    async fn a_run_works_in_the_session_its_stage_names_until_the_stage_ends() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let run = begun(&runs, Some(42), "2026-10-14T12:00:00Z").await;
        let live = async || runs.get(run).await.unwrap().unwrap().live();
        let mut time = at("2026-10-14T12:00:01Z");
        for worker in ["builder", "reviewer"] {
            let visit = come_to(&runs, run, worker, time).await.unwrap();
            kept_as_it_goes_on(&runs, run, visit, &worker_session(work_dir.path(), worker)).await;
            time += TimeDelta::minutes(1);
            runs.stage_ended(run, visit, "done", &[], None, time)
                .await
                .unwrap();
        }
        assert_eq!(live().await, Live::InFlight { working: None });
        let rework = come_to(&runs, run, "rework", time).await.unwrap();
        assert_eq!(
            live().await,
            Live::InFlight { working: None },
            "before its session starts"
        );

        let builder = runs.session(run, "builder").await.unwrap().unwrap();
        runs.stage_session(run, rework, StageSession::GoesOn(builder.number))
            .await
            .unwrap();

        assert_eq!(live().await, Live::InFlight { working: Some(1) });
        runs.stage_ended(run, rework, "done", &[], None, time)
            .await
            .unwrap();
        assert_eq!(live().await, Live::InFlight { working: None });
        come_to_wait(&runs, run, "checks", &wait_commit(), time)
            .await
            .unwrap();
        assert_eq!(live().await, Live::InFlight { working: None });
        runs.done(run, time).await.unwrap();
        assert_eq!(live().await, Live::Ended);
    }

    #[test_log::test(tokio::test)]
    async fn a_new_session_is_its_stages_and_the_runs_as_it_starts_and_goes_on_once_kept_so() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let run = begun(&runs, Some(42), "2026-10-14T12:00:00Z").await;
        let visit = come_to(&runs, run, "design", at("2026-10-14T12:00:01Z"))
            .await
            .unwrap();
        let started = worker_session(work_dir.path(), "designer");

        let number = runs
            .stage_session(run, visit, StageSession::New(&started))
            .await
            .unwrap();

        let recorded = runs.get(run).await.unwrap().unwrap();
        assert_eq!(recorded.live(), Live::InFlight { working: Some(1) });
        assert_eq!(recorded.sessions.len(), 1, "{:?}", recorded.sessions);
        assert_eq!(
            runs.session(run, "designer").await.unwrap(),
            None,
            "no later stage goes on in it yet"
        );
        let mut cost_so_far = started.clone();
        cost_so_far.cost = SessionCost {
            time: Some(Duration::from_secs(90)),
            spend: Some(figures()),
        };
        let first = NumberedSession {
            number,
            session: cost_so_far,
        };
        runs.keep_session(run, &first, Next::StartsAnew)
            .await
            .unwrap();
        assert_eq!(runs.session(run, "designer").await.unwrap(), None);
        assert_eq!(
            runs.get(run).await.unwrap().unwrap().sessions[0].cost,
            first.session.cost,
            "a session that the stage starts anew after keeps its cost"
        );

        let mut again = worker_session(work_dir.path(), "designer");
        again.record = work_dir.path().join("sessions/issue-42/designer-2");
        let second = kept_as_it_goes_on(&runs, run, visit, &again).await;

        assert_ne!(second.number, first.number);
        assert_eq!(
            runs.get(run).await.unwrap().unwrap().live(),
            Live::InFlight { working: Some(2) },
            "the session after the one it started anew after"
        );
        assert_eq!(
            runs.session(run, "designer").await.unwrap(),
            Some(second.clone())
        );
        runs.keep_session(run, &second, Next::StartsAnew)
            .await
            .unwrap();
        assert_eq!(
            runs.session(run, "designer").await.unwrap(),
            Some(second),
            "a session that later stages go on in stays so"
        );
        let elsewhere = runs
            .stage_session(run, visit, StageSession::GoesOn(SessionNumber(7)))
            .await;
        assert!(elsewhere.is_err(), "the run has no session 7");
        let unknown = NumberedSession {
            number: SessionNumber(7),
            session: again,
        };
        assert!(
            runs.keep_session(run, &unknown, Next::GoesOnInIt)
                .await
                .is_err(),
            "the run has no session 7 to keep"
        );
    }

    #[test_log::test(tokio::test)]
    async fn the_clones_kept_are_those_of_runs_in_flight_and_of_failed_runs_not_discarded() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let mut ids = Vec::new();
        for (n, name) in ["working", "failed", "discarded", "done", "cancelled"]
            .into_iter()
            .enumerate()
        {
            let run = begun(&runs, Some(40 + n as u64), "2026-10-14T12:00:00Z").await;
            runs.keep_clone(run, Some(name)).await.unwrap();
            ids.push(run);
        }
        let ended = at("2026-10-14T13:00:00Z");
        runs.fail(ids[1], &"it failed", ended).await.unwrap();
        runs.fail(ids[2], &"it failed", ended).await.unwrap();
        runs.discard(ids[2]).await.unwrap().unwrap();
        runs.done(ids[3], ended).await.unwrap();
        runs.cancel(ids[4], ended).await.unwrap();
        let without = begun(&runs, Some(50), "2026-10-14T12:00:00Z").await;
        runs.keep_clone(without, None).await.unwrap();

        assert_eq!(runs.clones().await.unwrap(), ["working", "failed"]);
    }

    /// A run on issue #42 that opened pull request #50, whose issue was
    /// closed at 11:00 when the run started at 12:00.
    fn on_42_with_50() -> Recorded {
        Recorded {
            item: Some(StartedItem {
                number: Number(42),
                at_start: AtStart::of(closed_at("2026-10-14T11:00:00Z")),
            }),
            pull: Some(Number(50)),
            ..Recorded::new(
                RunId(1),
                labeled("ready-for-agent"),
                at("2026-10-14T12:00:00Z"),
                State::Working { session: None },
            )
        }
    }

    fn closed_at(time: &str) -> Openness {
        Openness::Closed { at: at(time) }
    }

    #[test_log::test]
    fn an_item_closed_at_the_runs_start_is_closed_before_it_until_it_is_reopened_and_closed_again()
    {
        let run = on_42_with_50();

        assert_eq!(
            run.closing(Number(42), closed_at("2026-10-14T11:00:00Z")),
            Closing::BeforeStart,
            "still closed by the close it was closed by"
        );
        assert_eq!(
            run.closing(Number(42), Openness::Open),
            Closing::Open,
            "reopened"
        );
        assert_eq!(
            run.closing(Number(42), closed_at("2026-10-14T13:00:00Z")),
            Closing::SinceStart,
            "reopened and closed again"
        );
    }

    #[test_log::test]
    fn a_runs_pull_request_counts_as_open_at_its_start() {
        let run = on_42_with_50();

        assert_eq!(run.closing(Number(50), Openness::Open), Closing::Open);
        assert_eq!(
            run.closing(Number(50), closed_at("2026-10-14T11:00:00Z")),
            Closing::SinceStart
        );
    }

    #[test_log::test(tokio::test)]
    async fn the_record_keeps_each_part_of_a_run_across_a_reopen() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let files = Files::from([
            ("pipeline.yaml".to_owned(), "on: []\n".to_owned()),
            ("prompts/design.md".to_owned(), "Design it.\n".to_owned()),
        ]);
        let kept = runs.keep_files(&files).await.unwrap();
        assert_eq!(runs.keep_files(&files).await.unwrap(), kept, "kept once");
        let run = runs
            .begin(&Begin {
                entry_key: None,
                started_by: labeled("ready-for-agent"),
                item: Some(StartedItem {
                    number: Number(42),
                    at_start: AtStart::Closed {
                        at: at("2026-10-14T11:00:00Z"),
                    },
                }),
                pull: None,
                branch: Some("linewright/42-gadgets".to_owned()),
                files: kept,
                operator_env: crate::testing::runs::operator_env(&["CARGO_*"], "old"),
                at: at("2026-10-14T12:00:00Z"),
            })
            .await
            .unwrap();
        let design = come_to(&runs, run, "design", at("2026-10-14T12:00:01Z"))
            .await
            .unwrap();
        let comment_key = WriteKey {
            run,
            visit: design,
            output: 0,
            write: 0,
        };
        runs.write_begun(
            &comment_key,
            &serde_json::json!({"assign": "linewright"}),
            at("2026-10-14T12:00:00Z"),
        )
        .await
        .unwrap();
        runs.write_done(
            &comment_key,
            &serde_json::json!({"assigned": true}),
            at("2026-10-14T12:00:01Z"),
        )
        .await
        .unwrap();
        let filing = |write| WriteKey {
            run,
            visit: design,
            output: 1,
            write,
        };
        let failed = End::Failed {
            error: crate::outputs::OutputError::Store {
                error: "HTTP 502".into(),
            },
        };
        runs.output_ended(&comment_key.output(), &End::Done { warnings: vec![] })
            .await
            .unwrap();
        runs.output_ended(&filing(0).output(), &failed)
            .await
            .unwrap();
        for entry in 0..2 {
            runs.write_begun(
                &filing(entry),
                &serde_json::json!({"title": entry}),
                at("2026-10-14T12:10:00Z"),
            )
            .await
            .unwrap();
        }
        runs.write_done(
            &filing(0),
            &serde_json::json!({"issue": 43}),
            at("2026-10-14T12:10:01Z"),
        )
        .await
        .unwrap();
        runs.stage_ended(
            run,
            design,
            "cut",
            &[Output::Issue(43), Output::Issue(44)],
            Some(&figures()),
            at("2026-10-14T12:10:02Z"),
        )
        .await
        .unwrap();
        let in_loop = engine::Frame::first(&StageName::new("fix-checks").unwrap());
        let checks = runs
            .come_to_wait(
                run,
                &Moved {
                    ends: 0,
                    enters: vec![in_loop.clone()],
                },
                &engine::Position {
                    stage: StageName::new("checks").unwrap(),
                    frames: engine::Frames::new(vec![in_loop]),
                },
                &wait_commit(),
                at("2026-10-14T12:20:00Z"),
            )
            .await
            .unwrap()
            .arrived
            .visit;
        runs.hold_pull(run, Number(50)).await.unwrap();
        runs.keep_clone(run, Some("stage-design-AbC123"))
            .await
            .unwrap();
        runs.took(run, &CommitId::from("0123abcd")).await.unwrap();
        let session = WorkerSession {
            worker: "designer".to_owned(),
            harness: "0b0e0f3c".to_owned(),
            record: work_dir.path().join("sessions/issue-42/designer"),
            counted: Duration::from_secs(600),
            ran: ran("opus", Some("claude-opus-5-5"), Some(Effort::High)),
            cost: SessionCost {
                time: Some(Duration::from_secs(600)),
                spend: Some(figures()),
            },
            origin: SessionOrigin::Fresh(None),
        };
        let mut later = kept_as_it_goes_on(&runs, run, design, &session).await;
        later.session.counted = Duration::from_mins(15);
        runs.keep_session(run, &later, Next::GoesOnInIt)
            .await
            .unwrap();
        let waiting = runs
            .wait_event(
                Some(Number(42)),
                at("2026-10-14T12:30:00Z"),
                &serde_json::json!({"event": "issue_commented"}),
            )
            .await
            .unwrap();
        runs.wait_event(
            None,
            at("2026-10-14T12:31:00Z"),
            &serde_json::json!({"event": "workflow_run_completed"}),
        )
        .await
        .unwrap();
        let weekly = ScheduleKey {
            entry: NonZeroU32::new(3).unwrap(),
            schedule: "0 6 * * 1".into(),
        };
        runs.schedule_ran(&weekly, at("2026-10-12T06:00:00Z"))
            .await
            .unwrap();
        runs.schedule_ran(&weekly, at("2026-10-19T06:00:00Z"))
            .await
            .unwrap();
        drop(runs);

        let reopened = runs_in(work_dir.path()).await;

        assert_eq!(reopened.files(kept).await.unwrap(), Some(files));
        let recorded = reopened.get(run).await.unwrap().unwrap();
        assert_eq!(
            (
                recorded.started_by.clone(),
                recorded.item,
                recorded.pull,
                recorded.branch.as_deref(),
                recorded.state.clone(),
            ),
            (
                labeled("ready-for-agent"),
                Some(StartedItem {
                    number: Number(42),
                    at_start: AtStart::Closed {
                        at: at("2026-10-14T11:00:00Z"),
                    },
                }),
                Some(Number(50)),
                Some("linewright/42-gadgets"),
                State::Waiting,
            )
        );
        assert_eq!(
            recorded.stages.top(),
            [
                StageVisit {
                    stage: "design".to_owned(),
                    round: NonZeroU32::MIN,
                    kind: VisitKind::Agent {
                        outputs: vec![Output::Issue(43), Output::Issue(44)],
                        cost: Some(figures()),
                    },
                    outcome: Some("cut".to_owned()),
                    started_at: at("2026-10-14T12:00:01Z"),
                    ended_at: Some(at("2026-10-14T12:10:02Z")),
                },
                StageVisit {
                    stage: "fix-checks".to_owned(),
                    round: NonZeroU32::MIN,
                    kind: VisitKind::Group {
                        stages: StageVisits::new(vec![StageVisit {
                            stage: "checks".to_owned(),
                            round: NonZeroU32::MIN,
                            kind: VisitKind::Wait,
                            outcome: None,
                            started_at: at("2026-10-14T12:20:00Z"),
                            ended_at: None,
                        }]),
                    },
                    outcome: None,
                    started_at: at("2026-10-14T12:20:00Z"),
                    ended_at: None,
                },
            ]
        );
        assert_eq!(
            reopened.session(run, "designer").await.unwrap(),
            Some(later)
        );
        assert_eq!(reopened.session(run, "builder").await.unwrap(), None);
        assert_eq!(
            recorded.sessions.len(),
            1,
            "keeping a session again adds none"
        );
        assert_eq!(
            reopened.ends(run).await.unwrap(),
            BTreeMap::from([
                (comment_key.output(), End::Done { warnings: vec![] }),
                (filing(0).output(), failed.clone()),
            ])
        );
        reopened.clear_ends(run, design, &[1]).await.unwrap();
        assert_eq!(reopened.ends(run).await.unwrap().len(), 1);
        let writes: Vec<_> = reopened
            .writes(run)
            .await
            .unwrap()
            .into_iter()
            .map(|write| {
                (
                    write.key,
                    write.intent,
                    write.written.map(|(written, _)| written),
                )
            })
            .collect();
        assert_eq!(
            writes,
            [
                (
                    comment_key,
                    serde_json::json!({"assign": "linewright"}),
                    Some(serde_json::json!({"assigned": true}))
                ),
                (
                    filing(0),
                    serde_json::json!({"title": 0}),
                    Some(serde_json::json!({"issue": 43}))
                ),
                (filing(1), serde_json::json!({"title": 1}), None),
            ]
        );
        assert_eq!(
            reopened.in_flight().await.unwrap(),
            [InFlight {
                id: run,
                started_by: labeled("ready-for-agent"),
                item: Some(StartedItem {
                    number: Number(42),
                    at_start: AtStart::Closed {
                        at: at("2026-10-14T11:00:00Z"),
                    },
                }),
                pull: Some(Number(50)),
                branch: Some("linewright/42-gadgets".to_owned()),
                files: kept,
                operator_env: crate::testing::runs::operator_env(&["CARGO_*"], "old"),
                at: Some((
                    checks,
                    Position {
                        stage: "checks".to_owned(),
                        frames: engine::Frames::new(vec![engine::Frame::first(
                            &StageName::new("fix-checks").unwrap()
                        )]),
                        standing: Standing::Waiting(wait_commit()),
                    },
                    at("2026-10-14T12:20:00Z")
                )),
                stage_outcome: None,
                stage_cost: None,
                result: None,
                clone: Some("stage-design-AbC123".to_owned()),
                taken: Some(CommitId::from("0123abcd")),
            }]
        );
        let events: Vec<_> = reopened
            .waiting_events()
            .await
            .unwrap()
            .into_iter()
            .map(|event| (event.item, event.event["event"].clone()))
            .collect();
        assert_eq!(
            events,
            [
                (Some(Number(42)), serde_json::json!("issue_commented")),
                (None, serde_json::json!("workflow_run_completed")),
            ]
        );
        reopened.event_handled(waiting).await.unwrap();
        assert_eq!(reopened.waiting_events().await.unwrap().len(), 1);
        assert_eq!(
            reopened.schedules().await.unwrap(),
            BTreeMap::from([(weekly, at("2026-10-19T06:00:00Z"))])
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_failed_run_resumes_where_it_failed_until_it_is_discarded() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let run = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        come_to_wait(
            &runs,
            run,
            "checks",
            &wait_commit(),
            at("2026-10-14T12:01:00Z"),
        )
        .await
        .unwrap();
        runs.fail(
            run,
            &"the checks did not finish within 6h: no check has appeared",
            at("2026-10-14T18:01:00Z"),
        )
        .await
        .unwrap();
        let failed = runs.get(run).await.unwrap().unwrap();
        assert_eq!(
            failed.state,
            State::Failed {
                at: at("2026-10-14T18:01:00Z"),
                reason: "the checks did not finish within 6h: no check has appeared".to_owned(),
                then: AfterFailing::Kept,
            }
        );
        assert_eq!(
            failed.stages.top()[0].ended_at,
            Some(at("2026-10-14T18:01:00Z")),
            "a run that ends ends its stage"
        );
        assert_eq!(
            runs.discard(RunId(99)).await.unwrap(),
            Err(NotFailed::NoSuchRun)
        );

        assert_eq!(
            runs.resume(run, at("2026-10-14T19:00:00Z")).await.unwrap(),
            Err(NotResuming),
            "a run goes on only once a person asked to resume it"
        );
        assert_eq!(
            runs.ask_resume(run, at("2026-10-14T19:00:00Z"))
                .await
                .unwrap(),
            Ok(at("2026-10-14T19:00:00Z"))
        );
        assert_eq!(
            runs.resume(run, at("2026-10-14T19:00:00Z")).await.unwrap(),
            Ok(vec![])
        );
        let resumed = runs.get(run).await.unwrap().unwrap();
        assert_eq!(resumed.state, State::Waiting);
        assert_eq!(
            runs.resume(run, at("2026-10-14T19:00:00Z")).await.unwrap(),
            Err(NotResuming)
        );

        runs.fail(run, &"again", at("2026-10-15T12:00:00Z"))
            .await
            .unwrap();
        assert_eq!(runs.discard(run).await.unwrap(), Ok(()));
        drop(runs);
        let reopened = runs_in(work_dir.path()).await;
        let discarded = reopened.get(run).await.unwrap().unwrap();
        assert_eq!(
            discarded.state,
            State::Failed {
                at: at("2026-10-15T12:00:00Z"),
                reason: "again".to_owned(),
                then: AfterFailing::Discarded,
            }
        );
        assert_eq!(
            reopened
                .resume(run, at("2026-10-15T13:00:00Z"))
                .await
                .unwrap(),
            Err(NotResuming)
        );
        assert_eq!(
            reopened.discard(run).await.unwrap(),
            Err(NotFailed::Discarded)
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_failed_run_asked_to_resume_stays_resuming_since_it_was_first_asked_until_it_is_kept_or_discarded()
     {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let run = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        let kept = begun(&runs, Some(8), "2026-10-14T12:00:00Z").await;
        for failing in [run, kept] {
            runs.fail(failing, &"it timed out", at("2026-10-14T13:00:00Z"))
                .await
                .unwrap();
        }
        assert_eq!(
            runs.ask_resume(RunId(99), at("2026-10-14T14:00:00Z"))
                .await
                .unwrap(),
            Err(NotFailed::NoSuchRun)
        );

        for asked in ["2026-10-14T14:00:00Z", "2026-10-14T15:00:00Z"] {
            assert_eq!(
                runs.ask_resume(run, at(asked)).await.unwrap(),
                Ok(at("2026-10-14T14:00:00Z"))
            );
        }

        drop(runs);
        let reopened = runs_in(work_dir.path()).await;
        let resuming = State::Failed {
            at: at("2026-10-14T13:00:00Z"),
            reason: "it timed out".to_owned(),
            then: AfterFailing::Resuming {
                since: at("2026-10-14T14:00:00Z"),
            },
        };
        assert_eq!(
            reopened.get(run).await.unwrap().unwrap().state,
            resuming,
            "resuming it again changes nothing"
        );
        assert_eq!(
            reopened.resuming().await.unwrap(),
            [(run, at("2026-10-14T14:00:00Z"))]
        );

        reopened.keep_failed(run).await.unwrap();

        assert_eq!(
            reopened.get(run).await.unwrap().unwrap().state,
            State::Failed {
                at: at("2026-10-14T13:00:00Z"),
                reason: "it timed out".to_owned(),
                then: AfterFailing::Kept,
            },
            "a run kept failed can be resumed again"
        );
        assert_eq!(
            reopened
                .ask_resume(run, at("2026-10-14T15:30:00Z"))
                .await
                .unwrap(),
            Ok(at("2026-10-14T15:30:00Z"))
        );

        assert_eq!(reopened.discard(run).await.unwrap(), Ok(()));

        assert_eq!(
            reopened.get(run).await.unwrap().unwrap().state,
            State::Failed {
                at: at("2026-10-14T13:00:00Z"),
                reason: "it timed out".to_owned(),
                then: AfterFailing::Discarded,
            }
        );
        assert_eq!(reopened.resuming().await.unwrap(), []);
        assert_eq!(
            reopened
                .ask_resume(run, at("2026-10-14T16:00:00Z"))
                .await
                .unwrap(),
            Err(NotFailed::Discarded)
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_run_that_comes_to_a_wait_on_a_pull_request_cancels_the_run_that_waited_on_it() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let earlier = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        runs.hold_pull(earlier, Number(8)).await.unwrap();
        let elsewhere = begun(&runs, Some(9), "2026-10-14T12:00:00Z").await;
        runs.hold_pull(elsewhere, Number(10)).await.unwrap();
        for run in [earlier, elsewhere] {
            let came = come_to_wait(
                &runs,
                run,
                "checks",
                &wait_commit(),
                at("2026-10-14T12:01:00Z"),
            )
            .await
            .unwrap();
            assert_eq!(came.cancelled, [], "no other run waits on its pull request");
        }
        let later = begun(&runs, Some(8), "2026-10-14T12:30:00Z").await;
        runs.hold_pull(later, Number(8)).await.unwrap();

        let came = come_to_wait(
            &runs,
            later,
            "ready",
            &wait_commit(),
            at("2026-10-14T13:00:00Z"),
        )
        .await
        .unwrap();

        assert_eq!(came.cancelled, [earlier]);
        assert_eq!(came.arrived.visit, Visit::new(1).unwrap());
        let state = async |run| runs.get(run).await.unwrap().unwrap().state;
        assert_eq!(state(later).await, State::Waiting);
        assert_eq!(
            state(earlier).await,
            State::Cancelled {
                at: at("2026-10-14T13:00:00Z")
            }
        );
        assert_eq!(state(elsewhere).await, State::Waiting);
    }

    /// Has run `run` come into the loop `fix-checks` at `implement`, at
    /// `at`, and end that stage there with `done`.
    async fn done_in_a_loop(runs: &Runs, run: RunId, at: Timestamp) {
        let in_loop = engine::Frame::first(&StageName::new("fix-checks").unwrap());
        let arrived = runs
            .arrive(
                run,
                &Moved {
                    ends: 0,
                    enters: vec![in_loop.clone()],
                },
                &engine::Position {
                    stage: StageName::new("implement").unwrap(),
                    frames: engine::Frames::new(vec![in_loop]),
                },
                at,
            )
            .await
            .unwrap();
        runs.stage_ended(run, arrived.visit, "done", &[], None, at)
            .await
            .unwrap();
    }

    /// The loop's visit of run `run`: its outcome and its end.
    async fn the_loop(runs: &Runs, run: RunId) -> (Option<String>, Option<Timestamp>) {
        let recorded = runs.get(run).await.unwrap().unwrap();
        let (_, visit) = recorded.stages.first("fix-checks").unwrap();
        (visit.outcome.clone(), visit.ended_at)
    }

    #[test_log::test(tokio::test)]
    async fn a_run_done_in_a_group_ends_it_with_its_last_outcome_and_one_cancelled_leaves_it_open()
    {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let done = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        let cancelled = begun(&runs, Some(8), "2026-10-14T12:00:00Z").await;
        for run in [done, cancelled] {
            done_in_a_loop(&runs, run, at("2026-10-14T12:01:00Z")).await;
        }

        runs.done(done, at("2026-10-14T12:02:00Z")).await.unwrap();
        runs.cancel(cancelled, at("2026-10-14T12:02:00Z"))
            .await
            .unwrap();

        assert_eq!(
            the_loop(&runs, done).await,
            (Some("done".to_owned()), Some(at("2026-10-14T12:02:00Z")))
        );
        assert_eq!(the_loop(&runs, cancelled).await, (None, None));
    }

    #[test_log::test(tokio::test)]
    async fn a_failed_run_resumed_at_a_wait_cancels_the_run_that_waited_on_its_pull_request() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let failed = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        runs.hold_pull(failed, Number(8)).await.unwrap();
        come_to_wait(
            &runs,
            failed,
            "checks",
            &wait_commit(),
            at("2026-10-14T12:01:00Z"),
        )
        .await
        .unwrap();
        runs.fail(failed, &"late", at("2026-10-14T18:01:00Z"))
            .await
            .unwrap();
        let waiting = begun(&runs, Some(8), "2026-10-14T19:00:00Z").await;
        runs.hold_pull(waiting, Number(8)).await.unwrap();
        come_to_wait(
            &runs,
            waiting,
            "ready",
            &wait_commit(),
            at("2026-10-14T19:01:00Z"),
        )
        .await
        .unwrap();
        let state = async |run| runs.get(run).await.unwrap().unwrap().state;
        runs.ask_resume(failed, at("2026-10-14T20:00:00Z"))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(
            runs.resume(failed, at("2026-10-14T20:00:00Z"))
                .await
                .unwrap(),
            Ok(vec![waiting])
        );

        assert_eq!(state(failed).await, State::Waiting);
        assert_eq!(
            state(waiting).await,
            State::Cancelled {
                at: at("2026-10-14T20:00:00Z")
            }
        );
    }

    #[test_log::test(tokio::test)]
    async fn the_record_refuses_a_second_run_waiting_on_one_pull_request() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let mut waiting = Vec::new();
        for item in [7, 8] {
            let run = begun(&runs, Some(item), "2026-10-14T12:00:00Z").await;
            runs.hold_pull(run, Number(8)).await.unwrap();
            waiting.push(run);
        }
        come_to_wait(
            &runs,
            waiting[0],
            "checks",
            &wait_commit(),
            at("2026-10-14T12:01:00Z"),
        )
        .await
        .unwrap();

        let refused = sqlx::query("UPDATE runs SET outcome = 'waiting' WHERE id = ?")
            .bind(waiting[1].row().unwrap())
            .execute(runs.database().pool())
            .await;

        let refusal = refused.expect_err("a second waiting run").to_string();
        assert!(refusal.contains("UNIQUE constraint failed"), "{refusal}");
        assert_eq!(
            runs.get(waiting[1]).await.unwrap().unwrap().state,
            State::Working { session: None }
        );
    }

    #[test_log::test(tokio::test)]
    async fn only_a_run_in_flight_moves_on_or_ends() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let done = begun(&runs, Some(1), "2026-10-14T12:00:00Z").await;
        let cancelled = begun(&runs, Some(2), "2026-10-14T12:00:00Z").await;
        runs.done(done, at("2026-10-14T12:05:00Z")).await.unwrap();
        runs.cancel(cancelled, at("2026-10-14T12:06:00Z"))
            .await
            .unwrap();

        assert!(runs.cancel(done, at("2026-10-14T12:07:00Z")).await.is_err());
        assert!(
            come_to(&runs, cancelled, "design", at("2026-10-14T12:07:00Z"))
                .await
                .is_err()
        );
        let outcomes: Vec<_> = runs
            .read()
            .await
            .unwrap()
            .into_iter()
            .map(|run| (run.id, run.state))
            .collect();
        assert_eq!(
            outcomes,
            [
                (
                    cancelled,
                    State::Cancelled {
                        at: at("2026-10-14T12:06:00Z")
                    }
                ),
                (
                    done,
                    State::Done {
                        at: at("2026-10-14T12:05:00Z")
                    }
                ),
            ]
        );
        assert_eq!(runs.in_flight().await.unwrap(), []);
    }

    #[test_log::test(tokio::test)]
    async fn a_query_keeps_the_runs_that_held_an_item_went_through_a_stage_and_started_since() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let mut ids = vec![];
        for (item, stages, start) in [
            (1, &["design", "implement"][..], "2026-10-14T08:00:00Z"),
            (2, &["triage"], "2026-10-14T09:00:00Z"),
            (1, &["rework"], "2026-10-14T10:00:00Z"),
            (3, &["implement"], "2026-10-14T11:00:00Z"),
        ] {
            let run = begun(&runs, Some(item), start).await;
            for stage in stages {
                come_to(&runs, run, stage, at(start)).await.unwrap();
            }
            ids.push(run);
        }
        runs.hold_pull(ids[3], Number(1)).await.unwrap();
        let listed = async |query: Query| -> (Vec<RunId>, usize) {
            let (runs, left_out) = runs.list(&query).await.unwrap();
            (runs.into_iter().map(|run| run.id).collect(), left_out)
        };

        assert_eq!(
            listed(Query::default()).await,
            (vec![ids[3], ids[2], ids[1], ids[0]], 0)
        );
        assert_eq!(
            listed(Query {
                item: Some(Number(1)),
                ..Query::default()
            })
            .await,
            (vec![ids[3], ids[2], ids[0]], 0)
        );
        assert_eq!(
            listed(Query {
                stage: Some("implement".to_owned()),
                ..Query::default()
            })
            .await,
            (vec![ids[3], ids[0]], 0)
        );
        assert_eq!(
            listed(Query {
                since: Some(at("2026-10-14T09:00:00Z")),
                ..Query::default()
            })
            .await,
            (vec![ids[3], ids[2], ids[1]], 0)
        );
        assert_eq!(
            listed(Query {
                limit: Some(1),
                ..Query::default()
            })
            .await,
            (vec![ids[3]], 3)
        );
        assert_eq!(
            runs.stages().await.unwrap(),
            ["design", "implement", "rework", "triage"]
        );
    }
}

/// The back door that tests keep runs through writes what the record's front
/// door leaves, field for field.
#[cfg(test)]
mod back_door {
    use super::*;
    use crate::cost::{Spend, Usd};
    use crate::testing::runs::{begun, come_to, labeled};
    use crate::testing::{at, keep_record};

    #[test_log::test(tokio::test)]
    async fn a_run_kept_through_the_back_door_reads_as_one_the_record_kept() {
        let front = tempfile::tempdir().unwrap();
        let back = tempfile::tempdir().unwrap();
        let runs = Runs::new(
            Database::upgrade(front.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        );
        let run = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        let visit = come_to(&runs, run, "design", at("2026-10-14T12:00:01Z"))
            .await
            .unwrap();
        runs.stage_ended(
            run,
            visit,
            "cut",
            &[Output::Issue(8)],
            Some(&Figures(BTreeMap::from([(
                "claude-opus-5-5".to_owned(),
                Spend {
                    tokens: None,
                    usd: Usd::new(0.25),
                },
            )]))),
            at("2026-10-14T12:10:00Z"),
        )
        .await
        .unwrap();
        come_to(&runs, run, "design", at("2026-10-14T12:10:01Z"))
            .await
            .unwrap();
        runs.fail(run, &"it timed out after 30m", at("2026-10-14T12:40:00Z"))
            .await
            .unwrap();
        let back_runs = Runs::new(
            Database::upgrade(back.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        );
        keep_record(
            back.path(),
            &serde_json::json!({
                "id": 1,
                "started_by": labeled("ready-for-agent"),
                "item": 7,
                "item_at_start": {"state": "open"},
                "branch": "linewright/7",
                "started_at": "2026-10-14T12:00:00Z",
                "outcome": "failed",
                "reason": "it timed out after 30m",
                "ended_at": "2026-10-14T12:40:00Z",
                "stages": [
                    {
                        "stage": "design",
                        "outcome": "cut",
                        "outputs": [{"issue": 8}],
                        "cost": {"claude-opus-5-5": {"usd": 0.25}},
                        "started_at": "2026-10-14T12:00:01Z",
                        "ended_at": "2026-10-14T12:10:00Z",
                    },
                    {
                        "stage": "design",
                        "started_at": "2026-10-14T12:10:01Z",
                        "ended_at": "2026-10-14T12:40:00Z",
                    },
                ],
                "sessions": [],
            }),
        )
        .await;

        let through_the_front = runs.get(run).await.unwrap().unwrap();
        let through_the_back = back_runs.get(run).await.unwrap().unwrap();

        assert_eq!(through_the_back, through_the_front);
    }
}
