//! The actions on benchmarks, their tasks and their benchmark runs.

use std::num::NonZeroU32;
use std::path::PathBuf;

use anyhow::{Context as _, Result};

use super::{Action, Ended, Ending, logged};
use crate::access::{Act, Holder, Permit, Read};
use crate::api::Sources;
use crate::benchmarks::{
    Benchmark, BenchmarkId, BenchmarkRunId, BenchmarkRunRecord, BenchmarkRuns, BenchmarkShown,
    Benchmarks, CancelRefusal, ConfigurationId, EditTaskError, LaunchRefusal, Launched, MakeError,
    RemoveError, RemovedTask, RenameConfigurationError, RenameError, Repetitions, TaskChange,
    TaskId, TaskShown,
};
use crate::name::Name;
use crate::pipeline::{FilesRead, StageName};
use crate::repo_files::RepoLayer;
use crate::task::Target;
use crate::trial::{Configuration, ConfigurationRefusal};

/// The refusal of a benchmark named as one that exists.
pub fn benchmark_taken(name: &Name) -> String {
    format!("A benchmark named {name} already exists.")
}

/// The refusal of a task named as another task of its benchmark.
pub fn task_taken(task: &Name, benchmark: &Name) -> String {
    format!("A task named {task} already exists in {benchmark}.")
}

/// The refusal of the name `name` that another configuration has.
pub fn another_named(name: &Name) -> String {
    format!("Another configuration is named {name}.")
}

/// The refusal of a benchmark run on the benchmark `name`, which has no
/// tasks.
pub fn no_tasks(name: &Name) -> String {
    format!("The benchmark {name} has no tasks.")
}

/// The refusal of a change to the name of `as-is`, which keeps it.
pub const AS_IS_KEEPS_ITS_NAME: &str = "The configuration as-is keeps its name.";

/// The benchmarks of `serve`'s work directory.
pub(super) fn benchmarks(sources: &Sources) -> Benchmarks {
    Benchmarks::new(sources.runs.database().clone())
}

/// The benchmark runs of `serve`'s work directory.
pub(super) fn benchmark_runs(sources: &Sources) -> BenchmarkRuns {
    BenchmarkRuns::new(sources.runs.database().clone())
}

/// The benchmarks that can take a run that went through the agent stages
/// and groups `stages`: those of the whole pipeline, and those of one of
/// the stages, by name.
pub async fn benchmarks_taking(
    _: &Permit<Read>,
    sources: &Sources,
    stages: &[StageName],
) -> Result<Vec<Benchmark>> {
    Ok(benchmarks(sources)
        .list()
        .await?
        .into_iter()
        .filter(|listed| listed.benchmark.target.takes(stages))
        .map(|listed| listed.benchmark)
        .collect())
}

/// The agent stages and groups of the pipeline that `serve` last could use,
/// at any depth, in the order of the pipeline file: none before its first
/// poll, or while it never could use the repository's files.
pub fn pipeline_stages(_: &Permit<Read>, sources: &Sources) -> Vec<StageName> {
    stages_served(sources)
}

