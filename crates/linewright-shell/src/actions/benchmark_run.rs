//! The action that shows a benchmark run, and what it shows.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use schemars::JsonSchema;
use serde::Serialize;
use tracing::warn;

use super::benchmarks::{benchmark_run_record, trial_output_dir};
use crate::access::{Permit, Read};
use crate::api::Sources;
use crate::trial::{self, scorer};
use linewright_core::benchmarks::results::Results;
use linewright_core::domain::Timestamp;
use linewright_core::phrase::Status;
use linewright_core::pipeline::{FilesRead, PIPELINE_FILE, Stage, StageName, check_pipeline};
use linewright_core::results::Leak;
use linewright_core::task::Target;
use linewright_db::benchmarks::{
    BenchmarkOfRun, BenchmarkRunAnswer, BenchmarkRunId, BenchmarkRunRecord, BenchmarkRunState,
    ConfigurationAnswer, ConfigurationId, KeyedTrialAnswer, RunTask, Shown, TaskId, TrialShown,
    TrialState, keyed_trials,
};

/// A benchmark run as its screen shows it, with the names `benchmark-run
/// show --json` gives the same facts.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct BenchmarkRunScreen {
    pub id: BenchmarkRunId,
    pub benchmark: BenchmarkOfRun,
    pub target: Target,
    pub launched_at: Timestamp,
    /// When it ended or was cancelled, if it has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<Timestamp>,
    /// Its state, with what it waits for while it waits.
    #[serde(flatten)]
    pub shown: Shown,
    /// From its launch to its end, or up to now while it is open.
    pub duration_seconds: u64,
    pub repetitions: NonZeroU32,
    /// In the order of the benchmark at its launch.
    pub tasks: Vec<RunTask>,
    /// In the order of their IDs, `as-is` first.
    pub configurations: Vec<ConfigurationAnswer>,
    /// Every trial, in the order they start.
    pub trials: Vec<TrialScreen>,
    pub results: Results,
    /// Whether its target is a group in the pipeline of at least one of
    /// its configurations.
    #[serde(skip)]
    pub targets_a_group: bool,
}

impl BenchmarkRunScreen {
    /// Whether it is kept as open, neither ended nor cancelled, whatever
    /// `serve` shows of it.
    pub fn open(&self) -> bool {
        self.ended_at.is_none()
    }
}

/// A trial of a benchmark run.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct TrialScreen {
    #[serde(flatten)]
    pub trial: KeyedTrialAnswer,
    /// The name of its state on the screen, such as "pass" or "no score".
    pub status: &'static str,
    /// What the scorer said of its score, or its reason for none.
    #[serde(flatten)]
    pub said: Option<TrialSaid>,
    /// What its status shows as.
    #[serde(skip)]
    pub shows_as: Status,
    /// Whether its run's transcript has started.
    #[serde(skip)]
    pub run_began: bool,
    /// Whether its scorer's transcript has started.
    #[serde(skip)]
    pub scorer_began: bool,
}

/// What a trial's details say besides its score's verdicts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum TrialSaid {
    /// The scorer's reasoning on its score, as its output holds it.
    Reasoning {
        correctness_reasoning: String,
        leak_reasoning: String,
        /// The tool calls that show a leak the scorer found.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        leak_calls: Vec<String>,
    },
    /// Its reason for no score, such as "No score. The build of its
    /// environment failed."
    NoScore { no_score: String },
}

impl BenchmarkRunScreen {
    /// Its trials of task `task` under configuration `configuration`, in
    /// the order they start.
    pub fn trials_of(&self, task: TaskId, configuration: ConfigurationId) -> Vec<&TrialScreen> {
        self.trials
            .iter()
            .filter(|trial| trial.trial.task == task && trial.trial.configuration == configuration)
            .collect()
    }
}

/// How benchmark run `record` shows: an open one as `serve` last showed it.
pub fn shown_of(sources: &Sources, record: &BenchmarkRunRecord) -> Shown {
    let served = sources
        .benchmark_runs
        .shown()
        .benchmark_runs
        .get(&record.id)
        .cloned();
    Shown::of(record.state, served)
}

/// Benchmark run `id` as its screen shows it now, `None` where there is no
/// such benchmark run; what the trials' outputs hold read through
/// `outputs`.
pub async fn get_benchmark_run(
    permit: &Permit<Read>,
    sources: &Sources,
    id: BenchmarkRunId,
    outputs: &Outputs,
) -> Result<Option<BenchmarkRunScreen>> {
    let Some(record) = benchmark_run_record(permit, sources, id).await? else {
        return Ok(None);
    };
    let BenchmarkRunAnswer {
        id: _,
        benchmark,
        target,
        launched_at,
        ended_at,
        shown,
        repetitions,
        tasks,
        configurations,
        trials: _,
        results,
    } = BenchmarkRunAnswer::new(&record, shown_of(sources, &record));
    let trials = keyed_trials(&record)
        .into_iter()
        .map(|(state, trial)| {
            let output = trial_output_dir(
                permit,
                sources,
                id,
                trial.configuration,
                trial.task,
                trial.repetition,
            );
            let reasoning = state.score().and_then(|_| outputs.reasoning(&output));
            trial_screen(
                record.state,
                state,
                trial,
                outputs.began(&output),
                reasoning.as_deref(),
            )
        })
        .collect();
    let targets_a_group = targets_a_group(sources, &record, &target);
    Ok(Some(BenchmarkRunScreen {
        targets_a_group,
        id,
        benchmark,
        target,
        launched_at,
        ended_at,
        shown,
        duration_seconds: record.duration(sources.clock.now()).as_secs(),
        repetitions,
        tasks,
        configurations,
        trials,
        results,
    }))
}

