//! Capturing a run, or one stage of it, as a task.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::benchmarks::{BenchmarkId, Benchmarks, ChosenBenchmark, KeptTask};
use crate::domain::{Number, Timestamp};
use crate::git::{self, CommitId};
use crate::input::{Input, SessionUpTo};
use crate::name::Name;
use crate::pipeline::StageName;
use crate::runs::{Recorded, RunId, Runs, Visit};
use crate::store::{Properties, RecordedItem, RecordedProperties, Store, properties};

mod item;

pub use item::{IssueState, Merge, TaskItem, TaskItemKind, TaskPull, TaskPullState};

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
impl<'de> serde::Deserialize<'de> for Criteria {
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
    Session,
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
            TaskPart::Session => "session",
            TaskPart::Repository => "repository",
            TaskPart::Properties => "properties",
            TaskPart::Criteria => "criteria",
            TaskPart::Run => "run",
        })
    }
}

/// What a benchmark measures, and what its tasks are of: an agent stage of
/// the pipeline, by its name, or the whole pipeline. The whole pipeline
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

    /// Whether a run that went through the agent stages `stages` can be
    /// captured as a task of it.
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

/// The run a task was captured from: by its ID or, for a run whose record
/// an earlier release did not keep in the database, by the ID it had then,
/// such as `7/implement-2`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(try_from = "CapturedFromRead", untagged)]
pub enum CapturedFrom {
    Run(RunId),
    Before(String),
}

/// What a task's `run` holds: a number, or text.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
enum CapturedFromRead {
    Number(u64),
    Text(String),
}

impl TryFrom<CapturedFromRead> for CapturedFrom {
    type Error = String;

    fn try_from(read: CapturedFromRead) -> Result<CapturedFrom, String> {
        match read {
            CapturedFromRead::Number(n) => RunId::new(n)
                .map(CapturedFrom::Run)
                .ok_or_else(|| crate::runs::not_a_run_id(n)),
            CapturedFromRead::Text(text) => text.parse(),
        }
    }
}

impl CapturedFrom {
    /// The run, where it is kept.
    pub fn run(&self) -> Option<RunId> {
        match self {
            CapturedFrom::Run(run) => Some(*run),
            CapturedFrom::Before(_) => None,
        }
    }
}

/// A run ID, or else an earlier ID: one that holds a `/`.
impl std::str::FromStr for CapturedFrom {
    type Err = String;

    fn from_str(text: &str) -> Result<CapturedFrom, String> {
        match text.parse() {
            Ok(run) => Ok(CapturedFrom::Run(run)),
            Err(_) if text.contains('/') => Ok(CapturedFrom::Before(text.to_owned())),
            Err(e) => Err(e),
        }
    }
}

impl fmt::Display for CapturedFrom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CapturedFrom::Run(run) => write!(f, "{run}"),
            CapturedFrom::Before(id) => f.write_str(id),
        }
    }
}

impl From<RunId> for CapturedFrom {
    fn from(run: RunId) -> CapturedFrom {
        CapturedFrom::Run(run)
    }
}

/// Why a run was not captured.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("there is no run {0}")]
    NoSuchRun(RunId),
    #[error("the run {0} recorded no input, so it cannot be captured")]
    NoInput(RunId),
    #[error("the run {run}'s record lacks the {part}, so it cannot be captured")]
    Lacks { run: RunId, part: TaskPart },
    #[error("a task named {task} already exists in {benchmark}")]
    Taken { task: Name, benchmark: Name },
    #[error("there is no benchmark {0}")]
    NoSuchBenchmark(BenchmarkId),
    #[error("a benchmark is already named {0}")]
    BenchmarkTaken(Name),
    #[error("the run {run} did not go through {stage}, and {benchmark} holds tasks of {stage}")]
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
            | CaptureError::Lacks { .. }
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
            | CaptureError::Lacks { .. }
            | CaptureError::Taken { .. }
            | CaptureError::BenchmarkTaken(_)
            | CaptureError::OtherStage { .. } => self.to_string(),
        }
    }
}

/// What `task.json` holds.
#[derive(Serialize)]
struct TaskFile<'a> {
    target: &'a Target,
    #[serde(skip_serializing_if = "Option::is_none")]
    item: Option<Number>,
    start: Timestamp,
    run: &'a RunId,
    api_version: &'a str,
}

