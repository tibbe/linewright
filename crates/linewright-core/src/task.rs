//! Pure task types, constants, and validation shared across crates.

pub mod item;

pub use item::{IssueState, Merge, TaskItem, TaskItemKind, TaskPull, TaskPullState};

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::benchmarks::{BenchmarkId, BenchmarkTaken};
use crate::domain::{Number, Timestamp};
use crate::name::Name;
use crate::pipeline::StageName;
use crate::runs::{Recorded, RunId, StageVisit, Visit};

/// The directory, under the work directory, that holds the tasks.
pub const TASKS: &str = "tasks";

/// What a good result is, in the capturer's words: text holding something
/// other than white space, for criteria that hold only white space are no
/// criteria.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Criteria(String);

impl Criteria {
    /// `text` as criteria, or none when it holds only white space.
    pub fn parse(text: &str) -> Option<Criteria> {
        (!text.trim().is_empty()).then(|| Criteria(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for Criteria {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// Text as [`Criteria::parse`] takes it, refusing text that holds only
/// white space with [`CRITERIA_REQUIRED`].
impl<'de> Deserialize<'de> for Criteria {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Criteria, D::Error> {
        let text = String::deserialize(deserializer)?;
        Criteria::parse(&text).ok_or_else(|| serde::de::Error::custom(CRITERIA_REQUIRED))
    }
}

/// Why a capture given blank criteria is refused.
pub const CRITERIA_REQUIRED: &str =
    "the criteria are required: what a good result is, not only white space";

/// A part of a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskPart {
    Target,
    Item,
    Start,
    Items,
    Event,
    Entry,
    Sessions,
    Repository,
    Properties,
    Criteria,
    Run,
}

impl fmt::Display for TaskPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TaskPart::Target => "target",
            TaskPart::Item => "item",
            TaskPart::Start => "start",
            TaskPart::Items => "items",
            TaskPart::Event => "event",
            TaskPart::Entry => "entry",
            TaskPart::Sessions => "sessions",
            TaskPart::Repository => "repository",
            TaskPart::Properties => "properties",
            TaskPart::Criteria => "criteria",
            TaskPart::Run => "run",
        })
    }
}

/// What a benchmark measures, and what its tasks are of: an agent stage or
/// a group of the pipeline, by its name, or the whole pipeline. The whole pipeline
/// comes first, then the stages by their names.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    Pipeline,
    Stage(StageName),
}

impl Target {
    /// The stage, for a target that is one.
    pub fn stage(&self) -> Option<&StageName> {
        match self {
            Target::Pipeline => None,
            Target::Stage(stage) => Some(stage),
        }
    }

    /// Whether a run that went through the agent stages and groups `stages`
    /// can be captured as a task of it.
    pub fn takes(&self, stages: &[StageName]) -> bool {
        match self {
            Target::Pipeline => true,
            Target::Stage(stage) => stages.contains(stage),
        }
    }

    /// The target as the command line writes it: the stage's name, or "the
    /// whole pipeline".
    pub fn in_text(&self) -> String {
        match self {
            Target::Pipeline => "the whole pipeline".to_owned(),
            Target::Stage(stage) => stage.to_string(),
        }
    }

    /// The target in words, as a prompt says it: "the stage NAME", or "the
    /// whole pipeline".
    pub fn words(&self) -> String {
        match self {
            Target::Pipeline => "the whole pipeline".to_owned(),
            Target::Stage(stage) => format!("the stage {stage}"),
        }
    }
}

/// The target as a screen shows it: the stage's name, or "Whole pipeline".
impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Target::Pipeline => f.write_str(WHOLE_PIPELINE),
            Target::Stage(stage) => write!(f, "{stage}"),
        }
    }
}

/// The stage, or the whole pipeline without one.
impl From<Option<StageName>> for Target {
    fn from(stage: Option<StageName>) -> Target {
        stage.map_or(Target::Pipeline, Target::Stage)
    }
}

/// How the whole pipeline shows as a target.
pub const WHOLE_PIPELINE: &str = "Whole pipeline";

/// A target as it shows: "Whole pipeline", or a stage's name, which never
/// holds a space.
impl std::str::FromStr for Target {
    type Err = String;

    fn from_str(text: &str) -> Result<Target, String> {
        if text == WHOLE_PIPELINE {
            Ok(Target::Pipeline)
        } else {
            StageName::parse(text).map(Target::Stage)
        }
    }
}