/// Whether `target`, the target of the benchmark run `record`, is a group in
/// the pipeline of at least one of its configurations: the repository's
/// files as the benchmark run kept them, with the configuration's in their
/// place but for `as-is`. Files that cannot be read are logged, and hold no
/// group.
fn targets_a_group(sources: &Sources, record: &BenchmarkRunRecord, target: &Target) -> bool {
    let Target::Stage(stage) = target else {
        return false;
    };
    let runs = super::benchmarks::benchmark_runs(sources);
    let kept = match crate::benchmarks::pipeline(&runs, record.id) {
        Ok(kept) => kept.unwrap_or_else(|| FilesRead::new([])),
        Err(e) => {
            warn!(benchmark_run = %record.id, error = format!("{e:#}"), "reading the repository's files of a benchmark run failed");
            return false;
        }
    };
    let pipelines: Vec<FilesRead> = (0..record.configurations.len())
        .filter_map(|place| {
            let id = ConfigurationId::of_place(place);
            if id == ConfigurationId::AS_IS {
                return Some(kept.clone());
            }
            let dir = runs.configuration_dir(record.id, id);
            match trial::Configuration::read(&dir) {
                Ok(configuration) => Some(configuration.over(&kept)),
                Err(e) => {
                    warn!(benchmark_run = %record.id, error = %e, "reading a configuration of a benchmark run failed");
                    None
                }
            }
        })
        .collect();
    is_group_in_any(stage, &pipelines)
}

/// Whether `stage` is a group in the pipeline that any of `pipelines`, each
/// Linewright's files, holds; a pipeline file that does not check holds
/// none.
fn is_group_in_any(stage: &StageName, pipelines: &[FilesRead]) -> bool {
    pipelines.iter().any(|files| {
        let text = files
            .get(PIPELINE_FILE)
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
        text.and_then(|text| check_pipeline(Some(&text)).ok())
            .is_some_and(|pipeline| matches!(pipeline.stage(stage), Some(Stage::Group(_))))
    })
}

/// `trial`, kept as `state`, of a benchmark run kept as `benchmark_run`,
/// with whether its output `began` and what its scorer said of its score,
/// `reasoning`.
fn trial_screen(
    benchmark_run: BenchmarkRunState,
    state: &TrialState,
    trial: KeyedTrialAnswer,
    began: bool,
    reasoning: Option<&Reasoning>,
) -> TrialScreen {
    let shown = TrialShown::of(benchmark_run, state);
    let said = match (reasoning, shown.reason()) {
        (Some(reasoning), _) => Some(reasoning.said()),
        (None, reason) => reason.map(|no_score| TrialSaid::NoScore { no_score }),
    };
    TrialScreen {
        status: shown.name(),
        said,
        shows_as: shown.status(),
        run_began: began && !state.run_never_started(),
        scorer_began: began && state.scorer_began(),
        trial,
    }
}

/// What the trials' outputs hold that a benchmark run's screen shows, by
/// output, as read
/// once it holds it: that an output has begun, and the scorers' reasoning
/// of a scored trial, whose score is never replaced.
#[derive(Clone, Default)]
pub struct Outputs(Arc<Mutex<HashMap<PathBuf, OutputRead>>>);

#[derive(Clone, Default)]
struct OutputRead {
    began: bool,
    score: Score,
}

/// What an output's score gave the screen.
#[derive(Clone, Default)]
enum Score {
    #[default]
    Unread,
    /// The scorers' reasoning, or none where the output holds no score
    /// that reads.
    Read(Option<Arc<Reasoning>>),
}

/// What a scorer said of a trial: its reasoning on its correctness, and
/// on a leak, with the tool calls that show one it found.
struct Reasoning {
    correctness: String,
    leak: Leak,
}

impl Reasoning {
    fn said(&self) -> TrialSaid {
        let (leak_reasoning, leak_calls) = match &self.leak {
            Leak::None { reasoning } => (reasoning.clone(), vec![]),
            Leak::Found { reasoning, calls } => (
                reasoning.clone(),
                calls.iter().map(str::to_string).collect(),
            ),
        };
        TrialSaid::Reasoning {
            correctness_reasoning: self.correctness.clone(),
            leak_reasoning,
            leak_calls,
        }
    }
}

impl Outputs {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<PathBuf, OutputRead>> {
        self.0.lock().expect("the outputs' lock is not poisoned")
    }

    /// Whether the output in `dir` has begun.
    fn began(&self, dir: &Path) -> bool {
        let mut read = self.lock();
        let output = read.entry(dir.to_path_buf()).or_default();
        if !output.began {
            output.began = trial::began(dir);
        }
        output.began
    }

    /// The reasoning of the score the output in `dir` of a scored
    /// trial holds, if it holds one that reads; one that does not read is
    /// logged.
    fn reasoning(&self, dir: &Path) -> Option<Arc<Reasoning>> {
        let mut read = self.lock();
        let output = read.entry(dir.to_path_buf()).or_default();
        if let Score::Read(reasoning) = &output.score {
            return reasoning.clone();
        }
        let reasoning = match scorer::read(dir) {
            Ok(kept) => kept.map(|kept| {
                Arc::new(Reasoning {
                    correctness: kept.correctness.reasoning,
                    leak: kept.leak,
                })
            }),
            Err(e) => {
                warn!(output = %dir.display(), error = format!("{e:#}"), "reading a score failed");
                None
            }
        };
        output.score = Score::Read(reasoning.clone());
        reasoning
    }
}
