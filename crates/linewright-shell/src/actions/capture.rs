//! Capturing a run as a task, and what a screen reads to offer it.

use tracing::warn;

use super::benchmarks::{benchmarks, task_taken};
use super::{Action, Ended, logged};
use crate::access::{Act, Holder, Permit, Read};
use crate::api::Sources;
use crate::task::{self, BenchmarkChoice, CapturableRun, CaptureError, Criteria, Refusal, Target};
use linewright_core::benchmarks::KeptTask;
use linewright_core::name::Name;
use linewright_core::pipeline::StageName;
use linewright_core::runs::RunId;

/// Run `run`, if it can be captured, or why not.
pub async fn capturable_run(
    _: &Permit<Read>,
    sources: &Sources,
    run: &RunId,
) -> Result<CapturableRun, CaptureError> {
    task::capturable_run(&sources.runs, run).await
}

/// The agent stages and groups that run `run` went through, at any depth,
/// in the order it first came to each, `None` for a run that does not
/// exist.
///
/// # Errors
///
/// When the run's record cannot be read.
pub async fn stages_of_run(
    _: &Permit<Read>,
    sources: &Sources,
    run: RunId,
) -> anyhow::Result<Option<Vec<StageName>>> {
    Ok(sources
        .runs
        .get(run)
        .await?
        .as_ref()
        .map(task::stages_gone_through))
}

/// The runs that can be captured into the benchmark `benchmark`, whose
/// target is `target`, latest first. Runs that do not read are logged and
/// left out.
pub async fn capturable_runs(
    _: &Permit<Read>,
    sources: &Sources,
    target: &Target,
    benchmark: &Name,
) -> Vec<RunId> {
    let mut recorded = match sources.runs.read().await {
        Ok(recorded) => recorded,
        Err(e) => {
            warn!(error = format!("{e:#}"), "reading the runs failed");
            return vec![];
        }
    };
    recorded.sort_by_key(|run| std::cmp::Reverse(run.started_at));
    let mut runs = vec![];
    for id in recorded.into_iter().map(|run| run.id) {
        match task::capturable_for(&sources.runs, id, target, benchmark).await {
            Ok(()) => runs.push(id),
            Err(e) if e.refusal() == Refusal::Failed => {
                warn!(run = %id, error = e.why(), "reading whether a run can be captured failed");
            }
            Err(_) => {}
        }
    }
    runs
}

/// Why a run was not captured.
#[derive(Debug, thiserror::Error)]
pub enum AddTaskError {
    /// `serve` has not polled yet.
    #[error("Linewright can't capture a run before its first poll.")]
    NotPolled,
    /// A new benchmark of a stage that is no agent stage or group of the
    /// pipeline that `serve` last could use.
    #[error("The pipeline has no agent stage or group named {0}.")]
    NoSuchStage(StageName),
    /// The capture was refused or failed for `error`, as `why` says of it,
    /// redacted.
    #[error("{why}")]
    Capture { error: CaptureError, why: String },
}

impl AddTaskError {
    /// Its message. A refusal the spec gives no message keeps the capture's own
    /// wording.
    pub fn said(&self) -> String {
        let AddTaskError::Capture { error, why } = self else {
            return self.to_string();
        };
        match error {
            CaptureError::Taken { task, benchmark } => task_taken(task, benchmark),
            CaptureError::OtherStage {
                run,
                stage,
                benchmark,
            } => format!(
                "Run {run} did not go through {stage}, and {benchmark} contains tasks for {stage}."
            ),
            CaptureError::NoInput(run) => format!("Run {run} recorded no input."),
            CaptureError::LacksSession(run) => {
                format!("The record of run {run} lacks its session.")
            }
            CaptureError::NoSuchRun(run) => no_such_run(run),
            CaptureError::BenchmarkTaken(taken) => taken.to_string(),
            CaptureError::NoSuchBenchmark(_) | CaptureError::Failed(_) => why.clone(),
        }
    }
}

/// The refusal of a capture of run `run`, which does not exist.
pub fn no_such_run(run: &impl std::fmt::Display) -> String {
    format!("No such run {run}.")
}

/// Captures run `run` as the task `name`, with `criteria` as what a good
/// result is, into the benchmark `choice`, with the store `serve` holds.
///
/// # Errors
///
/// Before `serve`'s first poll, and as [`task::capturable`] and
/// [`task::capture`], and, into a new benchmark of a stage, as
/// [`super::create_benchmark`] refuses that stage.
pub async fn add_task(
    permit: &Permit<Act, impl Holder>,
    sources: &Sources,
    run: &RunId,
    choice: &BenchmarkChoice,
    name: &Name,
    criteria: &Criteria,
) -> Result<KeptTask, AddTaskError> {
    let changed = format!("run {run}, as the task {name}");
    let Some(served) = sources.served.borrow().clone() else {
        let refused = AddTaskError::NotPolled;
        logged(
            permit.holder(),
            Action::AddTask,
            &changed,
            Ended::Refused(&refused),
        );
        return Err(refused);
    };
    if let BenchmarkChoice::New {
        target: Target::Stage(stage),
        ..
    } = choice
        && !super::benchmarks::stages_served(sources).contains(stage)
    {
        let refused = AddTaskError::NoSuchStage(stage.clone());
        logged(
            permit.holder(),
            Action::AddTask,
            &changed,
            Ended::Refused(&refused),
        );
        return Err(refused);
    }
    let benchmarks = benchmarks(sources);
    let captured = match task::capturable(&sources.runs, &benchmarks, run, name, choice).await {
        Ok(capturable) => task::capture(served.store(), capturable, criteria, &benchmarks).await,
        Err(e) => Err(e),
    };
    match captured {
        Ok(kept) => {
            let kept_as = format!(
                "run {run}, as the task {} named {name} in benchmark {}",
                kept.id, kept.benchmark.id
            );
            logged(permit.holder(), Action::AddTask, &kept_as, Ended::Done);
            Ok(kept)
        }
        Err(error) => {
            let why = served.redaction().apply(&error.why());
            let how = match error.refusal() {
                Refusal::NoSuch | Refusal::Refused => Ended::Refused(&why),
                Refusal::Failed => Ended::Failed(&why),
            };
            logged(permit.holder(), Action::AddTask, &changed, how);
            Err(AddTaskError::Capture { error, why })
        }
    }
}
