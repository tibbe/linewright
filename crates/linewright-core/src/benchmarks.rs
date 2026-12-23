//! Benchmarks, the tasks they hold and the benchmark runs on them, kept in the
//! database: every write to them, each in one transaction.

pub mod answers;
pub mod results;
pub mod runs;
mod trial_shown;

pub use answers::{
    BenchmarkOfRun, BenchmarkRunAnswer, BenchmarkRunSummary, ConfigurationAnswer, KeyedTrialAnswer,
    Shown, TrialAnswer, TrialFiguresAnswer, WaitingFor, WhyUnscored, dollars, duration,
    keyed_trials, mean, percent, render_benchmark_run, without,
};
pub use runs::{
    BENCHMARK_RUNS, BenchmarkRunId, BenchmarkRunRecord, BenchmarkRunState, CancelRefusal,
    Cancelled, ConfigurationId, LaunchRefusal, Launched, NoScore, RenameConfigurationError,
    Repetitions, RunTask, ScoreFigures, TrialChange, TrialEnd, TrialFigures, TrialKey, TrialName,
    TrialOf, TrialRef, TrialState, as_is_name,
};
pub use trial_shown::TrialShown;

use std::fmt;
use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use schemars::JsonSchema;
use serde::Serialize;

use crate::name::Name;
use crate::runs::RunId;
use crate::task::{Criteria, Target, TaskFacts, TaskRefusal};

/// An ID that Linewright gives: a positive number, the next of its counter.
macro_rules! given_id {
    ($(#[$doc:meta])* $id:ident, $whose:literal) => {
        $(#[$doc])*
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $id(pub i64);

        impl $id {
            /// `id`, if it is positive.
            fn positive(id: i64) -> Option<$id> {
                (id > 0).then_some($id(id))
            }

            /// The ID a row holds.
            pub fn from_row(id: i64) -> Result<$id> {
                $id::positive(id).with_context(|| format!("{id} is not {} ID", $whose))
            }

            /// The ID as a row holds it.
            pub fn row(self) -> i64 {
                self.0
            }
        }

        impl std::str::FromStr for $id {
            type Err = String;

            fn from_str(id: &str) -> Result<$id, String> {
                positive(id, $whose).map($id)
            }
        }

        impl fmt::Display for $id {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        /// A positive number, as it serializes.
        impl<'de> serde::Deserialize<'de> for $id {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<$id, D::Error> {
                let id = i64::deserialize(deserializer)?;
                $id::positive(id).ok_or_else(|| {
                    serde::de::Error::custom(format!("{id} is not {} ID", $whose))
                })
            }
        }
    };
}

/// `id`, an ID of `whose`, such as "a task's": a positive number in digits
/// alone.
fn positive<T: std::str::FromStr + Default + PartialOrd>(
    id: &str,
    whose: &str,
) -> Result<T, String> {
    id.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| id.parse::<T>().ok())
        .flatten()
        .filter(|id| *id > T::default())
        .ok_or_else(|| format!("{id:?} is not {whose} ID: it is a positive number"))
}

given_id!(
    /// A benchmark's ID.
    BenchmarkId,
    "a benchmark's"
);

given_id!(
    /// A task's ID, never given again, also once the task is removed.
    TaskId,
    "a task's"
);

/// A named set of tasks of one target.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize, JsonSchema)]
pub struct Benchmark {
    pub id: BenchmarkId,
    pub name: Name,
    pub target: Target,
}

/// The benchmark a capture puts its task into, resolved: one there is, or one
/// to make with the task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChosenBenchmark {
    Existing(Benchmark),
    New { name: Name, target: Target },
}

impl ChosenBenchmark {
    pub fn name(&self) -> &Name {
        match self {
            ChosenBenchmark::Existing(benchmark) => &benchmark.name,
            ChosenBenchmark::New { name, .. } => name,
        }
    }

    pub fn target(&self) -> &Target {
        match self {
            ChosenBenchmark::Existing(benchmark) => &benchmark.target,
            ChosenBenchmark::New { target, .. } => target,
        }
    }
}

/// A benchmark, with how many tasks it holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct BenchmarkListed {
    #[serde(flatten)]
    pub benchmark: Benchmark,
    pub tasks: usize,
}