/// The directory, in a task's directory, of the session it holds.
pub const SESSION_DIR: &str = "session";

/// The file, in a task's session, of the harness's transcript.
pub const TRANSCRIPT: &str = "transcript.jsonl";

/// The agent stages that `run` went through, in the order it first came to
/// each.
pub fn stages_gone_through(run: &Recorded) -> Vec<StageName> {
    agent_stages(run)
        .into_iter()
        .map(|(stage, _)| stage)
        .collect()
}

/// The agent stages of `run`, in the order it first came to each, each with
/// the visit of its first time.
fn agent_stages(run: &Recorded) -> Vec<(StageName, Visit)> {
    let mut stages: Vec<(StageName, Visit)> = vec![];
    for (n, visit) in run.stages.iter().enumerate() {
        let Some(stage) = StageName::new(&visit.stage).filter(|_| !visit.wait) else {
            continue;
        };
        if stages.iter().any(|(seen, _)| *seen == stage) {
            continue;
        }
        let Some(at) = u32::try_from(n + 1).ok().and_then(Visit::new) else {
            continue;
        };
        stages.push((stage, at));
    }
    stages
}

/// A run that can be captured: it recorded its input at its start, with
/// every part, and so can be captured as a task of the whole pipeline. It
/// can be captured as a task of a stage it went through.
#[derive(Debug)]
pub struct CapturableRun {
    run: RunId,
    /// The agent stages it went through, in the order it first came to
    /// each.
    stages: Vec<StageName>,
}

impl CapturableRun {
    pub fn id(&self) -> &RunId {
        &self.run
    }

    /// The agent stages it went through, in the order it first came to
    /// each.
    pub fn stages(&self) -> &[StageName] {
        &self.stages
    }

    /// Whether a benchmark of `target` can take it.
    pub fn takes(&self, target: &Target) -> bool {
        target.takes(&self.stages)
    }
}

/// `run`, of those `runs` keeps, if it can be captured, or why not.
pub async fn capturable_run(runs: &Runs, run: &RunId) -> Result<CapturableRun, CaptureError> {
    let recorded = runs.get(*run).await?.ok_or(CaptureError::NoSuchRun(*run))?;
    let input = runs
        .read_input(*run)
        .await?
        .ok_or(CaptureError::NoInput(*run))?;
    WholeInput::of(*run, input)?;
    Ok(CapturableRun {
        run: *run,
        stages: stages_gone_through(&recorded),
    })
}

/// A run's [`Input`] that lacks no part.
#[derive(Debug)]
struct WholeInput {
    api_version: String,
    start: Timestamp,
    items: Vec<RecordedItem>,
    heads: BTreeMap<String, CommitId>,
    properties: RecordedProperties,
    event: Value,
    session: Option<SessionUpTo>,
}

impl WholeInput {
    /// `input`, recorded by `run`, or the part it lacks.
    fn of(run: RunId, input: Input) -> Result<WholeInput, CaptureError> {
        let lacks = |part| CaptureError::Lacks { run, part };
        Ok(WholeInput {
            properties: input
                .properties
                .ok_or_else(|| lacks(TaskPart::Properties))?,
            event: input.event.ok_or_else(|| lacks(TaskPart::Event))?,
            api_version: input.api_version,
            start: input.start,
            items: input.items,
            heads: input.heads,
            session: input.session,
        })
    }
}

/// What a run gives a task of a target: its item, what it recorded as it
/// started or as the stage first started, and the record of the stage's
/// worker's session up to the stage, by where it is and how much of it.
#[derive(Debug)]
struct CapturedInput {
    item: Option<Number>,
    input: WholeInput,
    session: Option<(PathBuf, u64)>,
}

