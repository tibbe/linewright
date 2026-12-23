//! Benchmark runs, kept in the database and in `benchmark-runs/` under the work
//! directory.

use std::collections::BTreeMap;
use std::fmt;
use std::num::{NonZeroU32, NonZeroUsize};
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde::Serialize;

use crate::benchmarks::{Benchmark, BenchmarkId, TaskId};
use crate::cost::Usd;
use crate::domain::Timestamp;
use crate::name::Name;
use crate::results::Verdict;
use crate::runs::{Ending, OutcomeName, Unended};
use crate::trial::{self, SessionSpent, StageSpent};

/// A benchmark run's ID: a positive number, given at its launch.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, schemars::JsonSchema,
)]
pub struct BenchmarkRunId(pub i64);

impl std::str::FromStr for BenchmarkRunId {
    type Err = String;

    fn from_str(id: &str) -> Result<BenchmarkRunId, String> {
        id.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| id.parse::<i64>().ok())
            .flatten()
            .and_then(BenchmarkRunId::positive)
            .ok_or_else(|| format!("{id:?} is not a benchmark run's ID: it is a positive number"))
    }
}

impl fmt::Display for BenchmarkRunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A positive number, as it serializes.
impl<'de> serde::Deserialize<'de> for BenchmarkRunId {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BenchmarkRunId, D::Error> {
        let id = i64::deserialize(deserializer)?;
        BenchmarkRunId::positive(id)
            .ok_or_else(|| serde::de::Error::custom(format!("{id} is not a benchmark run's ID")))
    }
}

impl BenchmarkRunId {
    fn positive(id: i64) -> Option<BenchmarkRunId> {
        (id > 0).then_some(BenchmarkRunId(id))
    }

    pub fn from_row(id: i64) -> Result<BenchmarkRunId> {
        BenchmarkRunId::positive(id).with_context(|| format!("{id} is not a benchmark run's ID"))
    }
}

/// The name of the configuration that holds nothing, first in every
/// benchmark run.
pub fn as_is_name() -> Name {
    Name::parse("as-is").expect("as-is is a name")
}

/// A configuration's ID: its place in its benchmark run, from 1 for `as-is`.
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
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(transparent)]
pub struct ConfigurationId(NonZeroUsize);

impl ConfigurationId {
    /// The ID of `as-is`, first in every benchmark run.
    pub const AS_IS: ConfigurationId = ConfigurationId(NonZeroUsize::MIN);

    /// The ID of the configuration at `place` in its benchmark run's, from 0.
    pub fn of_place(place: usize) -> ConfigurationId {
        ConfigurationId(NonZeroUsize::MIN.saturating_add(place))
    }

    /// Its place in its benchmark run's configurations, from 0.
    pub fn place(self) -> usize {
        self.0.get() - 1
    }
}

impl std::str::FromStr for ConfigurationId {
    type Err = String;

    fn from_str(id: &str) -> Result<ConfigurationId, String> {
        let place: usize = super::positive(id, "a configuration's")?;
        NonZeroUsize::new(place)
            .map(ConfigurationId)
            .ok_or_else(|| format!("{id:?} is not a configuration's ID"))
    }
}

impl fmt::Display for ConfigurationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A task of a benchmark run: its ID, and its name as it is now, or as it
/// was when it was removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct RunTask {
    pub id: TaskId,
    pub name: Name,
}

/// A trial's name outside the rows of its task and its configuration:
/// "trial N of TASK under CONFIGURATION", by its repetition and the names of
/// its task and its configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrialName {
    repetition: NonZeroU32,
    task: Name,
    configuration: Name,
}

impl TrialName {
    pub fn new(repetition: NonZeroU32, task: &Name, configuration: &Name) -> TrialName {
        TrialName {
            repetition,
            task: task.clone(),
            configuration: configuration.clone(),
        }
    }

    /// The name for the start of a sentence or a heading.
    pub fn capitalized(&self) -> String {
        self.with("Trial")
    }

    /// The name, beginning with `trial`, the word for a trial.
    fn with(&self, trial: &str) -> String {
        format!(
            "{trial} {} of {} under {}",
            self.repetition, self.task, self.configuration
        )
    }
}

impl fmt::Display for TrialName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.with("trial"))
    }
}

/// How many times a benchmark run runs each task under each configuration.
pub type Repetitions = NonZeroU32;