/// A benchmark, with its tasks in its order and its benchmark runs, latest
/// first.
#[derive(Clone, Debug, PartialEq)]
pub struct BenchmarkShown {
    pub benchmark: Benchmark,
    pub tasks: Vec<TaskEntry>,
    pub benchmark_runs: Vec<BenchmarkRunRecord>,
}

/// A task of a benchmark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskEntry {
    pub id: TaskId,
    pub name: Name,
    /// The run it was captured from.
    pub run: RunId,
    /// Its criteria, or why they do not read, such as once a person
    /// emptied them.
    pub criteria: Result<Criteria, TaskRefusal>,
}

/// A task, with its benchmark and what its directory gives of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskShown {
    pub id: TaskId,
    pub name: Name,
    pub benchmark: Benchmark,
    /// The run it was captured from.
    pub run: RunId,
    /// Its target, item and start, or why they do not read.
    pub facts: Result<TaskFacts, TaskRefusal>,
    /// Its criteria, or why they do not read.
    pub criteria: Result<Criteria, TaskRefusal>,
}

/// A task that was removed: the benchmark it was removed from, and its name
/// then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovedTask {
    pub benchmark: BenchmarkId,
    pub name: Name,
}

/// A task just kept in its benchmark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptTask {
    pub id: TaskId,
    /// Its benchmark, made with it when it is new.
    pub benchmark: Benchmark,
    /// Its directory.
    pub dir: PathBuf,
}

/// The refusal of a benchmark named as one that exists. Its `Display` is the
/// whole message, for every surface to show as it is.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("A benchmark named {0} already exists.")]
pub struct BenchmarkTaken(pub Name);

/// Why a benchmark was not made.
#[derive(Debug, thiserror::Error)]
pub enum MakeError {
    #[error(transparent)]
    Taken(BenchmarkTaken),
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// Why a task was not removed.
#[derive(Debug, thiserror::Error)]
pub enum RemoveError {
    #[error("there is no benchmark {0}")]
    NoSuchBenchmark(BenchmarkId),
    #[error("the benchmark {benchmark} has no task {task}")]
    NoSuchTask {
        benchmark: BenchmarkId,
        task: TaskId,
    },
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// Why a benchmark was not renamed.
#[derive(Debug, thiserror::Error)]
pub enum RenameError {
    #[error("there is no benchmark {0}")]
    NoSuchBenchmark(BenchmarkId),
    #[error(transparent)]
    Taken(BenchmarkTaken),
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// A change to a task: its name, its criteria, or both, never neither.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskChange {
    Name(Name),
    Criteria(Criteria),
    Both(Name, Criteria),
}

impl TaskChange {
    /// The change of `name` and `criteria`, `None` when both are absent.
    pub fn of(name: Option<Name>, criteria: Option<Criteria>) -> Option<TaskChange> {
        match (name, criteria) {
            (Some(name), Some(criteria)) => Some(TaskChange::Both(name, criteria)),
            (Some(name), None) => Some(TaskChange::Name(name)),
            (None, Some(criteria)) => Some(TaskChange::Criteria(criteria)),
            (None, None) => None,
        }
    }

    pub fn name(&self) -> Option<&Name> {
        match self {
            TaskChange::Name(name) | TaskChange::Both(name, _) => Some(name),
            TaskChange::Criteria(_) => None,
        }
    }

