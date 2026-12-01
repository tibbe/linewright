//! The run shell: does for one run what the engine decides, from its start
//! until it ends or comes to a wait. Each step is the engine's: the shell
//! does it, reports what happened, and does the next.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde_json::Value;
use tracing::{info, warn};

use crate::attachments;
use crate::cost::{SessionCost, SessionSpend};
use crate::domain::{Item, Login, Number, label};
use crate::engine::{
    ActionError, Advance, After, At, FailReason, Happened, Position, RunState, advance,
};
use crate::git::CommitId;
use crate::harness::{NextTurn, Purpose, Reported, Reporter, SessionRef};
use crate::pipeline::{Action, AgentStage, Files, Inner, Operation, Outcome, Stage, StageName};
use crate::prompts;
use crate::results;
use crate::runs::{
    self, ActionKey, Output, Ran, RunId, Runs, SessionReports, UnexpectedEnd, Visit, WorkerSession,
};
use crate::session::{
    self, Cancellation, Ended, Failure, LogTail, RecordsSessions, SessionCtx, Sessions, Workspace,
    infra, lock_set_whole, retries_infrastructure_failure,
};
use crate::session_env::{Given, SessionEnv};
use crate::store::changes::ItemRead;
use crate::store::json::{EventJson, ItemJson};
use crate::store::operations::{
    self, Doubt, Label, Missing, Reason, RepoFacts, RunFacts, Unplanned, Write, WriteError, Written,
};
use crate::store::{self, Store};
use crate::work_settings::{SessionSettings, SessionWork};

/// What every run shares: the store, the sessions' parts, the record, and
/// what the sessions' settings and environments are made from.
pub(crate) struct Shell {
    pub sessions: Sessions,
    pub runs: Runs,
    pub work: SessionWork,
    /// The operator's `session-env` and `session-pass-env`.
    pub operator_env: SessionEnv,
    pub linewright_env: LinewrightEnv,
    pub repo: store::RepoSettings,
    /// The label that `require-label` names.
    pub required_label: Option<String>,
    /// Where the records of the runs' sessions are made.
    pub sessions_dir: PathBuf,
}

/// Linewright's environment, which a session is given the part of that
/// its settings let through.
#[derive(Clone, Debug, Default)]
pub struct LinewrightEnv {
    pub variables: Arc<Vec<(OsString, OsString)>>,
    /// The variables that Linewright sets in a session itself.
    pub set_by_linewright: Vec<&'static str>,
}

impl LinewrightEnv {
    /// What a session whose settings give `session_env` is given.
    fn given(&self, session_env: &SessionEnv) -> Arc<Given> {
        Arc::new(
            session_env
                .split(self.variables.iter().cloned(), &self.set_by_linewright)
                .given,
        )
    }
}

/// A run that starts, as it is recorded.
pub(crate) struct Begun {
    pub state: RunState,
    pub files: Arc<Files>,
    pub event: EventJson,
    pub branch: Option<String>,
}

/// Where a run's drive left it.
#[derive(Debug)]
pub(crate) enum Driven {
    Done,
    Failed,
    /// At a wait, which a later step ends.
    Waiting,
}

/// A run's drive: the run, as it was left, and where.
pub(crate) struct Drove {
    pub state: RunState,
    pub driven: Result<Driven>,
}

