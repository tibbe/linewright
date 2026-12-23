//! The run shell: does for one run what the engine decides, from its start
//! until it ends. Each step is the engine's: the shell
//! does it, reports what happened, and does the next.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde_json::Value;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::runs::{
    Arrived, End, Journalled, Next, NumberedSession, Output, OutputKey, Ran, RunId, Runs,
    SessionNumber, SessionReports, StageSession, UnexpectedEnd, Visit, WorkerSession, WriteKey,
};
use crate::session::{
    self, AfterRefusal, Cancellation, CannotContinue, Earlier, Ended, Failure, LogTail,
    RecordsSessions, SessionCtx, SessionOrigin, Sessions, Staleness, Workspace, infra,
    lock_set_whole, retries_infrastructure_failure,
};
use crate::store::operations::{
    self, Doubt, Label, Missing, Reason, RepoFacts, RunFacts, Write, WriteError, Written,
};
use linewright_core::attachments;
use linewright_core::checks::CommitChecks;
use linewright_core::clock::Clock;
use linewright_core::cost::{Figures, SessionBefore, SessionCost, StageSpend, TurnDollars};
use linewright_core::domain::{CommentId, Item, Mergeability, Number, Timestamp, label};
use linewright_core::engine::{
    self, Advance, After, At, FailReason, Happened, Moved, OutputFailed, Position, RunState,
    advance,
};
use linewright_core::git::CommitId;
use linewright_core::harness::{
    ByHarness, HarnessKind, NextTurn, Purpose, Reported, Reporter, SessionRef, Variables,
};
use linewright_core::input;
use linewright_core::merge_notice::{self, MergeNotice};
use linewright_core::outputs::{
    self, Asked, Can, ItemShown, Made, MergeShown, Needs, OutputError, OutputName, Planned,
    PullShown, Reads, Required, ReviewStep, Shown, Step, Unmergeable,
};
use linewright_core::pipeline::{AgentStage, Files, Outcome, Stage, StageName, WorkerName};
use linewright_core::prompts;
use linewright_core::results::{self, ParseError};
use linewright_core::session_env::{Given, OperatorEnv, SessionEnv};
use linewright_core::store::changes::{ItemRead, StorePull};
use linewright_core::store::json::{EventJson, ItemJson, NonEmpty, PullJson, PullState};
use linewright_core::store::{self, RequestFailed, Store};
use linewright_core::transcript;
use linewright_core::work_settings::{Partial, SessionSettings, SessionWork};

/// What every run shares: the store, the sessions' parts, the record, and
/// what the sessions' settings and environments are made from.
pub(crate) struct Shell {
    pub sessions: Sessions,
    pub runs: Runs,
    pub work: SessionWork,
    /// The operator's `session-env` and `session-pass-env` that a run
    /// starts with. A run's sessions' variables are made from its own
    /// ([`Begun::operator_env`]).
    pub operator_env: OperatorEnv,
    pub linewright_env: LinewrightEnv,
    pub repo: store::RepoSettings,
    /// The label that `require-label` names.
    pub required_label: Option<String>,
    /// Where the records of the runs' sessions are made.
    pub sessions_dir: PathBuf,
    /// Whether each run records what it is given, at its start and as each
    /// of its agent stages starts.
    pub records_input: bool,
    pub earlier: EarlierSessions,
    /// In a trial, what its run does beside what a run of `serve` does.
    pub trial: Option<Trialled>,
}

/// Where the earlier session of each worker that a new session of the
/// worker in a run may continue comes from.
#[derive(Clone, Debug)]
pub(crate) enum EarlierSessions {
    /// The record: the worker's sessions of the earlier runs that held the
    /// run's item, which go stale 14 days after they last worked. A session
    /// that a restarted stage starts anew starts as the one it replaces.
    OfItems,
    /// These sessions, by worker, which never go stale.
    Given(BTreeMap<WorkerName, Earlier>),
}

/// What a trial's run does beside what a run of `serve` does.
#[derive(Clone, Debug, Default)]
pub(crate) struct Trialled {
    /// The one agent stage that it does, after whose result's outputs it is
    /// done, where it does one.
    pub only: Option<StageName>,
    /// The settings of its configuration, over the workers'.
    pub configuration: Option<Partial>,
}

impl Trialled {
    /// Whether `stage` is the one agent stage that the run does.
    fn only_at(&self, stage: &StageName) -> bool {
        self.only.as_ref() == Some(stage)
    }
}

/// Linewright's environment, which a session is given the part of that
/// its settings let through.
#[derive(Clone, Debug, Default)]
pub struct LinewrightEnv {
    pub variables: Arc<Vec<(OsString, OsString)>>,
    /// The variables that Linewright sets in a session itself.
    pub set_by_linewright: Vec<&'static str>,
    /// The variables of each harness's program.
    pub harnesses: ByHarness<Variables>,
}

impl LinewrightEnv {
    /// What a session of the harness `harness` whose settings give
    /// `session_env` is given.
    pub(crate) fn given(&self, session_env: &SessionEnv, harness: HarnessKind) -> Arc<Given> {
        Arc::new(
            session_env
                .split(
                    self.variables.iter().cloned(),
                    &self.set_by_linewright,
                    self.harnesses.get(harness),
                )
                .given,
        )
    }
}

/// A run that starts, or goes on after a restart, as it is recorded.
pub(crate) struct Begun {
    pub state: RunState,
    pub files: Arc<Files>,
    /// The operator's `session-env` and `session-pass-env` as the run
    /// started, which its sessions' variables are made from.
    pub operator_env: Arc<OperatorEnv>,
    pub event: EventJson,
    pub branch: Option<String>,
    pub whence: Whence,
}

/// Where a run's drive takes it up.
pub(crate) enum Whence {
    /// At its start.
    Start,
    /// At the agent stage at this position, which it comes to
    /// from outside every group, its entry left out.
    AtStage(Position),
    /// Where a restart left it in flight, as the record kept it.
    Restart(Restored),
    /// Where it failed, as the record kept it, a person having resumed it.
    Resume(Restored),
}

/// What a drive takes a run up from: its start, a stage, a restart or a
/// resume.
enum First {
    Started,
    AtStage(Position),
    Restarted,
    Resumed,
}

/// What the record kept of a run that a restart left in flight, beside
/// where it was.
#[derive(Clone, Debug)]
pub(crate) struct Restored {
    /// The stage that it was at, `None` before its first.
    pub stage: Option<KeptStage>,
    /// Its clone, by its name under `clones`.
    pub clone: Option<String>,
    /// The head of its branch that it last took or pushed.
    pub taken: Option<CommitId>,
}

/// The stage that a run that a restart left in flight was at.
#[derive(Clone, Debug)]
pub(crate) struct KeptStage {
    pub visit: Visit,
    /// Its result, once accepted.
    pub result: Option<Value>,
    /// Whether it was recorded as ended, the outputs of its result all
    /// done.
    pub ended: bool,
    /// What its turns cost, as far as the record keeps it.
    pub cost: Option<Figures>,
}

/// How a working run is stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// `serve` stops: the run's session ends, once the output in progress
    /// is done, and the run stays in flight, to go on at the next start.
    Exit,
    /// A person stopped it: once the outputs in progress are made, it is
    /// cancelled.
    Cancel,
}

impl Stop {
    /// The stop of a run stopped by `self` after `earlier`: a cancel, once
    /// either is one.
    fn after(self, earlier: Option<Stop>) -> Stop {
        match (earlier, self) {
            (Some(Stop::Cancel), _) | (_, Stop::Cancel) => Stop::Cancel,
            (None | Some(Stop::Exit), Stop::Exit) => Stop::Exit,
        }
    }
}

/// The factory's end of what stops a run's drive.
#[derive(Clone)]
pub(crate) struct Stopping {
    stop: Arc<watch::Sender<Option<Stop>>>,
    sessions: CancellationToken,
}

/// The drive's end of what stops it, from [`Stopping::new`].
pub(crate) struct Stops {
    stop: watch::Receiver<Option<Stop>>,
    sessions: CancellationToken,
}

impl Stopping {
    pub fn new() -> (Stopping, Stops) {
        let (stop, stopped) = watch::channel(None);
        let sessions = CancellationToken::new();
        (
            Stopping {
                stop: Arc::new(stop),
                sessions: sessions.clone(),
            },
            Stops {
                stop: stopped,
                sessions,
            },
        )
    }

    /// Stops the run as `stop` says, a cancel taking the place of an exit,
    /// and ends its session.
    pub fn stop(&self, stop: Stop) {
        self.stop.send_modify(|now| *now = Some(stop.after(*now)));
        self.sessions.cancel();
    }

    /// How the run was stopped, if it was.
    pub fn stopped(&self) -> Option<Stop> {
        *self.stop.borrow()
    }
}

impl Stops {
    fn now(&self) -> Option<Stop> {
        *self.stop.borrow()
    }
}

/// Where a run's drive left it.
#[derive(Debug)]
pub(crate) enum Driven {
    Done,
    Failed,
    Cancelled,
    /// Stopped by [`Stop::Exit`], in flight, its clone kept.
    Stopped,
}

/// A run's drive: the run, as it was left, and where.
pub(crate) struct Drove {
    pub state: RunState,
    pub driven: Result<Driven>,
}

/// Drives the run `begun`, which `shell` recorded, from its start, or from
/// where a restart left it, until it ends or `stops` stops it.
pub(crate) async fn drive(shell: Arc<Shell>, begun: Begun, stops: Stops) -> Drove {
    let Begun {
        state,
        files,
        operator_env,
        event,
        branch,
        whence,
    } = begun;
    let (stage, clone_kept, taken, first) = match whence {
        Whence::Start => (None, None, None, First::Started),
        Whence::AtStage(position) => (None, None, None, First::AtStage(position)),
        Whence::Restart(Restored {
            stage,
            clone,
            taken,
        }) => (stage, clone, taken, First::Restarted),
        Whence::Resume(Restored {
            stage,
            clone,
            taken,
        }) => (stage, clone, taken, First::Resumed),
    };
    let mut run = Run {
        shell: &shell,
        state,
        files,
        operator_env,
        event,
        branch,
        clone: None,
        clone_kept,
        taken,
        filed: Vec::new(),
        stops,
        journal: std::collections::BTreeMap::new(),
        kept_stage: stage,
        full_timeout: false,
        resumed: false,
        journal_stale: false,
    };
    let driven = match run.go(first).await {
        Err(error) => run.failed_on_github(error).await,
        driven => driven,
    };
    if let Err(error) = &driven {
        warn!(
            run = %run.state.id,
            error = format!("{error:#}"),
            "the run stopped partway; it stays in flight"
        );
    }
    if matches!(driven, Ok(Driven::Stopped) | Err(_))
        && let Some(clone) = run.clone.take()
    {
        clone.keep();
    }
    Drove {
        state: run.state,
        driven,
    }
}