/// What `run`, of those `runs` keeps, gives a task of `target`, that
/// `benchmark` holds tasks of, or why it cannot.
async fn captured_input(
    runs: &Runs,
    run: RunId,
    target: &Target,
    benchmark: &Name,
) -> Result<CapturedInput, CaptureError> {
    let recorded = runs.get(run).await?.ok_or(CaptureError::NoSuchRun(run))?;
    let input = match target {
        Target::Pipeline => runs.read_input(run).await?,
        Target::Stage(stage) => {
            let visit = agent_stages(&recorded)
                .into_iter()
                .find(|(of, _)| of == stage)
                .map(|(_, visit)| visit)
                .ok_or_else(|| CaptureError::OtherStage {
                    run,
                    stage: stage.clone(),
                    benchmark: benchmark.clone(),
                })?;
            runs.read_stage_input(run, visit).await?
        }
    };
    let input = WholeInput::of(run, input.ok_or(CaptureError::NoInput(run))?)?;
    let session = match &input.session {
        None => None,
        Some(up_to) => {
            let entry = recorded
                .sessions
                .iter()
                .rev()
                .find(|session| session.worker.as_deref() == Some(up_to.worker.as_str()))
                .ok_or(CaptureError::Lacks {
                    run,
                    part: TaskPart::Session,
                })?;
            Some((entry.dir.join(TRANSCRIPT), up_to.bytes))
        }
    };
    Ok(CapturedInput {
        item: recorded.item,
        input,
        session,
    })
}

/// The lines of `transcript`, one JSON value to a line, that end within its
/// first `bytes`.
fn up_to(mut transcript: Vec<u8>, bytes: u64) -> Vec<u8> {
    let within = usize::try_from(bytes)
        .unwrap_or(usize::MAX)
        .min(transcript.len());
    let whole = transcript[..within]
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |at| at + 1);
    transcript.truncate(whole);
    transcript
}

/// The benchmark a capture puts its task into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BenchmarkChoice {
    /// A benchmark there is.
    Existing(BenchmarkId),
    /// A benchmark made, of `target`, as the task is captured into it.
    New { name: Name, target: Target },
}

/// A run that can be captured, with what it is to be captured as.
#[derive(Debug)]
pub struct Capturable {
    run: RunId,
    captured: CapturedInput,
    name: Name,
    benchmark: ChosenBenchmark,
}

impl Capturable {
    /// The target of the benchmark its task goes into.
    pub fn target(&self) -> &Target {
        self.benchmark.target()
    }
}

/// `run`, of those `runs` keeps, to capture as the task `name` into the
/// benchmark `choice` of `benchmarks`, or why it cannot be: read without the
/// store, so that a capture refused is refused before reaching it.
pub async fn capturable(
    runs: &Runs,
    benchmarks: &Benchmarks,
    run: &RunId,
    name: &Name,
    choice: &BenchmarkChoice,
) -> Result<Capturable, CaptureError> {
    if runs.get(*run).await?.is_none() {
        return Err(CaptureError::NoSuchRun(*run));
    }
    let benchmark = match choice {
        BenchmarkChoice::Existing(id) => {
            let existing = benchmarks
                .find(*id)
                .await?
                .ok_or(CaptureError::NoSuchBenchmark(*id))?;
            if benchmarks.has_task(existing.id, name).await? {
                return Err(CaptureError::Taken {
                    task: name.clone(),
                    benchmark: existing.name,
                });
            }
            ChosenBenchmark::Existing(existing)
        }
        BenchmarkChoice::New { name: new, target } => {
            if benchmarks.named(new).await?.is_some() {
                return Err(CaptureError::BenchmarkTaken(new.clone()));
            }
            ChosenBenchmark::New {
                name: new.clone(),
                target: target.clone(),
            }
        }
    };
    let captured = captured_input(runs, *run, benchmark.target(), benchmark.name()).await?;
    Ok(Capturable {
        run: *run,
        captured,
        name: name.clone(),
        benchmark,
    })
}

/// Whether `run`, of those `runs` keeps, can be captured as a task of
/// `benchmark`, whose target is `target`.
///
/// # Errors
///
/// Why it cannot, as [`capturable`] gives it.
pub async fn capturable_for(
    runs: &Runs,
    run: RunId,
    target: &Target,
    benchmark: &Name,
) -> Result<(), CaptureError> {
    captured_input(runs, run, target, benchmark).await.map(drop)
}