/// Drives the run `begun`, which `shell` recorded, from its start until it
/// ends or comes to a wait.
pub(crate) async fn drive(shell: Arc<Shell>, begun: Begun) -> Drove {
    let Begun {
        state,
        files,
        event,
        branch,
    } = begun;
    let mut run = Run {
        shell: &shell,
        state,
        files: &files,
        event,
        branch,
        clone: None,
        taken: None,
        filed: std::collections::BTreeMap::new(),
    };
    let driven = run.go().await;
    if let Err(error) = &driven {
        warn!(
            run = %run.state.id,
            error = format!("{error:#}"),
            "the run stopped partway; it stays in flight"
        );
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
    files: &'a Files,
    event: EventJson,
    branch: Option<String>,
    clone: Option<Workspace>,
    /// The head of the run's branch in the store when the run last pushed it
    /// or took it.
    taken: Option<CommitId>,
    /// The issues filed by the action in progress, by their `id`.
    filed: std::collections::BTreeMap<String, Number>,
}

/// How an agent stage, with the actions of its outcome, went.
enum StageWent {
    /// Its actions are done.
    Done,
    Failed(FailReason, Option<LogTail>),
}

/// How a list of actions went.
enum Acted {
    Done(Vec<Output>),
    /// The writes of the action of `operation`, and of those after it,
    /// cannot be made as the result gives them, for these reasons, which go
    /// back to the session.
    SendBack {
        operation: Operation,
        reasons: Vec<Reason>,
    },
    Failed(FailReason),
}

impl Run<'_> {
    fn id(&self) -> RunId {
        self.state.id
    }

    fn now(&self) -> crate::domain::Timestamp {
        self.shell.sessions.clock.now()
    }

    fn store(&self) -> &dyn Store {
        self.shell.sessions.store.as_ref()
    }

    /// The next step after `happened`, by the engine.
    fn next(&self, happened: Happened) -> Result<Advance> {
        advance(&self.state, self.files.pipeline(), happened, self.now())
            .map_err(|mismatch| anyhow!(mismatch))
    }

    async fn go(&mut self) -> Result<Driven> {
        let mut step = self.next(Happened::Started)?;
        loop {
            step = match step {
                Advance::Act { after, actions } => {
                    self.state.at = At::Acting(after);
                    match self.act(&actions, &Value::Null, None, None).await? {
                        Acted::Done(_) => self.next(Happened::ActionsDone)?,
                        Acted::SendBack { operation, reasons } => {
                            let secret = reasons.iter().any(|reason| {
                                matches!(
                                    reason,
                                    Reason::HeldCredential(_) | Reason::PushedSecret(_)
                                )
                            });
                            let reason = if secret {
                                FailReason::SecretPushedOutsideAResult
                            } else {
                                FailReason::ActionFailed {
                                    operation,
                                    error: ActionError::Store(texts(&reasons).join("; ")),
                                }
                            };
                            self.next(Happened::Failed(reason))?
                        }
                        Acted::Failed(reason) => self.next(Happened::Failed(reason))?,
                    }
                }
                Advance::Work(position) => {
                    self.state.at = At::Working(position.clone());
                    match self.agent_stage(&position).await? {
                        StageWent::Done => self.next(Happened::ActionsDone)?,
                        StageWent::Failed(reason, tail) => {
                            return self.fail(&reason, tail.as_ref()).await;
                        }
                    }
                }
                Advance::Wait { position, deadline } => {
                    self.shell
                        .runs
                        .at(
                            self.id(),
                            &runs::Position {
                                stage: position.stage.to_string(),
                                round: position.round,
                                waiting: true,
                            },
                            self.now(),
                        )
                        .await?;
                    self.state.at = At::Waiting { position, deadline };
                    self.clone = None;
                    return Ok(Driven::Waiting);
                }
                Advance::Done => {
                    self.shell.runs.done(self.id(), self.now()).await?;
                    self.clone = None;
                    self.let_go().await;
                    info!(run = %self.id(), "the run is done");
                    return Ok(Driven::Done);
                }
                Advance::Fail(reason) => return self.fail(&reason, None).await,
                Advance::Cancelled | Advance::Discard => {
                    self.shell.runs.cancel(self.id(), self.now()).await?;
                    self.clone = None;
                    self.let_go().await;
                    return Ok(Driven::Done);
                }
            };
        }
    }

    /// Records that the run failed for `reason`, keeps its clone, and, on
    /// its item, says why and adds `ready-for-human`.
    async fn fail(&mut self, reason: &FailReason, tail: Option<&LogTail>) -> Result<Driven> {
        self.shell.runs.fail(self.id(), reason, self.now()).await?;
        self.state.failed = true;
        if let Some(clone) = self.clone.take() {
            clone.keep();
        }
        warn!(run = %self.id(), reason = %reason, "the run failed");
        if let Some(item) = self.state.item {
            let comment = self
                .shell
                .sessions
                .secrets
                .redaction()
                .apply(&failure_comment(reason, tail));
            if let Err(error) = self.store().comment(item, &comment).await {
                warn!(run = %self.id(), error = format!("{error:#}"), "commenting on the failure");
            }
            let add = Write::AddLabel {
                on: item,
                label: Label {
                    name: label::READY_FOR_HUMAN.into(),
                    missing: Missing::Create,
                },
            };
            if let Err(error) =
                operations::execute(self.store(), &add, &RunFacts::default(), Doubt::Fresh).await
            {
                warn!(run = %self.id(), error = %error, "labeling the failed run's item");
            }
        }
        self.let_go().await;
        Ok(Driven::Failed)
    }

    /// Unassigns Linewright from what the run held.
    async fn let_go(&self) {
        for held in self.state.held() {
            if let Err(error) = self.store().unassign(held).await {
                warn!(run = %self.id(), item = %held, error = format!("{error:#}"), "unassigning");
            }
        }
    }

    /// The agent stage at `position`, with the actions of its outcome: its
    /// worker's session sent the stage's prompt, its result checked and sent
    /// back as the contract says, and the actions done.
    async fn agent_stage(&mut self, position: &Position) -> Result<StageWent> {
        let files = self.files;
        let stage = agent(files, &position.stage)
            .with_context(|| format!("the pipeline has no agent stage `{}`", position.stage))?;
        let contract = files
            .contract(&position.stage)
            .with_context(|| format!("the stage `{}` has no contract", position.stage))?;
        let visit = self
            .shell
            .runs
            .at(
                self.id(),
                &runs::Position {
                    stage: position.stage.to_string(),
                    round: position.round,
                    waiting: false,
                },
                self.now(),
            )
            .await?;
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
                &self.shell.operator_env,
                None,
            )
            .map_err(|problem| anyhow!(problem))?;
        let given = self.shell.linewright_env.given(&resolved.session_env);
        let settings = resolved.settings(given);
        let mut retries = 0;
        loop {
            let earlier = self.shell.runs.session(self.id(), worker).await?;
            let records = StageRecords::new(self, worker, earlier.as_ref());
            let went = self
                .converse(
                    &StageAt {
                        position,
                        stage,
                        contract,
                        settings: &settings,
                        visit,
                    },
                    earlier,
                    &records,
                )
                .await;
            let spend = records.stage_spend();
            let failed_to_start = records.earlier.is_none()
                && !records.turned()
                && matches!(went, Err(Failure::Infrastructure(_)));
            if let Some(kept) = records.kept().filter(|_| !failed_to_start) {
                self.shell.runs.keep_session(self.id(), &kept).await?;
            }
            match went {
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
                Err(Failure::Cancelled) => {
                    return Err(anyhow!("the stage's session was cancelled"));
                }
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

    fn redacted(&self, error: &anyhow::Error) -> String {
        self.shell
            .sessions
            .secrets
            .redaction()
            .apply(&format!("{error:#}"))
    }

    /// The worker's session at the stage `at`: started, or gone on in where
    /// `earlier` holds it, until a result of the stage's contract is
    /// accepted and its outcome's actions are done, or it fails.
    async fn converse(
        &mut self,
        at: &StageAt<'_>,
        earlier: Option<WorkerSession>,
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
        let cancel = Cancellation::default();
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
                    self.taken = Some(head);
                }
                (from.clone(), None)
            }
            (Some(branch), None) => (sessions.default_branch.clone(), Some(branch.clone())),
            (None, _) => (from.clone(), None),
        };
        let counted = earlier.as_ref().map_or(Duration::ZERO, |s| s.counted);
        let item = self
            .item_json()
            .await
            .map_err(|error| infra(error.context("reading what the run holds")))?;
        let opened = session::open_in_run(
            sessions,
            ctx,
            Purpose::Stage(position.stage.to_string()),
            earlier.as_ref().map(|s| s.record.clone()),
            &mut self.clone,
            (&clone_from, new_branch.as_deref()),
            counted,
        )
        .await?;
        let record = opened.record.clone();
        let session_id = earlier
            .as_ref()
            .map_or_else(|| uuid::Uuid::new_v4().to_string(), |s| s.harness.clone());
        records.began(&record, &session_id, counted);
        let text = self
            .files
            .prompt(stage.prompt().as_str())
            .unwrap_or_default()
            .to_string();
        let repo = &shell.repo;
        let event = self.event.clone();
        let (mut spec, attachments) = opened.spec_of(
            session_id.clone(),
            contract.harness_schema().clone(),
            |attachments| {
                prompts::stage(
                    &text,
                    &prompts::Facts {
                        repo: &repo.repo,
                        default_branch: &repo.default_branch,
                        merge_method: repo.merge_method,
                        attachments,
                    },
                    &item,
                    &event,
                )
            },
        );
        let mut next = match &earlier {
            Some(_) => NextTurn::Resume {
                session: SessionRef::Id(session_id.clone()),
                prompt: spec.prompt.clone(),
            },
            None => NextTurn::Start,
        };
        let mut sent_back = 0;
        let mut last_sent: Option<Vec<String>> = None;
        let conversed = loop {
            let turn = match session::take_turn(sessions, ctx, &mut spec, next).await {
                Ok(turn) => turn,
                Err(failure) => break Err(failure),
            };
            records.turned_in(&turn.session);
            let reasons = match results::check_stage(contract, turn.result.as_ref()) {
                Err(error) => prompts::parse_reasons(&error),
                Ok(outcome) => {
                    if let Some(json) = &turn.result {
                        session::record(
                            &spec,
                            "result.json",
                            &serde_json::to_string_pretty(json).unwrap_or_default(),
                        );
                    }
                    let result = turn.result.clone().unwrap_or(Value::Null);
                    let step = match self.next(Happened::StageEnded(outcome.clone())) {
                        Ok(Advance::Act { after, actions }) => (after, actions),
                        Ok(other) => {
                            break Err(infra(anyhow!(
                                "an outcome is followed by its actions, not {other:?}"
                            )));
                        }
                        Err(error) => break Ok(Conversed::Broken(error)),
                    };
                    let (after, actions) = step;
                    self.state.at = At::Acting(after);
                    let acting = spec.waits.deadline().paused();
                    let acted = self
                        .act(&actions, &result, Some(visit), Some(&attachments))
                        .await;
                    drop(acting);
                    let acted = match acted {
                        Ok(acted) => acted,
                        Err(error) => break Ok(Conversed::Broken(error)),
                    };
                    self.state.at = At::Working(position.clone());
                    match acted {
                        Acted::Done(outputs) => {
                            self.state.at = At::Acting(After::Outcome {
                                position: position.clone(),
                                outcome: outcome.clone(),
                            });
                            break Ok(Conversed::Done { outcome, outputs });
                        }
                        Acted::Failed(reason) => break Ok(Conversed::Failed(reason)),
                        Acted::SendBack { reasons, .. } => {
                            if let Err(error) = shell.runs.forget_actions(self.id(), visit).await {
                                break Ok(Conversed::Broken(error));
                            }
                            texts(&reasons)
                        }
                    }
                }
            };
            if sent_back >= sessions.result_retries {
                let log = session::scrub(&turn.message, &spec.dir);
                break Err(Ended {
                    end: UnexpectedEnd::NotAccepted {
                        why: last_sent.unwrap_or(reasons).join("; "),
                    },
                    log_tail: LogTail::session(&session::tail(&log)),
                }
                .into());
            }
            sent_back += 1;
            next = NextTurn::Resume {
                session: SessionRef::Id(turn.session.clone()),
                prompt: prompts::result_error(&reasons),
            };
            last_sent = Some(reasons);
        };
        session::end(sessions, &spec.record, &spec.report, spec.waits.deadline());
        conversed
    }

    /// What the run holds, as the store shows it now.
    async fn item_json(&self) -> Result<ItemJson> {
        let mut json = ItemJson::default();
        for number in [self.state.item, self.state.pull].into_iter().flatten() {
            match self.store().item(number).await? {
                Some(ItemRead::Issue(issue)) => json.issue = Some(issue.json),
                Some(ItemRead::Pull(pull)) => json.pull_request = Some(pull.json),
                None => {}
            }
        }
        Ok(json)
    }

    /// What the run's writes work on.
    async fn facts(&self, attachments: Option<&attachments::Dir>) -> Result<RunFacts> {
        let item = self.state.item.map(|n| {
            if self.state.pull == Some(n) {
                Item::Pull(n)
            } else {
                Item::Issue(n)
            }
        });
        let pull_threads = match self.state.pull {
            Some(pull) => match self.store().item(pull).await? {
                Some(ItemRead::Pull(read)) => {
                    read.json.threads.iter().map(|t| t.id.clone()).collect()
                }
                _ => vec![],
            },
            None => vec![],
        };
        let feedback_from = match &self.event {
            EventJson::PrFeedback {
                comments,
                reviews,
                threads,
            } => {
                let mut from: Vec<Login> = Vec::new();
                let authors = comments
                    .iter()
                    .map(|c| &c.author)
                    .chain(reviews.iter().map(|r| &r.author))
                    .chain(
                        threads
                            .iter()
                            .flat_map(|t| t.comments.iter().map(|c| &c.author)),
                    );
                for author in authors {
                    if !from.contains(author) {
                        from.push(author.clone());
                    }
                }
                from
            }
            EventJson::WorkitemLabeled { .. }
            | EventJson::WorkitemAssigned { .. }
            | EventJson::WorkitemCommented { .. }
            | EventJson::PrMerged { .. }
            | EventJson::PrConflict
            | EventJson::WorkflowRunCompleted(_)
            | EventJson::Schedule { .. } => vec![],
        };
        Ok(RunFacts {
            item,
            pull: self.state.pull,
            branch: self.branch.clone(),
            threads: pull_threads,
            feedback_from,
            clone: self.clone.as_ref().map(|ws| ws.dir.clone()),
            taken: self.taken.clone(),
            attachments: attachments.cloned(),
            secrets: self.shell.sessions.secrets.clone(),
            filed: self.filed.clone(),
        })
    }

    fn repo_facts(&self) -> RepoFacts {
        RepoFacts {
            categories: self.shell.repo.categories.clone(),
            merge_method: self.shell.repo.merge_method,
            required_label: self.shell.required_label.clone(),
            pipeline_labels: self.files.pipeline().labels(),
        }
    }

    /// Does `actions`, in order, from `result`, the result of the stage of
    /// `visit`, or of no stage: each write journalled before it is made and
    /// once it is done. Before any write, every action's writes are planned,
    /// and the reasons they cannot be made go back to the session.
    async fn act(
        &mut self,
        actions: &[Action],
        result: &Value,
        visit: Option<Visit>,
        attachments: Option<&attachments::Dir>,
    ) -> Result<Acted> {
        self.filed.clear();
        let repo = self.repo_facts();
        let before = self.facts(attachments).await?;
        let mut refused: Option<Operation> = None;
        let mut found = Vec::new();
        for action in actions {
            if let Err(Unplanned::SendBack(reasons)) =
                operations::plan(action, result, &before, &repo)
            {
                refused.get_or_insert(action.operation());
                found.extend(reasons);
            }
        }
        if let Some(operation) = refused {
            return Ok(Acted::SendBack {
                operation,
                reasons: found,
            });
        }
        let mut outputs = Vec::new();
        for (index, action) in actions.iter().enumerate() {
            let facts = self.facts(attachments).await?;
            let writes = match operations::plan(action, result, &facts, &repo) {
                Ok(writes) => writes,
                Err(Unplanned::SendBack(reasons)) => {
                    return Ok(Acted::SendBack {
                        operation: action.operation(),
                        reasons,
                    });
                }
                Err(Unplanned::Lacks(crate::pipeline::WorksOn::Pull)) => {
                    return Ok(Acted::Failed(FailReason::NoPull {
                        name: action.operation().name().to_string(),
                    }));
                }
                Err(unplanned) => {
                    return Ok(Acted::Failed(FailReason::ActionFailed {
                        operation: action.operation(),
                        error: ActionError::Store(unplanned.to_string()),
                    }));
                }
            };
            for (entry, write) in writes.iter().enumerate() {
                let key = ActionKey {
                    run: self.id(),
                    visit,
                    action: u32::try_from(index)?,
                    entry: u32::try_from(entry)?,
                };
                match self.write(&key, write, attachments).await? {
                    Ok(written) => outputs.extend(self.wrote(&written).await?),
                    Err(WriteError::SendBack(reason)) => {
                        return Ok(Acted::SendBack {
                            operation: action.operation(),
                            reasons: vec![reason],
                        });
                    }
                    Err(WriteError::Retry(error) | WriteError::Fail(error)) => {
                        return Ok(Acted::Failed(FailReason::ActionFailed {
                            operation: action.operation(),
                            error: ActionError::Store(self.redacted(&error)),
                        }));
                    }
                }
            }
        }
        Ok(Acted::Done(outputs))
    }

    /// Makes `write`, journalled as `key`, retried once where a retry could
    /// change what the store gave.
    async fn write(
        &mut self,
        key: &ActionKey,
        write: &Write,
        attachments: Option<&attachments::Dir>,
    ) -> Result<Result<Written, WriteError>> {
        let begun_at = self.now();
        self.shell
            .runs
            .action_begun(key, &serde_json::to_value(write)?, begun_at)
            .await?;
        let facts = self.facts(attachments).await?;
        let mut done = operations::execute(self.store(), write, &facts, Doubt::Fresh).await;
        if let Err(WriteError::Retry(error)) = &done {
            warn!(run = %self.id(), error = format!("{error:#}"), "a write failed; retrying once");
            done = operations::execute(self.store(), write, &facts, Doubt::Begun { at: begun_at })
                .await;
        }
        if let Ok(written) = &done {
            self.shell
                .runs
                .action_done(key, &serde_json::to_value(written)?, self.now())
                .await?;
        }
        Ok(done)
    }

    /// Takes in what a write made: the run's pull request, which it then
    /// holds, its branch's head, or an issue filed.
    async fn wrote(&mut self, written: &Written) -> Result<Option<Output>> {
        Ok(match written {
            Written::Done => None,
            Written::Filed { id, number } => {
                self.filed.insert(id.clone(), *number);
                Some(Output::Issue(number.0))
            }
            Written::Opened { pull } => {
                self.state.pull = Some(*pull);
                self.shell.runs.hold_pull(self.id(), *pull).await?;
                if let Err(error) = self.store().assign(*pull).await {
                    warn!(run = %self.id(), item = %pull, error = format!("{error:#}"), "assigning Linewright");
                }
                Some(Output::PullRequest(pull.0))
            }
            Written::Pushed { head } => {
                self.taken = Some(head.clone());
                None
            }
        })
    }
}