/// A run as its drive has it.
struct Run<'a> {
    shell: &'a Shell,
    state: RunState,
    files: Arc<Files>,
    /// The operator's `session-env` and `session-pass-env` as the run
    /// started.
    operator_env: Arc<OperatorEnv>,
    event: EventJson,
    branch: Option<String>,
    clone: Option<Workspace>,
    /// The name of the clone that the record keeps as the run's.
    clone_kept: Option<String>,
    /// The head of the run's branch in the store when the run last pushed it
    /// or took it.
    taken: Option<CommitId>,
    /// The issues filed by the outputs of the result being made.
    filed: Vec<Number>,
    stops: Stops,
    /// The journal of the writes begun before a restart and not yet made
    /// again since.
    journal: std::collections::BTreeMap<WriteKey, Journalled>,
    /// For a run that a restart left in flight, the stage that it was at,
    /// until that stage is taken up again.
    kept_stage: Option<KeptStage>,
    /// Whether the next session's timeout counts from nothing.
    full_timeout: bool,
    /// Whether a person resumed the run, so that the outputs that failed,
    /// and those that need them, are made again.
    resumed: bool,
    /// Whether a person resumed the run in this drive, so that the writes
    /// its journal says it made moved nothing now.
    journal_stale: bool,
}

/// How an agent stage, with the outputs of its result, went.
enum StageWent {
    /// Its outputs are made.
    Done,
    Failed(FailReason, Option<LogTail>),
    /// A stop ended its session, or came before the next of its outputs.
    Stopped,
}

/// What the outputs of a result share as they are made.
struct InMaking<'a> {
    asked: &'a Asked,
    visit: Visit,
    repo: RepoFacts,
    made: Made,
    /// Whether each output of the result, by its index, succeeded.
    succeeded: Vec<bool>,
    attachments: Option<&'a attachments::Dir>,
}

/// How making one output went.
enum One {
    /// It ended, having made these issues and pull requests.
    Ended(End, Vec<Output>),
    /// The store refused it for a reason that the session can fix.
    SendBack(Reason),
}

/// What an output comes to before its writes are made.
enum Prepared {
    /// It ended without a write.
    Ended(End),
    /// Its comment is held for the review of the pull request `0`.
    Held(Number),
    /// These writes make it.
    Writes(Vec<Write>),
}

/// How making a step went.
enum Stepped {
    /// Its outputs ended, each by its index, having made these issues and
    /// pull requests.
    Ended(Vec<(usize, End)>, Vec<Output>),
    /// The store refused the output named so for a reason that the session
    /// can fix.
    SendBack(OutputName, Reason),
}

/// How making the outputs of a result went.
enum Making {
    /// Each was made, or skipped, making these issues and pull requests.
    Done(Vec<Output>),
    /// The result cannot be made as it is, for these reasons, which go back
    /// to the session: they are those of `output` where one was refused.
    SendBack {
        output: Option<OutputName>,
        reasons: NonEmpty<Reason>,
    },
    Failed(FailReason),
    /// `serve` stops before the next write.
    Stopped,
}