/// Captures `capturable` as its task, with `criteria` as what a good result is,
/// and its commits fetched from `store`, into its benchmark of `benchmarks`,
/// making the benchmark when it is a new one, and gives the task kept. All or
/// nothing: the task's directory, its benchmark's record of it and a new
/// benchmark are all written or none is, and of two captures under one name
/// into one benchmark, one is refused as [`CaptureError::Taken`].
pub async fn capture(
    store: &dyn Store,
    capturable: Capturable,
    criteria: &Criteria,
    benchmarks: &Benchmarks,
) -> Result<KeptTask, CaptureError> {
    let Capturable {
        run,
        captured:
            CapturedInput {
                item,
                input,
                session,
            },
        name,
        benchmark,
    } = capturable;
    let tasks = benchmarks.tasks_dir();
    std::fs::create_dir_all(&tasks).context("creating the tasks' directory")?;
    let building = tempfile::Builder::new()
        .prefix(".capturing-")
        .tempdir_in(&tasks)
        .context("creating a directory to capture into")?;
    let write = |file: &str, contents: &[u8]| {
        std::fs::write(building.path().join(file), contents)
            .with_context(|| format!("writing the task's {file}"))
    };
    let task = TaskFile {
        target: benchmark.target(),
        item,
        start: input.start,
        run: &run,
        api_version: &input.api_version,
    };
    write(TASK_FILE, &json(&task)?)?;
    write(ITEMS_FILE, &json(&input.items)?)?;
    write(EVENT_FILE, &json(&input.event)?)?;
    write(PROPERTIES_FILE, &json(&input.properties)?)?;
    write(CRITERIA_FILE, criteria.as_str().as_bytes())?;
    if let Some((transcript, bytes)) = session {
        let kept = match std::fs::read(&transcript) {
            Ok(read) => up_to(read, bytes),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return Err(CaptureError::Lacks {
                    run,
                    part: TaskPart::Session,
                });
            }
            Err(e) => {
                return Err(anyhow::Error::from(e)
                    .context(format!(
                        "reading the session's record {}",
                        transcript.display()
                    ))
                    .into());
            }
        };
        let dir = building.path().join(SESSION_DIR);
        std::fs::create_dir(&dir).context("making the task's session")?;
        std::fs::write(dir.join(TRANSCRIPT), kept).context("writing the task's session")?;
    }
    store
        .fetch_commits(&building.path().join("repository.git"), &input.heads)
        .await?;
    let kept = benchmarks
        .keep_task(&benchmark, &name, &run, building.path())
        .await?;
    let _moved = building.keep();
    Ok(kept)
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

/// A task, opened: every part of it read, so that whatever its content, a
/// store can be seeded from it.
#[derive(Clone, Debug)]
pub struct Task {
    target: Target,
    item: Option<Number>,
    start: Timestamp,
    run: CapturedFrom,
    items: Vec<TaskItem>,
    event: Value,
    session: Option<PathBuf>,
    properties: Properties,
    heads: BTreeMap<String, CommitId>,
    repository: PathBuf,
    criteria: Criteria,
}