/// An agent stage that a run came to, with what its session works with.
#[derive(Clone, Copy)]
struct StageAt<'a> {
    position: &'a Position,
    stage: &'a AgentStage,
    contract: &'a crate::pipeline::Contract,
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
    /// It stopped on an error of its own record or of the store, which
    /// leaves the run where it was.
    Broken(anyhow::Error),
}

/// `reasons`, each in the words that send it back to the session.
fn texts(reasons: &[Reason]) -> Vec<String> {
    reasons.iter().map(ToString::to_string).collect()
}

/// The agent stage `name` of the pipeline of `files`, loops' own included.
fn agent<'a>(files: &'a Files, name: &StageName) -> Option<&'a AgentStage> {
    files
        .pipeline()
        .stages()
        .iter()
        .find_map(|(top, stage)| match stage {
            Stage::Agent(agent) if top == name => Some(agent),
            Stage::Loop(stage) => match stage.stages().get(name) {
                Some(Inner::Agent(agent)) => Some(agent),
                Some(Inner::Wait(_)) | None => None,
            },
            Stage::Agent(_) | Stage::Wait(_) => None,
        })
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
/// record, and what its turns at this stage spent.
struct StageRecords {
    run: RunId,
    worker: String,
    sessions_dir: PathBuf,
    earlier: Option<WorkerSession>,
    /// `None` until the session is recorded.
    reports: Arc<Mutex<Option<SessionReports>>>,
    stage: Arc<Mutex<SessionSpend>>,
    began: Mutex<Option<Began>>,
    ended: Arc<Mutex<Option<Duration>>>,
}