impl Run<'_> {
    fn id(&self) -> RunId {
        self.state.id
    }

    fn now(&self) -> linewright_core::domain::Timestamp {
        self.shell.sessions.clock.now()
    }

    fn store(&self) -> &dyn Store {
        self.shell.sessions.store.as_ref()
    }

    /// The next step after `happened`, by the engine.
    fn next(&self, happened: Happened) -> Result<Advance> {
        advance(&self.state, self.files.pipeline(), happened).map_err(|mismatch| anyhow!(mismatch))
    }

    /// Drives the run on from `first`: its start, a stage, a restart that
    /// left it in flight, or a resume.
    async fn go(&mut self, first: First) -> Result<Driven> {
        let mut step = match first {
            First::Started => self.next(Happened::Started)?,
            First::AtStage(position) => {
                engine::come_to(&self.state, self.files.pipeline(), position)
                    .map_err(|mismatch| anyhow!(mismatch))?
            }
            First::Restarted => {
                self.restart().await?;
                self.next(Happened::Restarted)?
            }
            First::Resumed => {
                info!(run = %self.id(), at = ?self.state.at, "the run goes on where it failed");
                self.take_up_again().await?;
                self.resumed = true;
                self.journal_stale = true;
                if !matches!(self.state.at, At::Acting(After::Outcome { .. })) {
                    self.kept_stage = None;
                }
                let step = self.next(Happened::Resumed)?;
                self.state.failed = false;
                self.full_timeout = matches!(step, Advance::Work { .. });
                step
            }
        };
        loop {
            let stop = match (&step, self.stops.now()) {
                (Advance::Make { .. } | Advance::Work { .. }, stop)
                | (Advance::Done { .. }, stop @ Some(Stop::Cancel)) => stop,
                (
                    Advance::Done { .. } | Advance::Fail(_) | Advance::Cancelled | Advance::Discard,
                    _,
                ) => None,
            };
            if let Some(stop) = stop {
                return self.stopped(stop).await;
            }
            step = match step {
                Advance::Make { after } => {
                    self.state.at = At::Acting(after.clone());
                    let kept = match &after {
                        After::Entry => None,
                        After::Outcome { .. } => Some(self.kept_stage.take().context(
                            "an outcome's outputs are made apart from its stage only after a restart",
                        )?),
                    };
                    if kept.as_ref().is_some_and(|kept| kept.ended) {
                        step = self.next(Happened::OutputsMade)?;
                        continue;
                    }
                    let files = Arc::clone(&self.files);
                    let making = match (&after, &kept) {
                        (After::Outcome { position, .. }, Some(kept)) => {
                            match agent(&files, &position.stage) {
                                Some(stage) => {
                                    let result = kept.result.clone().unwrap_or(Value::Null);
                                    let attachments = self.attachments_of(&after).await?;
                                    self.make_outputs(
                                        stage.can(),
                                        &result,
                                        kept.visit,
                                        attachments.as_ref(),
                                    )
                                    .await?
                                }
                                None => Making::Done(vec![]),
                            }
                        }
                        _ => Making::Done(vec![]),
                    };
                    match making {
                        Making::Done(outputs) => {
                            if let (After::Outcome { outcome, .. }, Some(kept)) = (&after, &kept) {
                                self.shell
                                    .runs
                                    .stage_ended(
                                        self.id(),
                                        kept.visit,
                                        outcome.as_str(),
                                        &outputs,
                                        None,
                                        self.now(),
                                    )
                                    .await?;
                            }
                            self.next(Happened::OutputsMade)?
                        }
                        Making::Stopped => return self.stopped_now().await,
                        Making::SendBack { output, reasons } => {
                            let secret = reasons.iter().any(|reason| {
                                matches!(
                                    reason,
                                    Reason::HeldCredential(_) | Reason::PushedSecret(_)
                                )
                            });
                            let reason = match output {
                                _ if secret => FailReason::SecretPushedOutsideAResult,
                                Some(output) => FailReason::OutputsFailed(NonEmpty::new(
                                    OutputFailed {
                                        output,
                                        error: OutputError::Store {
                                            error: prompts::joined(&texts(&reasons)),
                                        },
                                    },
                                    vec![],
                                )),
                                None => FailReason::Session(UnexpectedEnd::NotAccepted {
                                    why: prompts::joined(&texts(&reasons)),
                                }),
                            };
                            self.next(Happened::Failed(reason))?
                        }
                        Making::Failed(reason) => self.next(Happened::Failed(reason))?,
                    }
                }
                Advance::Work { position, moved } => {
                    self.state.at = At::Working(position.clone());
                    match Box::pin(self.agent_stage(&position, &moved)).await? {
                        StageWent::Done if self.only_at(&position.stage) => Advance::Done {
                            moved: Moved::default(),
                        },
                        StageWent::Done => self.next(Happened::OutputsMade)?,
                        StageWent::Failed(reason, tail) => {
                            return self.fail(&reason, tail.as_ref()).await;
                        }
                        StageWent::Stopped => return self.stopped_now().await,
                    }
                }
                Advance::Done { .. } => {
                    self.shell.runs.done(self.id(), self.now()).await?;
                    self.clone = None;
                    info!(run = %self.id(), "the run is done");
                    return Ok(Driven::Done);
                }
                Advance::Fail(reason) => return self.fail(&reason, None).await,
                Advance::Cancelled | Advance::Discard => return self.cancelled().await,
            };
        }
    }

    /// What the stop that stopped the run makes of it.
    async fn stopped_now(&mut self) -> Result<Driven> {
        let stop = self.stops.now().context("the run stopped with no stop")?;
        self.stopped(stop).await
    }

    /// What the stop `stop` makes of the run.
    async fn stopped(&mut self, stop: Stop) -> Result<Driven> {
        match stop {
            Stop::Exit => {
                info!(run = %self.id(), "the run stops, in flight, to go on at the next start");
                Ok(Driven::Stopped)
            }
            Stop::Cancel => match self.next(Happened::Stopped)? {
                Advance::Cancelled => self.cancelled().await,
                other @ (Advance::Make { .. }
                | Advance::Work { .. }
                | Advance::Done { .. }
                | Advance::Fail(_)
                | Advance::Discard) => Err(anyhow!("a stopped run is cancelled, not {other:?}")),
            },
        }
    }

    /// Records that the run was cancelled and removes its clone.
    async fn cancelled(&mut self) -> Result<Driven> {
        self.shell.runs.cancel(self.id(), self.now()).await?;
        self.clone = None;
        info!(run = %self.id(), "the run is cancelled");
        Ok(Driven::Cancelled)
    }

    /// Removes the run's clone, which the record then no longer keeps.
    async fn let_clone_go(&mut self) -> Result<()> {
        self.clone = None;
        if self.clone_kept.take().is_some() {
            self.shell.runs.keep_clone(self.id(), None).await?;
        }
        Ok(())
    }

    /// Records the run's clone, once made, as the record's.
    async fn keep_clone(&mut self) -> Result<()> {
        let Some(name) = self.clone.as_ref().map(Workspace::name) else {
            return Ok(());
        };
        if self.clone_kept.as_deref() != Some(name.as_str()) {
            self.shell.runs.keep_clone(self.id(), Some(&name)).await?;
            self.clone_kept = Some(name);
        }
        Ok(())
    }

    /// Records `head` as the head of the run's branch that it took or
    /// pushed.
    async fn took(&mut self, head: CommitId) -> Result<()> {
        self.shell.runs.took(self.id(), &head).await?;
        self.taken = Some(head);
        Ok(())
    }

    /// Takes up again, after a restart, the run's clone and the journal of
    /// its writes.
    async fn restart(&mut self) -> Result<()> {
        info!(run = %self.id(), at = ?self.state.at, "the run goes on where a restart left it");
        self.take_up_again().await
    }

    /// Takes up again the run's clone and the journal of its writes.
    async fn take_up_again(&mut self) -> Result<()> {
        if let Some(name) = self.clone_kept.clone() {
            self.clone = session::Workspace::reopen(&self.shell.sessions, &name).await?;
            if self.clone.is_none() {
                warn!(run = %self.id(), clone = name, "the run's clone is gone; a new one is made");
                self.let_clone_go().await?;
            }
        }
        self.read_journal().await
    }

    /// Takes up the journal of the writes begun and not yet made again.
    async fn read_journal(&mut self) -> Result<()> {
        self.journal = self
            .shell
            .runs
            .writes(self.id())
            .await?
            .into_iter()
            .map(|journalled| (journalled.key, journalled))
            .collect();
        Ok(())
    }

    /// The attachments directory of the session whose stage's outcome
    /// `after` is, for its outputs; none for an entry's.
    async fn attachments_of(&self, after: &After) -> Result<Option<attachments::Dir>> {
        let After::Outcome { position, .. } = after else {
            return Ok(None);
        };
        let Some(stage) = agent(&self.files, &position.stage) else {
            return Ok(None);
        };
        let session = self
            .shell
            .runs
            .session(self.id(), stage.worker().as_str())
            .await?;
        session
            .map(|numbered| {
                attachments::Dir::create(&numbered.session.record)
                    .context("opening the attachments directory")
            })
            .transpose()
    }

    /// Records the run's input as it entered each group of `moved`, by its
    /// visit in `arrived`, with the sessions of the group's workers.
    async fn record_groups_input(&self, moved: &Moved, arrived: &Arrived) -> Result<()> {
        let files = Arc::clone(&self.files);
        for (frame, visit) in moved.enters.iter().zip(&arrived.entered) {
            self.record_visit_input(*visit, files.pipeline().workers_in(&frame.group))
                .await?;
        }
        Ok(())
    }

    /// Records the run's input as its visit `visit` starts, with the
    /// session of each of `workers` that has one now.
    async fn record_visit_input<'w>(
        &self,
        visit: Visit,
        workers: impl IntoIterator<Item = &'w WorkerName>,
    ) -> Result<()> {
        let mut sessions = vec![];
        for worker in workers {
            if let Some(numbered) = self.shell.runs.session(self.id(), worker.as_str()).await? {
                sessions.push(numbered.session);
            }
        }
        record_input(
            self.shell,
            &self.state,
            self.branch.as_deref(),
            &self.event,
            InputAt::Visit {
                visit,
                sessions: &sessions,
            },
        )
        .await;
        Ok(())
    }

    /// Fails the run where `error`, which stopped its drive, holds a
    /// request to GitHub that failed: a read that the run needed. Any other
    /// error, and any error once the run is stopped, is given back, leaving
    /// the run where it was.
    async fn failed_on_github(&mut self, error: anyhow::Error) -> Result<Driven> {
        let Some(failed) = RequestFailed::in_chain(&error) else {
            return Err(error);
        };
        if self.stops.now().is_some() {
            return Err(error);
        }
        warn!(run = %self.id(), error = self.redacted(&error), "a read of GitHub that the run needs failed");
        let reason = FailReason::GitHub {
            error: self.shell.sessions.secrets.redaction().apply(&failed.error),
        };
        self.fail(&reason, None).await
    }

    /// Records that the run failed for `reason`, keeps its clone, and, on
    /// its item, says why and adds `ready-for-human`.
    async fn fail(&mut self, reason: &FailReason, tail: Option<&LogTail>) -> Result<Driven> {
        self.state.failed = true;
        if let Some(clone) = self.clone.take() {
            clone.keep();
        }
        fail(self.shell, self.id(), self.state.item, reason, tail).await?;
        Ok(Driven::Failed)
    }

    /// The agent stage at `position`, with the outputs of its result: its
    /// worker's session sent the stage's prompt, its result checked and sent
    /// back as the contract says, and the outputs made.
    async fn agent_stage(&mut self, position: &Position, moved: &Moved) -> Result<StageWent> {
        let files = Arc::clone(&self.files);
        let stage = agent(&files, &position.stage)
            .with_context(|| format!("the pipeline has no agent stage `{}`", position.stage))?;
        let contract = files
            .contract(&position.stage)
            .with_context(|| format!("the stage `{}` has no contract", position.stage))?;
        let kept_cost = self.kept_stage.as_ref().and_then(|kept| kept.cost.clone());
        let visit = match self.kept_stage.take().map(|kept| kept.visit) {
            Some(visit) => {
                self.shell.runs.forget_writes(self.id(), visit).await?;
                self.journal.clear();
                visit
            }
            None => {
                let arrived = Box::pin(self.shell.runs.arrive(
                    self.id(),
                    moved,
                    position,
                    self.now(),
                ))
                .await?;
                Box::pin(self.record_groups_input(moved, &arrived)).await?;
                Box::pin(self.record_visit_input(arrived.visit, [stage.worker()])).await?;
                arrived.visit
            }
        };
        let worker = stage.worker().as_str();
        let worker_settings = files
            .pipeline()
            .workers()
            .get(stage.worker())
            .with_context(|| format!("the pipeline has no worker `{worker}`"))?;
        let resolved = self
            .shell
            .work
            .for_worker(
                worker_settings,
                files.settings(),
                &self.operator_env,
                self.shell
                    .trial
                    .as_ref()
                    .and_then(|trial| trial.configuration.as_ref()),
            )
            .map_err(|problem| anyhow!(problem))?;
        let given = self
            .shell
            .linewright_env
            .given(&resolved.session_env, resolved.model.value.harness());
        let settings = resolved.settings(given);
        let had = self.shell.runs.session(self.id(), worker).await?;
        let before = match &had {
            Some(had) => SessionBefore::GoesOn(&had.session.cost),
            None => SessionBefore::New,
        };
        let stage_spend = Arc::new(Mutex::new(StageSpend::new(before, kept_cost.as_ref())));
        let mut retries = 0;
        loop {
            let earlier = self.shell.runs.session(self.id(), worker).await?;
            let origin = match &earlier {
                Some(earlier) => earlier.session.origin.clone(),
                None => {
                    self.origin(stage.worker(), settings.model.value.harness())
                        .await?
                }
            };
            let counted = if self.full_timeout {
                Duration::ZERO
            } else {
                earlier
                    .as_ref()
                    .map_or(Duration::ZERO, |earlier| earlier.session.counted)
            };
            let records = StageRecords::new(
                self,
                worker,
                visit,
                (earlier.as_ref(), &origin),
                counted,
                &stage_spend,
            );
            let went = self
                .converse(
                    &StageAt {
                        position,
                        stage,
                        contract,
                        settings: &settings,
                        visit,
                    },
                    earlier.map(|numbered| numbered.session),
                    origin,
                    &records,
                )
                .await;
            let spend = records.stage_spend();
            if records.kept().is_some() {
                self.full_timeout = false;
            }
            let failed_to_start = records.earlier.is_none()
                && (!records.opened()
                    || (!records.turned()
                        && matches!(
                            went,
                            Err(Failure::Infrastructure(_)
                                | Failure::Ended(Ended {
                                    end: UnexpectedEnd::NotInstalled(_),
                                    ..
                                }))
                                | Ok(Conversed::Failed(_))
                        )));
            let stopped_new = records.earlier.is_none() && matches!(went, Err(Failure::Cancelled));
            if let Some(kept) = records.kept() {
                let next = if failed_to_start || stopped_new {
                    Next::StartsAnew
                } else {
                    Next::GoesOnInIt
                };
                self.shell.runs.keep_session(self.id(), &kept, next).await?;
            }
            self.shell
                .runs
                .stage_cost(self.id(), visit, spend.as_ref())
                .await?;
            match went {
                Err(Failure::Infrastructure(error))
                    if RequestFailed::in_chain(&error).is_some() =>
                {
                    return Err(error);
                }
                Err(Failure::Infrastructure(error)) if retries_infrastructure_failure(retries) => {
                    retries += 1;
                    let error = self.redacted(&error);
                    warn!(run = %self.id(), error, "the stage failed on its infrastructure; retrying once");
                }
                Err(Failure::Infrastructure(error)) => {
                    let error = self.redacted(&error);
                    return Ok(StageWent::Failed(
                        FailReason::Session(UnexpectedEnd::Infrastructure { error }),
                        None,
                    ));
                }
                Err(Failure::Ended(Ended { end, log_tail })) => {
                    return Ok(StageWent::Failed(FailReason::Session(end), log_tail));
                }
                Err(Failure::Cancelled) if self.stops.now().is_some() => {
                    return Ok(StageWent::Stopped);
                }
                Err(Failure::Cancelled) => {
                    return Err(anyhow!("the stage's session was cancelled"));
                }
                Ok(Conversed::Stopped) => return Ok(StageWent::Stopped),
                Ok(Conversed::Failed(reason)) => return Ok(StageWent::Failed(reason, None)),
                Ok(Conversed::Broken(error)) => return Err(error),
                Ok(Conversed::Done { outcome, outputs }) => {
                    self.shell
                        .runs
                        .stage_ended(
                            self.id(),
                            visit,
                            outcome.as_str(),
                            &outputs,
                            spend.as_ref(),
                            self.now(),
                        )
                        .await?;
                    return Ok(StageWent::Done);
                }
            }
        }
    }

    /// Records `result` as the accepted result of the stage of `visit`,
    /// with what its turns spent and the worker's session as it is, before
    /// any output of its result, so that a restart makes those left.
    async fn accepted(&self, visit: Visit, result: &Value, records: &StageRecords) -> Result<()> {
        self.shell
            .runs
            .accepted(self.id(), visit, result, records.stage_spend().as_ref())
            .await?;
        if let Some(kept) = records.kept() {
            self.shell
                .runs
                .keep_session(self.id(), &kept, Next::GoesOnInIt)
                .await?;
        }
        Ok(())
    }

    fn redacted(&self, error: &anyhow::Error) -> String {
        self.shell
            .sessions
            .secrets
            .redaction()
            .apply(&format!("{error:#}"))
    }

    /// The worker's session at the stage `at`: gone on in where `earlier`
    /// holds it, or else started from `origin`, until a result of the
    /// stage's contract is accepted and its outputs are made, or it fails.
    async fn converse(
        &mut self,
        at: &StageAt<'_>,
        earlier: Option<WorkerSession>,
        mut origin: SessionOrigin,
        records: &StageRecords,
    ) -> Result<Conversed, Failure> {
        let StageAt {
            position,
            stage,
            contract,
            settings,
            visit,
        } = *at;
        let shell = self.shell;
        let sessions = &shell.sessions;
        let cancel = Cancellation::within(&self.stops.sessions);
        let ctx = SessionCtx {
            settings,
            cancel: &cancel,
            records,
        };
        let from = self
            .branch
            .clone()
            .unwrap_or_else(|| sessions.default_branch.clone());
        let heads = sessions
            .store
            .heads(std::slice::from_ref(&from))
            .await
            .map_err(infra)?;
        let existing = heads.get(&from).cloned();
        let (clone_from, new_branch) = match (&self.branch, existing) {
            (Some(_), Some(head)) => {
                if self.clone.is_none() {
                    self.took(head).await.map_err(infra)?;
                }
                (from.clone(), None)
            }
            (Some(branch), None) => (sessions.default_branch.clone(), Some(branch.clone())),
            (None, _) => (from.clone(), None),
        };
        let opened = session::open_in_run(
            sessions,
            ctx,
            Purpose::Stage(position.stage.to_string()),
            earlier.as_ref().map(|s| s.record.clone()),
            &mut self.clone,
            (&clone_from, new_branch.as_deref()),
            records.counted,
        )
        .await;
        self.keep_clone().await.map_err(infra)?;
        let opened = opened?;
        records.opened_in_its_clone();
        let item = self
            .item_json()
            .await
            .map_err(|error| infra(error.context("reading what the run holds")))?;
        let session_id = records.harness.clone();
        let text = self
            .files
            .prompt(stage.prompt().as_str())
            .unwrap_or_default()
            .to_string();
        let repo = &shell.repo;
        let event = self.event.clone();
        let (mut spec, attachments) = opened.spec_of(session_id.clone(), |attachments| {
            prompts::stage(
                &text,
                &prompts::Facts {
                    repo: &repo.repo,
                    default_branch: &repo.default_branch,
                    attachments,
                },
                &item,
                &event,
                contract.schema(),
            )
        });
        let mut next = match (&earlier, &origin) {
            (Some(_), _) => NextTurn::Prompt {
                session: SessionRef::Id(session_id.clone()),
            },
            (None, SessionOrigin::Continues(continued)) => NextTurn::Prompt {
                session: SessionRef::Record(continued.record.clone()),
            },
            (None, SessionOrigin::Fresh(_)) => NextTurn::Start,
        };
        let mut send_backs = session::SendBacks::new(sessions.result_retries);
        let conversed = loop {
            let took = session::take_turn(sessions, ctx, &mut spec, next).await;
            if let Err(error) = records.worked(self.now()).await {
                break Ok(Conversed::Broken(error));
            }
            let turn = match took {
                Ok(turn) => turn,
                Err(failure) => {
                    let refused = CannotContinue::of(&failure)
                        .filter(|_| earlier.is_none())
                        .and_then(|error| origin.refused(error));
                    let fresh = match refused {
                        None => break Err(failure),
                        Some(AfterRefusal::Fail(reason)) => {
                            info!(run = %self.id(), %reason, "the session cannot go on");
                            break Ok(Conversed::Failed(reason));
                        }
                        Some(AfterRefusal::Fresh(reason)) => SessionOrigin::Fresh(Some(reason)),
                    };
                    info!(run = %self.id(), origin = ?fresh, "the session starts fresh");
                    origin = fresh;
                    if let Err(error) = records.started_from(&origin).await {
                        break Ok(Conversed::Broken(error));
                    }
                    next = NextTurn::Start;
                    continue;
                }
            };
            records.turned_in(&turn.session);
            let checked =
                results::read(&turn.message, sessions.secrets.redaction()).and_then(|object| {
                    let outcome =
                        results::check_stage(contract, &object).map_err(ParseError::Schema)?;
                    Ok((object, outcome))
                });
            let reasons = match checked {
                Err(error) => prompts::parse_reasons(&error),
                Ok((object, outcome)) => {
                    session::record(&spec, "result.json", &object.pretty());
                    let result = object.as_value();
                    match outputs::check(result, stage.can(), &self.repo_facts(), &self.facts(None))
                    {
                        Err(reasons) => texts(&reasons),
                        Ok(_) => {
                            let after = match self.next(Happened::StageEnded(outcome.clone())) {
                                Ok(Advance::Make { after }) => after,
                                Ok(other) => {
                                    break Err(infra(anyhow!(
                                        "an outcome is followed by its outputs, not {other:?}"
                                    )));
                                }
                                Err(error) => break Ok(Conversed::Broken(error)),
                            };
                            if let Err(error) = self.accepted(visit, result, records).await {
                                break Ok(Conversed::Broken(error));
                            }
                            if self.stops.now().is_some() {
                                break Ok(Conversed::Stopped);
                            }
                            self.state.at = At::Acting(after);
                            let making = spec.waits.deadline().paused();
                            let made = self
                                .make_outputs(stage.can(), result, visit, Some(&attachments))
                                .await;
                            drop(making);
                            let made = match made {
                                Ok(made) => made,
                                Err(error) => break Ok(Conversed::Broken(error)),
                            };
                            self.state.at = At::Working(position.clone());
                            match made {
                                Making::Done(outputs) => {
                                    self.state.at = At::Acting(After::Outcome {
                                        position: position.clone(),
                                        outcome: outcome.clone(),
                                    });
                                    break Ok(Conversed::Done { outcome, outputs });
                                }
                                Making::Failed(reason) => break Ok(Conversed::Failed(reason)),
                                Making::Stopped => break Ok(Conversed::Stopped),
                                Making::SendBack { reasons, .. } => {
                                    if let Err(error) =
                                        shell.runs.forget_writes(self.id(), visit).await
                                    {
                                        break Ok(Conversed::Broken(error));
                                    }
                                    texts(&reasons)
                                }
                            }
                        }
                    }
                }
            };
            let prompt = match send_backs.send_back(&reasons) {
                Ok(prompt) => prompt,
                Err(end) => {
                    let log = session::scrub(&turn.message, &spec.dir);
                    break Err(Ended {
                        end,
                        log_tail: LogTail::session(&log),
                    }
                    .into());
                }
            };
            next = NextTurn::Resume {
                session: SessionRef::Id(turn.session.clone()),
                prompt,
            };
        };
        session::end(sessions, &spec.record, &spec.report, spec.waits.deadline());
        conversed
    }

    /// Where a new session of `worker` in the run, on `harness`, starts
    /// from now.
    async fn origin(&self, worker: &WorkerName, harness: HarnessKind) -> Result<SessionOrigin> {
        let runs = &self.shell.runs;
        match &self.shell.earlier {
            EarlierSessions::OfItems => {
                if let Some(origin) = runs.interrupted_origin(self.id(), worker.as_str()).await? {
                    return Ok(origin);
                }
                let earlier = match self.state.item {
                    Some(item) => {
                        runs.earlier_session(item, worker.as_str(), self.id())
                            .await?
                    }
                    None => None,
                };
                Ok(session::origin(
                    earlier,
                    harness,
                    Staleness::of_runs(),
                    self.now(),
                ))
            }
            EarlierSessions::Given(by_worker) => Ok(session::origin(
                by_worker.get(worker).cloned(),
                harness,
                Staleness::Never,
                self.now(),
            )),
        }
    }

    /// Whether `stage` is the one agent stage that a trial's run does.
    fn only_at(&self, stage: &StageName) -> bool {
        self.shell
            .trial
            .as_ref()
            .is_some_and(|trial| trial.only_at(stage))
    }

    /// What the run holds, as the store shows it now, with the checks on
    /// its pull request's head commit.
    async fn item_json(&self) -> Result<ItemJson> {
        let mut json = ItemJson::default();
        let other_pull = self
            .state
            .pull
            .filter(|pull| self.state.item != Some(*pull));
        for number in [self.state.item, other_pull].into_iter().flatten() {
            match self.store().item(number).await? {
                Some(ItemRead::Issue(issue)) => json.issue = Some(issue.json),
                Some(ItemRead::Pull(pull)) => {
                    let checks = self.head_checks_of(&pull).await?;
                    json.pull_request = Some(PullJson::new(pull.json, &checks));
                }
                None => {}
            }
        }
        Ok(json)
    }

    /// The checks on the head commit of `pull`, as the store shows them now.
    async fn head_checks_of(&self, pull: &StorePull) -> Result<CommitChecks> {
        let head = CommitId::from(pull.head_commit.as_str());
        self.store().commit_checks(&head).await
    }

    /// What the run's writes work on.
    fn facts(&self, attachments: Option<&attachments::Dir>) -> RunFacts {
        let item = self.state.item.map(|n| {
            if self.state.pull == Some(n) {
                Item::Pull(n)
            } else {
                Item::Issue(n)
            }
        });
        RunFacts {
            item,
            pull: self.state.pull,
            branch: self.branch.clone(),
            clone: self.clone.as_ref().map(|ws| ws.dir.clone()),
            taken: self.taken.clone(),
            attachments: attachments.cloned(),
            secrets: self.shell.sessions.secrets.clone(),
            filed: self.filed.clone(),
        }
    }

    fn repo_facts(&self) -> RepoFacts {
        RepoFacts {
            categories: self.shell.repo.categories.clone(),
            default_branch: self.shell.repo.default_branch.clone(),
            required_label: self.shell.required_label.clone(),
            linewright: self.shell.sessions.identity.login.clone(),
            merge_methods: self.shell.repo.allowed_merge_methods.clone(),
        }
    }

    /// Makes the outputs that `result`, the result of the stage of `visit`
    /// whose agent `can` ask for them, asks for, in order: each write
    /// journalled before it is made and once it is done, and each output's
    /// end recorded. An output whose end the record keeps is not made
    /// again, but for a run that a person resumed, which makes again those
    /// that failed and those that need them. A failure stops no other
    /// output, and fails the run after the last. Once `serve` stops, no
    /// output starts.
    async fn make_outputs(
        &mut self,
        can: &Can,
        result: &Value,
        visit: Visit,
        attachments: Option<&attachments::Dir>,
    ) -> Result<Making> {
        let asked = match outputs::check(result, can, &self.repo_facts(), &self.facts(attachments))
        {
            Ok(asked) => asked,
            Err(reasons) => {
                return Ok(Making::SendBack {
                    output: None,
                    reasons,
                });
            }
        };
        let mut ends: std::collections::BTreeMap<u32, End> = self
            .shell
            .runs
            .ends(self.id())
            .await?
            .into_iter()
            .filter(|(key, _)| key.visit == visit)
            .map(|(key, end)| (key.output, end))
            .collect();
        let started = !ends.is_empty() || self.journal.keys().any(|write| write.visit == visit);
        if !started {
            let reasons = self.store_reasons(&asked, can, attachments).await;
            if let Some(reasons) = NonEmpty::from_vec(reasons) {
                return Ok(Making::SendBack {
                    output: None,
                    reasons,
                });
            }
        }
        if std::mem::take(&mut self.resumed) {
            let failed: std::collections::BTreeSet<usize> = ends
                .iter()
                .filter(|(_, end)| matches!(end, End::Failed { .. }))
                .filter_map(|(output, _)| usize::try_from(*output).ok())
                .collect();
            let again: Vec<u32> = asked
                .with_dependents(&failed)
                .into_iter()
                .filter_map(|index| u32::try_from(index).ok())
                .collect();
            self.shell.runs.clear_ends(self.id(), visit, &again).await?;
            for output in &again {
                ends.remove(output);
            }
        }
        self.filed.clear();
        let mut making = InMaking {
            asked: &asked,
            visit,
            repo: self.repo_facts(),
            made: Made::default(),
            succeeded: vec![false; asked.requested().len()],
            attachments,
        };
        let mut outputs = Vec::new();
        let mut failures = Vec::new();
        for step in asked.steps() {
            if self.stops.now() == Some(Stop::Exit) {
                return Ok(Making::Stopped);
            }
            let ended = match self.make_step(&mut making, step, can, &ends).await? {
                Stepped::Ended(ended, written) => {
                    outputs.extend(written);
                    ended
                }
                Stepped::SendBack(name, reason) => {
                    return Ok(Making::SendBack {
                        output: Some(name),
                        reasons: NonEmpty::new(reason, vec![]),
                    });
                }
            };
            for (index, end) in ended {
                let name = asked.requested()[index].output.name();
                match end {
                    End::Done { warnings } => {
                        making.succeeded[index] = true;
                        for warning in warnings {
                            warn!(run = %self.id(), output = %name, warning, "an output was made with a warning");
                        }
                    }
                    End::Skipped { why } => {
                        info!(run = %self.id(), output = %name, why, "an output was skipped");
                    }
                    End::Failed { error } => failures.push(OutputFailed {
                        output: name,
                        error,
                    }),
                }
            }
        }
        let no_pull = OutputError::Lacks { needs: Needs::Pull };
        if let Some(failed) = failures.iter().find(|failed| failed.error == no_pull) {
            return Ok(Making::Failed(FailReason::NoPull {
                name: failed.output.name().to_string(),
            }));
        }
        Ok(
            match linewright_core::store::json::NonEmpty::from_vec(failures) {
                Some(failures) => Making::Failed(FailReason::OutputsFailed(failures)),
                None => Making::Done(outputs),
            },
        )
    }

    /// Makes `step` of what `making` makes, whose agent `can` ask for its
    /// outputs, where the record keeps `ends`: each of its outputs' ends,
    /// in the order of the result, recorded where the record kept none. A
    /// step whose outputs the record keeps as done is made again from the
    /// journal, and one that it keeps an output of as failed or skipped is
    /// not.
    async fn make_step(
        &mut self,
        making: &mut InMaking<'_>,
        step: &Step,
        can: &Can,
        ends: &BTreeMap<u32, End>,
    ) -> Result<Stepped> {
        let visit = making.visit;
        let mut kept = BTreeMap::new();
        for index in step.outputs() {
            if let Some(end) = ends.get(&u32::try_from(index)?) {
                kept.insert(index, end.clone());
            }
        }
        let (made, written) = match step.settled(&kept) {
            Some(settled) => (settled, vec![]),
            None => {
                let journalled = step.journalled();
                let begun = self.journal.keys().any(|write| {
                    write.visit == visit && usize::try_from(write.output) == Ok(journalled)
                });
                let unchecked = !begun && !kept.contains_key(&journalled);
                match step {
                    Step::One(index) => {
                        let settings = settings_of(can, making.asked, *index)?;
                        match self.make_one(making, *index, settings, unchecked).await? {
                            One::Ended(end, written) => (vec![(*index, end)], written),
                            One::SendBack(reason) => {
                                let name = making.asked.requested()[*index].output.name();
                                return Ok(Stepped::SendBack(name, reason));
                            }
                        }
                    }
                    Step::Review(review) => {
                        match self
                            .make_review(making, step, review, can, unchecked)
                            .await?
                        {
                            Stepped::Ended(ended, written) => (ended, written),
                            sent @ Stepped::SendBack(..) => return Ok(sent),
                        }
                    }
                }
            }
        };
        let mut ended = Vec::with_capacity(made.len());
        for (index, made_end) in made {
            let end = match kept.get(&index) {
                Some(kept_end) => kept_end.clone(),
                None => {
                    let key = OutputKey {
                        run: self.id(),
                        visit,
                        output: u32::try_from(index)?,
                    };
                    self.shell.runs.output_ended(&key, &made_end).await?;
                    made_end
                }
            };
            ended.push((index, end));
        }
        Ok(Stepped::Ended(ended, written))
    }

    /// Makes `step`, the step of `review`, of what `making` makes, whose
    /// agent `can` ask for its outputs: its comments are posted by one
    /// write, the review's or else a `COMMENT` review's, and the step fails
    /// whole, as [`ReviewStep::ended_early`] and [`ReviewStep::ended`] say.
    /// Where it is `unchecked`, none of its writes having begun, it first
    /// checks that each output that it needs succeeded.
    async fn make_review(
        &mut self,
        making: &mut InMaking<'_>,
        step: &Step,
        review: &ReviewStep,
        can: &Can,
        unchecked: bool,
    ) -> Result<Stepped> {
        let asked = making.asked;
        let ended_early = |cause, end| Ok(Stepped::Ended(review.ended_early(cause, &end), vec![]));
        making.made.held.clear();
        if unchecked && let Some((index, error)) = asked.unmet(step, &making.succeeded) {
            return ended_early(index, End::Failed { error });
        }
        let mut pull = None;
        for &comment in review.comments() {
            let settings = settings_of(can, asked, comment)?;
            match self.prepare(making, comment, settings, unchecked).await? {
                Prepared::Held(held) => pull = Some(held),
                Prepared::Ended(end) => return ended_early(comment, end),
                Prepared::Writes(_) => {
                    anyhow::bail!("the review comment `outputs[{comment}]` planned writes");
                }
            }
        }
        let journalled = review.journalled();
        let writes = match review.review() {
            Some(at) => {
                let settings = settings_of(can, asked, at)?;
                match self.prepare(making, at, settings, unchecked).await? {
                    Prepared::Writes(writes) => writes,
                    Prepared::Ended(end) => return ended_early(at, end),
                    Prepared::Held(_) => anyhow::bail!("the review `outputs[{at}]` was held"),
                }
            }
            None => pull
                .and_then(|pull| making.made.post_held(pull))
                .into_iter()
                .collect(),
        };
        let settings = settings_of(can, asked, journalled)?;
        match self
            .write_all(making, journalled, settings, &writes)
            .await?
        {
            One::Ended(end, written) => Ok(Stepped::Ended(review.ended(&end), written)),
            One::SendBack(reason) => Ok(Stepped::SendBack(
                asked.requested()[journalled].output.name(),
                reason,
            )),
        }
    }

    /// Makes the output at `index` of what `making` makes, with `settings`:
    /// where it is `unchecked`, none of its writes having begun, first
    /// checking that each output that it needs succeeded, that its items
    /// fit its settings and that the repository has the labels it gives.
    /// Its writes already made are taken from the journal.
    async fn make_one(
        &mut self,
        making: &mut InMaking<'_>,
        index: usize,
        settings: &outputs::Settings,
        unchecked: bool,
    ) -> Result<One> {
        if unchecked
            && let Some((_, error)) = making.asked.unmet(&Step::One(index), &making.succeeded)
        {
            return Ok(One::Ended(End::Failed { error }, vec![]));
        }
        match self.prepare(making, index, settings, unchecked).await? {
            Prepared::Ended(end) => Ok(One::Ended(end, vec![])),
            Prepared::Writes(writes) => self.write_all(making, index, settings, &writes).await,
            Prepared::Held(_) => {
                anyhow::bail!("the review comment `outputs[{index}]` is in no review")
            }
        }
    }

    /// What the output at `index` of what `making` makes, with `settings`,
    /// comes to before its writes are made: where it is `unchecked`, none
    /// of its writes having begun, after checking that its items fit its
    /// settings and that the repository has the labels it gives. A review
    /// comment is held in `making`.
    async fn prepare(
        &mut self,
        making: &mut InMaking<'_>,
        index: usize,
        settings: &outputs::Settings,
        unchecked: bool,
    ) -> Result<Prepared> {
        let InMaking {
            asked, attachments, ..
        } = *making;
        let requested = &asked.requested()[index];
        let failed = |error| Ok(Prepared::Ended(End::Failed { error }));
        let facts = self.facts(attachments);
        let reads = match outputs::reads(requested, settings, &facts, &making.made) {
            Ok(reads) => reads,
            Err(error) => return failed(error),
        };
        let mut shown = match self.shown(&reads, &[]).await {
            Ok(shown) => shown,
            Err(error) => return failed(error),
        };
        if let Err(error) = self.determine_merges(&mut shown).await {
            return failed(error);
        }
        let required = if unchecked {
            match outputs::requirements(requested, settings, &facts, &making.made, &shown) {
                Ok(required) => required,
                Err(error) => return failed(error),
            }
        } else {
            vec![]
        };
        let unread: Vec<Required> = required
            .iter()
            .filter(|one| !shown.items.contains_key(&one.item))
            .cloned()
            .collect();
        if !unread.is_empty() {
            match self.shown(&Reads::default(), &unread).await {
                Ok(more) => shown.items.extend(more.items),
                Err(error) => return failed(error),
            }
        }
        for one in &required {
            if let Some(why) = shown.items.get(&one.item).and_then(|item| one.fits(item)) {
                return Ok(Prepared::Ended(End::Skipped { why }));
            }
        }
        let planned = outputs::plan(
            requested,
            settings,
            &facts,
            &making.repo,
            &making.made,
            &shown,
        );
        let writes = match planned {
            Ok(Planned::Writes(writes)) => writes,
            Ok(Planned::Held { pull, comment }) => {
                making.made.hold(pull, comment);
                return Ok(Prepared::Held(pull));
            }
            Ok(Planned::Skip(why)) => return Ok(Prepared::Ended(End::Skipped { why })),
            Ok(Planned::Unmergeable(unmergeable)) => {
                self.hand_over_unmerged(&unmergeable).await;
                return Ok(Prepared::Ended(End::Skipped {
                    why: unmergeable.why(),
                }));
            }
            Err(error) => return failed(error),
        };
        if unchecked {
            match operations::lacking_label(self.store(), &writes).await {
                Ok(None) => {}
                Ok(Some(label)) => {
                    return failed(OutputError::Store {
                        error: format!("the repository has no label `{label}`"),
                    });
                }
                Err(error) => {
                    return failed(OutputError::Store {
                        error: self.redacted(&error),
                    });
                }
            }
        }
        Ok(Prepared::Writes(writes))
    }

    /// Makes `writes`, those of the output at `index` of what `making`
    /// makes, with `settings`, each journalled under that index. Its writes
    /// already made are taken from the journal.
    async fn write_all(
        &mut self,
        making: &mut InMaking<'_>,
        index: usize,
        settings: &outputs::Settings,
        writes: &[Write],
    ) -> Result<One> {
        let InMaking {
            asked,
            visit,
            attachments,
            ..
        } = *making;
        let requested = &asked.requested()[index];
        let failed = |error| Ok(One::Ended(End::Failed { error }, vec![]));
        let made = &mut making.made;
        let mut warnings = Vec::new();
        let mut written_items = Vec::new();
        for (at, write) in writes.iter().enumerate() {
            let key = WriteKey {
                run: self.id(),
                visit,
                output: u32::try_from(index)?,
                write: u32::try_from(at)?,
            };
            match self.write(&key, write, attachments).await? {
                Ok(Written::Unchanged { head }) => {
                    if matches!(write, Write::Push { .. }) {
                        self.took(head).await?;
                    }
                    match outputs::nothing_to_push(settings) {
                        Ok(warning) => warnings.extend(warning),
                        Err(error) => return failed(error),
                    }
                    break;
                }
                Ok(Written::Filed {
                    number,
                    warnings: links,
                    ..
                }) => {
                    self.filed.push(number);
                    made.record_filed(requested, number);
                    warnings.extend(links);
                    written_items.push(Output::Issue(number.0));
                }
                Ok(written) => written_items.extend(self.wrote(&written).await?),
                Err(WriteError::SendBack(reason)) => return Ok(One::SendBack(reason)),
                Err(WriteError::Retry(error) | WriteError::Fail(error)) => {
                    return failed(OutputError::Store {
                        error: self.redacted(&error),
                    });
                }
            }
        }
        Ok(One::Ended(End::Done { warnings }, written_items))
    }

    /// Reads again each merge of an open pull request of `shown` that the
    /// store has not determined, after the waits of [`UNDETERMINED_WAITS`].
    async fn determine_merges(&self, shown: &mut Shown) -> Result<(), OutputError> {
        for (pull, merge) in &mut shown.merges {
            let open = shown
                .pulls
                .get(pull)
                .is_some_and(|shown| shown.state == PullState::Open);
            if !open {
                continue;
            }
            *merge = determined_merge(
                self.store(),
                self.shell.sessions.clock.as_ref(),
                *pull,
                merge.clone(),
            )
            .await
            .map_err(|error| OutputError::Store {
                error: self.redacted(&error),
            })?;
        }
        Ok(())
    }

    /// Hands the pull request of a merge skipped for `unmergeable` to a
    /// person, with the notice it gives, unless Linewright's latest comment
    /// on it is already that notice. Every read and write that fails is
    /// logged: one that tells whether to post counts as no notice
    /// recorded, or as checks not settled.
    async fn hand_over_unmerged(&self, unmergeable: &Unmergeable) {
        let pull = unmergeable.number();
        let Some(candidate) = merge_notice::candidate(unmergeable) else {
            return;
        };
        let checks = if candidate.waits_for_checks() {
            self.logged(
                pull,
                "reading the checks on a head",
                self.store().head_checks(pull).await,
            )
        } else {
            None
        };
        let Some(notice) = candidate.given(checks.as_ref()) else {
            return;
        };
        let last = self
            .logged(
                pull,
                "reading the merge notice last posted",
                self.shell.runs.merge_notice(pull).await,
            )
            .flatten();
        let latest = match last {
            Some(_) => self
                .logged(
                    pull,
                    "reading Linewright's latest comment",
                    self.store().latest_linewright_comment(pull).await,
                )
                .flatten(),
            None => None,
        };
        if !merge_notice::to_post(&notice, last.as_ref(), latest.as_ref()) {
            return;
        }
        let Some(comment) = hand_to_person(self.store(), pull, &notice.reasons.text()).await else {
            return;
        };
        let posted = MergeNotice { notice, comment };
        let recorded = self.shell.runs.merge_noticed(pull, &posted).await;
        self.logged(pull, "recording the merge notice posted", recorded);
    }

    /// What `result` holds, where it is no error: where it is, logs that
    /// `doing` on the item `item` failed.
    fn logged<T>(&self, item: Number, doing: &str, result: Result<T>) -> Option<T> {
        result
            .inspect_err(|error| {
                warn!(run = %self.id(), item = %item, error = format!("{error:#}"), "{doing}");
            })
            .ok()
    }

    /// What the store shows of what `reads` asks for, and of the items that
    /// `required` must fit.
    async fn shown(&self, reads: &Reads, required: &[Required]) -> Result<Shown, OutputError> {
        let (shown, mut unread) = self.shown_what_it_can(reads, required).await;
        if unread.is_empty() {
            Ok(shown)
        } else {
            Err(unread.swap_remove(0))
        }
    }

    /// What the store shows of what `reads` asks for, and of the items that
    /// `required` must fit, without what it could not read; with why it
    /// could not read each of that, in order.
    async fn shown_what_it_can(
        &self,
        reads: &Reads,
        required: &[Required],
    ) -> (Shown, Vec<OutputError>) {
        let store_error = |error: anyhow::Error| OutputError::Store {
            error: self.redacted(&error),
        };
        let mut shown = Shown::default();
        let mut unread = Vec::new();
        let items = reads
            .items
            .iter()
            .chain(required.iter().map(|one| &one.item));
        for &number in items {
            if shown.items.contains_key(&number) {
                continue;
            }
            match self.store().item(number).await {
                Ok(Some(ItemRead::Issue(issue))) => {
                    shown.items.insert(
                        number,
                        ItemShown {
                            labels: issue.json.labels.clone(),
                            title: issue.json.title.clone(),
                            body: issue.json.body.clone(),
                            author: issue.json.author.clone(),
                            open: issue.json.state
                                == linewright_core::store::json::IssueState::Open,
                            comments: issue.json.comments.iter().map(|c| c.id.clone()).collect(),
                        },
                    );
                }
                Ok(Some(ItemRead::Pull(pull))) => {
                    shown.items.insert(
                        number,
                        ItemShown {
                            labels: pull.labels.clone(),
                            title: pull.json.title.clone(),
                            body: pull.json.body.clone(),
                            author: pull.json.author.clone(),
                            open: pull.json.state == linewright_core::store::json::PullState::Open,
                            comments: pull.json.comments.iter().map(|c| c.id.clone()).collect(),
                        },
                    );
                }
                Ok(None) => unread.push(OutputError::Store {
                    error: format!("there is no item {number}"),
                }),
                Err(error) => unread.push(store_error(error)),
            }
        }
        if reads.milestones {
            match self.store().milestones().await {
                Ok(milestones) => shown.milestones = milestones,
                Err(error) => unread.push(store_error(error)),
            }
        }
        if reads.statuses {
            match self.store().issue_statuses().await {
                Ok(statuses) => shown.statuses = statuses,
                Err(error) => unread.push(store_error(error)),
            }
        }
        if reads.fields {
            match self.store().issue_fields().await {
                Ok(fields) => shown.fields = fields,
                Err(error) => unread.push(store_error(error)),
            }
        }
        for &number in &reads.pulls {
            match self.store().item(number).await {
                Ok(Some(ItemRead::Pull(pull))) => match self.head_checks_of(&pull).await {
                    Ok(checks) => {
                        shown.pulls.insert(number, pull_shown(&pull, checks));
                    }
                    Err(error) => unread.push(store_error(error)),
                },
                Ok(Some(ItemRead::Issue(_)) | None) => unread.push(OutputError::Store {
                    error: format!("there is no pull request {number}"),
                }),
                Err(error) => unread.push(store_error(error)),
            }
        }
        for &number in &reads.merges {
            match self.store().pull(number).await {
                Ok(pull) => {
                    shown.merges.insert(number, MergeShown::from(pull));
                }
                Err(error) => unread.push(store_error(error)),
            }
        }
        for id in &reads.threads {
            match self.store().review_thread(id).await {
                Ok(thread) => {
                    shown.threads.insert(id.clone(), thread);
                }
                Err(error) => unread.push(store_error(error)),
            }
        }
        (shown, unread)
    }

    /// The reason for each output of `asked`, from `can`, that what the
    /// store shows fails, from one read of what the check needs. What the
    /// read cannot show is passed over with a warning: the outputs that
    /// need it fail or skip as they are made.
    async fn store_reasons(
        &self,
        asked: &Asked,
        can: &Can,
        attachments: Option<&attachments::Dir>,
    ) -> Vec<Reason> {
        let facts = self.facts(attachments);
        let reads = outputs::store_reads(asked, can, &facts);
        let (shown, unread) = self.shown_what_it_can(&reads, &[]).await;
        for error in unread {
            warn!(run = %self.id(), %error, "what a result names cannot be read to check it");
        }
        outputs::store_reasons(asked, can, &facts, &shown)
    }

    /// Makes `write`, journalled as `key`, retried once where a retry could
    /// change what the store gave. A push that found nothing to push is
    /// forgotten, so that it is made again where the output is.
    async fn write(
        &mut self,
        key: &WriteKey,
        write: &Write,
        attachments: Option<&attachments::Dir>,
    ) -> Result<Result<Written, WriteError>> {
        let (write, begun_at, doubt) = match self.journal.remove(key) {
            Some(Journalled {
                written: Some((written, _)),
                ..
            }) => {
                let written: Written = serde_json::from_value(written)
                    .context("reading what a write made, as the journal keeps it")?;
                return Ok(Ok(if self.journal_stale {
                    written.long_since()
                } else {
                    written
                }));
            }
            Some(Journalled {
                intent, begun_at, ..
            }) => {
                let begun: Write = serde_json::from_value(intent)
                    .context("reading a write begun, as the journal keeps it")?;
                info!(
                    run = %self.id(),
                    output = key.output,
                    write = key.write,
                    "a write begun before a restart is looked up first"
                );
                (begun, begun_at, Doubt::Begun { at: begun_at })
            }
            None => {
                let begun_at = self.now();
                self.shell
                    .runs
                    .write_begun(key, &serde_json::to_value(write)?, begun_at)
                    .await?;
                (write.clone(), begun_at, Doubt::Fresh)
            }
        };
        let write = &write;
        let facts = self.facts(attachments);
        let mut done = operations::execute(self.store(), write, &facts, doubt).await;
        if let Err(WriteError::Retry(error)) = &done {
            warn!(run = %self.id(), error = format!("{error:#}"), "a write failed; retrying once");
            done = operations::execute(self.store(), write, &facts, Doubt::Begun { at: begun_at })
                .await;
        }
        match &done {
            Ok(Written::Unchanged { .. }) => self.shell.runs.forget_write(key).await?,
            Ok(written) => {
                self.shell
                    .runs
                    .write_done(key, &serde_json::to_value(written)?, self.now())
                    .await?;
            }
            Err(_) => {}
        }
        Ok(done)
    }

    /// Takes in what a write made: the run's pull request, which it then
    /// holds, or the head the run goes on from.
    async fn wrote(&mut self, written: &Written) -> Result<Option<Output>> {
        Ok(match written {
            Written::Done | Written::Moved { .. } => None,
            Written::Filed { number, .. } => Some(Output::Issue(number.0)),
            Written::Opened { pull } => {
                self.state.pull = Some(*pull);
                self.shell.runs.hold_pull(self.id(), *pull).await?;
                if let Err(error) = self.store().assign(*pull).await {
                    warn!(run = %self.id(), item = %pull, error = format!("{error:#}"), "assigning Linewright");
                }
                Some(Output::PullRequest(pull.0))
            }
            Written::Pushed { head } | Written::Took { head } | Written::Unchanged { head } => {
                self.took(head.clone()).await?;
                None
            }
        })
    }
}

