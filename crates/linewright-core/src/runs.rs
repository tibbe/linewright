//! Linewright's record of its runs: each run by its number, what started
//! it, the stages it went through, the journal of its writes, each worker's
//! session, the files it started from and how it ended; and beside the runs,
//! the events that wait and each schedule's last time.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::TimeDelta;
use serde::{Deserialize, Serialize};

use crate::cost::{Figures, RunCost, SessionCost, SessionSpend};
use crate::domain::{Number, Openness, Repo, Timestamp};
use crate::engine::{self, ScheduleKey};
use crate::git::CommitId;
use crate::harness::Reported;
use crate::layer::Layer;
use crate::phrase::{Phrase, Status};
use crate::pipeline::{EntryKey, StageName};
use crate::session::SessionOrigin;
use crate::session_env::OperatorEnv;
use crate::status::Paint;
use crate::transcript::Live;
use crate::work_settings::{Effort, SessionSettings, Setting, TimeoutSetting};

/// The directory holding session files in the work directory.
pub const SESSIONS: &str = "sessions";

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
    pub fn row(self) -> Result<i64> {
        i64::try_from(self.0).with_context(|| format!("the run {self} is beyond the database"))
    }

    pub fn of_row(id: i64) -> Result<RunId> {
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
pub fn schedule_row(schedule: &ScheduleKey) -> String {
    format!("{} {}", schedule.entry, schedule.schedule)
}

/// The schedule whose row of the record is `row`.
pub fn schedule_of_row(row: &str) -> Result<ScheduleKey> {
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

/// How a run ended, or that it is in flight, working.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Done,
    Failed,
    Cancelled,
    Working,
}

impl Outcome {
    pub const ALL: [Outcome; 4] = [
        Outcome::Done,
        Outcome::Failed,
        Outcome::Cancelled,
        Outcome::Working,
    ];

    /// Its name, as in JSON.
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Done => "done",
            Outcome::Failed => "failed",
            Outcome::Cancelled => "cancelled",
            Outcome::Working => "working",
        }
    }

    /// The status it shows as.
    pub fn status(self) -> Status {
        match self {
            Outcome::Done => Status::Done,
            Outcome::Failed => Status::Failed,
            Outcome::Cancelled => Status::Cancelled,
            Outcome::Working => Status::InFlight,
        }
    }

    /// Whether the run has not ended.
    pub fn in_flight(self) -> bool {
        self == Outcome::Working
    }

    pub fn parse(name: &str) -> Result<Outcome> {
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

/// Where a run stands: in flight, working, or how it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Working {
        /// The session its stage works in, from 1 among its sessions;
        /// `None` before the session starts, or where the record does not
        /// say.
        session: Option<usize>,
    },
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
            State::Working { .. } => None,
            State::Done { at } | State::Cancelled { at } | State::Failed { at, .. } => Some(*at),
        }
    }

    /// Why the run failed.
    pub fn reason(&self) -> Option<&str> {
        match self {
            State::Failed { reason, .. } => Some(reason),
            State::Working { .. } | State::Done { .. } | State::Cancelled { .. } => None,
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
pub struct FilesId(pub i64);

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

/// Where a run in flight is: the stage, and the groups around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub stage: String,
    /// The groups around the stage, outermost first, each with the round
    /// that the run is in there.
    pub frames: engine::Frames,
}

/// A run that came to a stage: the visit of the stage, and those of the
/// groups that it entered on the way, outermost first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrived {
    pub visit: Visit,
    pub entered: Vec<Visit>,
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
pub struct Visit(pub NonZeroU32);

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

/// A stage that a run came to, as the record keeps it: an agent stage, or a
/// group with the visits of its own stages.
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

    /// What its turns cost, or for a group, the turns of every agent stage
    /// under it; `None` where that is not known.
    pub fn cost(&self) -> Option<Figures> {
        match &self.kind {
            VisitKind::Agent { cost, .. } => cost.clone(),
            VisitKind::Group { stages } => {
                stages.0.iter().try_fold(Figures::default(), |all, visit| {
                    Some(all.plus(&visit.cost()?))
                })
            }
        }
    }

    /// What the outputs of its result made, in order, or for a group, those
    /// of every agent stage under it.
    pub fn outputs(&self) -> Vec<Output> {
        match &self.kind {
            VisitKind::Agent { outputs, .. } => outputs.clone(),
            VisitKind::Group { stages } => stages.0.iter().flat_map(StageVisit::outputs).collect(),
        }
    }
}