impl StageRecords {
    /// The records of a stage of `worker` in `run`, whose session goes on
    /// in the one that `earlier` keeps, if any.
    fn new(run: &Run<'_>, worker: &str, earlier: Option<&WorkerSession>) -> StageRecords {
        StageRecords {
            run: run.id(),
            worker: worker.to_string(),
            sessions_dir: run.shell.sessions_dir.join(run.id().to_string()),
            earlier: earlier.cloned(),
            reports: Arc::new(Mutex::new(None)),
            stage: Arc::new(Mutex::new(SessionSpend::new())),
            began: Mutex::new(None),
            ended: Arc::new(Mutex::new(None)),
        }
    }

    /// The session's record is `record`, of the harness's ID `id`, its
    /// timeout having counted `counted` before this stage.
    fn began(&self, record: &Path, id: &str, counted: Duration) {
        *lock_set_whole(&self.began) = Some(Began {
            record: record.to_path_buf(),
            harness: id.to_string(),
            counted,
            turned: false,
        });
    }

    /// A turn of the session ended, which goes on as the harness's `id`.
    fn turned_in(&self, id: &str) {
        if let Some(began) = lock_set_whole(&self.began).as_mut() {
            began.harness = id.to_string();
            began.turned = true;
        }
    }

    /// Whether a turn of the session ended at this stage.
    fn turned(&self) -> bool {
        lock_set_whole(&self.began)
            .as_ref()
            .is_some_and(|began| began.turned)
    }