    pub fn criteria(&self) -> Option<&Criteria> {
        match self {
            TaskChange::Criteria(criteria) | TaskChange::Both(_, criteria) => Some(criteria),
            TaskChange::Name(_) => None,
        }
    }
}

/// Why a task was not changed.
#[derive(Debug, thiserror::Error)]
pub enum EditTaskError {
    #[error("there is no benchmark {0}")]
    NoSuchBenchmark(BenchmarkId),
    #[error("the benchmark {benchmark} has no task {task}")]
    NoSuchTask {
        benchmark: BenchmarkId,
        task: TaskId,
    },
    #[error("a task named {task} already exists in {benchmark}")]
    Taken { task: Name, benchmark: Name },
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// The benchmarks of a work directory, kept in its database: every handle on
/// one database sees the same benchmarks.
#[derive(Clone, Debug, Serialize)]
pub struct BenchmarksAnswer {
    pub benchmarks: Vec<BenchmarkListed>,
}

/// The benchmarks as `benchmarks` prints them: a line for each.
pub fn render_benchmarks(answer: &BenchmarksAnswer) -> String {
    if answer.benchmarks.is_empty() {
        return "benchmarks: none\n".into();
    }
    let mut text = String::new();
    for listed in &answer.benchmarks {
        let tasks = match listed.tasks {
            0 => "no tasks".to_string(),
            1 => "1 task".to_string(),
            n => format!("{n} tasks"),
        };
        let _ = writeln!(
            text,
            "{} ({}): {}, {tasks}",
            listed.benchmark.id,
            listed.benchmark.name,
            listed.benchmark.target.in_text()
        );
    }
    text
}

/// What `benchmark show BENCHMARK` answers.
#[derive(Serialize)]
pub struct BenchmarkAnswer {
    #[serde(flatten)]
    pub benchmark: Benchmark,
    pub tasks: Vec<TaskAnswer>,
    pub benchmark_runs: Vec<BenchmarkRunSummary>,
}

/// A task as `benchmark show BENCHMARK` answers it: its criteria, or why they
/// do not read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct TaskAnswer {
    pub id: TaskId,
    pub name: Name,
    pub run: RunId,
    #[serde(flatten)]
    pub criteria: CriteriaAnswer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum CriteriaAnswer {
    Criteria(String),
    /// Why they do not read.
    Unreadable(String),
}

impl CriteriaAnswer {
    /// `criteria`, or why they do not read.
    pub fn of(criteria: &Result<Criteria, TaskRefusal>) -> CriteriaAnswer {
        match criteria {
            Ok(criteria) => CriteriaAnswer::Criteria(criteria.as_str().to_string()),
            Err(refused) => CriteriaAnswer::Unreadable(refused.why()),
        }
    }
}

impl From<&TaskEntry> for TaskAnswer {
    fn from(task: &TaskEntry) -> TaskAnswer {
        TaskAnswer {
            id: task.id,
            name: task.name.clone(),
            run: task.run,
            criteria: CriteriaAnswer::of(&task.criteria),
        }
    }
}

impl BenchmarkAnswer {
    /// `shown`, its benchmark runs in the states `states`, one for each in
    /// order.
    pub fn new(shown: &BenchmarkShown, states: Vec<Shown>) -> BenchmarkAnswer {
        BenchmarkAnswer {
            benchmark: shown.benchmark.clone(),
            tasks: shown.tasks.iter().map(TaskAnswer::from).collect(),
            benchmark_runs: shown
                .benchmark_runs
                .iter()
                .zip(states)
                .map(|(record, state)| BenchmarkRunSummary::new(record, state))
                .collect(),
        }
    }
}

/// A benchmark as `benchmark show BENCHMARK` prints it: its facts, then each
/// task with its run, and its criteria indented under it, then each benchmark
/// run, latest first.
pub fn render_benchmark(answer: &BenchmarkAnswer) -> String {
    let mut text = format!(
        "benchmark: {} ({})\ntarget: {}\n",
        answer.benchmark.id,
        answer.benchmark.name,
        answer.benchmark.target.in_text()
    );
    if answer.tasks.is_empty() {
        text.push_str("tasks: none\n");
    }
    for task in &answer.tasks {
        let _ = writeln!(
            text,
            "task {} ({}): captured from {}",
            task.id, task.name, task.run
        );
        match &task.criteria {
            CriteriaAnswer::Criteria(criteria) => {
                for line in criteria.lines() {
                    let indent = if line.is_empty() { "" } else { "  " };
                    let _ = writeln!(text, "{indent}{line}");
                }
            }
            CriteriaAnswer::Unreadable(why) => {
                let _ = writeln!(text, "  the criteria do not read: {why}");
            }
        }
    }
    if answer.benchmark_runs.is_empty() {
        text.push_str("benchmark runs: none\n");
    }
    for benchmark_run in &answer.benchmark_runs {
        text.push_str(&answers::render_summary(benchmark_run));
    }
    text
}
