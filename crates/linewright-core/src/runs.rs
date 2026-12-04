//! Linewright's record of its runs: each run by its number, what started
//! it, the stages it went through, the journal of its writes, each worker's
//! session, the files it started from and how it ended; and beside the runs,
//! the events that wait and each schedule's last time.

pub mod files;
mod rows;

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::TimeDelta;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::cost::{Figures, RunCost, SessionCost, SessionSpend};
use crate::database::Database;
use crate::domain::{Number, Openness, Repo, Timestamp};
use crate::engine::{LastTimes, ScheduleKey};
use crate::git::CommitId;
use crate::harness::Reported;
use crate::input::Input;
use crate::layer::Layer;
use crate::phrase::{Phrase, Status};
use crate::session_env::SessionEnv;
use crate::status::Paint;
use crate::store::filters::EventName;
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
    fn row(self) -> Result<i64> {
        i64::try_from(self.0).with_context(|| format!("the run {self} is beyond the database"))
    }

    fn of_row(id: i64) -> Result<RunId> {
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

/// The reason of each run that an earlier release kept as handed back or
/// failed, which this release keeps as failed and discarded.
pub const ENDED_BEFORE_RESUMING: &str = "it ended before runs could be resumed";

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
    /// `at` is `None` for a run an earlier release kept that never ended.
    Cancelled {
        at: Option<Timestamp>,
    },
    Failed {
        at: Timestamp,
        reason: String,
        discarded: bool,
    },
}