/// A benchmark run's state as it is kept: whether `serve` runs it or waits to
/// is not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BenchmarkRunState {
    Open,
    Ended { at: Timestamp },
    Cancelled { at: Timestamp },
}

impl BenchmarkRunState {
    pub fn name(self) -> &'static str {
        match self {
            BenchmarkRunState::Open => "open",
            BenchmarkRunState::Ended { .. } => "ended",
            BenchmarkRunState::Cancelled { .. } => "cancelled",
        }
    }

    /// When it ended or was cancelled, if it has.
    pub fn ended_at(self) -> Option<Timestamp> {
        match self {
            BenchmarkRunState::Open => None,
            BenchmarkRunState::Ended { at } | BenchmarkRunState::Cancelled { at } => Some(at),
        }
    }

    /// The state a row keeps as `name` and `ended_at`.
    pub fn parse(name: &str, ended_at: Option<&str>) -> Result<BenchmarkRunState> {
        let at = ended_at
            .map(|at| {
                chrono::DateTime::parse_from_rfc3339(at)
                    .map(|dt| dt.to_utc())
                    .with_context(|| format!("{at:?} is not a time"))
            })
            .transpose()?;
        match (name, at) {
            ("open", None) => Ok(BenchmarkRunState::Open),
            ("open", Some(_)) => anyhow::bail!("an open benchmark run has an end"),
            ("ended", Some(at)) => Ok(BenchmarkRunState::Ended { at }),
            ("cancelled", Some(at)) => Ok(BenchmarkRunState::Cancelled { at }),
            ("ended" | "cancelled", None) => {
                anyhow::bail!("a benchmark run that is {name} has no end")
            }
            (name, _) => anyhow::bail!("{name:?} is not a benchmark run's state"),
        }
    }
}

/// A trial of a benchmark run: of one task under one configuration in one
/// repetition, then its scorer. Its order is the order the trials
/// start in: by repetition, then task, then configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrialKey {
    pub repetition: NonZeroU32,
    /// The task's place in the benchmark run's tasks.
    pub task: usize,
    /// The configuration's place in the benchmark run's configurations.
    pub configuration: usize,
}

/// A trial of a given benchmark run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TrialRef {
    pub benchmark_run: BenchmarkRunId,
    pub key: TrialKey,
}

/// Where a trial stands.
#[derive(Clone, Debug, PartialEq)]
pub enum TrialState {
    Pending,
    Running,
    /// Its run ended, to be scored, and awaits its scorer.
    Ran {
        run: TrialFigures,
    },
    Scoring {
        run: TrialFigures,
    },
    Ended(TrialEnd),
}

impl TrialState {
    /// The figures of its run, once its run has ended.
    pub fn run(&self) -> Option<&TrialFigures> {
        match self {
            TrialState::Pending | TrialState::Running => None,
            TrialState::Ended(TrialEnd::Cancelled(cancelled)) => cancelled.run(),
            TrialState::Ran { run }
            | TrialState::Scoring { run }
            | TrialState::Ended(TrialEnd::Scored { run, .. }) => Some(run),
            TrialState::Ended(TrialEnd::Unscored(no_score)) => no_score.run(),
        }
    }

    /// Its time, once it has one: its run's, or the time to a build that
    /// failed.
    pub fn time(&self) -> Option<Duration> {
        if let TrialState::Ended(TrialEnd::Unscored(
            NoScore::BuildFailed { time } | NoScore::Refused { time, .. },
        )) = self
        {
            Some(*time)
        } else {
            self.run().map(|run| run.time)
        }
    }

    /// Its score, if its scorer made one.
    pub fn score(&self) -> Option<&ScoreFigures> {
        match self {
            TrialState::Ended(TrialEnd::Scored { score, .. }) => Some(score),
            TrialState::Pending
            | TrialState::Running
            | TrialState::Ran { .. }
            | TrialState::Scoring { .. }
            | TrialState::Ended(TrialEnd::Unscored(_) | TrialEnd::Cancelled(_)) => None,
        }
    }

    /// Whether it ended without its run ever starting, though its output
    /// may have begun: its build failed, or the cancel came first.
    pub fn run_never_started(&self) -> bool {
        matches!(
            self,
            TrialState::Ended(
                TrialEnd::Unscored(NoScore::BuildFailed { .. } | NoScore::Refused { .. })
                    | TrialEnd::Cancelled(Cancelled::BeforeRun)
            )
        )
    }

