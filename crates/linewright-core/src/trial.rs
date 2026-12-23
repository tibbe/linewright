//! Running a task again, with the task in place of GitHub.

mod configuration;
mod gh_gate;
mod journal;
pub mod scorer;

pub use configuration::{Configuration, ConfigurationRefusal};
pub(crate) use configuration::{keep_files, kept_files};
pub use gh_gate::{Gate, GhConfigDir, Upstream};
pub use journal::Journal;

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result, anyhow};
use chrono::TimeDelta;
use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};

use crate::clock::{Clock, Instant, RunningFrom};
use crate::clones::Clones;
use crate::cost::{Figures, RunCost, Spend, Usd};
use crate::database::Database;
use crate::engine::{self, After, At, Next, Position, Root, RunState};
use crate::environment::trials::{self, BuildLog};
use crate::environment::{self, Source};
use crate::factory::FactoryConfig;
use crate::harness::{GhReach, HarnessKind, Harnesses};
use crate::pipeline::{Files, FilesRead, Pipeline, Problem, Stage, StageName, Trigger, WorkerName};
use crate::repo_files::{self, RepoLayer};
use crate::run::{self, Driven, EarlierSessions, Shell, Stop, Stopping, Trialled};
use crate::runs::files::RunFiles;
use crate::runs::{
    AtStart, Begin, Ending, Outcome, Recorded, RunId, Runs, SESSIONS as RUN_SESSIONS, StageVisits,
    StartedBy, StartedItem,
};

use crate::domain::{Number, Timestamp};
use crate::session::{Cancellation, Earlier, EarlierFrom, Sessions};
use crate::store::events::{Actor, EventFacts, ItemState};
use crate::store::filters::{EventName, Facts, ItemFacts};
use crate::store::json::EventJson;
use crate::store::local::LocalStore;
use crate::store::{RepoSettings, Store};
use crate::task::{
    IssueState, Target, Task, TaskItemKind, TaskPart, TaskPull, TaskPullState, TaskRefusal,
};
use crate::usage_limit::UsageLimitWaits;
use crate::winding_up::WindingUp;
use crate::{COMMAND, version_and_commit};

const OUTCOME: &str = "outcome";
/// The directory of the output that keeps the sessions' records, as the
/// runs of the trial keep them in the output.
const SESSIONS: &str = crate::runs::SESSIONS;
/// The directory of the output that keeps the writes.
const WRITES: &str = "writes";
/// The directory of the output that keeps the attachments.
const ATTACHMENTS: &str = "attachments";
const VERSION: &str = "version";
/// The directory, under the work directory, of the clones and the
/// environments of trials.
pub const TRIALS: &str = "trials";
/// The part of an output that names the run whose task it runs.
pub const TASK: &str = "task";
/// The directory of the output that keeps a copy of the configuration.
const CONFIGURATION: &str = "configuration";
const BUILD_LOG: &str = "build.log";
/// Beside [`BUILD_LOG`]: how long the build took, in seconds.
const BUILD_SECONDS: &str = "build-seconds";
/// The time of the trial and what its run cost.
const COST: &str = "cost.json";
const COMMITS: &str = "commits.git";

/// What a trial or a scorer runs under: what cancels its run, where its
/// sessions' waits for the usage limit hold runs, and the clock whose pace
/// its own clock keeps.
pub struct Under {
    pub cancel: Cancellation,
    pub usage_limit: UsageLimitWaits,
    pub clock: Arc<dyn Clock>,
}

/// The link to the attachment `name` from the writes, its path from them.
fn attachment_link(name: &str) -> String {
    format!("../{ATTACHMENTS}/{name}")
}

/// The directory of a trial's output: one that held nothing.
#[derive(Clone, Debug)]
pub struct Output {
    dir: PathBuf,
    /// The clock that times the trial.
    clock: Arc<dyn Clock>,
    /// When the trial started.
    started: Instant,
    written: Arc<Mutex<Parts>>,
}

/// What the output holds that later writes depend on.
#[derive(Debug, Default)]
struct Parts {
    /// The trial's run, once it began.
    run: Option<RunId>,
    /// Whether the cost is written: it is written once, as the trial ends.
    cost_written: bool,
    /// What the trial spent, once it ended.
    spent: Option<Spent>,
    /// The agent stages and groups of the trial's pipeline, at any depth,
    /// in the file's order, once they are known.
    stages: Vec<StageName>,
    /// Those of them that are the stages of the trial's target.
    target_stages: Vec<StageName>,
    /// When each session of the trial's run started, as its record gives
    /// it, once the run ended.
    session_starts: Vec<Option<Timestamp>>,
}

/// What a trial spent: its time, and what its run, each of its stages and
/// each of its sessions cost.
#[derive(Clone, Debug, PartialEq)]
pub struct Spent {
    pub time: std::time::Duration,
    /// `None` when its run has no cost, or did not begin.
    pub money: Option<Usd>,
    /// Each stage of its target that its run went through, in its pipeline
    /// file's order.
    pub stages: Vec<StageSpent>,
    /// Each session of its run, in the order the run started them.
    pub sessions: Vec<SessionSpent>,
}

/// What a session of a trial's run, or a scorer's session, cost, and when
/// it started.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SessionSpent {
    pub started_at: Timestamp,
    /// `None` when the harness gave no figures for it.
    pub money: Option<Usd>,
}

/// What a stage of a trial's run cost, its rounds and its times through it
/// together: for a group, those of every agent stage under it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageSpent {
    pub stage: String,
    /// `None` when a time through it has no cost.
    pub money: Option<Usd>,
}

/// The cost of a trial, as its output keeps it.
#[derive(Serialize)]
struct TrialCost {
    seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    run: Option<RunCost>,
    /// Each agent stage and group that the run went through, at any depth.
    stages: Vec<KeptStageCost>,
    /// The stages of the trial's target, by name.
    target_stages: Vec<StageName>,
}

/// What a stage of a trial's run cost, as its output keeps it.
#[derive(Serialize, Deserialize)]
struct KeptStageCost {
    stage: String,
    all: Spend,
}

impl KeptStageCost {
    fn spent(&self) -> StageSpent {
        StageSpent {
            stage: self.stage.clone(),
            money: self.all.usd,
        }
    }
}

/// The cost by stage of a trial of `target` whose run went through
/// `visits` on `pipeline`: what each stage of the target that the run went
/// through cost, in the file's order, a group as one stage at the cost of
/// every agent stage under it.
pub fn cost_by_stage(
    visits: &StageVisits,
    pipeline: &Pipeline,
    target: &Target,
) -> Vec<StageSpent> {
    stage_costs(visits, &target_stages(pipeline, target))
        .iter()
        .map(KeptStageCost::spent)
        .collect()
}

