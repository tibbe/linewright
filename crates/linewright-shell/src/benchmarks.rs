//! Shell operations for benchmarks and benchmark runs combining SQLite records
//! (`linewright_db::benchmarks`) with task, pipeline, and configuration files on
//! disk.

use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};

pub use linewright_core::benchmarks::*;
use linewright_core::domain::Timestamp;
use linewright_core::name::Name;
use linewright_core::pipeline::FilesRead;
use linewright_core::task;
use linewright_db::benchmarks::runs::{CONFIGURATIONS, KEPT, PIPELINE};
pub use linewright_db::benchmarks::{BenchmarkRuns, Benchmarks};

use crate::task as task_io;
use crate::tree;
use crate::trial::{self, Configuration};

/// Shows `id` with its tasks' criteria read from disk.
pub async fn show(benchmarks: &Benchmarks, id: BenchmarkId) -> Result<Option<BenchmarkShown>> {
    benchmarks.show_with(id, task_io::read_criteria).await
}

/// Shows task `id` with its facts and criteria read from disk.
pub async fn show_task(benchmarks: &Benchmarks, id: TaskId) -> Result<Option<TaskShown>> {
    benchmarks
        .task_with(id, task_io::read_facts, task_io::read_criteria)
        .await
}

/// Edits task `task` of `benchmark`, replacing its criteria file when needed.
pub async fn edit_task(
    benchmarks: &Benchmarks,
    benchmark: BenchmarkId,
    task: TaskId,
    change: &TaskChange,
) -> Result<(), EditTaskError> {
    benchmarks
        .edit_task_with(
            benchmark,
            task,
            change,
            task_io::replace_criteria,
            super::task::ReplacedCriteria::put_back,
        )
        .await
}

/// Reads the pipeline files kept for benchmark run `id`.
pub fn pipeline(runs: &BenchmarkRuns, id: BenchmarkRunId) -> Result<Option<FilesRead>> {
    trial::kept_files(&runs.dir(id).join(KEPT).join(PIPELINE))
}

/// Keeps `read` as the pipeline files for benchmark run `id`, unless kept already.
pub fn keep_pipeline(
    runs: &BenchmarkRuns,
    id: BenchmarkRunId,
    read: &FilesRead,
) -> Result<FilesRead> {
    let kept = runs.dir(id).join(KEPT);
    let building = tempfile::Builder::new()
        .prefix(".pipeline-")
        .tempdir_in(&kept)
        .with_context(|| format!("making a directory in {}", kept.display()))?;
    trial::keep_files(building.path(), read.iter())?;
    let renamed = rustix::fs::renameat_with(
        rustix::fs::CWD,
        building.path(),
        rustix::fs::CWD,
        kept.join(PIPELINE),
        rustix::fs::RenameFlags::NOREPLACE,
    );
    match renamed {
        Ok(()) => {
            let _moved = building.keep();
        }
        Err(rustix::io::Errno::EXIST | rustix::io::Errno::NOTEMPTY) => {}
        Err(e) => {
            return Err(anyhow::Error::from(std::io::Error::from(e))
                .context("keeping the repository's files"));
        }
    }
    pipeline(runs, id)?.context("the repository's files were kept, and are gone")
}

/// Marks interrupted trials in `runs` using what their outputs recorded.
pub async fn interrupted(runs: &BenchmarkRuns) -> Result<()> {
    runs.interrupted_with(trial::kept_spent).await
}

#[derive(PartialEq, Eq)]
struct TaskDir {
    dev: u64,
    ino: u64,
    criteria: Option<(u64, i64, i64)>,
}

impl TaskDir {
    fn of(dir: &Path) -> Result<TaskDir> {
        let meta = std::fs::symlink_metadata(dir)
            .with_context(|| format!("looking at {}", dir.display()))?;
        let criteria = std::fs::symlink_metadata(dir.join(task::CRITERIA_FILE))
            .ok()
            .map(|c| (c.ino(), c.mtime(), c.mtime_nsec()));
        Ok(TaskDir {
            dev: meta.dev(),
            ino: meta.ino(),
            criteria,
        })
    }
}

fn kept_task(dir: &Path, task: TaskId) -> PathBuf {
    dir.join(KEPT).join(task::TASKS).join(task.to_string())
}

fn kept_configuration(dir: &Path, configuration: ConfigurationId) -> PathBuf {
    dir.join(KEPT)
        .join(CONFIGURATIONS)
        .join(configuration.to_string())
}

/// Stages task/pipeline/configuration copies on disk and launches a benchmark run.
pub async fn launch(
    runs: &BenchmarkRuns,
    benchmark: BenchmarkId,
    configurations: Vec<(Name, Configuration)>,
    pipeline_files: &FilesRead,
    repetitions: Repetitions,
    at: Timestamp,
) -> Result<Launched, LaunchRefusal> {
    let custom_names: Vec<Name> = configurations
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let (_found, tasks) = runs.check_launch(benchmark, &custom_names).await?;
    let launching = format!("launching a benchmark run on the benchmark {benchmark}");
    let benchmark_runs_dir = runs.database().work_dir().join(BENCHMARK_RUNS);
    std::fs::create_dir_all(&benchmark_runs_dir)
        .with_context(|| format!("making {}", benchmark_runs_dir.display()))
        .context(launching.clone())?;
    let dir = tempfile::Builder::new()
        .prefix(".launching-")
        .tempdir_in(&benchmark_runs_dir)
        .context(launching.clone())?;
    let tasks_dir = runs.database().work_dir().join(task::TASKS);
    let mut copied = Vec::with_capacity(tasks.len());
    for &task in &tasks {
        let from = tasks_dir.join(task.to_string());
        let before = TaskDir::of(&from).context(launching.clone())?;
        tree::copy(&from, &kept_task(dir.path(), task))
            .await
            .with_context(|| format!("copying the task {task} from {}", from.display()))
            .context(launching.clone())?;
        copied.push(before);
    }
    trial::keep_files(&dir.path().join(KEPT).join(PIPELINE), pipeline_files.iter())
        .context("keeping the repository's files")
        .context(launching.clone())?;
    let as_is = kept_configuration(dir.path(), ConfigurationId::AS_IS);
    std::fs::create_dir_all(&as_is)
        .with_context(|| format!("making {}", as_is.display()))
        .context(launching.clone())?;
    let after_as_is = (1..).map(ConfigurationId::of_place);
    for (id, (name, configuration)) in after_as_is.zip(&configurations) {
        configuration
            .keep(&kept_configuration(dir.path(), id))
            .with_context(|| format!("copying the configuration {name}"))
            .context(launching.clone())?;
    }
    let configuration_names: Vec<Name> = std::iter::once(as_is_name())
        .chain(configurations.into_iter().map(|(name, _)| name))
        .collect();
    runs.keep_launched(
        benchmark,
        &tasks,
        &configuration_names,
        repetitions,
        at,
        dir.path(),
        || {
            tasks.iter().zip(&copied).all(|(task, before)| {
                TaskDir::of(&tasks_dir.join(task.to_string())).ok().as_ref() == Some(before)
            })
        },
    )
    .await
    .map_err(|e| e.context(launching).into())
}