/// `pull`, with the `checks` on its head, as [`outputs::plan`] reads it.
fn pull_shown(pull: &StorePull, checks: CommitChecks) -> PullShown {
    PullShown {
        state: pull.json.state,
        draft: pull.json.is_draft,
        base: pull.json.base.clone(),
        head: pull.json.head.clone(),
        head_commit: pull.head_commit.clone(),
        conflicting: pull.conflicting(),
        reviews: pull
            .json
            .reviews
            .iter()
            .map(|review| (review.author.clone(), review.state))
            .collect(),
        approvals: pull.approvals.clone(),
        checks,
        threads: pull.review_threads.clone(),
    }
}

/// When a run records what it is given.
pub(crate) enum InputAt<'a> {
    Start,
    /// As the visit `visit` of an agent stage or a group starts, with the
    /// `sessions` that its workers have then.
    Visit {
        visit: Visit,
        sessions: &'a [WorkerSession],
    },
}

/// Records, where `shell`'s runs record their input, what the run `state`,
/// on `branch` and started by `event`, is given now, `at` its start or as an
/// agent stage or a group starts: then with the record of each session of
/// its workers up to now. A record that fails is logged: the run goes on
/// without it.
pub(crate) async fn record_input(
    shell: &Shell,
    state: &RunState,
    branch: Option<&str>,
    event: &EventJson,
    at: InputAt<'_>,
) {
    if !shell.records_input {
        return;
    }
    let recorded = async {
        let wanted = input::Wanted {
            items: state.on().collect(),
            branches: std::iter::once(shell.repo.default_branch.clone())
                .chain(branch.map(str::to_owned))
                .collect(),
        };
        let event = serde_json::to_value(event).context("writing the event as JSON")?;
        let now = shell.sessions.clock.now();
        let mut given = input::record(shell.sessions.store.as_ref(), &wanted, now, event).await?;
        match at {
            InputAt::Start => shell.runs.record_input(state.id, &given).await,
            InputAt::Visit { visit, sessions } => {
                given.sessions = sessions
                    .iter()
                    .map(|session| input::SessionUpTo {
                        worker: session.worker.clone(),
                        bytes: std::fs::metadata(
                            session.record.join(linewright_core::task::TRANSCRIPT),
                        )
                        .map_or(0, |metadata| metadata.len()),
                    })
                    .collect();
                shell.runs.record_stage_input(state.id, visit, &given).await
            }
        }
    };
    if let Err(error) = recorded.await {
        warn!(run = %state.id, error = format!("{error:#}"), "recording what the run is given failed");
    }
}