    /// Whether its scorer has started, and was not stopped by a cancel.
    pub fn scorer_began(&self) -> bool {
        matches!(
            self,
            TrialState::Scoring { .. }
                | TrialState::Ended(
                    TrialEnd::Scored { .. } | TrialEnd::Unscored(NoScore::Scorer { .. })
                )
        )
    }
}

/// How a trial ended.
#[derive(Clone, Debug, PartialEq)]
pub enum TrialEnd {
    Scored {
        run: TrialFigures,
        score: ScoreFigures,
    },
    /// It has no score for a reason.
    Unscored(NoScore),
    /// Its benchmark run's cancel ended it.
    Cancelled(Cancelled),
}

/// A trial its benchmark run's cancel ended: no score and no reason.
#[derive(Clone, Debug, PartialEq)]
pub enum Cancelled {
    /// Before its run started.
    BeforeRun,
    /// The cancel stopped its run, with what that run spent until it
    /// stopped. Its outcome is never done or waiting.
    RunStopped(TrialFigures),
    /// Its run ended, to be scored, and the cancel came before its scorer
    /// made a score.
    AfterRun(TrialFigures),
}

impl Cancelled {
    /// A cancelled trial whose run ended with `run`: after its run when
    /// that run is to be scored, and stopped by the cancel otherwise.
    pub fn of_run(run: TrialFigures) -> Cancelled {
        if run.scoreable() {
            Cancelled::AfterRun(run)
        } else {
            Cancelled::RunStopped(run)
        }
    }

    /// The figures of its run, if it has them.
    pub fn run(&self) -> Option<&TrialFigures> {
        match self {
            Cancelled::BeforeRun => None,
            Cancelled::RunStopped(run) | Cancelled::AfterRun(run) => Some(run),
        }
    }
}

/// What the results need of a trial.
#[derive(Clone, Debug, PartialEq)]
pub struct TrialFigures {
    pub outcome: OutcomeName,
    /// `None` when its run has no cost.
    pub money: Option<Usd>,
    pub time: Duration,
    /// What each stage of the target that its run went through cost, in
    /// its pipeline file's order.
    pub stages: Vec<StageSpent>,
    /// Each session of its run, in the order the run started them.
    pub sessions: Vec<SessionSpent>,
}

impl TrialFigures {
    /// Whether the scorer scores its run: done.
    pub fn scoreable(&self) -> bool {
        self.outcome == OutcomeName::Ended(Ending::Done)
    }
}

/// What the results need of a score.
#[derive(Clone, Debug, PartialEq)]
pub struct ScoreFigures {
    pub correctness: Verdict,
    pub leak: bool,
    /// The scorer's session.
    pub scorer: SessionSpent,
}

/// Why a trial that ended has no score, with the figures it has.
#[derive(Clone, Debug, PartialEq)]
pub enum NoScore {
    /// The build of its environment failed, so it has no run, and no cost:
    /// the time it took until then.
    BuildFailed { time: Duration },
    /// Linewright refused its task, for `why`, so it has no run, and no
    /// cost: the time it took until then.
    Refused { why: String, time: Duration },
    /// Its run failed or was cancelled.
    Outcome(TrialFigures),
    /// Its scorer made no score.
    Scorer {
        run: TrialFigures,
        why: String,
        /// `None` when the scorer opened no session.
        scorer: Option<SessionSpent>,
    },
}

impl NoScore {
    /// The figures of its run, if it began.
    pub fn run(&self) -> Option<&TrialFigures> {
        match self {
            NoScore::BuildFailed { .. } | NoScore::Refused { .. } => None,
            NoScore::Outcome(run) | NoScore::Scorer { run, .. } => Some(run),
        }
    }

    /// The reason the trial shows.
    pub fn reason(&self) -> String {
        format!("No score. {}", self.why())
    }

    /// Why it has no score, as [`NoScore::reason`] gives it after "No
    /// score.".
    pub fn why(&self) -> String {
        match self {
            NoScore::BuildFailed { .. } => "The build of its environment failed.".into(),
            NoScore::Refused { why, .. } => format!("Linewright cannot run the task: {why}"),
            NoScore::Outcome(run) => format!("The run's outcome: {}", run.outcome.word()),
            NoScore::Scorer { why, .. } => why.clone(),
        }
    }
}