/// Those of `kept`, each stage's cost, that are of `target_stages`, in
/// their order.
fn of_target(kept: &[KeptStageCost], target_stages: &[StageName]) -> Vec<StageSpent> {
    target_stages
        .iter()
        .filter_map(|name| kept.iter().find(|cost| cost.stage == name.as_str()))
        .map(KeptStageCost::spent)
        .collect()
}

/// What each of `stages` that a run's `visits` went through cost, in their
/// order: a group at the cost of every agent stage under it.
fn stage_costs(visits: &StageVisits, stages: &[StageName]) -> Vec<KeptStageCost> {
    stages
        .iter()
        .filter_map(|name| {
            let mut visits = visits
                .rows()
                .map(|(_, visit)| visit)
                .filter(|visit| visit.stage == name.as_str())
                .peekable();
            visits.peek()?;
            let all = visits.fold(Spend::ZERO, |all, visit| {
                all.plus(visit.cost().as_ref().map_or(Spend::UNKNOWN, Figures::all))
            });
            Some(KeptStageCost {
                stage: name.to_string(),
                all,
            })
        })
        .collect()
}

/// The stages of `target` in `pipeline`, in the file's order: the agent
/// stages and groups of its `stages` for the whole pipeline, those of the
/// group's own `stages` for a group, and none for an agent stage.
fn target_stages(pipeline: &Pipeline, target: &Target) -> Vec<StageName> {
    let stages = match target {
        Target::Pipeline => pipeline.stages(),
        Target::Stage(name) => match pipeline.stage(name) {
            Some(Stage::Group(group)) => group.stages(),
            Some(Stage::Agent(_)) | None => return vec![],
        },
    };
    stages.iter().map(|(name, _)| name.clone()).collect()
}

/// What a trial spent, as its output in `dir` kept it once the trial ended;
/// `None`, which it logs, when that does not read, such as after a hard kill.
pub fn kept_spent(dir: &Path) -> Option<Spent> {
    /// The parts of [`TrialCost`] that [`Spent`] holds.
    #[derive(Deserialize)]
    struct KeptCost {
        seconds: f64,
        run: Option<KeptRunCost>,
        stages: Vec<KeptStageCost>,
        target_stages: Vec<StageName>,
    }
    /// The part of [`RunCost`] that [`Spent`] holds.
    #[derive(Deserialize)]
    struct KeptRunCost {
        all: Option<Spend>,
    }
    let path = dir.join(COST);
    let kept = std::fs::read_to_string(&path)
        .map_err(anyhow::Error::from)
        .and_then(|text| Ok(serde_json::from_str::<KeptCost>(&text)?))
        .and_then(|kept| {
            Ok(Spent {
                time: std::time::Duration::try_from_secs_f64(kept.seconds)?,
                money: kept.run.and_then(|run| run.all).and_then(|all| all.usd),
                stages: of_target(&kept.stages, &kept.target_stages),
                sessions: kept_sessions(dir),
            })
        });
    match kept {
        Ok(spent) => Some(spent),
        Err(e) => {
            warn!(
                error = format!("{e:#}"),
                path = %path.display(),
                "reading what a trial spent failed"
            );
            None
        }
    }
}

/// Each session of the trial's run, as its output in `dir` kept the run;
/// none, which it logs, where that does not read.
fn kept_sessions(dir: &Path) -> Vec<SessionSpent> {
    match RunFiles::new(dir).read_all() {
        Ok(runs) => runs
            .iter()
            .flat_map(|recorded| sessions_spent(recorded, &[]))
            .collect(),
        Err(e) => {
            warn!(
                error = format!("{e:#}"),
                dir = %dir.display(),
                "reading the sessions of a trial's run failed"
            );
            vec![]
        }
    }
}

/// Each session of the trial's run `recorded`, in the order the run
/// started them: started as `starts` gives it, by its place, and otherwise
/// as [`kept_session_start`] tells from the record.
fn sessions_spent(recorded: &Recorded, starts: &[Option<Timestamp>]) -> Vec<SessionSpent> {
    let visits: Vec<Timestamp> = recorded
        .stages
        .leaves()
        .filter(|visit| matches!(visit.kind, crate::runs::VisitKind::Agent { .. }))
        .map(|visit| visit.started_at)
        .collect();
    recorded
        .sessions
        .iter()
        .enumerate()
        .map(|(place, session)| SessionSpent {
            started_at: starts.get(place).copied().flatten().unwrap_or_else(|| {
                kept_session_start(
                    &visits,
                    crate::session::record_made(&session.dir),
                    recorded.started_at,
                )
            }),
            money: session.cost.usd(),
        })
        .collect()
}

/// When a session of a run started, given when each of the run's agent
/// stage visits started, `visits`, when the session's record was made, to
/// the second, `made`, and when the run started, `run_started`: the start
/// of the latest visit that started by `made`, to the second; `made` where
/// none did; and `run_started` where `made` is not known.
pub(crate) fn kept_session_start(
    visits: &[Timestamp],
    made: Option<Timestamp>,
    run_started: Timestamp,
) -> Timestamp {
    let Some(made) = made else {
        return run_started;
    };
    visits
        .iter()
        .copied()
        .filter(|started| started.timestamp() <= made.timestamp())
        .max()
        .unwrap_or(made)
}