/// Records that the run `run` failed for `reason`, and, on its item `item`,
/// says why and adds `ready-for-human`.
pub(crate) async fn fail(
    shell: &Shell,
    run: RunId,
    item: Option<Number>,
    reason: &FailReason,
    tail: Option<&LogTail>,
) -> Result<()> {
    let store = shell.sessions.store.as_ref();
    shell
        .runs
        .fail(run, reason, shell.sessions.clock.now())
        .await?;
    warn!(run = %run, reason = %reason, "the run failed");
    if let Some(item) = item {
        let comment = shell
            .sessions
            .secrets
            .redaction()
            .apply(&failure_comment(reason, tail));
        hand_to_person(store, item, &comment).await;
    }
    Ok(())
}

/// How long a run waits before each read again of a merge that the store
/// has not determined.
const UNDETERMINED_WAITS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// The merge of the pull request `pull`, which the store showed as `merge`:
/// where the store had not determined it, read again after each of
/// [`UNDETERMINED_WAITS`] on `clock` until it has, and as the last read
/// shows it.
///
/// # Errors
///
/// Where a read again fails.
pub(crate) async fn determined_merge(
    store: &dyn Store,
    clock: &dyn Clock,
    pull: Number,
    mut merge: MergeShown,
) -> Result<MergeShown> {
    for wait in UNDETERMINED_WAITS {
        if merge.mergeability != Mergeability::Unknown {
            break;
        }
        clock.sleep(wait).await;
        merge = MergeShown::from(store.pull(pull).await?);
    }
    Ok(merge)
}