/// A benchmark run, as it was launched and as far as it has gone.
#[derive(Clone, Debug, PartialEq)]
pub struct BenchmarkRunRecord {
    pub id: BenchmarkRunId,
    pub benchmark: Benchmark,
    pub launched_at: Timestamp,
    pub repetitions: Repetitions,
    pub state: BenchmarkRunState,
    /// The benchmark's tasks at the launch, in its order.
    pub tasks: Vec<RunTask>,
    /// In the order of their IDs, `as-is` first.
    pub configurations: Vec<Name>,
    /// Every trial, in start order, each of a task and a configuration of
    /// the benchmark run's.
    pub trials: BTreeMap<TrialKey, TrialState>,
}

impl BenchmarkRunRecord {
    /// The time from its launch to its end, or to `now` while it is open.
    pub fn duration(&self, now: Timestamp) -> Duration {
        let end = self.state.ended_at().unwrap_or(now);
        (end - self.launched_at).to_std().unwrap_or_default()
    }

    /// What its trial `key` is of; `None` when it lacks the trial's
    /// configuration or task.
    pub fn trial_of(&self, key: &TrialKey) -> Option<TrialOf<'_>> {
        Some(TrialOf {
            configuration_name: self.configurations.get(key.configuration)?,
            configuration: ConfigurationId::of_place(key.configuration),
            task: self.tasks.get(key.task)?,
        })
    }
}

/// What a trial of a benchmark run is of: a configuration and a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrialOf<'a> {
    pub configuration: ConfigurationId,
    pub configuration_name: &'a Name,
    pub task: &'a RunTask,
}

/// The directory, under the work directory, that holds the benchmark runs.
pub const BENCHMARK_RUNS: &str = "benchmark-runs";

/// Why a benchmark run was not launched.
#[derive(Debug, thiserror::Error)]
pub enum LaunchRefusal {
    /// A launch before `serve`'s first poll, which reads the repository's
    /// files.
    #[error("Linewright can't launch a benchmark run before its first poll.")]
    NotPolled,
    #[error("there is no benchmark {0}")]
    NoSuchBenchmark(BenchmarkId),
    #[error("the benchmark {0} has no tasks")]
    NoTasks(Name),
    #[error("two configurations are named {0}")]
    DuplicateConfiguration(Name),
    /// The configuration `name` has these errors, each as "FILE has an
    /// error: ERROR".
    #[error("the configuration {name} cannot be used: {}", errors.join("; "))]
    Configuration { name: Name, errors: Vec<String> },
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// A benchmark run just launched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Launched {
    pub id: BenchmarkRunId,
    /// How many trials it makes.
    pub trials: usize,
}

