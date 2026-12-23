//! The trials and scorers of benchmark runs in flight under `serve`: each step
//! starts as the plan says, and each of its trial's changes is recorded.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, anyhow};
use tokio::task::{Id, JoinError, JoinSet};
use tracing::{error, info, warn};

use super::plan::{Gate, Step, plan};
use crate::factory::FactoryConfig;
use crate::runs::{Ending, OutcomeName};
use crate::session::Cancellation;
use crate::task::Task;
use crate::trial::scorer::{self, ScoreRefusal, ScoreableTrial, ScorerRecord, Unscored};
use crate::trial::{self, Configuration, Output, Refused, Spent, Under, Unrun};
use linewright_core::benchmarks::TrialState;
use linewright_core::clock::Clock;
use linewright_core::engine::Next;
use linewright_core::harness::Harnesses;
use linewright_core::pipeline::FilesRead;
use linewright_core::repo_files::RepoLayer;
use linewright_core::store::Store;
use linewright_core::usage_limit::UsageLimitWaits;
use linewright_db::benchmarks::{
    BenchmarkRunId, BenchmarkRunRecord, BenchmarkRunState, BenchmarkRuns, ConfigurationId,
    ScoreFigures, Shown, TaskId, TrialChange, TrialFigures, TrialRef,
};

/// How the benchmark runs stand, as `serve` shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BenchmarkRunsShown {
    /// Each open benchmark run, as the last plan showed it.
    pub benchmark_runs: BTreeMap<BenchmarkRunId, Shown>,
    /// The trials and scorers in flight.
    pub in_flight: usize,
    pub max_trials: usize,
}

/// A step in flight.
struct InFlight {
    step: Step,
    cancel: Cancellation,
    /// Whether its benchmark run was cancelled, which ends its trial.
    benchmark_run_cancelled: bool,
}

/// A step that ended: the task that ran it, and the change of its trial it
/// makes, or how the task failed.
pub type Finished = Result<(Id, TrialChange), JoinError>;

/// What every step runs with.
#[derive(Clone)]
struct StepContext {
    benchmark_runs: BenchmarkRuns,
    repository: RepositoryFiles,
    clock: Arc<dyn Clock>,
    harnesses: Harnesses,
    config: FactoryConfig,
    usage_limit: UsageLimitWaits,
}

/// Where the repository's files of Linewright's are read from, for a
/// benchmark run that kept none as it was launched.
#[derive(Clone)]
pub struct RepositoryFiles {
    pub store: Arc<dyn Store>,
    pub default_branch: String,
}

impl RepositoryFiles {
    /// The files on the default branch as they are now.
    async fn read(&self) -> Result<FilesRead> {
        let (_, read) = RepoLayer::read_with_files(self.store.as_ref(), &self.default_branch)
            .await
            .context("reading Linewright's files in the repository")?;
        Ok(read)
    }
}

/// The trials and scorers of benchmark runs in flight, at most `max-trials`.
pub struct BenchmarkRunsRunner {
    context: StepContext,
    max_trials: usize,
    steps: JoinSet<TrialChange>,
    /// Each step in flight, by the task that runs it.
    in_flight: HashMap<Id, InFlight>,
    /// The changes of trials that ended but could not be recorded, recorded
    /// again at each tick.
    unrecorded: Vec<(TrialRef, TrialChange)>,
    /// Whether the trials a stop left in flight were taken back
    /// ([`BenchmarkRuns::interrupted`]): nothing starts before.
    taken_back: bool,
    /// Set once a stop cancelled every step: the trials of those that end
    /// are left as they are, for [`BenchmarkRuns::interrupted`] at the next
    /// start.
    stopping: bool,
    shown: BTreeMap<BenchmarkRunId, Shown>,
    /// What each step that was to start does first, once worked out.
    first_steps: HashMap<FirstStepOf, Next>,
}

/// What a step's first session depends on: its trial's task and
/// configuration in its benchmark run, and whether it is the scorer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FirstStepOf {
    benchmark_run: BenchmarkRunId,
    task: TaskId,
    configuration: ConfigurationId,
    scorer: bool,
}