    /// What this stage's turns spent, `None` where one gave no figures.
    fn stage_spend(&self) -> Option<crate::cost::Figures> {
        lock_set_whole(&self.stage).figures().cloned()
    }

    /// The worker's session as the record keeps it once this stage is done
    /// with it, `None` where it never began.
    fn kept(&self) -> Option<WorkerSession> {
        let Began {
            record,
            harness,
            counted,
            ..
        } = lock_set_whole(&self.began).clone()?;
        let counted = counted + lock_set_whole(&self.ended).unwrap_or_default();
        let reports = lock_set_whole(&self.reports);
        let reports = reports.as_ref()?;
        Some(WorkerSession {
            worker: self.worker.clone(),
            harness,
            record,
            counted,
            ran: reports.ran().clone(),
            cost: Some(SessionCost {
                time: Some(counted),
                ..reports.cost()
            }),
        })
    }
}

/// A stage's session once it began: its record, its ID in the harness, what
/// its timeout counted before the stage, and whether a turn of it ended.
#[derive(Clone, Debug)]
struct Began {
    record: PathBuf,
    harness: String,
    counted: Duration,
    turned: bool,
}

#[async_trait::async_trait]
impl RecordsSessions for StageRecords {
    fn record_dir(&self, purpose: &Purpose, now: crate::domain::Timestamp) -> Result<PathBuf> {
        session::new_record_dir(&self.sessions_dir, purpose, now)
            .with_context(|| format!("making a record of a session of the run {}", self.run))
    }

    async fn session(&self, _dir: &Path, settings: &SessionSettings) -> Reporter {
        *lock_set_whole(&self.reports) = Some(match &self.earlier {
            Some(earlier) => SessionReports::resumed(earlier.ran.clone(), earlier.cost.clone()),
            None => SessionReports::new(Ran::new(settings)),
        });
        let (reports, stage, ended) =
            (self.reports.clone(), self.stage.clone(), self.ended.clone());
        Reporter::new(move |report: Reported| {
            let mut stage = lock_set_whole(&stage);
            match &report {
                Reported::TurnStarted => stage.turn_started(),
                Reported::TurnEnded(spend) => stage.turn_ended(spend.clone()),
                Reported::Model(_) => {}
            }
            if let Some(reports) = lock_set_whole(&reports).as_mut() {
                reports.reported(report);
            }
        })
        .ending(move |time| {
            *lock_set_whole(&ended) = Some(time);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