/// [`pipeline_stages`].
pub(super) fn stages_served(sources: &Sources) -> Vec<StageName> {
    sources
        .served
        .borrow()
        .as_ref()
        .and_then(|served| served.files().cloned())
        .map(|files| {
            files
                .pipeline()
                .targets()
                .into_iter()
                .map(|(name, _)| name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Why a benchmark was not made, beside why [`Benchmarks::make`] refuses.
#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    /// A benchmark of a stage, before `serve`'s first poll.
    #[error("Linewright can't make a benchmark of a stage before its first poll.")]
    NotPolled,
    /// A benchmark of a stage that is no agent stage or group of the
    /// pipeline that `serve` last could use.
    #[error("The pipeline has no agent stage or group named {0}.")]
    NoSuchStage(StageName),
    #[error(transparent)]
    Make(#[from] MakeError),
}

impl CreateError {
    /// Its message: the refusal of a name that another benchmark has is
    /// [`benchmark_taken`].
    pub fn said(&self) -> String {
        match self {
            CreateError::Make(MakeError::Taken(name)) => benchmark_taken(name),
            CreateError::NotPolled | CreateError::NoSuchStage(_) | CreateError::Make(_) => {
                self.to_string()
            }
        }
    }
}

/// Benchmark `id`, with its tasks and its benchmark runs, `None` where
/// there is no such benchmark.
pub async fn benchmark_shown(
    _: &Permit<Read, impl Holder>,
    sources: &Sources,
    id: BenchmarkId,
) -> Result<Option<BenchmarkShown>> {
    benchmarks(sources).show(id).await
}

/// Task `id` as it was when it was removed, `None` where no such task was
/// removed: what Benchmark says of it once.
pub async fn removed_task(
    _: &Permit<Read>,
    sources: &Sources,
    id: TaskId,
) -> Result<Option<RemovedTask>> {
    benchmarks(sources).removed_task(id).await
}

/// Task `id`, with its benchmark and what its directory gives of it,
/// `None` where there is no such task.
pub async fn task_shown(
    _: &Permit<Read>,
    sources: &Sources,
    id: TaskId,
) -> Result<Option<TaskShown>> {
    benchmarks(sources).task(id).await
}

/// Benchmark run `id` as it is kept, `None` where there is no such
/// benchmark run.
pub async fn benchmark_run_record(
    _: &Permit<Read>,
    sources: &Sources,
    id: BenchmarkRunId,
) -> Result<Option<BenchmarkRunRecord>> {
    benchmark_runs(sources).show(id).await
}

/// The output of the trial of benchmark run `id` that is `repetition` of
/// task `task` under `configuration`.
pub fn trial_output_dir(
    _: &Permit<Read>,
    sources: &Sources,
    id: BenchmarkRunId,
    configuration: ConfigurationId,
    task: TaskId,
    repetition: NonZeroU32,
) -> PathBuf {
    benchmark_runs(sources).output_dir(id, configuration, task, repetition)
}

/// Makes the benchmark `name` of `target`.
///
/// # Errors
///
/// When the name is taken; for a target that is a stage, before `serve`'s
/// first poll and when the stage is no agent stage or group of the pipeline
/// that `serve` last could use; and when the benchmark cannot be written.
pub async fn create_benchmark(
    permit: &Permit<Act, impl Holder>,
    sources: &Sources,
    name: &Name,
    target: &Target,
) -> Result<Benchmark, CreateError> {
    let made = make_benchmark(sources, name, target).await;
    let how = Ended::of(&made);
    let changed = match &made {
        Ok(benchmark) => format!(
            "benchmark {} named {name} of {}",
            benchmark.id,
            target.words()
        ),
        Err(_) => format!("a benchmark named {name} of {}", target.words()),
    };
    logged(permit.holder(), Action::CreateBenchmark, &changed, how);
    made
}

/// [`create_benchmark`], but for the log: refused by the first refusal that
/// fits, a name another benchmark has first.
async fn make_benchmark(
    sources: &Sources,
    name: &Name,
    target: &Target,
) -> Result<Benchmark, CreateError> {
    let benchmarks = benchmarks(sources);
    if benchmarks
        .named(name)
        .await
        .map_err(MakeError::from)?
        .is_some()
    {
        return Err(MakeError::Taken(name.clone()).into());
    }
    if let Target::Stage(stage) = target {
        if sources.served.borrow().is_none() {
            return Err(CreateError::NotPolled);
        }
        if !stages_served(sources).contains(stage) {
            return Err(CreateError::NoSuchStage(stage.clone()));
        }
    }
    Ok(benchmarks.make(name, target).await?)
}

/// Renames benchmark `id` to `name`.
///
/// # Errors
///
/// When there is no such benchmark, the name is taken, or the change cannot
/// be written.
pub async fn edit_benchmark(
    permit: &Permit<Act, impl Holder>,
    sources: &Sources,
    id: BenchmarkId,
    name: &Name,
) -> Result<(), RenameError> {
    let renamed = benchmarks(sources).rename(id, name).await;
    let how = Ended::of(&renamed);
    logged(
        permit.holder(),
        Action::EditBenchmark,
        &format!("benchmark {id}, renamed to {name}"),
        how,
    );
    renamed
}

/// Changes task `task` of benchmark `benchmark` as `change` says.
///
/// # Errors
///
/// When there is no such benchmark or task, the name is taken in the
/// benchmark, or the change cannot be written.
pub async fn edit_task(
    permit: &Permit<Act, impl Holder>,
    sources: &Sources,
    benchmark: BenchmarkId,
    task: TaskId,
    change: &TaskChange,
) -> Result<(), EditTaskError> {
    let changed = benchmarks(sources).edit_task(benchmark, task, change).await;
    let how = Ended::of(&changed);
    logged(
        permit.holder(),
        Action::EditTask,
        &format!("task {task} of benchmark {benchmark}"),
        how,
    );
    changed
}

/// Removes task `task` from benchmark `benchmark`, and gives its name.
///
/// # Errors
///
/// When there is no such benchmark or task, or the removal cannot be
/// written.
pub async fn remove_task(
    permit: &Permit<Act, impl Holder>,
    sources: &Sources,
    benchmark: BenchmarkId,
    task: TaskId,
) -> Result<Name, RemoveError> {
    let removed = benchmarks(sources).remove_task(benchmark, task).await;
    let how = Ended::of(&removed);
    let changed = match &removed {
        Ok(name) => format!("task {task} named {name} of benchmark {benchmark}"),
        Err(_) => format!("task {task} of benchmark {benchmark}"),
    };
    logged(permit.holder(), Action::RemoveTask, &changed, how);
    removed
}

/// Launches a benchmark run on benchmark `benchmark` with `configurations`
/// and `repetitions`, on the repository's files on its default branch as
/// they are now, and tells `serve` so.
///
/// # Errors
///
/// Before `serve`'s first poll, before anything else; when the repository's
/// files cannot be read, when Linewright cannot use the pipeline of a
/// configuration's trials, and as [`BenchmarkRuns::launch`].
pub async fn run_benchmark(
    permit: &Permit<Act, impl Holder>,
    sources: &Sources,
    benchmark: BenchmarkId,
    configurations: Vec<(Name, Configuration)>,
    repetitions: Repetitions,
) -> Result<Launched, LaunchRefusal> {
    let launched = launch(sources, benchmark, configurations, repetitions).await;
    if launched.is_ok() {
        sources.benchmark_runs.changed();
    }
    let how = Ended::of(&launched);
    let changed = match &launched {
        Ok(launched) => format!(
            "benchmark run {} on benchmark {benchmark}, of {} trials",
            launched.id, launched.trials
        ),
        Err(_) => format!("a benchmark run on benchmark {benchmark}"),
    };
    logged(permit.holder(), Action::RunBenchmark, &changed, how);
    launched
}

/// [`run_benchmark`], but for the log.
async fn launch(
    sources: &Sources,
    benchmark: BenchmarkId,
    configurations: Vec<(Name, Configuration)>,
    repetitions: Repetitions,
) -> Result<Launched, LaunchRefusal> {
    let pipeline = repository_files(sources).await?;
    for (name, configuration) in &configurations {
        if let Err(refused) = configuration.check_over(&pipeline) {
            return Err(LaunchRefusal::Configuration {
                name: name.clone(),
                errors: refused.errors(),
            });
        }
    }
    benchmark_runs(sources)
        .launch(
            benchmark,
            configurations,
            &pipeline,
            repetitions,
            sources.clock.now(),
        )
        .await
}

/// The repository's files of Linewright's on its default branch, as they
/// are now.
///
/// # Errors
///
/// Before `serve`'s first poll, which reads the store, and when they cannot
/// be read.
async fn repository_files(sources: &Sources) -> Result<FilesRead, LaunchRefusal> {
    let served = sources.served.borrow().clone();
    let served = served.ok_or(LaunchRefusal::NotPolled)?;
    let (_, read) = RepoLayer::read_with_files(served.store(), served.default_branch())
        .await
        .context("reading Linewright's files in the repository")?;
    Ok(read)
}

/// Why a benchmark run on configurations in directories was not launched.
#[derive(Debug, thiserror::Error)]
pub enum LaunchOfDirsRefusal {
    #[error("the configuration {name} cannot be used: {refusal}")]
    Configuration {
        name: Name,
        refusal: ConfigurationRefusal,
    },
    #[error(transparent)]
    Launch(#[from] LaunchRefusal),
}

/// Launches a benchmark run on benchmark `benchmark` with the
/// configurations in the directories `dirs`, each read as
/// [`Configuration::read`] reads it, and `repetitions`, as
/// [`run_benchmark`] does, giving the benchmark with what was launched.
///
/// # Errors
///
/// When there is no such benchmark, then when a configuration cannot be
/// used, before anything is written; and as [`run_benchmark`].
pub async fn run_benchmark_of_dirs(
    permit: &Permit<Act, impl Holder>,
    sources: &Sources,
    benchmark: BenchmarkId,
    dirs: Vec<(Name, PathBuf)>,
    repetitions: Repetitions,
) -> Result<(Benchmark, Launched), LaunchOfDirsRefusal> {
    let refused = |refusal: LaunchOfDirsRefusal| {
        let changed = format!("a benchmark run on benchmark {benchmark}");
        let how = match &refusal {
            LaunchOfDirsRefusal::Launch(LaunchRefusal::Failed(e)) => Ended::Failed(e),
            refusal @ (LaunchOfDirsRefusal::Configuration { .. }
            | LaunchOfDirsRefusal::Launch(_)) => Ended::Refused(refusal),
        };
        logged(permit.holder(), Action::RunBenchmark, &changed, how);
        refusal
    };
    let found = match benchmarks(sources).find(benchmark).await {
        Ok(Some(found)) => found,
        Ok(None) => return Err(refused(LaunchRefusal::NoSuchBenchmark(benchmark).into())),
        Err(e) => return Err(refused(LaunchRefusal::Failed(e).into())),
    };
    let mut configurations = Vec::with_capacity(dirs.len());
    for (name, dir) in dirs {
        match Configuration::read(&dir) {
            Ok(configuration) => configurations.push((name, configuration)),
            Err(refusal) => {
                return Err(refused(LaunchOfDirsRefusal::Configuration {
                    name,
                    refusal,
                }));
            }
        }
    }
    let launched = run_benchmark(permit, sources, benchmark, configurations, repetitions).await?;
    Ok((found, launched))
}

/// Renames configuration `configuration` of benchmark run `id` to `name`.
///
/// # Errors
///
/// As [`BenchmarkRuns::rename_configuration`].
pub async fn edit_configuration(
    permit: &Permit<Act, impl Holder>,
    sources: &Sources,
    id: BenchmarkRunId,
    configuration: ConfigurationId,
    name: &Name,
) -> Result<(), RenameConfigurationError> {
    let renamed = benchmark_runs(sources)
        .rename_configuration(id, configuration, name)
        .await;
    let how = Ended::of(&renamed);
    logged(
        permit.holder(),
        Action::EditConfiguration,
        &format!("configuration {configuration} of benchmark run {id}, renamed to {name}"),
        how,
    );
    renamed
}

/// Cancels benchmark run `id`, and tells `serve` so.
///
/// # Errors
///
/// When there is no such benchmark run, it has ended, or the change cannot
/// be written.
pub async fn cancel_benchmark_run(
    permit: &Permit<Act, impl Holder>,
    sources: &Sources,
    id: BenchmarkRunId,
) -> Result<(), CancelRefusal> {
    let cancelled = benchmark_runs(sources)
        .cancel(id, sources.clock.now())
        .await;
    if cancelled.is_ok() {
        sources.benchmark_runs.changed();
    }
    let how = Ended::of(&cancelled);
    logged(
        permit.holder(),
        Action::CancelBenchmarkRun,
        &format!("benchmark run {id}"),
        how,
    );
    cancelled
}

impl Ending for MakeError {
    fn failure(&self) -> Option<&anyhow::Error> {
        match self {
            MakeError::Taken(_) => None,
            MakeError::Failed(e) => Some(e),
        }
    }
}

impl Ending for CreateError {
    fn failure(&self) -> Option<&anyhow::Error> {
        match self {
            CreateError::NotPolled | CreateError::NoSuchStage(_) => None,
            CreateError::Make(made) => made.failure(),
        }
    }
}

impl Ending for RenameError {
    fn failure(&self) -> Option<&anyhow::Error> {
        match self {
            RenameError::NoSuchBenchmark(_) | RenameError::Taken(_) => None,
            RenameError::Failed(e) => Some(e),
        }
    }
}

impl Ending for EditTaskError {
    fn failure(&self) -> Option<&anyhow::Error> {
        match self {
            EditTaskError::NoSuchBenchmark(_)
            | EditTaskError::NoSuchTask { .. }
            | EditTaskError::Taken { .. } => None,
            EditTaskError::Failed(e) => Some(e),
        }
    }
}

impl Ending for RemoveError {
    fn failure(&self) -> Option<&anyhow::Error> {
        match self {
            RemoveError::NoSuchBenchmark(_) | RemoveError::NoSuchTask { .. } => None,
            RemoveError::Failed(e) => Some(e),
        }
    }
}

impl Ending for LaunchRefusal {
    fn failure(&self) -> Option<&anyhow::Error> {
        match self {
            LaunchRefusal::NotPolled
            | LaunchRefusal::NoSuchBenchmark(_)
            | LaunchRefusal::NoTasks(_)
            | LaunchRefusal::DuplicateConfiguration(_)
            | LaunchRefusal::Configuration { .. } => None,
            LaunchRefusal::Failed(e) => Some(e),
        }
    }
}

impl Ending for RenameConfigurationError {
    fn failure(&self) -> Option<&anyhow::Error> {
        match self {
            RenameConfigurationError::NoSuchBenchmarkRun(_)
            | RenameConfigurationError::NoSuchConfiguration { .. }
            | RenameConfigurationError::AsIs
            | RenameConfigurationError::Taken(_) => None,
            RenameConfigurationError::Failed(e) => Some(e),
        }
    }
}

impl Ending for CancelRefusal {
    fn failure(&self) -> Option<&anyhow::Error> {
        match self {
            CancelRefusal::NoSuchBenchmarkRun(_) | CancelRefusal::NotOpen { .. } => None,
            CancelRefusal::Failed(e) => Some(e),
        }
    }
}