impl Task {
    /// Opens the task in the directory `dir`, refusing it when it lacks a
    /// part or holds a part that does not read, such as blank criteria, a
    /// merge commit its repository lacks, or an item or default branch it
    /// lacks.
    pub async fn open(dir: &Path) -> Result<Task, TaskRefusal> {
        let dir = &std::path::absolute(dir)
            .map_err(|e| unreadable(TaskPart::Target, format!("{}: {e}", dir.display())))?;
        let file = read_task_file(dir)?;
        let repository = dir.join("repository.git");
        let heads = read_heads(&repository).await?;
        let recorded: RecordedProperties = read_json(dir, PROPERTIES_FILE, TaskPart::Properties)?;
        let properties = properties::read(&recorded)
            .map_err(|e| unreadable(TaskPart::Properties, e.to_string()))?;
        let default_branch = &properties.settings.default_branch;
        if !heads.contains_key(default_branch) {
            return Err(TaskRefusal::LacksDefaultBranch(default_branch.clone()));
        }
        let recorded_items: Vec<RecordedItem> = read_json(dir, ITEMS_FILE, TaskPart::Items)?;
        let items = read_items(&recorded_items, &repository).await?;
        if let Some(item) = file.item
            && !items.iter().any(|read| read.number == item)
        {
            return Err(TaskRefusal::LacksItem(item));
        }
        let event: Value = read_json(dir, EVENT_FILE, TaskPart::Event)?;
        let session = dir.join(SESSION_DIR).join(TRANSCRIPT);
        let session = match std::fs::metadata(&session) {
            Ok(metadata) if metadata.is_file() => Some(session),
            Ok(_) => {
                return Err(unreadable(
                    TaskPart::Session,
                    format!("{SESSION_DIR}/{TRANSCRIPT} is not a file"),
                ));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => {
                return Err(unreadable(
                    TaskPart::Session,
                    format!("{SESSION_DIR}/{TRANSCRIPT}: {e}"),
                ));
            }
        };
        let criteria = read_criteria(dir)?;
        Ok(Task {
            target: file.target,
            item: file.item,
            start: file.start,
            run: file.run,
            items,
            event,
            session,
            properties,
            heads,
            repository,
            criteria,
        })
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    /// The item of the task's run, `None` for a run without one.
    pub fn item(&self) -> Option<Number> {
        self.item
    }

    /// When the task's run, or its stage, started.
    pub fn start(&self) -> Timestamp {
        self.start
    }

    /// The run the task was captured from.
    pub fn run(&self) -> &CapturedFrom {
        &self.run
    }

    pub fn items(&self) -> &[TaskItem] {
        &self.items
    }

    /// What started the task's run, as its JSON.
    pub fn event(&self) -> &Value {
        &self.event
    }

    /// The harness's transcript of the session that the task's stage went
    /// on in, up to the stage, if it went on in one.
    pub fn session(&self) -> Option<&Path> {
        self.session.as_deref()
    }

    pub fn properties(&self) -> &Properties {
        &self.properties
    }

    /// Each branch its repository holds, with its head, the default branch
    /// among them.
    pub fn heads(&self) -> &BTreeMap<String, CommitId> {
        &self.heads
    }

    /// Its bare repository.
    pub fn repository(&self) -> &Path {
        &self.repository
    }

    /// What a good result is, in the capturer's words.
    pub fn criteria(&self) -> &Criteria {
        &self.criteria
    }
}

/// The criteria of the task in the directory `dir`, refused when they do
/// not read or hold only white space.
pub fn read_criteria(dir: &Path) -> Result<Criteria, TaskRefusal> {
    let criteria = match std::fs::read(dir.join(CRITERIA_FILE)) {
        Ok(criteria) => criteria,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(TaskRefusal::Lacks(TaskPart::Criteria));
        }
        Err(e) => {
            return Err(unreadable(
                TaskPart::Criteria,
                format!("{CRITERIA_FILE}: {e}"),
            ));
        }
    };
    let criteria = String::from_utf8(criteria)
        .map_err(|_| unreadable(TaskPart::Criteria, format!("{CRITERIA_FILE} is not UTF-8")))?;
    Criteria::parse(&criteria).ok_or_else(|| {
        unreadable(
            TaskPart::Criteria,
            format!("{CRITERIA_FILE} holds only white space"),
        )
    })
}

/// Replaces the criteria of the task in the directory `dir` with `criteria`,
/// by a rename, so that a reader sees the old criteria or the new; gives
/// what the file held before, for [`ReplacedCriteria::put_back`].
pub(crate) fn replace_criteria(
    dir: &Path,
    criteria: &Criteria,
) -> anyhow::Result<ReplacedCriteria> {
    let place = dir.join(CRITERIA_FILE);
    let was = match std::fs::read(&place) {
        Ok(was) => Some(was),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => {
            return Err(anyhow::Error::from(e).context(format!("reading {}", place.display())));
        }
    };
    write_criteria(dir, criteria.as_str().as_bytes())?;
    Ok(ReplacedCriteria {
        dir: dir.to_path_buf(),
        was,
    })
}

/// Writes `contents` as the criteria file of the task in the directory
/// `dir`, with the mode of the file it replaces: a new file, written and
/// synced beside the task's directory so that a copy of the directory never
/// holds it, is renamed into place.
fn write_criteria(dir: &Path, contents: &[u8]) -> anyhow::Result<()> {
    let place = dir.join(CRITERIA_FILE);
    let writing = || format!("writing {}", place.display());
    let beside = dir.parent().with_context(writing)?;
    let permissions = match std::fs::metadata(&place) {
        Ok(metadata) => metadata.permissions(),
        Err(_) => std::fs::Permissions::from_mode(0o644),
    };
    let mut file = tempfile::Builder::new()
        .prefix(".criteria-")
        .permissions(permissions)
        .tempfile_in(beside)
        .with_context(writing)?;
    file.write_all(contents).with_context(writing)?;
    file.as_file().sync_all().with_context(writing)?;
    file.persist(&place)
        .map_err(|e| e.error)
        .with_context(writing)?;
    std::fs::File::open(dir)
        .and_then(|dir| dir.sync_all())
        .with_context(writing)?;
    Ok(())
}

/// A task's criteria just replaced, with what its file held before, `None`
/// when it had none.
pub(crate) struct ReplacedCriteria {
    dir: PathBuf,
    was: Option<Vec<u8>>,
}

impl ReplacedCriteria {
    /// Puts back the criteria the task had before.
    pub(crate) fn put_back(self) -> anyhow::Result<()> {
        match self.was {
            Some(was) => write_criteria(&self.dir, &was),
            None => std::fs::remove_file(self.dir.join(CRITERIA_FILE))
                .context("removing the new criteria"),
        }
    }
}

/// What a task's directory gives of the task beside its criteria and its
/// repository: its target, its item with the item's title as at the start,
/// and its start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskFacts {
    pub target: Target,
    /// `None` for a task of a run without an item.
    pub item: Option<(Number, String)>,
    /// When the task's run, or its stage, started.
    pub start: Timestamp,
}