/// Posts `comment` on `item` and adds `ready-for-human` to it, logging
/// what fails, and returns the posted comment's ID: `None` where posting it
/// failed.
pub(crate) async fn hand_to_person(
    store: &dyn Store,
    item: Number,
    comment: &str,
) -> Option<CommentId> {
    let posted = store
        .comment(item, comment)
        .await
        .inspect_err(|error| {
            warn!(item = %item, error = format!("{error:#}"), "commenting on an item for a person");
        })
        .ok();
    let add = Write::AddLabel {
        on: item,
        label: Label {
            name: label::READY_FOR_HUMAN.into(),
            missing: Missing::Create,
        },
    };
    if let Err(error) = operations::execute(store, &add, &RunFacts::default(), Doubt::Fresh).await {
        warn!(item = %item, error = %error, "labeling an item for a person");
    }
    posted
}

/// Unassigns Linewright from each item of `let_go`, as the run `run` ends.
pub(crate) async fn let_go(
    store: &dyn Store,
    run: RunId,
    let_go: impl IntoIterator<Item = Number>,
) {
    for item in let_go {
        if let Err(error) = store.unassign(item).await {
            warn!(run = %run, item = %item, error = format!("{error:#}"), "unassigning");
        }
    }
}

/// An agent stage that a run came to, with what its session works with.
#[derive(Clone, Copy)]
struct StageAt<'a> {
    position: &'a Position,
    stage: &'a AgentStage,
    contract: &'a linewright_core::pipeline::Contract,
    settings: &'a SessionSettings,
    visit: Visit,
}