impl BenchmarkRunsRunner {
    /// Runs the steps of `benchmark_runs` with `harnesses` and `config`, a
    /// trial's, at most `max_trials` at once, their sessions' waits for the
    /// usage limit holding runs in `usage_limit`, and records when
    /// each change happens by `clock`.
    pub fn new(
        benchmark_runs: BenchmarkRuns,
        repository: RepositoryFiles,
        clock: Arc<dyn Clock>,
        harnesses: Harnesses,
        config: FactoryConfig,
        max_trials: usize,
        usage_limit: UsageLimitWaits,
    ) -> BenchmarkRunsRunner {
        BenchmarkRunsRunner {
            context: StepContext {
                benchmark_runs,
                repository,
                clock,
                harnesses,
                config,
                usage_limit,
            },
            max_trials,
            steps: JoinSet::new(),
            in_flight: HashMap::new(),
            unrecorded: vec![],
            taken_back: false,
            stopping: false,
            shown: BTreeMap::new(),
            first_steps: HashMap::new(),
        }
    }

    /// Starts what the plan says of the open benchmark runs, each step once
    /// `gate` is open for what it does first, and cancels the steps of the
    /// benchmark runs
    /// cancelled. The first tick first takes back the trials a stop left in
    /// flight, and each records the changes earlier ones could not. What
    /// fails is logged, for the next tick to try again.
    pub async fn tick(&mut self, gate: impl Fn(Next) -> Gate) {
        if self.stopping {
            return;
        }
        if !self.taken_back {
            if let Err(e) = crate::benchmarks::interrupted(&self.context.benchmark_runs).await {
                error!(
                    error = format!("{e:#}"),
                    "taking back the trials a stop interrupted failed"
                );
                return;
            }
            self.taken_back = true;
        }
        for (trial, change) in std::mem::take(&mut self.unrecorded) {
            self.record(trial, change).await;
        }
        let open = match self.context.benchmark_runs.open().await {
            Ok(open) => open,
            Err(e) => {
                error!(
                    error = format!("{e:#}"),
                    "reading the open benchmark runs failed"
                );
                return;
            }
        };
        for step in self.in_flight.values_mut() {
            let benchmark_run = step.step.trial().benchmark_run;
            if !step.benchmark_run_cancelled
                && !open.iter().any(|record| record.id == benchmark_run)
            {
                info!(benchmark_run = %benchmark_run, ?step.step, "its benchmark run was cancelled: stopping a trial or scorer");
                step.benchmark_run_cancelled = true;
                step.cancel.cancel();
            }
        }
        let first_steps = self.first_steps(&open).await;
        let planned = plan(&open, self.in_flight.len(), self.max_trials, |step| {
            gate(first_steps.get(&step).copied().unwrap_or(Next::NoSession))
        });
        for (id, shown) in &planned.shown {
            if *shown == Shown::Ended
                && let Err(e) = self
                    .context
                    .benchmark_runs
                    .end(*id, self.context.clock.now())
                    .await
            {
                error!(
                    error = format!("{e:#}"),
                    "recording a benchmark run's end failed"
                );
            }
        }
        self.shown = planned.shown;
        for step in planned.starts {
            if let Some(record) = open
                .iter()
                .find(|record| record.id == step.trial().benchmark_run)
            {
                self.start(step, record).await;
            }
        }
    }

    /// What each step of `open` that is to start does first: a scorer of
    /// each trial that ran, and each pending trial. A step whose task, files
    /// or configuration cannot be read now, which fails as it starts, starts
    /// no session; it is worked out again at the next tick.
    async fn first_steps(&mut self, open: &[BenchmarkRunRecord]) -> HashMap<Step, Next> {
        let mut first_steps = HashMap::new();
        for record in open {
            for (key, state) in &record.trials {
                let trial = TrialRef {
                    benchmark_run: record.id,
                    key: *key,
                };
                let step = match state {
                    TrialState::Pending => Step::Trial(trial),
                    TrialState::Ran { .. } => Step::Scorer(trial),
                    TrialState::Running | TrialState::Scoring { .. } | TrialState::Ended(_) => {
                        continue;
                    }
                };
                let Some(at) = StepAt::of(record, trial) else {
                    continue;
                };
                let of = FirstStepOf {
                    benchmark_run: record.id,
                    task: at.task,
                    configuration: at.configuration,
                    scorer: matches!(step, Step::Scorer(_)),
                };
                let next = match self.first_steps.get(&of) {
                    Some(next) => Some(*next),
                    None => self.context.first(&at, of.scorer).await,
                };
                if let Some(next) = next {
                    self.first_steps.insert(of, next);
                }
                first_steps.insert(step, next.unwrap_or(Next::NoSession));
            }
        }
        first_steps
    }