/// The facts of the task in the directory `dir`, refused when a part they
/// come from does not read.
pub fn read_facts(dir: &Path) -> Result<TaskFacts, TaskRefusal> {
    let file = read_task_file(dir)?;
    let item = match file.item {
        None => None,
        Some(number) => {
            let items: Vec<RecordedItem> = read_json(dir, ITEMS_FILE, TaskPart::Items)?;
            let item = items
                .iter()
                .find(|item| item.number == number)
                .ok_or(TaskRefusal::LacksItem(number))?;
            let title = item::title(item).map_err(|why| unreadable(TaskPart::Items, why))?;
            Some((number, title))
        }
    };
    Ok(TaskFacts {
        target: file.target,
        item,
        start: file.start,
    })
}

/// The file, in a task's directory, of its criteria.
pub(crate) const CRITERIA_FILE: &str = "criteria.md";

/// The file, in a task's directory, of its target, item, start and run.
const TASK_FILE: &str = "task.json";

/// The file, in a task's directory, of its items.
const ITEMS_FILE: &str = "items.json";

/// The file, in a task's directory, of its event.
const EVENT_FILE: &str = "event.json";

/// The file, in a task's directory, of the repository's properties.
const PROPERTIES_FILE: &str = "properties.json";

fn unreadable(part: TaskPart, error: String) -> TaskRefusal {
    TaskRefusal::Unreadable { part, error }
}

/// What `task.json` gives.
struct TaskFileRead {
    target: Target,
    item: Option<Number>,
    start: Timestamp,
    run: CapturedFrom,
}

/// `task.json` in `dir`: a `stage` in place of a `target` is the target of
/// that stage.
fn read_task_file(dir: &Path) -> Result<TaskFileRead, TaskRefusal> {
    let file: serde_json::Map<String, Value> = read_json(dir, TASK_FILE, TaskPart::Target)?;
    let target = match file.get("target") {
        Some(_) => task_field(&file, TaskPart::Target, "target")?,
        None => Target::Stage(task_field(&file, TaskPart::Target, "stage")?),
    };
    Ok(TaskFileRead {
        target,
        item: match file.get("item") {
            None | Some(Value::Null) => None,
            Some(_) => Some(task_field(&file, TaskPart::Item, "item")?),
        },
        start: task_field(&file, TaskPart::Start, "start")?,
        run: task_field(&file, TaskPart::Run, "run")?,
    })
}

/// The field `name` of `task.json`, which holds `part`.
fn task_field<T: DeserializeOwned>(
    file: &serde_json::Map<String, Value>,
    part: TaskPart,
    name: &str,
) -> Result<T, TaskRefusal> {
    let value = file.get(name).ok_or(TaskRefusal::Lacks(part))?;
    T::deserialize(value).map_err(|e| unreadable(part, format!("{TASK_FILE}'s {name}: {e}")))
}