/// How a stage's conversation ended, short of a failure of its session.
enum Conversed {
    Done {
        outcome: Outcome,
        outputs: Vec<Output>,
    },
    Failed(FailReason),
    /// `serve` stopped partway through the result's outputs.
    Stopped,
    /// It stopped on an error of its own record or of the store, which
    /// leaves the run where it was.
    Broken(anyhow::Error),
}

/// `reasons`, each in the words that send it back to the session.
fn texts(reasons: &NonEmpty<Reason>) -> NonEmpty<String> {
    reasons.map(ToString::to_string)
}

/// What a run of `files` under `shell`, its sessions given the operator's
/// `operator_env`, does next where it next has a session at `stage`, if
/// anywhere, as [`next_session_at`] says.
pub(crate) fn next_at(
    shell: &Shell,
    files: &Files,
    operator_env: &OperatorEnv,
    stage: Option<&StageName>,
) -> engine::Next {
    let configuration = shell
        .trial
        .as_ref()
        .and_then(|trial| trial.configuration.as_ref());
    next_session_at(&shell.work, files, operator_env, configuration, stage)
}

/// What a run of `files`, its sessions given the operator's `operator_env`
/// and resolved by `work` under the trial's `configuration` where one is
/// given, does next where it next has a session at `stage`, if anywhere: a
/// session on the harness of the model its worker resolves to. A stage that
/// is no agent stage, or whose settings do not resolve, so that its session
/// fails as it starts, starts none.
pub(crate) fn next_session_at(
    work: &SessionWork,
    files: &Files,
    operator_env: &OperatorEnv,
    configuration: Option<&Partial>,
    stage: Option<&StageName>,
) -> engine::Next {
    let harness = stage
        .and_then(|stage| agent(files, stage))
        .and_then(|stage| worker_harness(work, files, operator_env, configuration, stage.worker()));
    match harness {
        Some(harness) => engine::Next::Session(harness),
        None => engine::Next::NoSession,
    }
}

/// The harness that the sessions of `worker` in a run of `files` run on,
/// its sessions given the operator's `operator_env` and resolved by `work`
/// under the trial's `configuration` where one is given: that of the model
/// the worker resolves to. `None` for a worker that the pipeline lacks, or
/// whose settings do not resolve, so that its sessions fail as they start.
pub(crate) fn worker_harness(
    work: &SessionWork,
    files: &Files,
    operator_env: &OperatorEnv,
    configuration: Option<&Partial>,
    worker: &WorkerName,
) -> Option<HarnessKind> {
    let settings = files.pipeline().workers().get(worker)?;
    let resolved = work
        .for_worker(settings, files.settings(), operator_env, configuration)
        .ok()?;
    Some(resolved.model.value.harness())
}

/// The agent stage `name` of the pipeline of `files`, at any depth.
fn agent<'a>(files: &'a Files, name: &StageName) -> Option<&'a AgentStage> {
    match files.pipeline().stage(name) {
        Some(Stage::Agent(agent)) => Some(agent),
        Some(Stage::Group(_)) | None => None,
    }
}

/// The name of the branch that Linewright makes for the issue `number`
/// titled `title`: `linewright/NUMBER-SLUG`, where SLUG is the title in
/// lowercase, each run of characters other than ASCII letters and digits as
/// one `-`, cut to 40 characters and with no `-` at either end; or
/// `linewright/NUMBER` where SLUG is empty.
pub fn branch_name(number: Number, title: &str) -> String {
    let mut runs = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            runs.push(c.to_ascii_lowercase());
        } else if !runs.ends_with('-') {
            runs.push('-');
        }
    }
    let cut: String = runs.chars().take(40).collect();
    let slug = cut.trim_matches('-');
    if slug.is_empty() {
        format!("linewright/{}", number.0)
    } else {
        format!("linewright/{}-{slug}", number.0)
    }
}

/// The comment that Linewright posts on the item of a run that failed for
/// `reason`, with the end of the log that `tail` gives.
pub fn failure_comment(reason: &FailReason, tail: Option<&LogTail>) -> String {
    let mut comment = format!("The run failed: {reason}.");
    if let FailReason::Session(UnexpectedEnd::TimedOut { .. }) = reason {
        comment.push_str(
            " The work may need cutting smaller, or `session-timeout` may need to be longer.",
        );
    }
    if let Some(tail) = tail {
        let heading = match tail.logged() {
            session::Logged::Session => "The end of the session's log:",
            session::Logged::Maintenance => "The end of the maintenance command's output:",
        };
        let fence = fence_for(tail.text());
        comment.push_str(&format!(
            "\n\n{heading}\n\n{fence}\n{}\n{fence}",
            tail.text()
        ));
    }
    comment
}

/// A code fence that `text` cannot close: longer than its longest run of
/// backticks, and at least three.
fn fence_for(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    "`".repeat((longest + 1).max(3))
}

/// The records of one stage's session: the worker's session in the run's
/// record, the session the stage's visit works in, and what its turns at
/// this stage spent.
struct StageRecords {
    run: RunId,
    runs: Runs,
    visit: Visit,
    worker: String,
    sessions_dir: PathBuf,
    earlier: Option<NumberedSession>,
    /// The harness's ID of the session as it starts: the earlier session's,
    /// or a new one.
    harness: String,
    /// Where the session started from.
    origin: Mutex<SessionOrigin>,
    /// When the harness last reported a turn of the session started, until
    /// the record keeps it.
    turn_began: Arc<Mutex<Option<Timestamp>>>,
    /// When each turn of the session that the harness reported ended with
    /// figures ended, and what they gave of its dollar cost, until the
    /// record keeps them.
    turn_costs: Arc<Mutex<Vec<(Timestamp, TurnDollars)>>>,
    clock: Arc<dyn Clock>,
    /// What the session's timeout counted before this stage.
    counted: Duration,
    /// `None` until the session is recorded.
    reports: Arc<Mutex<Option<SessionReports>>>,
    stage: Arc<Mutex<StageSpend>>,
    began: Mutex<Option<Began>>,
    ended: Arc<Mutex<Option<Duration>>>,
}

impl StageRecords {
    /// The records of a stage of `worker` in `run`, at the stage's
    /// `visit`, whose session goes on in the one that `earlier` keeps, if
    /// any, or else is new, starting from `origin`, its timeout having
    /// counted `counted` before the stage, and its turns' spend counted in
    /// `stage`, which every attempt at the stage shares.
    fn new(
        run: &Run<'_>,
        worker: &str,
        visit: Visit,
        (earlier, origin): (Option<&NumberedSession>, &SessionOrigin),
        counted: Duration,
        stage: &Arc<Mutex<StageSpend>>,
    ) -> StageRecords {
        StageRecords {
            run: run.id(),
            runs: run.shell.runs.clone(),
            visit,
            worker: worker.to_string(),
            sessions_dir: run.shell.sessions_dir.join(run.id().to_string()),
            harness: earlier.map_or_else(
                || uuid::Uuid::new_v4().to_string(),
                |earlier| earlier.session.harness.clone(),
            ),
            origin: Mutex::new(origin.clone()),
            turn_began: Arc::new(Mutex::new(None)),
            turn_costs: Arc::new(Mutex::new(Vec::new())),
            clock: run.shell.sessions.clock.clone(),
            counted,
            earlier: earlier.cloned(),
            reports: Arc::new(Mutex::new(None)),
            stage: Arc::clone(stage),
            began: Mutex::new(None),
            ended: Arc::new(Mutex::new(None)),
        }
    }

    /// A turn of the session ended, which goes on as the harness's `id`.
    fn turned_in(&self, id: &str) {
        if let Some(began) = lock_set_whole(&self.began).as_mut() {
            began.harness = id.to_string();
            began.turned = true;
        }
    }

    /// The session's clone is ready, and its agent is to start.
    fn opened_in_its_clone(&self) {
        if let Some(began) = lock_set_whole(&self.began).as_mut() {
            began.opened = true;
        }
    }

    /// Whether the session's agent was to start at this stage, its clone
    /// ready.
    fn opened(&self) -> bool {
        lock_set_whole(&self.began)
            .as_ref()
            .is_some_and(|began| began.opened)
    }

    /// Whether a turn of the session ended at this stage.
    fn turned(&self) -> bool {
        lock_set_whole(&self.began)
            .as_ref()
            .is_some_and(|began| began.turned)
    }

    /// The session's number in the run, once it began.
    fn number(&self) -> Option<SessionNumber> {
        lock_set_whole(&self.began)
            .as_ref()
            .map(|began| began.number)
    }