    /// Records that `step` of `record` starts, and starts it.
    async fn start(&mut self, step: Step, record: &BenchmarkRunRecord) {
        let trial = step.trial();
        let Some(at) = StepAt::of(record, trial) else {
            error!(
                ?trial,
                "a trial is of a task or a configuration its benchmark run lacks"
            );
            return;
        };
        let starts = match step {
            Step::Trial(_) => TrialChange::RunStarts,
            Step::Scorer(_) => TrialChange::ScorerStarts,
        };
        if let Err(e) = self
            .context
            .benchmark_runs
            .step(&trial, starts, self.context.clock.now())
            .await
        {
            error!(
                error = format!("{e:#}"),
                "starting a trial or scorer failed"
            );
            return;
        }
        let cancel = Cancellation::default();
        let context = self.context.clone();
        let under = Under {
            cancel: cancel.clone(),
            usage_limit: context.usage_limit.clone(),
            clock: context.clock.clone(),
        };
        info!(benchmark_run = %trial.benchmark_run, task = %at.task, configuration = %at.configuration, repetition = trial.key.repetition, ?step, "a step of a benchmark run starts");
        let task = self.steps.spawn(async move {
            match step {
                Step::Trial(_) => context.trial(&at, &under).await,
                Step::Scorer(_) => context.score(&at, &under).await,
            }
        });
        self.in_flight.insert(
            task.id(),
            InFlight {
                step,
                cancel,
                benchmark_run_cancelled: false,
            },
        );
    }

    /// The next step to end, `None` with none in flight. Taking it is
    /// cancel-safe: [`BenchmarkRunsRunner::finished`] records it.
    pub async fn join_next(&mut self) -> Option<Finished> {
        self.steps.join_next_with_id().await
    }

    /// Records how the step `ended` changed its trial: cancelled once its
    /// benchmark run is, and nothing once a stop began, unless its benchmark
    /// run was cancelled. A step that panicked ends its trial without a score.
    pub async fn finished(&mut self, ended: Finished) {
        let (id, change) = match ended {
            Ok((id, change)) => (id, Some(change)),
            Err(e) => {
                error!(error = %e, "a trial or scorer of a benchmark run panicked");
                (e.id(), None)
            }
        };
        let Some(InFlight {
            step,
            benchmark_run_cancelled,
            ..
        }) = self.in_flight.remove(&id)
        else {
            return;
        };
        if self.stopping && !benchmark_run_cancelled {
            info!(
                ?step,
                "a trial or scorer stopped: it starts again with serve"
            );
            return;
        }
        let trial = step.trial();
        let cancelled = benchmark_run_cancelled
            || match self.context.benchmark_runs.state(trial.benchmark_run).await {
                Ok(state) => state != Some(BenchmarkRunState::Open),
                Err(e) => {
                    warn!(
                        error = format!("{e:#}"),
                        "reading whether a benchmark run is open failed"
                    );
                    false
                }
            };
        let change = match (cancelled, change, step) {
            (true, change, _) => TrialChange::on_cancel(change),
            (false, Some(change), _) => change,
            (false, None, Step::Trial(_)) => TrialChange::RunEnds(TrialFigures {
                outcome: OutcomeName::Ended(Ending::Failed),
                money: None,
                time: std::time::Duration::ZERO,
                stages: vec![],
                sessions: vec![],
            }),
            (false, None, Step::Scorer(_)) => {
                scorer_makes_none(Unscored::Unexpected(anyhow!("the scorer panicked")))
            }
        };
        self.record(trial, change).await;
    }