/// The JSON file `name` in `dir`, which holds `part`.
fn read_json<T: DeserializeOwned>(
    dir: &Path,
    name: &str,
    part: TaskPart,
) -> Result<T, TaskRefusal> {
    let text = match std::fs::read_to_string(dir.join(name)) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(TaskRefusal::Lacks(part)),
        Err(e) => return Err(unreadable(part, format!("{name}: {e}"))),
    };
    serde_json::from_str(&text).map_err(|e| unreadable(part, format!("{name}: {e}")))
}

/// Runs git on the bare repository `repository`, and on no repository
/// around it.
async fn git_in(repository: &Path, args: &[&str]) -> anyhow::Result<String> {
    let git_dir = format!("--git-dir={}", repository.display());
    let mut all = vec![git_dir.as_str()];
    all.extend(args);
    git::git(repository, &all).await
}

/// The branches of the bare repository `repository`, with their heads.
async fn read_heads(repository: &Path) -> Result<BTreeMap<String, CommitId>, TaskRefusal> {
    if !repository.is_dir() {
        return Err(TaskRefusal::Lacks(TaskPart::Repository));
    }
    let unreadable = |e: anyhow::Error| unreadable(TaskPart::Repository, format!("{e:#}"));
    let bare = git_in(repository, &["rev-parse", "--is-bare-repository"])
        .await
        .map_err(unreadable)?;
    if bare.trim() != "true" {
        return Err(TaskRefusal::Unreadable {
            part: TaskPart::Repository,
            error: "repository.git is not a bare repository".to_string(),
        });
    }
    let refs = git_in(
        repository,
        &[
            "for-each-ref",
            "--format=%(refname:lstrip=2) %(objectname)",
            "refs/heads",
        ],
    )
    .await
    .map_err(unreadable)?;
    Ok(refs
        .lines()
        .filter_map(|line| line.rsplit_once(' '))
        .map(|(branch, head)| (branch.to_string(), CommitId::from(head)))
        .collect())
}

/// `recorded` read, each merge read from `repository`.
async fn read_items(
    recorded: &[RecordedItem],
    repository: &Path,
) -> Result<Vec<TaskItem>, TaskRefusal> {
    let unreadable_items = |why: String| unreadable(TaskPart::Items, why);
    let mut merges = BTreeMap::new();
    for item in recorded {
        if let Some(merge_commit) = item::merge_commit(item).map_err(unreadable_items)? {
            let merge = merge_of(repository, &merge_commit)
                .await
                .map_err(|why| unreadable(TaskPart::Repository, why))?;
            merges.insert(item.number, merge);
        }
    }
    let held: BTreeSet<Number> = recorded.iter().map(|item| item.number).collect();
    if held.len() != recorded.len() {
        return Err(unreadable_items("they hold an item twice".to_string()));
    }
    recorded
        .iter()
        .map(|item| item::read(item, &held, &merges).map_err(unreadable_items))
        .collect()
}

/// What `merge_commit` did to the branch it merged into, read from
/// `repository`, which must hold it on a branch.
async fn merge_of(repository: &Path, merge_commit: &item::MergeCommit) -> Result<Merge, String> {
    let after = &merge_commit.commit;
    let lacks = |e: anyhow::Error| format!("it lacks the merge commit {after}: {e:#}");
    let on_branches = git_in(
        repository,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "--contains",
            after,
            "refs/heads",
        ],
    )
    .await
    .map_err(lacks)?;
    if on_branches.trim().is_empty() {
        return Err(format!("no branch of it holds the merge commit {after}"));
    }
    let count = merge_commit.commits.max(1).saturating_add(1).to_string();
    let log = git_in(
        repository,
        &[
            "log",
            "--first-parent",
            "--format=%H %ct %P",
            "-n",
            &count,
            after,
            "--",
        ],
    )
    .await
    .map_err(lacks)?;
    let before = merged_onto(&log, merge_commit.commits)?;
    let range = format!("{before}..{after}");
    let files = git_in(repository, &["diff", "--name-only", &range, "--"])
        .await
        .map_err(lacks)?;
    Ok(Merge {
        before,
        after: after.clone(),
        commits: merge_commit.commits,
        files: files.lines().map(str::to_string).collect(),
    })
}