/// Why a run was not captured.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("there is no run {0}")]
    NoSuchRun(RunId),
    #[error("the run {0} recorded no input, so it cannot be captured")]
    NoInput(RunId),
    #[error("the run {0}'s record lacks the session, so it cannot be captured")]
    LacksSession(RunId),
    #[error("a task named {task} already exists in {benchmark}")]
    Taken { task: Name, benchmark: Name },
    #[error("there is no benchmark {0}")]
    NoSuchBenchmark(BenchmarkId),
    #[error(transparent)]
    BenchmarkTaken(BenchmarkTaken),
    #[error("the run {run} did not go through {stage}, and {benchmark} contains tasks for {stage}")]
    OtherStage {
        run: RunId,
        stage: StageName,
        benchmark: Name,
    },
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// How a capture that did not happen is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// There is no such run, or no such benchmark.
    NoSuch,
    /// The run cannot be captured, or not under the name asked.
    Refused,
    /// The capture failed.
    Failed,
}

impl CaptureError {
    pub fn refusal(&self) -> Refusal {
        match self {
            CaptureError::NoSuchRun(_) | CaptureError::NoSuchBenchmark(_) => Refusal::NoSuch,
            CaptureError::NoInput(_)
            | CaptureError::LacksSession(_)
            | CaptureError::Taken { .. }
            | CaptureError::BenchmarkTaken(_)
            | CaptureError::OtherStage { .. } => Refusal::Refused,
            CaptureError::Failed(_) => Refusal::Failed,
        }
    }

    /// Why the capture did not happen, a failure with all its causes.
    pub fn why(&self) -> String {
        match self {
            CaptureError::Failed(e) => format!("{e:#}"),
            CaptureError::NoSuchRun(_)
            | CaptureError::NoSuchBenchmark(_)
            | CaptureError::NoInput(_)
            | CaptureError::LacksSession(_)
            | CaptureError::Taken { .. }
            | CaptureError::BenchmarkTaken(_)
            | CaptureError::OtherStage { .. } => self.to_string(),
        }
    }
}

pub const SESSIONS_DIR: &str = "sessions";
pub const TRANSCRIPT: &str = "transcript.jsonl";
pub const HARNESS: &str = "harness";
pub const CRITERIA_FILE: &str = "criteria.md";

/// Where a captured task goes.
#[derive(Clone, Debug)]
pub enum BenchmarkChoice {
    /// A benchmark there is.
    Existing(BenchmarkId),
    /// A benchmark made, of `target`, as the task is captured into it.
    New { name: Name, target: Target },
}

/// Why a task cannot be opened, as a trial refused for it says why.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TaskRefusal {
    #[error("it has no {0}")]
    Lacks(TaskPart),
    #[error("its {part} cannot be read: {error}")]
    Unreadable { part: TaskPart, error: String },
    #[error("its items lack the task's item {}", .0.0)]
    LacksItem(Number),
    #[error("its repository lacks the default branch {0}")]
    LacksDefaultBranch(String),
}

impl TaskRefusal {
    /// Why, without the part it is about where it names it: what the file
    /// system or the parser gives of a part that cannot be read.
    pub fn why(&self) -> String {
        match self {
            TaskRefusal::Unreadable { error, .. } => error.clone(),
            TaskRefusal::Lacks(_)
            | TaskRefusal::LacksItem(_)
            | TaskRefusal::LacksDefaultBranch(_) => self.to_string(),
        }
    }

    /// The part it is about.
    pub fn part(&self) -> TaskPart {
        match self {
            TaskRefusal::Lacks(part) | TaskRefusal::Unreadable { part, .. } => *part,
            TaskRefusal::LacksItem(_) => TaskPart::Items,
            TaskRefusal::LacksDefaultBranch(_) => TaskPart::Repository,
        }
    }
}

/// What a task's files say without opening its repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskFacts {
    pub target: Target,
    /// `None` for a task of a run without an item.
    pub item: Option<(Number, String)>,
    /// When the task's run, or its stage, started.
    pub start: Timestamp,
}

/// The stages `run` went through, in the order it first visited them.
pub fn stages_gone_through(run: &Recorded) -> Vec<StageName> {
    first_visits(run)
        .into_iter()
        .map(|(stage, _, _)| stage)
        .collect()
}

/// The agent stages and groups of `run`, at any depth, in the order it
/// first came to each, each with its first visit.
fn first_visits(run: &Recorded) -> Vec<(StageName, Visit, &StageVisit)> {
    let mut stages: Vec<(StageName, Visit, &StageVisit)> = vec![];
    for (at, visit) in run.stages.numbered() {
        let Some(stage) = StageName::new(&visit.stage) else {
            continue;
        };
        if stages.iter().any(|(seen, _, _)| *seen == stage) {
            continue;
        }
        stages.push((stage, at, visit));
    }
    stages
}