    /// Records `change` of `trial`, or keeps it to record at the next tick.
    async fn record(&mut self, trial: TrialRef, change: TrialChange) {
        if let Err(e) = self
            .context
            .benchmark_runs
            .step(&trial, change.clone(), self.context.clock.now())
            .await
        {
            error!(
                error = format!("{e:#}"),
                "recording how a trial or scorer ended failed; the next tick tries again"
            );
            self.unrecorded.push((trial, change));
        }
    }

    /// Waits for the next step to end, and records it.
    pub async fn next_finished(&mut self) {
        if let Some(ended) = self.join_next().await {
            self.finished(ended).await;
        }
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    /// Cancels every step in flight, leaving their trials to start again.
    pub fn cancel_all(&mut self) {
        self.stopping = true;
        for step in self.in_flight.values() {
            step.cancel.cancel();
        }
    }

    pub fn shown(&self) -> BenchmarkRunsShown {
        BenchmarkRunsShown {
            benchmark_runs: self.shown.clone(),
            in_flight: self.in_flight.len(),
            max_trials: self.max_trials,
        }
    }
}

/// Where a step's trial is in its benchmark run.
struct StepAt {
    trial: TrialRef,
    task: TaskId,
    configuration: ConfigurationId,
}

impl StepAt {
    /// Where `trial` of `record` is, `None` when `record` lacks its task or
    /// configuration.
    fn of(record: &BenchmarkRunRecord, trial: TrialRef) -> Option<StepAt> {
        let of = record.trial_of(&trial.key)?;
        Some(StepAt {
            trial,
            task: of.task.id,
            configuration: of.configuration,
        })
    }
}

impl StepContext {
    /// The output of `at`'s trial.
    fn output_dir(&self, at: &StepAt) -> PathBuf {
        self.benchmark_runs.output_dir(
            at.trial.benchmark_run,
            at.configuration,
            at.task,
            at.trial.key.repetition,
        )
    }

    /// The benchmark run's copy of `at`'s task.
    async fn task(&self, at: &StepAt) -> Result<Task> {
        Task::open(
            &self
                .benchmark_runs
                .task_dir(at.trial.benchmark_run, at.task),
        )
        .await
        .context("opening the benchmark run's copy of the task")
    }

    /// Runs `at`'s task under its configuration into a new output, one a
    /// stop left in its place removed first, and gives how it ended: a trial
    /// whose build failed has no score, and a run that did not run or end
    /// otherwise failed.
    async fn trial(&self, at: &StepAt, under: &Under) -> TrialChange {
        let started = self.clock.instant();
        let dir = self.output_dir(at);
        remove_left_behind(dir.clone()).await;
        let (outcome, spent) = match Output::make(self.clock.clone(), &dir) {
            Ok(out) => {
                let ended = self.trial_into(at, &out, under).await;
                out.finished();
                (ended, out.spent())
            }
            Err(e) => (Err(Unrun::Failed(e.into())), None),
        };
        match &outcome {
            Ok(_) => {}
            Err(Unrun::Refused(e)) => {
                warn!(why = %e, dir = %dir.display(), "a trial's task was refused");
            }
            Err(Unrun::BuildFailed(e)) => {
                warn!(error = %e, dir = %dir.display(), "the build of a trial's environment failed");
            }
            Err(Unrun::Failed(e)) => {
                error!(error = format!("{e:#}"), dir = %dir.display(), "a trial of a benchmark run failed");
            }
        }
        ran(
            &outcome,
            spent.unwrap_or(Spent {
                time: self.clock.instant() - started,
                money: None,
                stages: vec![],
                sessions: vec![],
            }),
        )
    }

    async fn trial_into(&self, at: &StepAt, out: &Output, under: &Under) -> Result<Ending, Unrun> {
        let task = Task::open(
            &self
                .benchmark_runs
                .task_dir(at.trial.benchmark_run, at.task),
        )
        .await
        .map_err(Refused::Task)?;
        let pipeline = self.pipeline(at.trial.benchmark_run).await?;
        let configuration = if at.configuration == ConfigurationId::AS_IS {
            None
        } else {
            let dir = self
                .benchmark_runs
                .configuration_dir(at.trial.benchmark_run, at.configuration);
            Some(
                Configuration::read(&dir)
                    .context("reading the benchmark run's copy of the configuration")?,
            )
        };
        trial::run(
            &task,
            out,
            self.harnesses.clone(),
            self.config.clone(),
            &pipeline,
            configuration.as_ref(),
            under,
        )
        .await
    }