impl State {
    /// The state that a record's outcome, end, reason and whether it was
    /// discarded make, or why they make none: a working run works in the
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
        discarded: bool,
        working: Option<usize>,
    ) -> Result<State> {
        let state = match (outcome, ended_at, reason, discarded) {
            (Outcome::Working, None, None, false) => State::Working { session: working },
            (Outcome::Waiting, None, None, false) => State::Waiting,
            (Outcome::Done, Some(at), None, false) => State::Done { at },
            (Outcome::Cancelled, at, None, false) => State::Cancelled { at },
            (Outcome::Failed, Some(at), Some(reason), discarded) => State::Failed {
                at,
                reason,
                discarded,
            },
            (outcome, ..) => {
                anyhow::bail!("a {outcome} run's end, reason and discarding do not go together")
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

    /// When the run ended; `None` in flight, and for a run that ended at no
    /// known time.
    pub fn ended_at(&self) -> Option<Timestamp> {
        match self {
            State::Working { .. } | State::Waiting => None,
            State::Done { at } | State::Failed { at, .. } => Some(*at),
            State::Cancelled { at } => *at,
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

    /// Whether the failed run was discarded.
    pub fn discarded(&self) -> bool {
        matches!(
            self,
            State::Failed {
                discarded: true,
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

    /// Whether its event was the close or the merge of the run's item.
    fn closed_the_item(&self) -> bool {
        [
            EventName::IssueClosed,
            EventName::PullRequestClosed,
            EventName::PullRequestMerged,
        ]
        .iter()
        .any(|closing| self.event_name() == Some(closing.name()))
    }
}

/// How a run's item stood when the run started, as Linewright last read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum AtStart {
    Open,
    /// `at` is `None` for a run of an earlier release that its item's close
    /// or merge started.
    Closed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<Timestamp>,
    },
}

impl AtStart {
    /// How the item of a run stood at its start, as Linewright last read it
    /// then.
    pub fn of(read: Openness) -> AtStart {
        match read {
            Openness::Open => AtStart::Open,
            Openness::Closed { at } => AtStart::Closed { at: Some(at) },
        }
    }

    /// How the item stood at the start of a run that an earlier release
    /// kept, which recorded nothing of it: closed at an unknown time where
    /// its close or merge started the run, as `started_by` says, and open
    /// otherwise.
    fn earlier(started_by: Option<&StartedBy>) -> AtStart {
        if started_by.is_some_and(StartedBy::closed_the_item) {
            AtStart::Closed { at: None }
        } else {
            AtStart::Open
        }
    }

    /// How an item that stood as this at a run's start stands now, as `now`.
    /// An item closed by the close it was closed by at the start, any close
    /// where that is unknown, was closed before the start; one closed by
    /// another close, after a reopening, was closed since.
    fn closing(self, now: Openness) -> Closing {
        match (self, now) {
            (_, Openness::Open) => Closing::Open,
            (AtStart::Closed { at: None }, Openness::Closed { .. }) => Closing::BeforeStart,
            (AtStart::Closed { at: Some(then) }, Openness::Closed { at }) if then == at => {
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
    pub item: Option<StartedItem>,
    pub pull: Option<Number>,
    pub branch: Option<String>,
    pub files: FilesId,
    /// The operator's `session-env` and `session-pass-env` as the run
    /// starts, which its sessions are given whatever they are later.
    pub operator_env: SessionEnv,
    pub at: Timestamp,
}

/// Where a run in flight is: the stage, its round, and whether it waits
/// there or works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub stage: String,
    /// From 1; 1 outside a loop.
    pub round: NonZeroU32,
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

/// Where a run in flight is, as the record keeps it: as a [`Position`], but
/// a wait that an earlier release recorded has no commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptPosition {
    pub stage: String,
    /// From 1; 1 outside a loop.
    pub round: NonZeroU32,
    pub standing: KeptStanding,
}

/// Whether a run works at a stage, or waits there, as the record keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeptStanding {
    Working,
    /// At a wait about this commit; `None` for a wait that an earlier
    /// release recorded.
    Waiting(Option<CommitId>),
}

/// A run that came to a wait: the visit of the wait, and the runs that
/// waited on its pull request, which its coming cancelled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameToWait {
    pub visit: Visit,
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

/// A stage that a run came to, as the record keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StageVisit {
    pub stage: String,
    pub round: NonZeroU32,
    /// Whether the stage is a wait.
    pub wait: bool,
    /// The stage's outcome, by its name in the pipeline; `None` until it
    /// ends, and for the stage of a run an earlier release kept.
    pub outcome: Option<String>,
    /// What the outputs of its result made, in order.
    pub outputs: Vec<Output>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
    /// What its turns cost; `None` where the harness gave no figures.
    #[schemars(with = "Option<BTreeMap<String, serde_json::Value>>")]
    pub cost: Option<Figures>,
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
    pub cost: Option<SessionCost>,
}

/// A session's number in its run, which names it in the run's record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionNumber(pub(crate) i64);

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
    pub started_by: Option<StartedBy>,
    pub item: Option<StartedItem>,
    pub pull: Option<Number>,
    pub branch: Option<String>,
    pub files: Option<FilesId>,
    /// The operator's `session-env` and `session-pass-env` as it started.
    pub operator_env: SessionEnv,
    /// Its stage, the time it came to it, and the stage's visit; `None`
    /// before its first.
    pub at: Option<(Visit, KeptPosition, Timestamp)>,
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
    result: Option<serde_json::Value>,
    /// The commit of its last stage, where that is a wait.
    wait_commit: Option<CommitId>,
    clone: Option<String>,
    taken: Option<CommitId>,
    operator_env: SessionEnv,
}

impl InFlight {
    /// The items that it is on: its item, and its pull request where that
    /// is another.
    pub fn on(&self) -> Vec<Number> {
        let item = self.item.map(|item| item.number);
        item.into_iter()
            .chain(self.pull.filter(|pull| Some(*pull) != item))
            .collect()
    }

    /// How `number`, which it holds, stands now, as `now`, against its
    /// start.
    pub fn closing(&self, number: Number, now: Openness) -> Closing {
        closing(self.item, number, now)
    }

    /// `run`, with what the record keeps `beside` it, as it goes on from
    /// where it is.
    fn of(run: Recorded, beside: Beside) -> Result<InFlight> {
        let visits = u32::try_from(run.stages.len()).context("a run came to too many stages")?;
        let at = match (run.stages.last(), Visit::new(visits)) {
            (Some(last), Some(visit)) => Some((
                visit,
                KeptPosition {
                    stage: last.stage.clone(),
                    round: last.round,
                    standing: if last.wait {
                        KeptStanding::Waiting(beside.wait_commit)
                    } else {
                        KeptStanding::Working
                    },
                },
                last.started_at,
            )),
            _ => None,
        };
        Ok(InFlight {
            id: run.id,
            item: run.started_item(),
            started_by: run.started_by,
            pull: run.pull,
            branch: run.branch,
            files: run.files,
            operator_env: beside.operator_env,
            stage_outcome: run.stages.last().and_then(|last| last.outcome.clone()),
            stage_cost: run.stages.last().and_then(|last| last.cost.clone()),
            at,
            result: beside.result,
            clone: beside.clone,
            taken: beside.taken,
        })
    }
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

/// How a trial's run ended, as benchmark runs keep it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Ending {
    Done,
    HandedBack,
    /// Also what a record kept as `usage-limit` reads as.
    #[serde(alias = "usage-limit")]
    Cancelled,
    Failed,
    /// Its run came to a wait.
    Waiting,
}

/// The outcome of a trial's run, as benchmark runs keep it, by its name in
/// JSON: the outcomes of runs before runs walked a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum OutcomeName {
    Ended(Ending),
    Unended(Unended),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Unended {
    InFlight,
    Interrupted,
}

impl OutcomeName {
    /// Whether the run failed at its work, as opposed to being stopped.
    pub fn failed(self) -> bool {
        matches!(
            self,
            OutcomeName::Ended(Ending::Failed | Ending::HandedBack)
        )
    }

    /// Its words.
    pub fn word(self) -> &'static str {
        match self {
            OutcomeName::Ended(ending) => match ending {
                Ending::Done => "done",
                Ending::HandedBack => "handed back",
                Ending::Cancelled => "cancelled",
                Ending::Failed => "failed",
                Ending::Waiting => "waiting",
            },
            OutcomeName::Unended(Unended::InFlight) => "in flight",
            OutcomeName::Unended(Unended::Interrupted) => "interrupted",
        }
    }

    /// The status it shows as.
    pub fn status(self) -> Status {
        match self {
            OutcomeName::Ended(ending) => match ending {
                Ending::Done => Status::Done,
                Ending::Failed => Status::Failed,
                Ending::HandedBack => Status::Waiting,
                Ending::Cancelled => Status::Cancelled,
                Ending::Waiting => Outcome::Waiting.status(),
            },
            OutcomeName::Unended(Unended::InFlight) => Status::InFlight,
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
    /// Its last result was still not accepted, `why` being what was last
    /// sent back to it.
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

/// A session of a run: where its records are, and what Linewright kept of
/// it.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionEntry {
    pub dir: PathBuf,
    /// Its worker; `None` for a session of a run an earlier release kept.
    pub worker: Option<String>,
    /// `None` for a session recorded before Linewright kept what it ran
    /// with.
    pub kept: Option<SessionKept>,
}

impl SessionEntry {
    /// What it ran with, `None` for a session recorded before Linewright
    /// kept it.
    pub fn ran(&self) -> Option<&Ran> {
        self.kept.as_ref().map(|kept| &kept.ran)
    }
}

impl From<PathBuf> for SessionEntry {
    fn from(dir: PathBuf) -> SessionEntry {
        SessionEntry {
            dir,
            worker: None,
            kept: None,
        }
    }
}

/// What Linewright kept of a session: what it ran with, and what it cost.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionKept {
    pub ran: Ran,
    /// `None` for a session recorded before Linewright kept it.
    pub cost: Option<SessionCost>,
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
    pub(crate) fn resumed(ran: Ran, cost: Option<SessionCost>) -> SessionReports {
        SessionReports {
            ran,
            spend: cost.as_ref().map_or_else(SessionSpend::new, |cost| {
                SessionSpend::resumed(cost.spend.clone())
            }),
            time: cost.and_then(|cost| cost.time),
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
/// and brief files came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(from = "KeptRan")]
pub struct Ran {
    /// `None` only in a record kept before every session had a model.
    pub model: Option<String>,
    /// `None` until the harness reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_model: Option<String>,
    /// `None` only in a record kept before every session had an effort.
    pub effort: Option<Effort>,
    pub layers: Layers,
}

/// A [`Ran`] as a record holds it.
#[derive(Deserialize, schemars::JsonSchema)]
struct KeptRan {
    model: Option<String>,
    #[serde(default)]
    reported_model: Option<String>,
    effort: Option<Effort>,
    layers: Layers,
}

/// A model or effort a record does not hold has no source. A record kept
/// before every session had both gives one it does not hold a source
/// anyway, Linewright's or the harness's, which no layer was.
impl From<KeptRan> for Ran {
    fn from(kept: KeptRan) -> Ran {
        let mut layers = kept.layers;
        for (setting, set) in [
            (Setting::MODEL, kept.model.is_some()),
            (Setting::EFFORT, kept.effort.is_some()),
        ] {
            if !set {
                layers.settings.remove(&setting);
            }
        }
        Ran {
            model: kept.model,
            reported_model: kept.reported_model,
            effort: kept.effort,
            layers,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(from = "KeptLayers")]
pub struct Layers {
    pub settings: BTreeMap<Setting, Layer>,
    /// By the file's path under `briefs/`, such as `prompts/triage.md` or
    /// `plugin/skills/tdd/SKILL.md`.
    pub briefs: BTreeMap<String, Layer>,
}

/// [`Layers`] as a record holds it: its brief files under `briefs`, or
/// under `prompts` by their paths under `briefs/prompts/`.
#[derive(Deserialize, schemars::JsonSchema)]
struct KeptLayers {
    settings: BTreeMap<Setting, KeptSource>,
    briefs: Option<BTreeMap<String, Layer>>,
    prompts: Option<BTreeMap<String, Layer>>,
}

impl From<KeptLayers> for Layers {
    fn from(kept: KeptLayers) -> Layers {
        let briefs = match (kept.briefs, kept.prompts) {
            (Some(briefs), _) => briefs,
            (None, prompts) => prompts
                .into_iter()
                .flatten()
                .map(|(path, layer)| (format!("prompts/{path}"), layer))
                .collect(),
        };
        Layers {
            settings: kept
                .settings
                .into_iter()
                .filter_map(|(setting, source)| match source {
                    KeptSource::Layer(layer) => Some((setting, layer)),
                    KeptSource::Harness => None,
                })
                .collect(),
            briefs,
        }
    }
}

/// Where a setting came from, as a record holds it: a layer, or, in a
/// record kept before every session had a model and effort, `harness`,
/// for a model or effort none set.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(try_from = "String")]
enum KeptSource {
    Layer(Layer),
    Harness,
}

/// The error is `Layer`'s, naming the source and the layers.
impl TryFrom<String> for KeptSource {
    type Error = serde::de::value::Error;

    fn try_from(name: String) -> Result<KeptSource, Self::Error> {
        if name == "harness" {
            return Ok(KeptSource::Harness);
        }
        Layer::deserialize(serde::de::value::StrDeserializer::new(&name)).map(KeptSource::Layer)
    }
}

impl Ran {
    /// What a session ran with `settings`.
    pub fn new(settings: &SessionSettings) -> Ran {
        Ran {
            model: Some(settings.model.value.to_string()),
            reported_model: None,
            effort: Some(settings.effort.value),
            layers: Layers {
                settings: settings.sources(),
                briefs: BTreeMap::new(),
            },
        }
    }

    /// The model the harness reported the session ran, else the one set.
    pub fn model_ran(&self) -> Option<&str> {
        self.reported_model.as_deref().or(self.model.as_deref())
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

    /// Gives each run that the record keeps without the operator's
    /// settings, as an earlier release kept it, `operator_env`, the
    /// operator's settings as the release starts: an earlier release gave a
    /// run in flight the settings of its last start, and that start is this
    /// one. Gives how many runs it gave them.
    pub async fn give_operator_env(&self, operator_env: &SessionEnv) -> Result<u64> {
        rows::give_operator_env(self.db.pool(), operator_env).await
    }

    /// Records a run that begins, working, at no stage yet, and gives it its
    /// ID.
    pub async fn begin(&self, begin: &Begin) -> Result<RunId> {
        rows::begin(self.db.pool(), begin).await
    }

    /// Records that run `run` came to the agent stage `stage`, in `round`,
    /// at `at`, working there. A run comes to a wait by
    /// [`Runs::come_to_wait`].
    pub async fn at(
        &self,
        run: RunId,
        stage: &str,
        round: NonZeroU32,
        at: Timestamp,
    ) -> Result<Visit> {
        let position = Position {
            stage: stage.to_owned(),
            round,
            standing: Standing::Working,
        };
        rows::at(self.db.pool(), run, &position, at).await
    }

    /// Records `commit` as what the wait of `visit` of run `run` is about,
    /// where an earlier release recorded the wait without one; a wait that
    /// has its commit keeps it.
    pub async fn pin_wait(&self, run: RunId, visit: Visit, commit: &CommitId) -> Result<()> {
        rows::pin_wait(self.db.pool(), run, visit, commit).await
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

    /// Records that run `run` came to the wait `stage`, in `round`, about
    /// `commit`, at `at`, and, in the same transaction, that every other run waiting on
    /// its pull request was cancelled at `at`.
    ///
    /// # Errors
    ///
    /// Where `run` is not in flight, or the record cannot be written.
    pub async fn come_to_wait(
        &self,
        run: RunId,
        stage: &str,
        round: NonZeroU32,
        commit: &CommitId,
        at: Timestamp,
    ) -> Result<CameToWait> {
        let position = Position {
            stage: stage.to_owned(),
            round,
            standing: Standing::Waiting(commit.clone()),
        };
        rows::come_to_wait(self.db.pool(), run, &position, at).await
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

    /// The latest session of `worker` in run `run` that later stages go on
    /// in, with its number, if it has one.
    ///
    /// # Errors
    ///
    /// When the database fails or the session's row cannot be read.
    pub async fn session(&self, run: RunId, worker: &str) -> Result<Option<NumberedSession>> {
        rows::session(self.db.pool(), self.work_dir(), run, worker).await
    }

    /// Records that run `run` ended done at `at`.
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

    /// Records that the failed run `run` goes on at `at`, working, or
    /// waiting where it failed at a wait. A run that goes on at a wait comes
    /// to it as [`Runs::come_to_wait`] says, and the runs that this cancels
    /// are given.
    pub async fn resume(&self, run: RunId, at: Timestamp) -> Result<Result<Vec<RunId>, NotFailed>> {
        rows::resume(self.db.pool(), run, at).await
    }

    /// Records that the failed run `run` was discarded.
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

    /// Makes the record of the issues that the runs an earlier release kept
    /// filed: `filed` gives, for each run, the issues its visit 1 made, in
    /// order. It writes them and marks the record made at once, or nothing,
    /// and writes nothing where the record is made already. Gives whether it
    /// made it.
    ///
    /// # Errors
    ///
    /// When the database cannot be written, such as where a run already
    /// has outputs at its visit 1, having written nothing.
    pub async fn make_filed(&self, filed: &BTreeMap<EarlierRun, Vec<Number>>) -> Result<bool> {
        rows::make_filed(self.db.pool(), filed).await
    }
}

/// A run that an earlier release kept, with the stage visit 1 that holds
/// what it made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EarlierRun(RunId);

impl EarlierRun {
    /// `run`, where an earlier release kept it and it has a stage visit 1.
    pub fn of(run: &Recorded) -> Option<EarlierRun> {
        (run.started_by.is_none() && !run.stages.is_empty()).then_some(EarlierRun(run.id))
    }

    pub fn id(self) -> RunId {
        self.0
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
    /// `None` for a run that an earlier release kept.
    pub started_by: Option<StartedBy>,
    pub item: Option<Number>,
    /// How its item stood when it started: `None` for a run without an
    /// item, and for one that an earlier release kept, whose item reads as
    /// closed at an unknown time where its close or merge started the run,
    /// and as open otherwise.
    pub at_start: Option<AtStart>,
    pub pull: Option<Number>,
    pub branch: Option<String>,
    pub files: Option<FilesId>,
    pub state: State,
    /// The stages it came to, in order.
    pub stages: Vec<StageVisit>,
    /// In the order it started them.
    pub sessions: Vec<SessionEntry>,
}

impl Recorded {
    /// A run with no item, no stage and no session, that started at
    /// `started_at` and stands as `state`.
    pub fn new(id: RunId, started_at: Timestamp, state: State) -> Recorded {
        Recorded {
            id,
            started_at,
            started_by: None,
            item: None,
            at_start: None,
            pull: None,
            branch: None,
            files: None,
            state,
            stages: vec![],
            sessions: vec![],
        }
    }

    /// Its item, with how it stood when the run started.
    pub fn started_item(&self) -> Option<StartedItem> {
        self.item.map(|number| StartedItem {
            number,
            at_start: self
                .at_start
                .unwrap_or_else(|| AtStart::earlier(self.started_by.as_ref())),
        })
    }

    /// How `number`, which it holds, stands now, as `now`, against its
    /// start.
    pub fn closing(&self, number: Number, now: Openness) -> Closing {
        closing(self.started_item(), number, now)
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
        self.item == Some(item) || self.pull == Some(item)
    }

    /// The stage it is at, or for a run that ended, the last it was at.
    pub fn stage(&self) -> Option<&str> {
        self.stages.last().map(|visit| visit.stage.as_str())
    }

    /// Whether its record keeps what it goes on from: what started it and
    /// its files.
    pub fn goes_on_from(&self) -> bool {
        self.started_by.is_some() && self.files.is_some()
    }

    /// Whether a person can resume it, among `all` the runs: it failed, was
    /// not discarded, keeps what it goes on from, and no run in flight holds
    /// what it held.
    pub fn resumable(&self, all: &[Recorded]) -> bool {
        let held: Vec<Number> = [self.item, self.pull].into_iter().flatten().collect();
        matches!(
            self.state,
            State::Failed {
                discarded: false,
                ..
            }
        ) && self.goes_on_from()
            && !all
                .iter()
                .any(|other| other.outcome().in_flight() && held.iter().any(|&n| other.on(n)))
    }

    /// Whether it went through `stage`.
    pub fn went_through(&self, stage: &str) -> bool {
        self.stages.iter().any(|visit| visit.stage == stage)
    }

    /// The time from its start to its end, or for a run in flight, as of
    /// `now`; `None` for a run that ended at no known time.
    pub fn duration(&self, now: Timestamp) -> Option<TimeDelta> {
        match (self.outcome().in_flight(), self.state.ended_at()) {
            (true, _) => Some(now - self.started_at),
            (false, Some(ended_at)) => Some(ended_at - self.started_at),
            (false, None) => None,
        }
    }

    /// What the run cost: the sum of its sessions' costs. A session with no
    /// cost kept counts as one with no figures.
    pub fn cost(&self) -> RunCost {
        cost_of(&self.sessions)
    }

    /// What each of its sessions ran with, `None` for one recorded before
    /// Linewright kept it.
    pub fn ran(&self) -> Vec<Option<Ran>> {
        self.sessions
            .iter()
            .map(|session| session.ran().cloned())
            .collect()
    }

    /// As a list of runs shows it, as of `now`, with its sessions where
    /// `sessions`.
    pub fn listed(self, now: Timestamp, sessions: bool) -> Run {
        let duration_seconds = self.duration(now).map(|span| span.num_seconds());
        let stage = self.stage().map(str::to_owned);
        Run {
            id: self.id,
            outcome: self.state.outcome(),
            discarded: self.state.discarded(),
            reason: self.state.reason().map(str::to_owned),
            item: self.item,
            pull: self.pull,
            stage,
            started_at: self.started_at,
            duration_seconds,
            stages: self.stages.into_iter().map(StageListed::from).collect(),
            sessions: sessions.then(|| {
                self.sessions
                    .into_iter()
                    .map(|session| SessionListed {
                        worker: session.worker,
                        ran: session.kept.map(|kept| kept.ran),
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
    /// The stage it is at, or that it was last at.
    pub stage: Option<String>,
    pub started_at: Timestamp,
    /// From its start to its end, waits included, or so far; `None` for a
    /// run that ended at no known time.
    pub duration_seconds: Option<i64>,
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
    /// `None` for a session of a run an earlier release kept.
    pub worker: Option<String>,
    /// `None` for a session recorded before Linewright kept it.
    #[serde(flatten)]
    pub ran: Option<Ran>,
}

/// A stage that a run came to, as a list of runs gives it: without what it
/// cost, which no list of runs shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StageListed {
    pub stage: String,
    pub round: NonZeroU32,
    pub wait: bool,
    pub outcome: Option<String>,
    pub outputs: Vec<Output>,
    pub started_at: Timestamp,
    pub ended_at: Option<Timestamp>,
}

impl From<StageVisit> for StageListed {
    fn from(visit: StageVisit) -> StageListed {
        StageListed {
            stage: visit.stage,
            round: visit.round,
            wait: visit.wait,
            outcome: visit.outcome,
            outputs: visit.outputs,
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
        for (i, session) in run.sessions.iter().flatten().enumerate() {
            let worker = session
                .worker
                .clone()
                .unwrap_or_else(|| format!("session {}", i + 1));
            let _ = writeln!(text, " {worker}: {}", describe_ran(session.ran.as_ref()));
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

/// The sum of the costs of `sessions`, as [`Recorded::cost`] gives it.
fn cost_of(sessions: &[SessionEntry]) -> RunCost {
    let unkept = SessionCost::default();
    RunCost::of(sessions.iter().map(|session| {
        session
            .kept
            .as_ref()
            .and_then(|kept| kept.cost.as_ref())
            .unwrap_or(&unkept)
    }))
}

/// A session's model, as the harness reported it ran or else as set, and
/// its effort as set.
pub fn describe_ran(ran: Option<&Ran>) -> String {
    let Some(ran) = ran else {
        return "model and effort not recorded".into();
    };
    format!(
        "model {}, effort {}",
        ran.model_ran().unwrap_or(NOT_RECORDED),
        ran.effort.map_or(NOT_RECORDED, Effort::name)
    )
}

/// A model or effort a record kept before every session had one does not
/// hold.
const NOT_RECORDED: &str = "not recorded";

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
    let phrase = describe_where(run).text(", started ").time(run.started_at);
    match duration(run) {
        Some(duration) => phrase.text(", ran ").then(duration),
        None => phrase,
    }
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

/// How long a run ran, running on while it is in flight; `None` for a run
/// that ended at no known time.
pub fn duration(run: &Run) -> Option<Phrase> {
    let span = TimeDelta::seconds(run.duration_seconds?);
    let since = run.outcome.in_flight().then_some(run.started_at);
    Some(Phrase::default().span(span, since))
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
    use crate::testing::runs::{begun, labeled, ran};
    use crate::testing::{at, keep_record};

    async fn runs_in(work_dir: &Path) -> Runs {
        Runs::new(
            Database::open(work_dir)
                .await
                .unwrap_or_else(|e| panic!("opening the database: {e:#}")),
        )
    }

    fn round(n: u32) -> NonZeroU32 {
        NonZeroU32::new(n).unwrap()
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
        let design = runs
            .at(run, "design", round(1), at("2026-10-14T12:00:01Z"))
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
            runs.get(run).await.unwrap().unwrap().stages[0].cost,
            Some(figures()),
            "the cost recorded with the result stays"
        );
    }

    /// A worker's session, kept in `work_dir`'s record as `worker`'s.
    fn worker_session(work_dir: &Path, worker: &str) -> WorkerSession {
        WorkerSession {
            worker: worker.to_owned(),
            harness: format!("{worker}-session"),
            record: work_dir.join(format!("sessions/issue-42/{worker}")),
            counted: Duration::from_secs(60),
            ran: ran(Some("opus"), Some("claude-opus-5-5"), Some(Effort::High)),
            cost: None,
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
            let visit = runs.at(run, worker, round(1), time).await.unwrap();
            kept_as_it_goes_on(&runs, run, visit, &worker_session(work_dir.path(), worker)).await;
            time += TimeDelta::minutes(1);
            runs.stage_ended(run, visit, "done", &[], None, time)
                .await
                .unwrap();
        }
        assert_eq!(live().await, Live::InFlight { working: None });
        let rework = runs.at(run, "rework", round(1), time).await.unwrap();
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
        runs.come_to_wait(run, "checks", round(1), &wait_commit(), time)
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
        let visit = runs
            .at(run, "design", round(1), at("2026-10-14T12:00:01Z"))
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
        cost_so_far.cost = Some(SessionCost {
            time: Some(Duration::from_secs(90)),
            spend: Some(figures()),
        });
        let first = NumberedSession {
            number,
            session: cost_so_far,
        };
        runs.keep_session(run, &first, Next::StartsAnew)
            .await
            .unwrap();
        assert_eq!(runs.session(run, "designer").await.unwrap(), None);
        assert_eq!(
            runs.get(run).await.unwrap().unwrap().sessions[0]
                .kept
                .as_ref()
                .unwrap()
                .cost,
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

    /// A run on issue #42 that opened pull request #50, whose issue stood as
    /// `at_start` when it started.
    fn on_42_with_50(at_start: AtStart) -> Recorded {
        Recorded {
            item: Some(Number(42)),
            at_start: Some(at_start),
            pull: Some(Number(50)),
            ..Recorded::new(
                RunId(1),
                at("2026-10-14T12:00:00Z"),
                State::Working { session: None },
            )
        }
    }

    fn closed_at(time: &str) -> Openness {
        Openness::Closed { at: at(time) }
    }

    #[test_log::test]
    fn an_item_open_at_the_runs_start_is_open_while_it_is_and_closed_since_once_it_closes() {
        let run = on_42_with_50(AtStart::Open);

        assert_eq!(run.closing(Number(42), Openness::Open), Closing::Open);
        assert_eq!(
            run.closing(Number(42), closed_at("2026-10-14T13:00:00Z")),
            Closing::SinceStart
        );
    }

    #[test_log::test]
    fn an_item_closed_at_the_runs_start_is_closed_before_it_until_it_is_reopened_and_closed_again()
    {
        let run = on_42_with_50(AtStart::of(closed_at("2026-10-14T11:00:00Z")));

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
        let run = on_42_with_50(AtStart::of(closed_at("2026-10-14T11:00:00Z")));

        assert_eq!(run.closing(Number(50), Openness::Open), Closing::Open);
        assert_eq!(
            run.closing(Number(50), closed_at("2026-10-14T11:00:00Z")),
            Closing::SinceStart
        );
    }

    #[test_log::test]
    fn a_run_of_an_earlier_release_reads_as_closed_at_its_start_only_where_its_items_close_started_it()
     {
        let earlier = |event: serde_json::Value| Recorded {
            started_by: Some(StartedBy {
                event,
                entry: NonZeroU32::MIN,
            }),
            at_start: None,
            ..on_42_with_50(AtStart::Open)
        };
        let closed = AtStart::Closed { at: None };
        let cases = [
            (serde_json::json!({"event": "issue_closed"}), closed),
            (serde_json::json!({"event": "pull_request_closed"}), closed),
            (serde_json::json!({"event": "pull_request_merged"}), closed),
            (serde_json::json!({"event": "issue_labeled"}), AtStart::Open),
            (
                serde_json::json!({"event": "issue_commented"}),
                AtStart::Open,
            ),
        ];
        for (event, at_start) in cases {
            let run = earlier(event.clone());

            assert_eq!(
                run.started_item(),
                Some(StartedItem {
                    number: Number(42),
                    at_start
                }),
                "{event}"
            );
        }
        let closed_by_a_close = earlier(serde_json::json!({"event": "issue_closed"}));
        assert_eq!(
            closed_by_a_close.closing(Number(42), closed_at("2026-10-14T13:00:00Z")),
            Closing::BeforeStart,
            "any close"
        );
        let unknown = Recorded {
            started_by: None,
            at_start: None,
            ..on_42_with_50(AtStart::Open)
        };
        assert_eq!(
            unknown.started_item().map(|item| item.at_start),
            Some(AtStart::Open)
        );
        let without_an_item = Recorded {
            item: None,
            ..earlier(serde_json::json!({"event": "cron_fired"}))
        };
        assert_eq!(without_an_item.started_item(), None);
    }

    #[test_log::test(tokio::test)]
    async fn a_run_that_kept_nothing_of_its_item_at_its_start_reads_as_an_earlier_releases() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        keep_record(
            work_dir.path(),
            &serde_json::json!({
                "id": 1,
                "started_by": {
                    "event": {"event": "pull_request_merged", "actor": "alice"},
                    "entry": 1,
                },
                "item": 50,
                "started_at": "2026-10-14T12:00:00Z",
                "outcome": "working",
                "stages": [],
                "sessions": [],
            }),
        )
        .await;

        let in_flight = runs.in_flight().await.unwrap();

        assert_eq!(
            in_flight[0].item,
            Some(StartedItem {
                number: Number(50),
                at_start: AtStart::Closed { at: None },
            })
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
                started_by: labeled("ready-for-agent"),
                item: Some(StartedItem {
                    number: Number(42),
                    at_start: AtStart::Closed {
                        at: Some(at("2026-10-14T11:00:00Z")),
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
        let design = runs
            .at(run, "design", round(1), at("2026-10-14T12:00:01Z"))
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
        let checks = runs
            .come_to_wait(
                run,
                "checks",
                round(2),
                &wait_commit(),
                at("2026-10-14T12:20:00Z"),
            )
            .await
            .unwrap()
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
            ran: ran(Some("opus"), Some("claude-opus-5-5"), Some(Effort::High)),
            cost: Some(SessionCost {
                time: Some(Duration::from_secs(600)),
                spend: Some(figures()),
            }),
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
                recorded.at_start,
                recorded.pull,
                recorded.branch.as_deref(),
                recorded.files,
                recorded.state.clone(),
            ),
            (
                Some(labeled("ready-for-agent")),
                Some(Number(42)),
                Some(AtStart::Closed {
                    at: Some(at("2026-10-14T11:00:00Z")),
                }),
                Some(Number(50)),
                Some("linewright/42-gadgets"),
                Some(kept),
                State::Waiting,
            )
        );
        assert_eq!(
            recorded.stages,
            [
                StageVisit {
                    stage: "design".to_owned(),
                    round: NonZeroU32::MIN,
                    wait: false,
                    outcome: Some("cut".to_owned()),
                    outputs: vec![Output::Issue(43), Output::Issue(44)],
                    started_at: at("2026-10-14T12:00:01Z"),
                    ended_at: Some(at("2026-10-14T12:10:02Z")),
                    cost: Some(figures()),
                },
                StageVisit {
                    stage: "checks".to_owned(),
                    round: NonZeroU32::new(2).unwrap(),
                    wait: true,
                    outcome: None,
                    outputs: vec![],
                    started_at: at("2026-10-14T12:20:00Z"),
                    ended_at: None,
                    cost: None,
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
                started_by: Some(labeled("ready-for-agent")),
                item: Some(StartedItem {
                    number: Number(42),
                    at_start: AtStart::Closed {
                        at: Some(at("2026-10-14T11:00:00Z")),
                    },
                }),
                pull: Some(Number(50)),
                branch: Some("linewright/42-gadgets".to_owned()),
                files: Some(kept),
                operator_env: crate::testing::runs::operator_env(&["CARGO_*"], "old"),
                at: Some((
                    checks,
                    KeptPosition {
                        stage: "checks".to_owned(),
                        round: round(2),
                        standing: KeptStanding::Waiting(Some(wait_commit())),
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
        runs.come_to_wait(
            run,
            "checks",
            round(1),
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
                discarded: false,
            }
        );
        assert_eq!(
            failed.stages[0].ended_at,
            Some(at("2026-10-14T18:01:00Z")),
            "a run that ends ends its stage"
        );
        assert_eq!(
            runs.discard(RunId(99)).await.unwrap(),
            Err(NotFailed::NoSuchRun)
        );

        assert_eq!(
            runs.resume(run, at("2026-10-14T19:00:00Z")).await.unwrap(),
            Ok(vec![])
        );
        let resumed = runs.get(run).await.unwrap().unwrap();
        assert_eq!(resumed.state, State::Waiting);
        assert_eq!(
            runs.resume(run, at("2026-10-14T19:00:00Z")).await.unwrap(),
            Err(NotFailed::NotFailed)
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
                discarded: true,
            }
        );
        assert_eq!(
            reopened
                .resume(run, at("2026-10-15T13:00:00Z"))
                .await
                .unwrap(),
            Err(NotFailed::Discarded)
        );
        assert_eq!(
            reopened.discard(run).await.unwrap(),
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
            let came = runs
                .come_to_wait(
                    run,
                    "checks",
                    NonZeroU32::MIN,
                    &wait_commit(),
                    at("2026-10-14T12:01:00Z"),
                )
                .await
                .unwrap();
            assert_eq!(came.cancelled, [], "no other run waits on its pull request");
        }
        let later = begun(&runs, Some(8), "2026-10-14T12:30:00Z").await;
        runs.hold_pull(later, Number(8)).await.unwrap();

        let came = runs
            .come_to_wait(
                later,
                "ready",
                NonZeroU32::MIN,
                &wait_commit(),
                at("2026-10-14T13:00:00Z"),
            )
            .await
            .unwrap();

        assert_eq!(came.cancelled, [earlier]);
        assert_eq!(came.visit, Visit::new(1).unwrap());
        let state = async |run| runs.get(run).await.unwrap().unwrap().state;
        assert_eq!(state(later).await, State::Waiting);
        assert_eq!(
            state(earlier).await,
            State::Cancelled {
                at: Some(at("2026-10-14T13:00:00Z"))
            }
        );
        assert_eq!(state(elsewhere).await, State::Waiting);
    }

    #[test_log::test(tokio::test)]
    async fn a_failed_run_resumed_at_a_wait_cancels_the_run_that_waited_on_its_pull_request() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let failed = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        runs.hold_pull(failed, Number(8)).await.unwrap();
        runs.come_to_wait(
            failed,
            "checks",
            NonZeroU32::MIN,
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
        runs.come_to_wait(
            waiting,
            "ready",
            NonZeroU32::MIN,
            &wait_commit(),
            at("2026-10-14T19:01:00Z"),
        )
        .await
        .unwrap();
        let state = async |run| runs.get(run).await.unwrap().unwrap().state;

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
                at: Some(at("2026-10-14T20:00:00Z"))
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
        runs.come_to_wait(
            waiting[0],
            "checks",
            NonZeroU32::MIN,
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
            runs.at(cancelled, "design", round(1), at("2026-10-14T12:07:00Z"))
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
                        at: Some(at("2026-10-14T12:06:00Z"))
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
                runs.at(run, stage, round(1), at(start)).await.unwrap();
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
    use crate::testing::runs::{begun, labeled};
    use crate::testing::{at, keep_record};

    #[test_log::test(tokio::test)]
    async fn a_run_kept_through_the_back_door_reads_as_one_the_record_kept() {
        let front = tempfile::tempdir().unwrap();
        let back = tempfile::tempdir().unwrap();
        let runs = Runs::new(Database::open(front.path()).await.unwrap());
        let run = begun(&runs, Some(7), "2026-10-14T12:00:00Z").await;
        let visit = runs
            .at(run, "design", NonZeroU32::MIN, at("2026-10-14T12:00:01Z"))
            .await
            .unwrap();
        runs.stage_ended(
            run,
            visit,
            "cut",
            &[Output::Issue(8)],
            None,
            at("2026-10-14T12:10:00Z"),
        )
        .await
        .unwrap();
        runs.at(run, "design", NonZeroU32::MIN, at("2026-10-14T12:10:01Z"))
            .await
            .unwrap();
        runs.fail(run, &"it timed out after 30m", at("2026-10-14T12:40:00Z"))
            .await
            .unwrap();
        let back_runs = Runs::new(Database::open(back.path()).await.unwrap());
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

        let mut through_the_front = runs.get(run).await.unwrap().unwrap();
        let through_the_back = back_runs.get(run).await.unwrap().unwrap();

        through_the_front.files = None;
        assert_eq!(through_the_back, through_the_front);
    }
}