/// Why a benchmark run was not cancelled.
#[derive(Debug, thiserror::Error)]
pub enum CancelRefusal {
    #[error("there is no benchmark run {0}")]
    NoSuchBenchmarkRun(BenchmarkRunId),
    #[error("benchmark run {id} is {}", state.name())]
    NotOpen {
        id: BenchmarkRunId,
        state: BenchmarkRunState,
    },
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// Why a configuration of a benchmark run was not renamed.
#[derive(Debug, thiserror::Error)]
pub enum RenameConfigurationError {
    #[error("there is no benchmark run {0}")]
    NoSuchBenchmarkRun(BenchmarkRunId),
    #[error("benchmark run {id} has no configuration {configuration}")]
    NoSuchConfiguration {
        id: BenchmarkRunId,
        configuration: ConfigurationId,
    },
    #[error("the configuration {}, as-is, keeps its name", ConfigurationId::AS_IS)]
    AsIs,
    #[error("another configuration is named {0}")]
    Taken(Name),
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// A change of a trial's state.
#[derive(Clone, Debug, PartialEq)]
pub enum TrialChange {
    /// Pending, its run starts.
    RunStarts,
    /// Running, the build of its environment fails: ended without a score,
    /// with the time it took.
    BuildFails { time: Duration },
    /// Running, Linewright refuses its task for `why`: ended without a
    /// score, with the time it took.
    TaskRefused { why: String, time: Duration },
    /// Running, its run ends: ran when its run can be scored, and else
    /// ended without a score.
    RunEnds(TrialFigures),
    /// Ran, its scorer starts.
    ScorerStarts,
    /// Scoring, its scorer makes a score.
    Scored(ScoreFigures),
    /// Scoring, its scorer makes none.
    ScorerMakesNone {
        why: String,
        /// `None` when the scorer opened no session.
        scorer: Option<SessionSpent>,
    },
    /// Not ended, its benchmark run is cancelled. Of a running trial, with
    /// the figures of the run the cancel stopped: without them, its run
    /// stopped with no money and no time.
    Cancelled { stopped: Option<TrialFigures> },
    /// Running, its benchmark run is cancelled and the build of its
    /// environment failed, so its run never started.
    CancelledBeforeRun,
}

impl TrialChange {
    /// What a step that ended once its benchmark run was cancelled records,
    /// given the change it made, if any: cancelled, with the run the cancel
    /// stopped when it has one.
    pub fn on_cancel(change: Option<TrialChange>) -> TrialChange {
        match change {
            Some(TrialChange::RunEnds(run)) => TrialChange::Cancelled { stopped: Some(run) },
            Some(TrialChange::BuildFails { .. } | TrialChange::TaskRefused { .. }) => {
                TrialChange::CancelledBeforeRun
            }
            Some(
                TrialChange::RunStarts
                | TrialChange::ScorerStarts
                | TrialChange::Scored(_)
                | TrialChange::ScorerMakesNone { .. }
                | TrialChange::Cancelled { .. }
                | TrialChange::CancelledBeforeRun,
            )
            | None => TrialChange::Cancelled { stopped: None },
        }
    }
}

impl TrialState {
    /// The state `change` leads to from this one.
    ///
    /// # Errors
    ///
    /// When this state does not take `change`.
    pub fn changed(self, change: TrialChange) -> Result<TrialState> {
        Ok(match (self, change) {
            (TrialState::Pending, TrialChange::RunStarts) => TrialState::Running,
            (TrialState::Running, TrialChange::RunEnds(run)) if run.scoreable() => {
                TrialState::Ran { run }
            }
            (TrialState::Running, TrialChange::RunEnds(run)) => {
                TrialState::Ended(TrialEnd::Unscored(NoScore::Outcome(run)))
            }
            (TrialState::Running, TrialChange::BuildFails { time }) => {
                TrialState::Ended(TrialEnd::Unscored(NoScore::BuildFailed { time }))
            }
            (TrialState::Running, TrialChange::TaskRefused { why, time }) => {
                TrialState::Ended(TrialEnd::Unscored(NoScore::Refused { why, time }))
            }
            (TrialState::Ran { run }, TrialChange::ScorerStarts) => TrialState::Scoring { run },
            (TrialState::Scoring { run }, TrialChange::Scored(score)) => {
                TrialState::Ended(TrialEnd::Scored { run, score })
            }
            (TrialState::Scoring { run }, TrialChange::ScorerMakesNone { why, scorer }) => {
                TrialState::Ended(TrialEnd::Unscored(NoScore::Scorer { run, why, scorer }))
            }
            (TrialState::Pending, TrialChange::Cancelled { stopped: None })
            | (TrialState::Running, TrialChange::CancelledBeforeRun) => {
                TrialState::Ended(TrialEnd::Cancelled(Cancelled::BeforeRun))
            }
            (TrialState::Running, TrialChange::Cancelled { stopped }) => {
                TrialState::Ended(TrialEnd::Cancelled(Cancelled::of_run(
                    stopped.unwrap_or_else(|| interrupted_run(None)),
                )))
            }
            (
                TrialState::Ran { run } | TrialState::Scoring { run },
                TrialChange::Cancelled { stopped: None },
            ) => TrialState::Ended(TrialEnd::Cancelled(Cancelled::AfterRun(run))),
            (state, change) => {
                anyhow::bail!("a trial {} cannot change by {change:?}", state.name())
            }
        })
    }

    fn name(&self) -> &'static str {
        match self {
            TrialState::Pending => "pending",
            TrialState::Running => "running",
            TrialState::Ran { .. } => "ran",
            TrialState::Scoring { .. } => "scoring",
            TrialState::Ended(_) => "ended",
        }
    }
}

/// The figures of a run a stop interrupted, which spent `spent`; with no
/// money and no time when what it spent is not known.
pub fn interrupted_run(spent: Option<trial::Spent>) -> TrialFigures {
    let (money, time, stages, sessions) = spent
        .map_or((None, Duration::ZERO, vec![], vec![]), |spent| {
            (spent.money, spent.time, spent.stages, spent.sessions)
        });
    TrialFigures {
        outcome: OutcomeName::Unended(Unended::Interrupted),
        money,
        time,
        stages,
        sessions,
    }
}