    /// What `at`'s scorer, where `scorer`, or else its trial, does first,
    /// `None` where its task, files or configuration cannot be read now.
    async fn first(&self, at: &StepAt, scorer: bool) -> Option<Next> {
        if scorer {
            let pipeline = self.pipeline(at.trial.benchmark_run).await.ok()?;
            return Some(match RepoLayer::settings_of(&pipeline) {
                Ok(repo) => scorer::first_session(&self.config, &repo),
                Err(_) => Next::NoSession,
            });
        }
        let task = self.task(at).await.ok()?;
        let pipeline = self.pipeline(at.trial.benchmark_run).await.ok()?;
        let configuration = if at.configuration == ConfigurationId::AS_IS {
            None
        } else {
            let dir = self
                .benchmark_runs
                .configuration_dir(at.trial.benchmark_run, at.configuration);
            Some(Configuration::read(&dir).ok()?)
        };
        Some(trial::first_session(
            &task,
            &self.config,
            &pipeline,
            configuration.as_ref(),
        ))
    }

    /// The repository's files of the benchmark run `id`: those it kept, or,
    /// where it kept none, those on the default branch now, which it keeps
    /// from then on. Only a benchmark run that an earlier release launched
    /// before `serve`'s first poll kept none.
    async fn pipeline(&self, id: BenchmarkRunId) -> Result<FilesRead> {
        let reading = "reading the benchmark run's copy of the repository's files";
        if let Some(kept) =
            crate::benchmarks::pipeline(&self.benchmark_runs, id).context(reading)?
        {
            return Ok(kept);
        }
        let read = self.repository.read().await?;
        crate::benchmarks::keep_pipeline(&self.benchmark_runs, id, &read)
    }