/// The stages that a run came to, as a tree: the visits at the top, each
/// visit to a group holding those to its own stages. A visit's [`Visit`] is
/// its place in the tree's rows, from 1.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct StageVisits(#[schemars(with = "Vec<serde_json::Value>")] pub Vec<StageVisit>);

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

    /// The visits to agent stages, in order, without the groups'.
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
                VisitKind::Agent { .. } => break,
            }
        }
        chain
    }

    /// The last visit to an agent stage, with its [`Visit`].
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
pub struct SessionNumber(pub i64);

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
    /// Its stage and the stage's visit; `None` before its first.
    pub at: Option<(Visit, Position)>,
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
pub struct Beside {
    pub files: FilesId,
    pub result: Option<serde_json::Value>,
    pub clone: Option<String>,
    pub taken: Option<CommitId>,
    pub operator_env: OperatorEnv,
}

impl InFlight {
    /// How `number`, which it holds, stands now, as `now`, against its
    /// start.
    pub fn closing(&self, number: Number, now: Openness) -> Closing {
        closing(self.item, number, now)
    }

    /// `run`, with what the record keeps `beside` it, as it goes on from
    /// where it is.
    pub fn of(run: Recorded, beside: Beside) -> Result<InFlight> {
        let chain = run.stages.current();
        let at = match (chain.split_last(), run.stages.last_leaf()) {
            (Some((last, _)), Some((visit, _))) => Some((
                visit,
                Position {
                    stage: last.stage.clone(),
                    frames: frames_of(&chain)?,
                },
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
pub struct WaitingEventId(pub i64);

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
    /// The harness's program is not on `serve`'s `PATH`, so it ran no turn.
    NotInstalled(crate::harness::NotInstalled),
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
            UnexpectedEnd::NotInstalled(missing) => missing.fmt(f),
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
pub struct SessionReports {
    ran: Ran,
    spend: SessionSpend,
    time: Option<std::time::Duration>,
}

impl SessionReports {
    /// A session that runs with `ran`, before any report.
    pub fn new(ran: Ran) -> SessionReports {
        SessionReports {
            ran,
            spend: SessionSpend::new(),
            time: None,
        }
    }

    /// A session that goes on with `ran` from what it cost so far, `cost`.
    pub fn resumed(ran: Ran, cost: SessionCost) -> SessionReports {
        SessionReports {
            ran,
            spend: SessionSpend::resumed(cost.spend),
            time: cost.time,
        }
    }

    pub fn reported(&mut self, reported: Reported) {
        match reported {
            Reported::Model(model) => self.ran.reported_model = Some(model),
            Reported::TurnStarted => self.spend.turn_started(),
            Reported::TurnEnded(turn) => self.spend.turn_ended(turn),
        }
    }

    /// The session ended, its session timeout having counted `time`.
    pub fn ended(&mut self, time: std::time::Duration) {
        self.time = Some(time);
    }

    pub fn ran(&self) -> &Ran {
        &self.ran
    }

    pub fn cost(&self) -> SessionCost {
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
    /// From its start to its end, or so far.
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
    pub fn of(visit: &StageVisit) -> StageListed {
        StageListed {
            stage: visit.stage.clone(),
            round: visit.round,
            kind: match &visit.kind {
                VisitKind::Agent { .. } => ListedKind::Agent,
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

/// Formats `listing` for display, with ANSI colors when `colour` is true.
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

/// The runs in flight among `recorded` that are on `item`, newest first.
pub fn in_flight_on(recorded: &[Recorded], item: Number) -> Vec<&Recorded> {
    let mut runs: Vec<&Recorded> = recorded
        .iter()
        .filter(|run| run.on(item) && run.outcome().in_flight())
        .collect();
    newest_first(&mut runs);
    runs
}

/// A run's line: "ID: OUTCOME — WHERE, started TIME, ran DURATION", its
/// outcome red where it failed and bold where it works.
pub(crate) fn render_run(run: &Run, paint: Paint) -> String {
    let word = run.outcome.name();
    let outcome = match run.outcome {
        Outcome::Failed => paint.red(word),
        Outcome::Working => paint.bold(word),
        Outcome::Done | Outcome::Cancelled => word.into(),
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

pub fn entries(dir: &Path) -> Result<Vec<PathBuf>> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| Ok(entry?.path()))
            .collect::<std::io::Result<_>>()
            .with_context(|| format!("reading {}", dir.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e).with_context(|| format!("reading {}", dir.display())),
    }
}