    /// The session worked until `at`: the record keeps the start of each
    /// turn the harness reported, the end and the dollar cost of each that
    /// ended with figures, and that the session last worked then.
    async fn worked(&self, at: Timestamp) -> Result<()> {
        let Some(number) = self.number() else {
            return Ok(());
        };
        let began = lock_set_whole(&self.turn_began).take();
        if let Some(began) = began {
            self.runs.turn_started(self.run, number, began).await?;
        }
        let costs = std::mem::take(&mut *lock_set_whole(&self.turn_costs));
        for (ended_at, dollars) in costs {
            self.runs
                .turn_cost(self.run, number, ended_at, dollars)
                .await?;
        }
        self.runs.worked(self.run, number, at).await
    }

    /// The session starts from `origin` after all, as the record keeps it
    /// from now.
    async fn started_from(&self, origin: &SessionOrigin) -> Result<()> {
        lock_set_whole(&self.origin).clone_from(origin);
        match self.kept() {
            Some(kept) => {
                self.runs
                    .keep_session(self.run, &kept, Next::StartsAnew)
                    .await?;
                self.say_started_from(&kept.session.record, origin);
                Ok(())
            }
            None => Ok(()),
        }
    }

    /// Writes in the transcript of the session whose record is in `dir`
    /// that it starts from `origin`, where its transcript says that, or
    /// else logs that it is not written, as the session goes on either
    /// way.
    fn say_started_from(&self, dir: &Path, origin: &SessionOrigin) {
        let Some(from) = origin.started_from() else {
            return;
        };
        let line = transcript::session_started(self.clock.now(), from);
        if let Err(unwritten) = session::append_event(dir, &line) {
            warn!(
                run = %self.run,
                error = format!("{unwritten:#}"),
                "where the session started from is not written in its transcript"
            );
        }
    }

    /// What this stage's turns spent, `None` where that is not known.
    fn stage_spend(&self) -> Option<Figures> {
        lock_set_whole(&self.stage).figures()
    }

    /// The worker's session as the record keeps it now, `None` where it
    /// never began.
    fn kept(&self) -> Option<NumberedSession> {
        let Began {
            number,
            record,
            harness,
            ..
        } = lock_set_whole(&self.began).clone()?;
        let reports = lock_set_whole(&self.reports);
        Some(NumberedSession {
            number,
            session: self.session_as(record, harness, reports.as_ref()?),
        })
    }

    /// The worker's session in `record`, as the harness's `harness`, as
    /// `reports` and the time counted have it now.
    fn session_as(
        &self,
        record: PathBuf,
        harness: String,
        reports: &SessionReports,
    ) -> WorkerSession {
        let counted = self.counted + lock_set_whole(&self.ended).unwrap_or_default();
        WorkerSession {
            worker: self.worker.clone(),
            harness,
            record,
            counted,
            ran: reports.ran().clone(),
            cost: SessionCost {
                time: Some(counted),
                ..reports.cost()
            },
            origin: lock_set_whole(&self.origin).clone(),
        }
    }
}

/// A stage's session once it began: its number in the run, its record, its
/// ID in the harness, whether its agent was to start, its clone ready, and
/// whether a turn of it ended.
#[derive(Clone, Debug)]
struct Began {
    number: SessionNumber,
    record: PathBuf,
    harness: String,
    opened: bool,
    turned: bool,
}

#[async_trait::async_trait]
impl RecordsSessions for StageRecords {
    fn record_dir(
        &self,
        purpose: &Purpose,
        now: linewright_core::domain::Timestamp,
    ) -> Result<PathBuf> {
        session::new_record_dir(&self.sessions_dir, purpose, now)
            .with_context(|| format!("making a record of a session of the run {}", self.run))
    }

    /// The session is named as the one the stage's visit works in, and a
    /// new one is added to the run's sessions, as it starts.
    async fn session(&self, dir: &Path, ran: Ran) -> Result<Reporter> {
        let so_far = match &self.earlier {
            Some(NumberedSession { session, .. }) => {
                SessionReports::resumed(session.ran.clone(), session.cost.clone())
            }
            None => SessionReports::new(ran),
        };
        let session = match &self.earlier {
            Some(earlier) => StageSession::GoesOn(earlier.number),
            None => StageSession::New(&self.session_as(
                dir.to_path_buf(),
                self.harness.clone(),
                &so_far,
            )),
        };
        let number = self
            .runs
            .stage_session(self.run, self.visit, session)
            .await?;
        if self.earlier.is_none() {
            let origin = lock_set_whole(&self.origin).clone();
            self.say_started_from(dir, &origin);
        }
        *lock_set_whole(&self.reports) = Some(so_far);
        *lock_set_whole(&self.began) = Some(Began {
            number,
            record: dir.to_path_buf(),
            harness: self.harness.clone(),
            opened: false,
            turned: false,
        });
        let (reports, stage, ended) =
            (self.reports.clone(), self.stage.clone(), self.ended.clone());
        let (turn_began, turn_costs, clock) = (
            self.turn_began.clone(),
            self.turn_costs.clone(),
            self.clock.clone(),
        );
        Ok(Reporter::priced(move |report: Reported| {
            let mut stage = lock_set_whole(&stage);
            match &report {
                Reported::TurnStarted => {
                    lock_set_whole(&turn_began).get_or_insert_with(|| clock.now());
                    stage.turn_started();
                }
                Reported::TurnEnded(spend) => {
                    if let Some(dollars) = TurnDollars::of(spend) {
                        lock_set_whole(&turn_costs).push((clock.now(), dollars));
                    }
                    stage.turn_ended(spend.clone());
                }
                Reported::Model(_) => {}
            }
            if let Some(reports) = lock_set_whole(&reports).as_mut() {
                reports.reported(report);
            }
        })
        .ending(move |time| {
            *lock_set_whole(&ended) = Some(time);
        }))
    }
}

/// The settings with which `can` lets the output at `index` of `asked` be
/// made.
fn settings_of<'a>(can: &'a Can, asked: &Asked, index: usize) -> Result<&'a outputs::Settings> {
    let name = asked.requested()[index].output.name();
    can.get(name)
        .with_context(|| format!("the stage cannot ask for `{name}`"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    use crate::testing::{Repository, local_store};
    use linewright_core::store::changes::ItemRead;
    use linewright_core::testing::{FakeClock, LINEWRIGHT};

    #[test_log::test(tokio::test)]
    async fn an_item_handed_to_a_person_is_labeled_and_gives_the_id_of_its_comment() {
        let dir = tempfile::tempdir().unwrap();
        let store = local_store(
            dir.path(),
            &Repository::default(),
            Arc::new(FakeClock::new()),
        )
        .await;
        let issue = store.open_issue(LINEWRIGHT, "An issue", "", &[]);

        let posted = hand_to_person(&store, issue, "Over to you.").await;

        let Some(ItemRead::Issue(read)) = store.item(issue).await.unwrap() else {
            panic!("{issue} is not an issue");
        };
        let ids: Vec<CommentId> = read
            .json
            .comments
            .iter()
            .map(|comment| CommentId(comment.id.clone()))
            .collect();
        assert_eq!(ids, Vec::from_iter(posted));
        let labels: Vec<&str> = read.json.labels.iter().map(String::as_str).collect();
        assert_eq!(labels, vec![label::READY_FOR_HUMAN]);
    }

    /// A local store with an open pull request whose merge the store has
    /// not determined, on `clock`, with what it shows of that merge.
    async fn undetermined(
        dir: &Path,
        clock: Arc<FakeClock>,
    ) -> (crate::store::local::LocalStore, Number, MergeShown) {
        let store = local_store(dir, &Repository::default(), clock).await;
        store
            .commit(LINEWRIGHT, "main", &[("README.md", "Hi.\n")], "Start")
            .await
            .unwrap();
        let pull = store
            .open_pull_as(LINEWRIGHT, "fix", "Fix it", "", &[("fix.txt", "fixed\n")])
            .await
            .unwrap();
        store.pend_merge_state(pull);
        let merge = MergeShown::from(store.pull(pull).await.unwrap());
        assert_eq!(merge.mergeability, Mergeability::Unknown);
        (store, pull, merge)
    }

    #[test_log::test(tokio::test)]
    async fn an_undetermined_merge_is_read_again_until_the_store_determines_it() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::new());
        let (store, pull, merge) = undetermined(dir.path(), clock.clone()).await;
        let driven = async {
            assert_eq!(clock.next_wait().await, Duration::from_secs(1));
            clock.advance(TimeDelta::seconds(1));
            assert_eq!(clock.next_wait().await, Duration::from_secs(3));
            store.work_out_merge_state(pull);
            clock.advance(TimeDelta::seconds(2));
        };

        let (determined, ()) = tokio::join!(
            determined_merge(&store, clock.as_ref(), pull, merge),
            driven
        );

        assert_ne!(determined.unwrap().mergeability, Mergeability::Unknown);
        assert_eq!(clock.advanced(), Duration::from_secs(3));
    }

    #[test_log::test(tokio::test)]
    async fn a_merge_still_undetermined_after_three_reads_again_stays_undetermined() {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::new());
        let (store, pull, merge) = undetermined(dir.path(), clock.clone()).await;
        let driven = async {
            for (ends, wait) in [(1, 1), (3, 2), (7, 4)] {
                assert_eq!(clock.next_wait().await, Duration::from_secs(ends));
                clock.advance(TimeDelta::seconds(wait));
            }
        };

        let (determined, ()) = tokio::join!(
            determined_merge(&store, clock.as_ref(), pull, merge),
            driven
        );

        assert_eq!(determined.unwrap().mergeability, Mergeability::Unknown);
        assert_eq!(clock.advanced(), Duration::from_secs(7));
    }

    #[test_log::test(tokio::test)]
    async fn an_item_whose_comment_fails_to_post_gives_no_comment_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = local_store(
            dir.path(),
            &Repository::default(),
            Arc::new(FakeClock::new()),
        )
        .await;

        let posted = hand_to_person(&store, Number(404), "Over to you.").await;

        assert_eq!(posted, None);
    }

    #[test_log::test]
    fn a_failed_runs_comment_gives_the_reason_and_fences_the_maintenance_output_whatever_it_holds()
    {
        let tail = LogTail::maintenance("installing\n```\nfailed").unwrap();

        assert_eq!(
            failure_comment(
                &FailReason::NoPull {
                    name: "pr.ready".into()
                },
                Some(&tail)
            ),
            "The run failed: `pr.ready` needs a pull request, and the run has none.\n\n\
             The end of the maintenance command's output:\n\n````\ninstalling\n```\nfailed\n````"
        );
        assert_eq!(
            failure_comment(
                &FailReason::NoPull {
                    name: "pr.ready".into()
                },
                None
            ),
            "The run failed: `pr.ready` needs a pull request, and the run has none."
        );
    }

    #[test_log::test]
    fn an_issues_branch_is_named_for_its_number_and_its_title_in_lowercase_runs_of_letters_and_digits()
     {
        assert_eq!(
            branch_name(Number(42), "Fix the login!"),
            "linewright/42-fix-the-login"
        );
        assert_eq!(
            branch_name(Number(7), "  Ünïcode -- and   spaces "),
            "linewright/7-n-code-and-spaces"
        );
        assert_eq!(
            branch_name(
                Number(8),
                "A title long enough to be cut at forty characters -"
            ),
            "linewright/8-a-title-long-enough-to-be-cut-at-forty-c"
        );
        assert_eq!(
            branch_name(
                Number(8),
                "A title long enough to be cut at fortyy, then more"
            ),
            "linewright/8-a-title-long-enough-to-be-cut-at-fortyy",
            "no `-` at the end once cut"
        );
        assert_eq!(branch_name(Number(9), "!!!"), "linewright/9");
    }
}