    /// Scores the output of `at`'s trial, the records of scorers a stop
    /// left there removed first, and keeps the score. An output that
    /// holds one, kept by a scorer a stop interrupted before its score
    /// was recorded, gives that one.
    async fn score(&self, at: &StepAt, under: &Under) -> TrialChange {
        let dir = self.output_dir(at);
        let task = match self.task(at).await {
            Ok(task) => task,
            Err(e) => {
                return scorer_makes_none(Unscored::Unexpected(
                    e.context("the task cannot be scored"),
                ));
            }
        };
        let scoreable = match ScoreableTrial::open(&dir, &task).await {
            Ok(scoreable) => scoreable,
            Err(ScoreRefusal::Scored) => {
                return match scorer::kept(&dir) {
                    Ok(Some(score)) => TrialChange::Scored(score),
                    Ok(None) => scorer_makes_none(Unscored::Unexpected(anyhow!(
                        "the output's score went missing"
                    ))),
                    Err(e) => scorer_makes_none(Unscored::Unexpected(e)),
                };
            }
            Err(e) => {
                return scorer_makes_none(Unscored::Unexpected(anyhow!(
                    "the output cannot be scored: {e}"
                )));
            }
        };
        let discarding = scoreable.clone();
        if let Err(e) =
            tokio::task::spawn_blocking(move || scorer::discard_unkept(&discarding)).await
        {
            warn!(error = %e, "removing the scorers' records a stop left failed");
        }
        let repo = match self.pipeline(at.trial.benchmark_run).await {
            Ok(pipeline) => match RepoLayer::settings_of(&pipeline) {
                Ok(repo) => repo,
                Err(unusable) => {
                    let problems = unusable
                        .iter()
                        .map(|file| format!("{}: {}", file.path, file.error))
                        .collect::<Vec<_>>()
                        .join("; ");
                    return scorer_makes_none(Unscored::Unexpected(anyhow!(
                        "the benchmark run's files cannot be used: {problems}"
                    )));
                }
            },
            Err(e) => return scorer_makes_none(Unscored::Unexpected(e)),
        };
        let record = match ScorerRecord::make(&scoreable, self.clock.now()) {
            Ok(record) => record,
            Err(e) => return scorer_makes_none(Unscored::Unexpected(e)),
        };
        let spent = record.spent();
        match scorer::run(
            &task,
            &scoreable,
            record,
            self.harnesses.clone(),
            self.config.clone(),
            &repo,
            under,
        )
        .await
        {
            Ok(score) => {
                let figures: ScoreFigures = score.figures();
                match scorer::keep(&scoreable, score) {
                    Ok(()) => TrialChange::Scored(figures),
                    Err(unscored) => TrialChange::ScorerMakesNone {
                        why: unscored.told(),
                        scorer: Some(figures.scorer),
                    },
                }
            }
            Err(unscored) => TrialChange::ScorerMakesNone {
                why: unscored.told(),
                scorer: spent.session(),
            },
        }
    }
}

/// A scorer that made no score for `unscored`, with no session of its own.
fn scorer_makes_none(unscored: Unscored) -> TrialChange {
    TrialChange::ScorerMakesNone {
        why: unscored.told(),
        scorer: None,
    }
}

/// The change of a trial whose run ended as `ended`, the trial having spent
/// `spent`: a build that failed leaves it without a score, with its time, and
/// a run that did not run or end failed.
fn ran(ended: &Result<Ending, Unrun>, spent: Spent) -> TrialChange {
    let outcome = match ended {
        Ok(ending) => *ending,
        Err(Unrun::BuildFailed(_)) => return TrialChange::BuildFails { time: spent.time },
        Err(Unrun::Refused(refused)) => {
            return TrialChange::TaskRefused {
                why: refused.to_string(),
                time: spent.time,
            };
        }
        Err(Unrun::Failed(_)) => Ending::Failed,
    };
    TrialChange::RunEnds(TrialFigures {
        outcome: OutcomeName::Ended(outcome),
        money: spent.money,
        time: spent.time,
        stages: spent.stages,
        sessions: spent.sessions,
    })
}

/// Removes the output in `dir` that a stop left, if any, off the runtime's
/// threads.
async fn remove_left_behind(dir: PathBuf) {
    let removing = tokio::task::spawn_blocking(move || remove_dir(&dir)).await;
    if let Err(e) = removing {
        warn!(error = %e, "removing the output a stop left failed");
    }
}

fn remove_dir(dir: &Path) {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            warn!(dir = %dir.display(), error = %e, "removing the output a stop left failed");
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::environment::trials::BuildFailed;
    use linewright_core::cost::Usd;

    const SPENT: Spent = Spent {
        time: Duration::from_secs(9),
        stages: vec![],
        money: None,
        sessions: vec![],
    };

    /// Its build failed, with its time; anything else that kept its run from
    /// running or ending is a run that failed.
    #[test_log::test]
    fn a_failed_build_leaves_a_trial_without_a_score_and_any_other_failure_a_run_that_failed() {
        let build_failed = Err(Unrun::BuildFailed(BuildFailed {
            why: "the setup command exited with status 3".into(),
            output: None,
        }));
        let failed = Err(Unrun::Failed(anyhow!("the environment cannot be had")));

        assert_eq!(
            [ran(&build_failed, SPENT), ran(&failed, SPENT)],
            [
                TrialChange::BuildFails {
                    time: Duration::from_secs(9)
                },
                TrialChange::RunEnds(TrialFigures {
                    outcome: OutcomeName::Ended(Ending::Failed),
                    money: None,
                    time: Duration::from_secs(9),
                    stages: vec![],
                    sessions: vec![],
                }),
            ]
        );
    }

    #[test_log::test]
    fn a_run_that_ended_keeps_its_ending_and_what_it_spent() {
        let spent = Spent {
            money: Usd::new(0.5),
            ..SPENT
        };

        assert_eq!(
            ran(&Ok(Ending::Failed), spent),
            TrialChange::RunEnds(TrialFigures {
                outcome: OutcomeName::Ended(Ending::Failed),
                money: Usd::new(0.5),
                time: Duration::from_secs(9),
                stages: vec![],
                sessions: vec![],
            })
        );
    }
}