/// A commit as `git log --format='%H %ct %P'` gives it.
struct Logged<'a> {
    time: &'a str,
    parents: Vec<&'a str>,
}

/// The commit a pull request of `commits` commits merged onto, from `log`,
/// the first-parent history of its merge commit as `git log
/// --format='%H %ct %P'` gives it, newest first: a merge commit merged onto
/// its first parent; a squash added one commit; and a rebase added the
/// pull request's commits, at most `commits`, which GitHub commits at one
/// time
/// (<https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/about-merge-methods-on-github>).
fn merged_onto(log: &str, commits: u64) -> Result<CommitId, String> {
    let logged: Vec<Logged> = log
        .lines()
        .map(|line| {
            let mut fields = line.split_whitespace();
            let _commit = fields.next();
            Logged {
                time: fields.next().unwrap_or_default(),
                parents: fields.collect(),
            }
        })
        .collect();
    let Some(merge) = logged.first() else {
        return Err("git gave no history of the merge commit".to_string());
    };
    let one_parent = |commit: &Logged| commit.parents.len() == 1;
    let mut added: usize = 1;
    if one_parent(merge) {
        while logged.get(added).is_some_and(|commit| {
            one_parent(commit)
                && commit.time == merge.time
                && u64::try_from(added).is_ok_and(|added| added < commits)
        }) {
            added += 1;
        }
    }
    logged[added - 1]
        .parents
        .first()
        .map(|&parent| CommitId::from(parent))
        .ok_or_else(|| "the merge commit has no parent".to_string())
}

fn json(value: &impl Serialize) -> anyhow::Result<Vec<u8>> {
    let mut json = serde_json::to_vec_pretty(value)?;
    json.push(b'\n');
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test_log::test]
    fn criteria_hold_something_other_than_white_space() {
        for text in ["A good result adds gadgets.\n", "  x  ", "\n\t-\n"] {
            assert_eq!(
                Criteria::parse(text).map(|c| c.as_str().to_string()),
                Some(text.into())
            );
        }
        for text in ["", " ", "\n\t \r\n", "\u{a0}\u{2003}"] {
            assert!(Criteria::parse(text).is_none(), "{text:?}");
        }
    }

    #[test_log::test]
    fn a_session_is_kept_up_to_its_last_whole_line_within_the_bytes() {
        let transcript = b"{\"a\":1}\n{\"b\":2}\n{\"c\":3}\n".to_vec();

        assert_eq!(up_to(transcript.clone(), 16), b"{\"a\":1}\n{\"b\":2}\n");
        assert_eq!(up_to(transcript.clone(), 12), b"{\"a\":1}\n");
        assert_eq!(up_to(transcript.clone(), 3), b"");
        assert_eq!(up_to(transcript.clone(), 99), transcript);
    }

    fn onto(log: &str, commits: u64) -> Result<String, String> {
        merged_onto(log, commits).map(|commit| commit.to_string())
    }

    #[test_log::test]
    fn a_merge_commit_merged_onto_its_first_parent() {
        assert_eq!(onto("m 100 a p\na 90 z\n", 2), Ok("a".into()));
    }

    #[test_log::test]
    fn a_squash_of_several_commits_merged_onto_its_parent() {
        assert_eq!(onto("s 100 a\na 90 z\nz 80 y\n", 3), Ok("a".into()));
    }

    #[test_log::test]
    fn a_rebase_merged_onto_the_parent_of_the_commits_committed_with_its_merge() {
        assert_eq!(onto("r2 100 r1\nr1 100 a\na 90 z\n", 2), Ok("a".into()));
        assert_eq!(
            onto("r2 100 r1\nr1 100 a\na 90 z\nz 80 y\n", 3),
            Ok("a".into()),
            "a commit the rebase dropped"
        );
    }

    #[test_log::test]
    fn a_rebase_added_no_more_than_the_pull_requests_commits() {
        assert_eq!(onto("r2 100 r1\nr1 100 a\na 100 z\n", 2), Ok("a".into()));
    }

    #[test_log::test]
    fn a_root_commit_merged_onto_nothing() {
        assert!(onto("r 100\n", 1).is_err());
    }
}