/// Why [`run()`] gives no ending, or [`Setting::prepare`] no setting.
#[derive(Debug, thiserror::Error)]
pub enum Unrun {
    /// Linewright cannot run the task.
    #[error("Linewright cannot run the task: {0}")]
    Refused(#[from] Refused),
    /// The build of its environment failed.
    #[error(transparent)]
    BuildFailed(#[from] trials::BuildFailed),
    /// Anything else, such as an environment that cannot be had, or an ending
    /// that could not be written.
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// Why a directory cannot take a trial's output.
#[derive(Debug, thiserror::Error)]
pub enum OutputRefusal {
    #[error("the output's directory {0} holds something: give an empty or missing one")]
    NotEmpty(PathBuf),
    #[error("the output's directory {dir} cannot be used")]
    Unusable {
        dir: PathBuf,
        #[source]
        error: std::io::Error,
    },
}

impl Output {
    /// The output in `dir`, which it makes when it is missing, of a trial
    /// timed on `clock`.
    ///
    /// # Errors
    ///
    /// When `dir` holds anything, or cannot be made or read.
    pub fn make(clock: Arc<dyn Clock>, dir: &Path) -> Result<Output, OutputRefusal> {
        Ok(Output {
            dir: make_empty_dir(dir)?,
            started: clock.instant(),
            clock,
            written: Arc::default(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    /// Writes the cost, as the trial ends now, unless it is written: the
    /// time since the output was made, and what the trial's run cost, if
    /// it began. It logs what it cannot write: the cost without the run's
    /// when the run's record cannot be read, and nothing when the file
    /// cannot be written.
    pub fn finished(&self) {
        let mut written = self.lock_written();
        if written.cost_written {
            return;
        }
        let time = self.clock.instant() - self.started;
        let seconds = time.as_secs_f64();
        let recorded =
            written
                .run
                .as_ref()
                .and_then(|id| match RunFiles::new(&self.dir).read(*id) {
                    Ok(Some(recorded)) => Some(recorded),
                    Ok(None) => {
                        error!(run = %id, "reading what the run cost failed: it has no record");
                        None
                    }
                    Err(e) => {
                        error!(error = format!("{e:#}"), "reading what the run cost failed");
                        None
                    }
                });
        let run = recorded.as_ref().map(Recorded::cost);
        let stages = recorded.as_ref().map_or_else(Vec::new, |recorded| {
            stage_costs(&recorded.stages, &written.stages)
        });
        let sessions = recorded.as_ref().map_or_else(Vec::new, |recorded| {
            sessions_spent(recorded, &written.session_starts)
        });
        written.spent = Some(Spent {
            time,
            money: run
                .as_ref()
                .and_then(|run| run.spend.as_ref())
                .and_then(|spend| spend.all.usd),
            stages: of_target(&stages, &written.target_stages),
            sessions,
        });
        let text = serde_json::to_string_pretty(&TrialCost {
            seconds,
            run,
            stages,
            target_stages: written.target_stages.clone(),
        })
        .map_err(anyhow::Error::from)
        .and_then(|text| self.write(COST, &format!("{text}\n")));
        match text {
            Ok(()) => written.cost_written = true,
            Err(e) => error!(error = format!("{e:#}"), "writing the cost failed"),
        }
    }

    /// Notes that the trial's run began as `run`, whose cost the output
    /// keeps once the trial ends.
    fn began(&self, run: RunId) {
        self.lock_written().run = Some(run);
    }

    /// Notes when each session of the trial's run started, in the order the
    /// run started them, `None` for one whose start is not known.
    fn sessions_started(&self, starts: Vec<Option<Timestamp>>) {
        self.lock_written().session_starts = starts;
    }

    /// Notes that the trial of `target` runs on `pipeline`, whose agent
    /// stages and groups, in the file's order, order what the output keeps
    /// of each stage's cost.
    fn runs_on(&self, pipeline: &Pipeline, target: &Target) {
        let mut written = self.lock_written();
        written.stages = pipeline
            .targets()
            .into_iter()
            .map(|(name, _)| name.clone())
            .collect();
        written.target_stages = target_stages(pipeline, target);
    }

    /// What the trial spent, once [`Output::finished`] says it ended.
    pub fn spent(&self) -> Option<Spent> {
        self.lock_written().spent.clone()
    }

    fn lock_written(&self) -> MutexGuard<'_, Parts> {
        self.written
            .lock()
            .expect("the output's lock is not poisoned")
    }

    /// Replaces the file `name` with one holding `text`, so that a reader
    /// sees the one or the other whole.
    fn write(&self, name: &str, text: &str) -> Result<()> {
        write_part(&self.dir, name, text)
    }
}

/// Writes the output of `build` and its time into `dir`, as the parts
/// [`BUILD_LOG`] and [`BUILD_SECONDS`].
fn write_build(dir: &Path, build: &BuildLog) -> Result<()> {
    write_part(dir, BUILD_LOG, &build.output)?;
    write_part(
        dir,
        BUILD_SECONDS,
        &format!("{}\n", build.time.as_secs_f64()),
    )
}

/// The directory `dir`, made when it is missing, as an absolute path.
///
/// # Errors
///
/// When `dir` holds anything, or cannot be made or read.
pub(crate) fn make_empty_dir(dir: &Path) -> Result<PathBuf, OutputRefusal> {
    let unusable = |error| OutputRefusal::Unusable {
        dir: dir.to_path_buf(),
        error,
    };
    std::fs::create_dir_all(dir).map_err(unusable)?;
    let dir = std::path::absolute(dir).map_err(unusable)?;
    if std::fs::read_dir(&dir).map_err(unusable)?.next().is_some() {
        return Err(OutputRefusal::NotEmpty(dir));
    }
    Ok(dir)
}

/// Replaces the outcome part in the output's directory `dir` with
/// `outcome`, so that a reader sees the one or the other whole.
pub(crate) fn write_outcome(dir: &Path, outcome: Outcome) -> Result<()> {
    write_part(dir, OUTCOME, &format!("{}\n", outcome.name()))
}

/// Whether the output in `dir` has begun: its `task` part names the run
/// whose task it runs.
pub fn began(dir: &Path) -> bool {
    dir.join(TASK).is_file()
}

/// The run whose task the output in `dir` runs, as its `task` part
/// names it; `None` before the trial wrote it.
///
/// # Errors
///
/// When the part cannot be read.
pub fn task_run(dir: &Path) -> Result<Option<RunId>> {
    let path = dir.join(TASK);
    match std::fs::read_to_string(&path) {
        Ok(text) => text
            .trim_end()
            .parse()
            .map(Some)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("reading {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Replaces the part `name` in the output's directory `dir` with one
/// holding `text`, so that a reader sees the one or the other whole.
fn write_part(dir: &Path, name: &str, text: &str) -> Result<()> {
    write_whole(&dir.join(name), &dir.join(format!(".{name}")), text)
}

/// Replaces the file at `path` with one holding `text`, written first at
/// `partial` in the same directory, so that a reader sees the one or the
/// other whole. A failed write leaves no file at `partial`.
fn write_whole(path: &Path, partial: &Path, text: impl AsRef<[u8]>) -> Result<()> {
    let written = std::fs::write(partial, text).and_then(|()| std::fs::rename(partial, path));
    if written.is_err() {
        let _ = std::fs::remove_file(partial);
    }
    written.with_context(|| format!("writing {}", path.display()))
}

/// Writes a file at `path` holding `text`, written first at `partial` in the
/// same directory, so that a reader sees it whole or not at all, and never
/// over a file already at `path`. No file is left at `partial`.
///
/// # Errors
///
/// When the file cannot be written, of kind
/// [`std::io::ErrorKind::AlreadyExists`] when one is already at `path`.
fn write_whole_new(path: &Path, partial: &Path, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    let written = std::fs::write(partial, text).and_then(|()| std::fs::hard_link(partial, path));
    if let Err(e) = std::fs::remove_file(partial) {
        warn!(partial = %partial.display(), error = %e, "removing a partial write failed");
    }
    written
}

/// Why Linewright cannot run a task, as the trial's reason says it.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    /// The task lacks a part, or holds one that cannot be read.
    #[error(transparent)]
    Task(#[from] TaskRefusal),
    /// The task is of a stage that is no agent stage or group of the trial's
    /// pipeline.
    #[error("the pipeline has no agent stage or group named `{0}`")]
    NoStage(StageName),
    /// The task is of a group of the trial's pipeline that holds no stage
    /// named as the task's entry, at any depth.
    #[error("the pipeline's group `{group}` has no stage named `{entry}`")]
    NoEntryInGroup { group: StageName, entry: StageName },
    /// The task is of the whole pipeline, and its event, by this name, fits
    /// no entry of the trial's pipeline's `on`.
    #[error("its event, `{0}`, fits no entry of the pipeline's `on`")]
    NoEntry(&'static str),
    /// The task holds a recorded session of `worker`, which ran on
    /// `recorded`, and the trial runs `worker`'s sessions on `trial`.
    #[error(
        "its session of `{worker}` ran on {recorded}, and the trial runs `{worker}` on {trial}"
    )]
    OtherHarness {
        worker: WorkerName,
        recorded: HarnessKind,
        trial: HarnessKind,
    },
    /// Linewright cannot use the trial's pipeline, for these problems.
    #[error("Linewright cannot use the trial's pipeline: {}", problems_text(.0))]
    Pipeline(Vec<Problem>),
}

/// `problems`, each as "FILE: PROBLEM", joined by "; ".
fn problems_text(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// The part of an output that holds the stages its run went through.
const STAGES: &str = "stages.json";

/// A stage that a trial's run went through, as its output keeps it.
#[derive(Serialize)]
struct StageGone {
    stage: String,
    round: std::num::NonZeroU32,
    /// `None` for the stage that the run was at as it ended.
    outcome: Option<String>,
}

/// Runs `task`'s target on the task as `serve` would, with `config` and
/// `harnesses`, on the pipeline `pipeline`, the repository's files as the
/// benchmark run started, with `configuration`'s files in place of theirs
/// and its settings over every other layer, with the task in place of
/// GitHub, and keeps what it did in `out`: the version, the ID of the task's
/// run and a copy of `configuration` first, then the run, its stages and
/// its outcome as it ends, and the cost once it returns, however it does.
/// A trial of a stage runs that stage and the actions of its outcome; a
/// trial of the whole pipeline starts where `on` sends the task's event,
/// and ends when its run ends. Either goes on, for each
/// worker the task holds a session of, in a copy of that session, whatever
/// its age. `under` cancels the run, and says what its sessions do at the
/// usage limit.
///
/// # Errors
///
/// [`Unrun::Refused`] for a task that Linewright cannot run,
/// [`Unrun::BuildFailed`] when the build of the environment fails, and
/// [`Unrun::Failed`] when the output cannot be written, the setting of the
/// trial cannot be had, or the run cannot be begun.
pub async fn run(
    task: &Task,
    out: &Output,
    harnesses: Harnesses,
    config: FactoryConfig,
    pipeline: &FilesRead,
    configuration: Option<&Configuration>,
    under: &Under,
) -> Result<Ending, Unrun> {
    let ran = run_unfinished(task, out, harnesses, config, pipeline, configuration, under).await;
    out.finished();
    ran
}

/// [`run`], but for writing the cost.
async fn run_unfinished(
    task: &Task,
    out: &Output,
    harnesses: Harnesses,
    config: FactoryConfig,
    pipeline: &FilesRead,
    configuration: Option<&Configuration>,
    under: &Under,
) -> Result<Ending, Unrun> {
    out.write(
        VERSION,
        &format!("{COMMAND} {}\n", version_and_commit(config.commit)),
    )?;
    out.write(TASK, &format!("{}\n", task.run()))?;
    if let Some(configuration) = configuration {
        configuration
            .keep(&out.path().join(CONFIGURATION))
            .context("keeping a copy of the configuration")?;
    }
    let read = configuration.map_or_else(|| pipeline.clone(), |c| c.over(pipeline));
    let files = Arc::new(
        crate::pipeline::check(&read, Some(&config.operator_env)).map_err(Refused::Pipeline)?,
    );
    let start = starting(task, files.pipeline())?;
    refuse_other_harnesses(task, &files, &config, configuration)?;
    out.runs_on(files.pipeline(), task.target());
    let (work_dir, winding_up) = (config.work_dir.clone(), config.winding_up.clone());
    in_own_dir(&work_dir, winding_up, "trial", async |own| {
        let trial = Trial {
            task,
            out,
            harnesses,
            config: &config,
            configuration,
            under,
        };
        let ending = run_in(trial, &files, start, own).await?;
        write_outcome(out.path(), outcome_of(ending))?;
        Ok(ending)
    })
    .await?
}

/// What a trial of `task` on `pipeline`, under `configuration` where one is
/// given and with `config`, does first: a session on the harness of the
/// model that the worker of the agent stage it first comes to resolves to,
/// or none where its run would be refused.
pub fn first_session(
    task: &Task,
    config: &FactoryConfig,
    pipeline: &FilesRead,
    configuration: Option<&Configuration>,
) -> Next {
    let read = configuration.map_or_else(|| pipeline.clone(), |c| c.over(pipeline));
    let Ok(files) = crate::pipeline::check(&read, Some(&config.operator_env)) else {
        return Next::NoSession;
    };
    let Ok(starting) = starting(task, files.pipeline()) else {
        return Next::NoSession;
    };
    if refuse_other_harnesses(task, &files, config, configuration).is_err() {
        return Next::NoSession;
    }
    let stage = match starting.start.position() {
        Some(position) => Some(position.stage.clone()),
        None => engine::entry_stage(files.pipeline(), starting.entry),
    };
    run::next_session_at(
        &config.work,
        &files,
        &config.operator_env,
        configuration.map(Configuration::settings),
        stage.as_ref(),
    )
}

/// Refuses `task` where it holds a recorded session of a worker whose
/// sessions in a trial of `files`, resolved by `config` under
/// `configuration` where one is given, run on another harness than that
/// session ran on, as [`other_harness`] decides. A worker with no stage in
/// the task's target has no sessions in the trial.
fn refuse_other_harnesses(
    task: &Task,
    files: &Files,
    config: &FactoryConfig,
    configuration: Option<&Configuration>,
) -> Result<(), Refused> {
    let of_target = match task.target() {
        Target::Pipeline => None,
        Target::Stage(stage) => Some(files.pipeline().workers_in(stage)),
    };
    let trial = |worker: &WorkerName| {
        if of_target
            .as_ref()
            .is_some_and(|workers| !workers.contains(&worker))
        {
            return None;
        }
        run::worker_harness(
            &config.work,
            files,
            &config.operator_env,
            configuration.map(Configuration::settings),
            worker,
        )
    };
    match other_harness(task.sessions(), trial) {
        Some(refused) => Err(refused),
        None => Ok(()),
    }
}

/// The refusal of a task holding `sessions`, each by its worker, in the
/// order of the workers' names, with the harness it ran on, where a trial
/// runs a worker's sessions on another harness, as `trial` gives a
/// worker's: naming the first such worker. A worker whose sessions the
/// trial runs on no harness has none to run on another.
fn other_harness(
    sessions: &[(WorkerName, HarnessKind, PathBuf)],
    trial: impl Fn(&WorkerName) -> Option<HarnessKind>,
) -> Option<Refused> {
    sessions.iter().find_map(|(worker, recorded, _)| {
        let trial = trial(worker)?;
        (trial != *recorded).then(|| Refused::OtherHarness {
            worker: worker.clone(),
            recorded: *recorded,
            trial,
        })
    })
}

/// The outcome of a run that ended as `ending`.
fn outcome_of(ending: Ending) -> Outcome {
    match ending {
        Ending::Done => Outcome::Done,
        Ending::Failed => Outcome::Failed,
        Ending::Cancelled => Outcome::Cancelled,
    }
}

/// Where a trial's run starts: the entry of `on` that it counts as started
/// by, and what it runs from where.
struct Starting {
    entry: NonZeroU32,
    event: EventJson,
    start: Start,
}

/// What a trial's run runs, and from where.
enum Start {
    /// The whole pipeline, from the entry of `on`.
    Pipeline,
    /// The one agent stage at this position.
    Agent(Position),
    /// The group `root`, from the agent stage at `at` inside it.
    Group { root: StageName, at: Position },
}

impl Start {
    /// What the run runs: the whole pipeline but for a trial of a group.
    fn root(&self) -> Root {
        match self {
            Start::Pipeline | Start::Agent(_) => Root::Pipeline,
            Start::Group { root, .. } => Root::Group(root.clone()),
        }
    }

    /// The agent stage that the run comes to first, for a trial of a stage.
    fn position(&self) -> Option<&Position> {
        match self {
            Start::Pipeline => None,
            Start::Agent(position) | Start::Group { at: position, .. } => Some(position),
        }
    }

    /// The one agent stage that the run does, for a trial of one.
    fn only(&self) -> Option<StageName> {
        match self {
            Start::Agent(position) => Some(position.stage.clone()),
            Start::Pipeline | Start::Group { .. } => None,
        }
    }
}

/// Where a trial of `task` on `pipeline` starts.
///
/// # Errors
///
/// When the task's event does not read, its stage is no agent stage or
/// group of `pipeline`, the group holds no stage named as its entry, or,
/// for a task of the whole pipeline, its event fits no entry of
/// `pipeline`'s `on`.
fn starting(task: &Task, pipeline: &Pipeline) -> Result<Starting, Refused> {
    let event: EventJson = serde_json::from_value(task.event().clone()).map_err(|e| {
        Refused::Task(TaskRefusal::Unreadable {
            part: TaskPart::Event,
            error: e.to_string(),
        })
    })?;
    let entry = entry_of(task, pipeline, &event);
    match task.target() {
        Target::Stage(stage) => {
            let arriving = |at: &StageName| {
                pipeline
                    .entering(at)
                    .map(Position::arriving)
                    .ok_or_else(|| Refused::NoStage(stage.clone()))
            };
            let start = match pipeline.stage(stage) {
                Some(Stage::Agent(_)) => Start::Agent(arriving(stage)?),
                Some(Stage::Group(_)) => {
                    let at = match task.entry() {
                        Some(at)
                            if pipeline.stage(at).is_some()
                                && pipeline.groups_around(at).contains(stage) =>
                        {
                            at
                        }
                        Some(at) => {
                            return Err(Refused::NoEntryInGroup {
                                group: stage.clone(),
                                entry: at.clone(),
                            });
                        }
                        None => stage,
                    };
                    Start::Group {
                        root: stage.clone(),
                        at: arriving(at)?,
                    }
                }
                None => return Err(Refused::NoStage(stage.clone())),
            };
            Ok(Starting {
                entry: entry.unwrap_or(NonZeroU32::MIN),
                event,
                start,
            })
        }
        Target::Pipeline => match entry {
            Some(entry) => Ok(Starting {
                entry,
                event,
                start: Start::Pipeline,
            }),
            None => Err(Refused::NoEntry(EventName::of(&event).name())),
        },
    }
}

/// The first entry of `pipeline`'s `on` that `event`, the event of `task`,
/// fits, with its item as the task holds it, from 1.
fn entry_of(task: &Task, pipeline: &Pipeline, event: &EventJson) -> Option<NonZeroU32> {
    let item = task
        .item()
        .and_then(|n| task.items().iter().find(|item| item.number == n));
    let linewright = &task.properties().identity.login;
    let (state, base, paths) = match item.map(|item| &item.kind) {
        Some(TaskItemKind::Issue(IssueState::Open)) => (Some(ItemState::Open), None, vec![]),
        Some(TaskItemKind::Issue(IssueState::Closed { .. })) => {
            (Some(ItemState::Closed), None, vec![])
        }
        Some(TaskItemKind::Pull(TaskPull { base, state, .. })) => match state {
            TaskPullState::Open { .. } => (Some(ItemState::Open), Some(base.clone()), vec![]),
            TaskPullState::Closed { .. } => (Some(ItemState::Closed), Some(base.clone()), vec![]),
            TaskPullState::Merged { merge, .. } => (
                Some(ItemState::Closed),
                Some(base.clone()),
                merge.files.clone(),
            ),
        },
        None => (None, None, vec![]),
    };
    let facts = EventFacts {
        actor: event
            .actor()
            .map(|login| Actor::of(login.clone(), linewright)),
        state,
        base,
        paths,
        ..EventFacts::default()
    };
    let facts = Facts {
        json: event,
        event: &facts,
        item: item.map(|item| ItemFacts {
            number: item.number,
            labels: &item.labels,
            assignees: &item.assignees,
            author: &item.author,
        }),
    };
    (1..).zip(pipeline.on()).find_map(|(n, entry)| {
        let fits = match (entry.trigger(), event) {
            (Trigger::Cron(schedule), EventJson::CronFired { schedule: text, .. }) => {
                schedule.text() == text
            }
            (Trigger::Cron(_), _) => false,
            (Trigger::Event(filter), _) => filter.fits(&facts),
        };
        fits.then(|| NonZeroU32::new(n)).flatten()
    })
}

/// The branch that the run of `task` works on: the branch beside the
/// default branch that the task's repository holds, else, for a task of an
/// issue, the branch that a run makes for it, and for one of an open pull
/// request, its branch.
fn branch_of(task: &Task) -> Option<String> {
    let default_branch = &task.properties().settings.default_branch;
    if let Some(branch) = task.heads().keys().find(|branch| *branch != default_branch) {
        return Some(branch.clone());
    }
    let item = task
        .items()
        .iter()
        .find(|item| Some(item.number) == task.item())?;
    match &item.kind {
        TaskItemKind::Issue(_) => Some(run::branch_name(item.number, &item.title)),
        TaskItemKind::Pull(TaskPull {
            head,
            state: TaskPullState::Open { .. },
            ..
        }) => Some(head.clone()),
        TaskItemKind::Pull(_) => None,
    }
}

/// The pull request that the run of `task`, on `branch`, holds: its item
/// where that is one, else an open one of `branch` that the task holds.
fn pull_of(task: &Task, branch: Option<&str>) -> Option<Number> {
    task.items().iter().find_map(|item| match &item.kind {
        TaskItemKind::Pull(pull)
            if Some(item.number) == task.item()
                || (Some(pull.head.as_str()) == branch
                    && matches!(pull.state, TaskPullState::Open { .. })) =>
        {
            Some(item.number)
        }
        TaskItemKind::Pull(_) | TaskItemKind::Issue(_) => None,
    })
}

/// What [`run`] runs a trial of: its task, the output it writes to, and
/// what its sessions run with.
struct Trial<'a> {
    task: &'a Task,
    out: &'a Output,
    harnesses: Harnesses,
    config: &'a FactoryConfig,
    configuration: Option<&'a Configuration>,
    under: &'a Under,
}

/// [`run`] of `trial` on `files`, from `start`, in the trial's own directory
/// `own`, once its output's first parts are written and its pipeline is
/// checked.
async fn run_in(
    trial: Trial<'_>,
    files: &Arc<Files>,
    start: Starting,
    own: OwnDir<'_>,
) -> Result<Ending, Unrun> {
    let Trial {
        task,
        out,
        harnesses,
        config,
        configuration,
        under,
    } = trial;
    let setting = Setting::prepare(
        task,
        config,
        &under.clock,
        &own.path.join("store"),
        &out.path().join(COMMITS),
        |build| write_build(out.path(), build),
    )
    .await?;
    let store: Arc<dyn Store> = Arc::new(Journal::new(setting.store.clone(), out.path()));
    let database = Database::upgrade(&own.path.join("record"), &config.upgrade)
        .await
        .context("opening the record of the trial's run")?;
    let runs = Runs::new(database);
    let mut earlier = BTreeMap::new();
    for (worker, _, transcript) in task.sessions() {
        let copy = own.path.join(format!("session-{worker}.jsonl"));
        std::fs::copy(transcript, &copy)
            .with_context(|| format!("copying the task's session of {worker}"))?;
        let recorded = Earlier {
            from: EarlierFrom::Task {
                worker: worker.clone(),
            },
            record: copy,
        };
        earlier.insert(worker.clone(), recorded);
    }
    let shell = Arc::new(Shell {
        sessions: setting.sessions(
            task,
            store,
            harnesses,
            config,
            own.clones(),
            &under.usage_limit,
        ),
        runs: runs.clone(),
        work: config.work.clone(),
        operator_env: config.operator_env.clone(),
        linewright_env: config.linewright_env.clone(),
        repo: setting.settings.clone(),
        required_label: config.require_label.clone(),
        sessions_dir: out.path().join(RUN_SESSIONS),
        records_input: false,
        earlier: EarlierSessions::Given(earlier),
        trial: Some(Trialled {
            only: start.start.only(),
            configuration: configuration.map(|c| c.settings().clone()),
        }),
    });
    let kept: crate::runs::Files = files
        .read()
        .iter()
        .map(|(path, bytes)| {
            (
                path.to_string(),
                String::from_utf8_lossy(bytes).into_owned(),
            )
        })
        .collect();
    let files_id = runs.keep_files(&kept).await?;
    let branch = branch_of(task);
    let pull = pull_of(task, branch.as_deref());
    let item = task.item();
    let now = setting.clock.now();
    let id = runs
        .begin(&Begin {
            entry_key: None,
            started_by: StartedBy {
                event: serde_json::to_value(&start.event).context("writing the event as JSON")?,
                entry: start.entry,
            },
            item: item.map(|number| StartedItem {
                number,
                at_start: AtStart::Open,
            }),
            pull,
            branch: branch.clone(),
            files: files_id,
            operator_env: shell.operator_env.clone(),
            at: now,
        })
        .await?;
    out.began(id);
    info!(run = %id, task = %task.run(), target = %task.target(), "running a trial");
    let (at, whence) = match start.start.position() {
        Some(position) => (
            At::Working(position.clone()),
            run::Whence::AtStage(position.clone()),
        ),
        None => (At::Acting(After::Entry), run::Whence::Start),
    };
    let state = RunState {
        id,
        entry: start.entry,
        item,
        pull,
        root: start.start.root(),
        at,
        failed: false,
    };
    let (stopping, stops) = Stopping::new();
    let cancel = under.cancel.clone();
    let cancelling = tokio::spawn(async move {
        cancel.cancelled().await;
        stopping.stop(Stop::Cancel);
    });
    let drove = run::drive(
        Arc::clone(&shell),
        run::Begun {
            state,
            files: Arc::clone(files),
            operator_env: Arc::new(shell.operator_env.clone()),
            event: start.event,
            branch,
            whence,
        },
        stops,
    )
    .await;
    cancelling.abort();
    if let Ok(Driven::Done | Driven::Failed | Driven::Cancelled) = drove.driven {
        run::let_go(shell.sessions.store.as_ref(), id, drove.state.on()).await;
    }
    drop(setting);
    let ending = match drove.driven {
        Ok(Driven::Done) => Ending::Done,
        Ok(Driven::Failed) => Ending::Failed,
        Ok(Driven::Cancelled | Driven::Stopped) => Ending::Cancelled,
        Err(error) => {
            warn!(run = %id, error = format!("{error:#}"), "a trial's run stopped partway");
            Ending::Failed
        }
    };
    let recorded = runs
        .get(id)
        .await?
        .context("the trial's run is not recorded")?;
    match runs.session_starts(id).await {
        Ok(starts) => out.sessions_started(starts),
        Err(e) => warn!(
            run = %id,
            error = format!("{e:#}"),
            "reading when the sessions of a trial's run started failed"
        ),
    }
    RunFiles::new(out.path()).write(&recorded)?;
    let stages: Vec<StageGone> = recorded
        .stages
        .leaves()
        .map(|visit| StageGone {
            stage: visit.stage.clone(),
            round: visit.round,
            outcome: visit.outcome.clone(),
        })
        .collect();
    out.write(
        STAGES,
        &format!(
            "{}\n",
            serde_json::to_string_pretty(&stages).context("writing the stages")?
        ),
    )?;
    Ok(ending)
}

/// A directory of a trial's or a scorer's own, among the trials', and what
/// winds up the clones made in it.
#[derive(Clone, Copy)]
struct OwnDir<'a> {
    path: &'a Path,
    clones_winding_up: &'a WindingUp,
}

impl OwnDir<'_> {
    /// The clones made in it.
    fn clones(self) -> Clones {
        Clones::new(self.path, self.clones_winding_up.clone())
    }
}

/// Runs `work` in a new directory of its own, named `prefix`, among the
/// trials' under `work_dir`, and removes the directory through `winding_up`
/// once the clones made in it are wound up. The directories of earlier ones that a signal ended are removed
/// meanwhile.
///
/// # Errors
///
/// When the directory cannot be made: `work` does not run then.
async fn in_own_dir<T>(
    work_dir: &Path,
    winding_up: WindingUp,
    prefix: &str,
    work: impl AsyncFnOnce(OwnDir<'_>) -> T,
) -> Result<T> {
    let trials = Clones::new(&work_dir.join(TRIALS), winding_up.clone());
    trials.sweep(std::collections::BTreeSet::new());
    let own = trials
        .make(prefix)
        .await
        .with_context(|| format!("creating the {prefix}'s own directory"))?;
    let clones_winding_up = WindingUp::new(winding_up.clock().clone());
    let done = work(OwnDir {
        path: own.path(),
        clones_winding_up: &clones_winding_up,
    })
    .await;
    clones_winding_up.wait().await;
    drop(own);
    Ok(done)
}

/// What a task gives the sessions run on it in place of GitHub: a model of
/// GitHub seeded from the task, Linewright's files on its default branch, its
/// environment and a `gh` kept from the task's repository. That `gh` reaches
/// GitHub only while the setting lives.
pub struct Setting {
    /// The model of GitHub, as the task's run found it.
    pub store: Arc<dyn Store>,
    /// The clock of the model, running from the task's start.
    pub clock: Arc<dyn Clock>,
    /// Linewright's files on the task's default branch.
    pub repo: RepoLayer,
    /// The repository's settings, as the task's properties and the config
    /// give them.
    pub settings: RepoSettings,
    /// What sessions copy the environment from.
    pub environment: Source,
    gate: Gate,
}

impl Setting {
    /// Prepares the setting of a scorer's session on `task` with `config`,
    /// its clock keeping `base`'s pace from the task's start: seeds the
    /// model of GitHub at `root`, its repository at `repository`, refuses a
    /// `config.yaml` on the task's default branch that Linewright cannot
    /// use, prepares the environment, handing the output of its build and
    /// its time to `build_log` when this built it, and starts the gate of
    /// the sessions' `gh`.
    ///
    /// # Errors
    ///
    /// [`Unrun::BuildFailed`] when the environment's build fails, and
    /// [`Unrun::Failed`] when the model of GitHub cannot be seeded, the
    /// task's `config.yaml` cannot be used, the environment cannot be had,
    /// `build_log` fails, or the gate cannot be started.
    pub async fn prepare(
        task: &Task,
        config: &FactoryConfig,
        base: &Arc<dyn Clock>,
        root: &Path,
        repository: &Path,
        build_log: impl Fn(&BuildLog) -> Result<()>,
    ) -> Result<Setting, Unrun> {
        let clock: Arc<dyn Clock> = Arc::new(RunningFrom::new(base.clone(), task.start()));
        let seeded = LocalStore::from_task(root, repository, task, clock.clone())
            .await
            .context("seeding the model of GitHub from the task")?;
        let store: Arc<dyn Store> = Arc::new(seeded);
        let properties = task.properties();
        let settings = properties.settings.clone();
        let repo = RepoLayer::read(store.as_ref(), &settings.default_branch)
            .await
            .context("reading Linewright's files in the task")?;
        if let Some(file) = repo
            .unusable
            .iter()
            .find(|file| file.path == repo_files::CONFIG)
        {
            return Err(anyhow!(
                "the task cannot be scored: {} on its default branch cannot be used: {}",
                file.path,
                file.error
            )
            .into());
        }
        let head = task
            .heads()
            .get(&settings.default_branch)
            .context("the task lacks the head of its default branch")?;
        let builder = environment::Builder {
            store: store.clone(),
            github_token: config.session_token.given().to_string(),
            bash: config.bash.clone(),
            clock: base.clone(),
            redaction: config.secrets.redaction().clone(),
            given: config.environments.pipeline.clone(),
            default_branch: settings.default_branch.clone(),
            winding_up: config.winding_up.clone(),
            database: config.database.clone(),
        };
        let max_age = TimeDelta::from_std(config.work.setup_max_age(&repo.settings))
            .context("`setup.max-age` is too long")?;
        let prepared = trials::prepare(
            &trials::dir(config.database.work_dir()),
            head,
            builder,
            config.work.setup(&repo.settings),
            base.now(),
            max_age,
        )
        .await;
        let environment = match prepared {
            Ok(in_use) => {
                if let Some(build) = in_use.built() {
                    build_log(build)?;
                }
                in_use.source()
            }
            Err(trials::Unprepared::Failed(failed)) => {
                if let Some(build) = &failed.output {
                    build_log(build)?;
                }
                return Err(failed.into());
            }
            Err(e @ trials::Unprepared::Unavailable(_)) => return Err(Unrun::Failed(e.into())),
        };
        let gate = Gate::start(&properties.settings.repo, Upstream::GitHub)
            .context("starting the gate of the sessions' gh")?;
        Ok(Setting {
            store,
            clock,
            repo,
            settings,
            environment,
            gate,
        })
    }

    /// How far the sessions' `gh` reaches: not to the task's repository.
    pub fn gh(&self) -> GhReach {
        self.gate.gh()
    }

    /// The parts the sessions run on `task` in this setting share, with
    /// `config` and `harnesses`: they fetch from and clone `store`, make their
    /// clones in `clones`, and their waits for the usage limit hold runs in
    /// `usage_limit`.
    pub(crate) fn sessions(
        &self,
        task: &Task,
        store: Arc<dyn Store>,
        harnesses: Harnesses,
        config: &FactoryConfig,
        clones: Clones,
        usage_limit: &UsageLimitWaits,
    ) -> Sessions {
        Sessions {
            store,
            harnesses,
            bash: config.bash.clone(),
            clock: self.clock.clone(),
            identity: task.properties().identity.clone(),
            default_branch: self.settings.default_branch.clone(),
            secrets: config.secrets.clone(),
            clones,
            environment: self.environment.clone(),
            gh: self.gh(),
            result_retries: config.result_retries,
            usage_limit: usage_limit.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::pipeline::check_pipeline;
    use crate::runs::{StageVisit, VisitKind};

    /// A pipeline whose group `build` holds `write` and the inner group
    /// `polish`, of `tidy` and `checks`.
    const NESTED: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    then: plan
stages:
  plan:
    worker: builder
    prompt: prompts/plan.md
    result: results/done.schema.json
    next:
      done:
        then: build
  build:
    start: write
    stages:
      write:
        worker: builder
        prompt: prompts/write.md
        result: results/done.schema.json
        next:
          done:
            then: polish
      polish:
        start: tidy
        stages:
          tidy:
            worker: builder
            prompt: prompts/tidy.md
            result: results/done.schema.json
            next:
              done:
                then: checks
          checks:
            worker: builder
            prompt: prompts/checks.md
            result: results/done.schema.json
            next:
              passed: {}
              failed: {}
        next:
          passed: {}
          failed: {}
    next:
      passed: {}
      failed: {}
";

    fn stage(name: &str) -> StageName {
        name.parse().unwrap()
    }

    fn visit(name: &str, kind: VisitKind) -> StageVisit {
        let at = "2026-10-14T12:00:00Z".parse().unwrap();
        StageVisit {
            stage: name.to_owned(),
            round: NonZeroU32::MIN,
            kind,
            outcome: None,
            started_at: at,
            ended_at: Some(at),
        }
    }

    fn costing(usd: f64) -> VisitKind {
        VisitKind::Agent {
            outputs: vec![],
            cost: Some(Figures(BTreeMap::from([(
                "opus".to_owned(),
                Spend {
                    tokens: None,
                    usd: Usd::new(usd),
                },
            )]))),
        }
    }

    fn group(visits: Vec<StageVisit>) -> VisitKind {
        VisitKind::Group {
            stages: StageVisits::new(visits),
        }
    }

    /// A run through `plan`, then `build`, whose inner group `polish` it
    /// went through twice.
    fn through_build() -> StageVisits {
        StageVisits::new(vec![
            visit("plan", costing(1.0)),
            visit(
                "build",
                group(vec![
                    visit("write", costing(0.5)),
                    visit(
                        "polish",
                        group(vec![
                            visit("tidy", costing(0.25)),
                            visit("checks", costing(0.0)),
                        ]),
                    ),
                    visit("polish", group(vec![visit("tidy", costing(0.125))])),
                ]),
            ),
        ])
    }

    fn costs(spent: &[StageSpent]) -> Vec<(&str, Option<Usd>)> {
        spent
            .iter()
            .map(|cost| (cost.stage.as_str(), cost.money))
            .collect()
    }

    #[test_log::test]
    fn the_cost_by_stage_of_a_group_lists_its_own_stages_with_an_inner_group_as_one() {
        let pipeline = check_pipeline(Some(NESTED)).unwrap();

        let spent = cost_by_stage(&through_build(), &pipeline, &Target::Stage(stage("build")));

        assert_eq!(
            costs(&spent),
            [("write", Usd::new(0.5)), ("polish", Usd::new(0.375))]
        );
    }

    #[test_log::test]
    fn the_cost_by_stage_of_the_whole_pipeline_lists_its_stages_with_a_group_as_one() {
        let pipeline = check_pipeline(Some(NESTED)).unwrap();

        let spent = cost_by_stage(&through_build(), &pipeline, &Target::Pipeline);

        assert_eq!(
            costs(&spent),
            [("plan", Usd::new(1.0)), ("build", Usd::new(0.875))]
        );
    }

    #[test_log::test]
    fn a_trial_of_an_agent_stage_has_no_cost_by_stage() {
        let pipeline = check_pipeline(Some(NESTED)).unwrap();

        let spent = cost_by_stage(&through_build(), &pipeline, &Target::Stage(stage("write")));

        assert_eq!(costs(&spent), []);
    }

    fn worker(name: &str) -> WorkerName {
        WorkerName::new(name).unwrap()
    }

    fn held(name: &str, harness: HarnessKind) -> (WorkerName, HarnessKind, PathBuf) {
        (
            worker(name),
            harness,
            PathBuf::from(format!("sessions/{name}/transcript.jsonl")),
        )
    }

    #[test_log::test]
    fn a_task_is_refused_naming_the_first_worker_by_name_that_the_trial_runs_on_another_harness() {
        let sessions = [
            held("builder", HarnessKind::Claude),
            held("designer", HarnessKind::Claude),
            held("reviewer", HarnessKind::Claude),
            held("tester", HarnessKind::Antigravity),
        ];
        let trial = |of: &WorkerName| match of.as_str() {
            "builder" => None,
            "tester" => Some(HarnessKind::Claude),
            _ => Some(HarnessKind::Antigravity),
        };

        let refused = other_harness(&sessions, trial);

        assert_eq!(
            refused.map(|refused| refused.to_string()),
            Some(
                "its session of `designer` ran on claude, and the trial runs `designer` on \
                 antigravity"
                    .to_owned()
            ),
        );
    }

    #[test_log::test]
    fn a_task_whose_sessions_the_trial_runs_on_their_harnesses_or_on_none_is_not_refused() {
        let sessions = [
            held("builder", HarnessKind::Antigravity),
            held("reviewer", HarnessKind::Claude),
        ];
        let trial = |of: &WorkerName| (of.as_str() == "reviewer").then_some(HarnessKind::Claude);

        assert_eq!(
            other_harness(&sessions, trial).map(|refused| refused.to_string()),
            None
        );
    }
}
