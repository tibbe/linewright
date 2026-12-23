//! `serve`'s work: it polls, reading what changed in the store as events,
//! runs the repository's pipeline on them, builds the environment and runs
//! the benchmark runs.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use futures_util::future::join_all;
use tracing::{error, info, warn};

use crate::api::{FailedRunAct, Publish, Served};
use crate::benchmark_runs::plan::Gate;
use crate::benchmark_runs::runner::{BenchmarkRunsRunner, RepositoryFiles};
use crate::benchmarks::BenchmarkRuns;
use crate::board::{self, BoardItems, Held, ItemSeen, Waiting, Work};
use crate::cadence::Cadence;
use crate::checks::JobId;
use crate::ci_schedule::CiSchedule;
use crate::clock::Clock;
use crate::clones::Clones;
use crate::daily_cost::Limit;
use crate::database::{Database, UpgradeSettings};
use crate::domain::{IssueRead, Item, ItemKind, Login, Number, Timestamp, label};
use crate::ending::Ends;
use crate::engine::{
    self, After, At, Dispatching, Happened, HeldBack, HeldRead, Hold, LastTimes, Next, Position,
    Ready, Root, RunState, Start, WaitRead, Waited,
};
use crate::environment::{self, Environment, SetupRead};
use crate::harness::GhReach;
use crate::harness::Harnesses;
use crate::holds::{Drain, InForce, Memory};
use crate::open_heads::OpenHeads;
use crate::pipeline::{
    self, Entry, Files, FilesRead, Outcome, Pipeline, Problem, StageName, WaitFor,
};
use crate::repo_files::{self, RepoLayer};
use crate::run::{
    self, Driven, Drove, EarlierSessions, KeptStage, LinewrightEnv, Restored, Shell, Stop, Stopping,
};
use crate::runs::{
    AfterFailing, AtStart, Begin, Closing, InFlight, Query, RunId, Runs, Standing, StartedBy,
    StartedItem,
};
use crate::secrets::Secrets;
use crate::session::Sessions;
use crate::session::Workspace;
use crate::session_env::OperatorEnv;
use crate::status::{FailedPolls, Poll, Polling, Polls, View};
use crate::steps::{Items, Step, timed};
use crate::store::board_items::BoardRecord;
use crate::store::changes::ItemRead;
use crate::store::changes::{BranchPush, Changes, CommitCi, HeadChecks, PushId, Watched};
use crate::store::events::{self, Event, Observed, Observing, Read, Used};
use crate::store::filters::EventName;
use crate::store::json::EventJson;
use crate::store::observed::ObservedRecord;
use crate::store::operations::{self, Write};
use crate::store::{RepoSettings, RequestFailed, SESSION_TOKEN_VARIABLE, Store};
use crate::usage_limit::{UsageLimitWaits, UsageLimitsHeld};
use crate::webhook::{Ci, Delivered, Pending};
use crate::winding_up::WindingUp;
use crate::work_settings::{Environments, ScorerSettings, SessionWork};
use tokio::task::JoinSet;

#[derive(Clone, Debug)]
pub struct FactoryConfig {
    /// The ceiling on working runs.
    pub max_runs: usize,
    /// The day's cost at which no run starts until the next day; `None`
    /// for no limit.
    pub max_daily_cost: Option<Limit>,
    /// How long a finished lane stays on the board.
    pub done_window: chrono::TimeDelta,
    /// The label that an item needs for an event to start a run on it.
    pub require_label: Option<String>,
    /// The operator's `session-env` and `session-pass-env`.
    pub operator_env: OperatorEnv,
    /// Linewright's environment, of which a run's sessions are given what
    /// their settings let through.
    pub linewright_env: LinewrightEnv,
    /// The ceiling on trials and scorers of benchmark runs in flight.
    pub max_trials: usize,
    pub result_retries: u32,
    /// The `bash` that runs the maintenance command.
    pub bash: PathBuf,
    /// The operator's settings for sessions.
    pub work: SessionWork,
    /// The operator's `scorer` mapping: the session settings of a scorer.
    pub scorer: Arc<ScorerSettings>,
    /// What sessions are given of Linewright's environment.
    pub environments: Environments,
    /// What the sessions of benchmark runs' trials and scorers are given of
    /// it, their `gh` reaching GitHub through a gate.
    pub trial_environments: Environments,
    /// Linewright's environment, of which a trial's or a scorer's sessions
    /// are given what their settings let through, their `gh` reaching
    /// GitHub through a gate.
    pub trial_linewright_env: LinewrightEnv,
    pub work_dir: PathBuf,
    /// The database of `work_dir`.
    pub database: Database,
    /// What the operator's settings give an upgrade of a database that the
    /// factory makes.
    pub upgrade: UpgradeSettings,
    pub session_token: SessionToken,
    /// Linewright's secrets, redacted from what a session's work prints that
    /// reaches Linewright other than through the harness, such as git's
    /// output from hooks the session left in its clone.
    pub secrets: Secrets,
    /// What drains and stops the factory.
    pub ends: Ends,
    /// What Linewright waits for before it exits, such as the removal of
    /// clones.
    pub winding_up: WindingUp,
    /// The commit the Linewright that runs is built from, abbreviated, or
    /// `unknown`.
    pub commit: &'static str,
}

/// The GitHub token agent sessions are given.
#[derive(Clone)]
pub enum SessionToken {
    /// Linewright's own, which can write to GitHub.
    Linewright(String),
    /// The operator's token for sessions, from [`SESSION_TOKEN_VARIABLE`].
    Separate(String),
}

impl SessionToken {
    /// The separate one (`separate` being [`SESSION_TOKEN_VARIABLE`]'s
    /// value) if set, Linewright's (`linewright`) if not; empty, a token is
    /// unset.
    pub fn new(linewright: String, separate: Option<String>) -> SessionToken {
        match separate {
            Some(token) if !token.is_empty() => SessionToken::Separate(token),
            _ => SessionToken::Linewright(linewright),
        }
    }

    pub fn given(&self) -> &str {
        match self {
            SessionToken::Linewright(token) | SessionToken::Separate(token) => token,
        }
    }
}

/// Without the token, so that no log shows it.
impl std::fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            SessionToken::Linewright(_) => "Linewright",
            SessionToken::Separate(_) => "Separate",
        })
    }
}

/// Why [`Factory::serve`] returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServeEnd {
    /// A drain began and no run works, nor any trial or scorer is in flight,
    /// any more.
    Drained,
    /// The trials and scorers in flight, if any, are left for
    /// [`Factory::stop`] to cancel.
    Stop,
}

pub struct Factory {
    store: Arc<dyn Store>,
    clock: Arc<dyn Clock>,
    secrets: Secrets,
    settings: RepoSettings,
    /// Who Linewright acts as.
    linewright: Login,
    /// What Linewright last saw of the store.
    observed: Observed,
    observed_record: ObservedRecord,
    /// Which commits' CI each read of what changed reads.
    ci_schedule: CiSchedule,
    /// The head commit of each open pull request, as Linewright last read
    /// it: by the last read of the open pull requests' heads, and since by
    /// each read of a pull request.
    heads: OpenHeads,
    /// The events seen since `serve` started, in the order in which they
    /// happened.
    events: Vec<Event>,
    work: SessionWork,
    /// The trials and scorers of benchmark runs in flight.
    benchmark_runs: BenchmarkRunsRunner,
    /// The usage limits' holds, as the sessions' waits make them.
    usage_limit: tokio::sync::watch::Receiver<UsageLimitsHeld>,
    memory: Memory,
    ends: Ends,
    winding_up: WindingUp,
    environment: Environment,
    kept: Option<Kept>,
    pipeline: Pipelines,
    board_items: BoardItems,
    board_record: BoardRecord,
    done_window: chrono::TimeDelta,
    max_daily_cost: Option<Limit>,
    /// When the daily cost limit ends, as the last dispatch found it in
    /// force; `None` where it found it not in force.
    daily_cost_until: Option<Timestamp>,
}

/// The pipeline's side of the factory: the files, the events, and the runs
/// in flight.
struct Pipelines {
    shell: Arc<Shell>,
    runs: Runs,
    max_runs: usize,
    require_label: Option<String>,
    /// The last files that Linewright could use, `None` while it never could.
    files: Option<Arc<Files>>,
    /// The problems of the files as last read.
    problems: Vec<Problem>,
    /// The events new since the last dispatch.
    new: Vec<engine::Event>,
    /// The events that wait, and why.
    waiting: Vec<engine::Waits>,
    /// What the store showed of each item as last read.
    items: engine::Observed,
    /// What a run's start reads of each item as last read: an issue's title
    /// and a pull request's branch.
    starts: BTreeMap<Number, StartFacts>,
    schedules: LastTimes,
    /// The runs in flight.
    in_flight: BTreeMap<RunId, RunState>,
    /// The drives of the working runs.
    running: JoinSet<Drove>,
    /// What stops each working run's drive.
    stopping: BTreeMap<RunId, Stopping>,
    /// The working runs that a restart left in flight, until their drives
    /// start.
    restarts: Vec<run::Begun>,
    /// Each item that a run in flight is on and that the store has shown
    /// Linewright assigned to since the run took it, with the run.
    assigned: BTreeSet<(RunId, Number)>,
    /// The waiting runs, each with what it goes on from.
    waits: BTreeMap<RunId, Waiter>,
    /// The failed runs that a person resumed, until they go on.
    resumes: BTreeMap<RunId, Resumed>,
    /// Each schedule's last time, as the record keeps it.
    schedules_kept: LastTimes,
}

/// A failed run that a person resumed, until it goes on: what it goes on
/// from, and when it was resumed.
struct Resumed {
    /// As a dispatch counts it: failed, where it failed.
    state: RunState,
    begun: run::Begun,
    at: Timestamp,
    /// Why the last dispatch held it back, and what it does next by then,
    /// `None` before any dispatch.
    held_back: Option<(HeldBack, Next)>,
}

/// What a run in flight goes on from, as the record keeps it.
struct Taken {
    begun: run::Begun,
    /// The stage that it was at, as it came to it.
    visit: Option<crate::runs::Visit>,
    /// The head of its branch that it last took or pushed.
    head: Option<crate::git::CommitId>,
}

/// Why `serve` did not resume or discard a run, each saying so as the
/// refusal's message.
#[derive(Debug, thiserror::Error)]
pub enum NotDone {
    #[error("No such run {0}.")]
    NoSuchRun(RunId),
    #[error("Run {0} is not failed.")]
    NotFailed(RunId),
    #[error("Run {0} was discarded.")]
    Discarded(RunId),
    /// Only a resume: another run holds the failed run's item.
    #[error("Run {other} holds {item}.")]
    Held { other: RunId, item: Number },
    #[error("`serve` took no request: it is exiting")]
    Exiting,
    #[error(transparent)]
    Error(anyhow::Error),
}

impl NotDone {
    fn of(id: RunId, not: crate::runs::NotFailed) -> NotDone {
        match not {
            crate::runs::NotFailed::NoSuchRun => NotDone::NoSuchRun(id),
            crate::runs::NotFailed::NotFailed => NotDone::NotFailed(id),
            crate::runs::NotFailed::Discarded => NotDone::Discarded(id),
        }
    }
}

/// A waiting run: what it goes on from, and how its wait ended, once it
/// did.
struct Waiter {
    parked: run::Parked,
    ended: Option<WaitEnd>,
}

/// How a wait ended: with `outcome`, as first seen at `at`.
#[derive(Clone)]
struct WaitEnd {
    outcome: Outcome,
    at: Timestamp,
}

/// The waiting runs whose waits a dispatch reads, to end them.
enum WaitReads {
    /// Every waiting run's.
    All,
    /// Those of the waiting runs that are on one of `pulls`, or whose wait
    /// is about one of `commits`.
    Of {
        pulls: BTreeSet<Number>,
        commits: BTreeSet<String>,
    },
}

impl WaitReads {
    fn none() -> WaitReads {
        WaitReads::Of {
            pulls: BTreeSet::new(),
            commits: BTreeSet::new(),
        }
    }

    /// Those that `deliveries` name: of each item named, and of each
    /// commit that a CI delivery is about; after a push to
    /// `default_branch`, which every open pull request is waited on in,
    /// every one.
    fn of(deliveries: &[(Delivered, Timestamp)], default_branch: &str) -> WaitReads {
        let mut pulls = BTreeSet::new();
        let mut commits = BTreeSet::new();
        for (delivered, _) in deliveries {
            match delivered {
                Delivered::Item(item) => {
                    pulls.insert(item.number());
                }
                Delivered::Ci(ci) => {
                    commits.insert(ci.commit().to_string());
                }
                Delivered::Push(push) if push.id.branch == default_branch => {
                    return WaitReads::All;
                }
                Delivered::Push(_) => {}
            }
        }
        WaitReads::Of { pulls, commits }
    }

    fn covers(&self, run: &RunState) -> bool {
        match self {
            WaitReads::All => true,
            WaitReads::Of { pulls, commits } => {
                run.pull.is_some_and(|pull| pulls.contains(&pull))
                    || matches!(&run.at, At::Waiting { commit, .. } if commits.contains(commit.as_str()))
            }
        }
    }
}

/// What a run's start reads of its item.
#[derive(Clone, Debug)]
enum StartFacts {
    Issue { title: String },
    Pull { head: String },
}

/// What the last poll that succeeded read.
#[derive(Clone)]
struct Kept {
    taken_at: Timestamp,
    /// Linewright's files in the repository, as the poll read them.
    repo: Arc<RepoLayer>,
}

impl Factory {
    pub async fn start(
        store: Arc<dyn Store>,
        harnesses: Harnesses,
        clock: Arc<dyn Clock>,
        config: FactoryConfig,
    ) -> Result<Factory> {
        let identity = store.identity().await.context("checking the token")?;
        if let SessionToken::Separate(token) = &config.session_token {
            store
                .check_reads(token)
                .await
                .with_context(|| format!("checking {SESSION_TOKEN_VARIABLE}"))?;
        }
        let settings = store
            .settings()
            .await
            .context("reading the repository's settings")?;
        info!(
            account = %identity.login,
            default_branch = %settings.default_branch,
            "started"
        );
        let runs = Runs::new(config.database.clone());
        let usage_limit = UsageLimitWaits::default();
        let benchmark_runs = BenchmarkRunsRunner::new(
            BenchmarkRuns::new(config.database.clone()),
            RepositoryFiles {
                store: store.clone(),
                default_branch: settings.default_branch.clone(),
            },
            clock.clone(),
            harnesses.clone(),
            FactoryConfig {
                environments: config.trial_environments.clone(),
                linewright_env: config.trial_linewright_env.clone(),
                ..config.clone()
            },
            config.max_trials,
            usage_limit.clone(),
        );
        let environment = Environment::open(
            environment::dir(config.database.work_dir()),
            environment::Builder {
                store: store.clone(),
                github_token: config.session_token.given().to_string(),
                bash: config.bash.clone(),
                clock: clock.clone(),
                redaction: config.secrets.redaction().clone(),
                given: config.environments.pipeline.clone(),
                default_branch: settings.default_branch.clone(),
                winding_up: config.winding_up.clone(),
                database: config.database.clone(),
            },
        )
        .await?;
        let clones = Clones::new(&config.work_dir, config.winding_up.clone());
        clones.sweep(
            runs.clones()
                .await?
                .into_iter()
                .map(OsString::from)
                .collect(),
        );
        let observed_record = ObservedRecord::new(config.database.clone());
        let observed = observed_record.load().await?;
        let board_record = BoardRecord::new(config.database.clone());
        let board_items = board_record.load().await?;
        let shell = Shell {
            sessions: Sessions {
                store: store.clone(),
                harnesses: harnesses.clone(),
                bash: config.bash.clone(),
                clock: clock.clone(),
                identity: identity.clone(),
                default_branch: settings.default_branch.clone(),
                secrets: config.secrets.clone(),
                clones,
                environment: environment.source(),
                gh: GhReach::Direct,
                result_retries: config.result_retries,
                usage_limit: usage_limit.clone(),
            },
            runs: runs.clone(),
            work: config.work.clone(),
            operator_env: config.operator_env.clone(),
            linewright_env: config.linewright_env.clone(),
            repo: settings.clone(),
            required_label: config.require_label.clone(),
            sessions_dir: config.work_dir.join(crate::runs::SESSIONS),
            records_input: true,
            earlier: EarlierSessions::OfItems,
            trial: None,
        };
        let schedules = runs.schedules().await?;
        let pipeline = Pipelines {
            shell: Arc::new(shell),
            runs,
            max_runs: config.max_runs,
            require_label: config.require_label.clone(),
            files: None,
            problems: vec![],
            new: vec![],
            waiting: vec![],
            items: engine::Observed::new(),
            starts: BTreeMap::new(),
            schedules: schedules.clone(),
            in_flight: BTreeMap::new(),
            running: JoinSet::new(),
            stopping: BTreeMap::new(),
            restarts: Vec::new(),
            assigned: BTreeSet::new(),
            waits: BTreeMap::new(),
            resumes: BTreeMap::new(),
            schedules_kept: schedules,
        };
        let mut pipeline = pipeline;
        pipeline.restore().await?;
        Ok(Factory {
            store,
            clock,
            secrets: config.secrets,
            settings,
            linewright: identity.login,
            observed,
            observed_record,
            ci_schedule: CiSchedule::default(),
            heads: OpenHeads::default(),
            events: vec![],
            work: config.work,
            benchmark_runs,
            usage_limit: usage_limit.held(),
            memory: Memory::default(),
            ends: config.ends,
            winding_up: config.winding_up,
            environment,
            kept: None,
            pipeline,
            board_items,
            board_record,
            done_window: config.done_window,
            max_daily_cost: config.max_daily_cost,
            daily_cost_until: None,
        })
    }

    /// Cancelling it lets the work in progress finish, so none is left half
    /// done.
    pub fn stopping(&self) -> tokio_util::sync::CancellationToken {
        self.ends.stopping()
    }

    pub fn ends(&self) -> Ends {
        self.ends.clone()
    }

    /// What the factory's work leaves to wait for before Linewright exits.
    pub fn winding_up(&self) -> WindingUp {
        self.winding_up.clone()
    }

    /// Cancelling it begins a drain: no trial or scorer starts from then
    /// on, and [`Factory::serve`] returns once none is in flight.
    pub fn draining(&self) -> tokio_util::sync::CancellationToken {
        self.ends.draining()
    }

    /// Polls now.
    pub async fn cycle(&mut self) -> Result<()> {
        self.environment.take_ended().await;
        let now = self.clock.now();
        self.poll(now).await
    }

    /// Polls as started at `now`: reads Linewright's files in the
    /// repository, gives the environment their `setup` table, reads what
    /// changed in the store since the last read, and starts the runs that its
    /// events start.
    async fn poll(&mut self, now: Timestamp) -> Result<()> {
        let clock = self.clock.clone();
        let clock = clock.as_ref();
        timed(clock, Step::ReadingFiles, self.read_files(now)).await?;
        timed(clock, Step::ReadingChanges, self.read_changes()).await?;
        timed(clock, Step::Dispatching, self.dispatch(WaitReads::All)).await?;
        timed(clock, Step::ReadingBoardItems, self.read_board_items()).await?;
        Ok(())
    }

    /// Reads Linewright's files in the repository, as read at `now`, and
    /// gives the environment their `setup` table.
    async fn read_files(&mut self, now: Timestamp) -> Result<()> {
        let (repo, read) = self.read_repo_files().await?;
        self.check_files(&read);
        self.poll_environment(&repo).await;
        self.kept = Some(Kept {
            taken_at: now,
            repo,
        });
        self.take_usage_limit();
        self.note_drain();
        self.memory.awaits_environment = !self.environment.ready();
        Ok(())
    }

    /// What a read of what changed reads beside it.
    fn watched(&self) -> Watched {
        Watched {
            pulls: self
                .pipeline
                .in_flight
                .values()
                .filter_map(|run| run.pull)
                .collect(),
            attempts: self.observed.attempts.keys().copied().collect(),
            pushes: self.observed.pushes(),
            reads: self.used().store_reads(),
        }
    }

    /// The optional events that the `on` entries of the files that runs
    /// start from use, and whether one of them has a `limit`; while
    /// Linewright has had no files it could use since it started, the
    /// events that the last files it could use did.
    fn used(&self) -> Used {
        match &self.pipeline.files {
            Some(files) => {
                let pipeline = files.pipeline();
                Used::of(pipeline.on().iter().map(Entry::event)).with_limits(pipeline.has_limits())
            }
            None => Used::of(self.observed.heeded.keys().map(|event| event.event())),
        }
    }

    /// Reads what changed in the store since the last read, and what
    /// [`Factory::watched`] gives beside it. With it, it reads the CI of
    /// the commits whose CI is due: of the heads of the open pull requests,
    /// of the commits pushed that Linewright remembers and of the commits of
    /// the pushes that it reads. It reads their check suites and statuses
    /// once Linewright has seen the store, while an `on` entry uses
    /// `check_suite_completed` or `commit_status`, and the checks on the
    /// heads, from the first read on, while one uses
    /// `pull_request_checks_completed` ([`Factory::read_head_checks`]): on
    /// every open pull request's head, due or not, where
    /// [`Observed::reads_every_head`] says. A head whose checks fail to read
    /// stays due. Returns how many items it read.
    async fn read_changes(&mut self) -> Result<Items> {
        let watched = self.watched();
        let now = self.clock.now();
        let cursor = self.observed.cursor();
        let used = self.used();
        let reads_commits_ci = cursor.is_some() && used.commits_ci();
        let reads_ci = reads_commits_ci || used.checks_completed();
        let changes = async {
            self.store
                .changes(cursor, &watched)
                .await
                .context("reading what changed in the store")
        };
        let open_heads = async {
            if !reads_ci {
                return Ok(BTreeMap::new());
            }
            self.store
                .open_heads()
                .await
                .context("reading the heads of the open pull requests")
        };
        let (mut read, open_heads) = tokio::try_join!(changes, open_heads)?;
        let ci_read = if reads_ci {
            self.heads.replace(&open_heads);
            let mut asked = self.due_ci(&read, &open_heads, now);
            if self.observed.reads_every_head(&used) {
                asked.extend(open_heads.values().cloned());
            }
            let mut running = BTreeMap::new();
            if reads_commits_ci {
                for commit in self.commits_ci(&asked).await? {
                    read.suites.extend(commit.suites.iter().cloned());
                    read.statuses.extend(commit.statuses.iter().cloned());
                    running.insert(commit.commit, commit.running);
                }
            }
            if used.checks_completed() {
                let due_heads: Vec<(Number, String)> = open_heads
                    .into_iter()
                    .filter(|(_, head)| asked.contains(head))
                    .collect();
                let mut unread: BTreeSet<String> =
                    due_heads.iter().map(|(_, head)| head.clone()).collect();
                for (head, head_running) in self.read_head_checks(&mut read, due_heads).await {
                    unread.remove(&head);
                    *running.entry(head).or_default() |= head_running;
                }
                running.retain(|commit, _| !unread.contains(commit));
            }
            Some((asked, running))
        } else {
            None
        };
        let items = Items(read.items.len());
        self.observe(read, Read::SinceCursor, now).await?;
        if let Some((asked, running)) = ci_read {
            self.ci_schedule.read(&asked, &running, now);
        }
        Ok(items)
    }

    /// The commits whose CI a read of what changed, `read`, reads at `now`:
    /// those that the CI schedule finds due among the sets, the heads of
    /// `open_heads`, the commits pushed that Linewright remembers and those
    /// of `read`'s pushes that join them ([`Observed::watches_push`]).
    fn due_ci(
        &mut self,
        read: &Changes,
        open_heads: &BTreeMap<Number, String>,
        now: Timestamp,
    ) -> BTreeSet<String> {
        let attempted = read
            .attempts
            .iter()
            .filter(|attempt| !self.observed.attempts.contains_key(&attempt.id))
            .map(|attempt| attempt.commit.clone());
        self.ci_schedule.attempted(attempted);
        let pushed = self
            .observed
            .watched_commits()
            .into_iter()
            .map(|(commit, at)| (commit, Some(at)));
        let used = self.used();
        let read_pushed = read
            .pushes
            .iter()
            .filter(|push| self.observed.watches_push(push.at, &used, now))
            .flat_map(|push| push.commits().map(|commit| (commit.clone(), Some(push.at))));
        let heads = open_heads.values().map(|head| (head.clone(), None));
        self.ci_schedule
            .due(pushed.chain(read_pushed).chain(heads), now)
    }

    /// Reads into `read` the checks on the head of each pull request of
    /// `due`, given with the head whose CI is due, and returns each head
    /// read with whether a check on it was running. Where the checks are
    /// ones that Linewright has not reported ([`Observed::unreported_checks`]),
    /// it also reads the excerpt of the log of each failed check's job, once,
    /// and the pull request where `read` lacks it. A pull request whose
    /// checks, or whose own read, fail is left out, so that its head is due
    /// again; a log that fails to read gives no excerpt.
    async fn read_head_checks(
        &self,
        read: &mut Changes,
        due: Vec<(Number, String)>,
    ) -> Vec<(String, bool)> {
        let reads = join_all(due.iter().map(|(pull, _)| self.store.head_checks(*pull))).await;
        let mut heads = vec![];
        for ((pull, head), checks) in due.into_iter().zip(reads) {
            let checks = match checks {
                Ok(checks) => checks,
                Err(error) => {
                    warn!(
                        %pull,
                        error = format!("{error:#}"),
                        "reading the checks on a pull request's head: the next poll reads them"
                    );
                    continue;
                }
            };
            let mut logs = BTreeMap::new();
            if let Some(jobs) = self.observed.unreported_checks(pull, &checks) {
                if read.pull(pull).is_none() {
                    match self.store.item(pull).await {
                        Ok(item) => read.items.extend(item),
                        Err(error) => {
                            warn!(
                                %pull,
                                error = format!("{error:#}"),
                                "reading the pull request of settled checks: the next poll reads it"
                            );
                            continue;
                        }
                    }
                }
                for job in jobs {
                    if let Some(log) = self.job_log_excerpt(pull, job).await {
                        logs.insert(job, log);
                    }
                }
            }
            heads.push((head, checks.running()));
            read.head_checks.push(HeadChecks {
                pull,
                read: checks,
                logs,
            });
        }
        heads
    }

    /// The excerpt of the log of `job`, whose check failed on `pull`'s
    /// head: `None` where the store gives none or fails to read it.
    async fn job_log_excerpt(&self, pull: Number, job: JobId) -> Option<String> {
        match self.store.job_log_excerpt(job).await {
            Ok(log) => log,
            Err(error) => {
                warn!(
                    %pull,
                    job = job.0,
                    error = format!("{error:#}"),
                    "reading a failed job's log: the event has no excerpt of it"
                );
                None
            }
        }
    }

    /// The CI of `commits`, with no request for none.
    async fn commits_ci(&self, commits: &BTreeSet<String>) -> Result<Vec<CommitCi>> {
        if commits.is_empty() {
            return Ok(vec![]);
        }
        self.store
            .commits_ci(commits)
            .await
            .context("reading the commits' CI")
    }

    /// Takes in what `deliveries` show, each as of when it arrived: first
    /// the change that each CI or push delivery carries, then each item
    /// named, read now, so that an item that fails to read loses none of the
    /// changes. A push is compared, and taken in, only where
    /// [`Observed::takes_delivered_push`] says: one whose comparison fails is
    /// left to the next poll. A push to the default branch names every open
    /// pull request.
    /// While an `on` entry uses a CI event, a workflow run attempt delivered
    /// has the next poll read its commit's CI. While one uses
    /// `pull_request_checks_completed`, the checks on each open pull
    /// request's head that a CI delivery is for are read
    /// ([`Factory::read_delivered_heads`]). Returns how many items it read.
    async fn read_delivered(&mut self, deliveries: Vec<(Delivered, Timestamp)>) -> Result<Items> {
        let now = self.clock.now();
        let mut ci_commits: BTreeMap<String, Timestamp> = BTreeMap::new();
        let mut named = BTreeSet::new();
        let mut open_pulls = false;
        let mut last_item_arrival = None;
        let mut reads: BTreeMap<Timestamp, Changes> = BTreeMap::new();
        let mut pushes: BTreeMap<PushId, (BranchPush, Timestamp)> = BTreeMap::new();
        for (delivered, arrived_at) in deliveries {
            match delivered {
                Delivered::Item(item) => {
                    named.insert(item.number());
                    last_item_arrival = last_item_arrival.max(Some(arrived_at));
                }
                Delivered::Push(push) => {
                    if push.id.branch == self.settings.default_branch {
                        open_pulls = true;
                        last_item_arrival = last_item_arrival.max(Some(arrived_at));
                    }
                    pushes.entry(push.id.clone()).or_insert((push, arrived_at));
                }
                Delivered::Ci(ci) => {
                    let latest = ci_commits
                        .entry(ci.commit().to_string())
                        .or_insert(arrived_at);
                    *latest = (*latest).max(arrived_at);
                    match ci {
                        Ci::Suite(suite) => {
                            reads.entry(arrived_at).or_default().suites.push(suite);
                        }
                        Ci::Status(status) => {
                            reads.entry(arrived_at).or_default().statuses.push(status);
                        }
                        Ci::Attempt(attempt) => {
                            reads.entry(arrived_at).or_default().attempts.push(attempt);
                        }
                        Ci::Commit(_) => {}
                    }
                }
            }
        }
        let used = self.used();
        for (push, arrived_at) in pushes.into_values() {
            if !self.observed.takes_delivered_push(&push, arrived_at, &used) {
                continue;
            }
            let compared = self
                .store
                .compare_push(push.id.before.as_deref(), &push.id.after)
                .await;
            match compared {
                Ok(compared) => {
                    reads
                        .entry(arrived_at)
                        .or_default()
                        .pushes
                        .push(push.read(compared));
                }
                Err(error) => warn!(
                    branch = %push.id.branch,
                    commit = %push.id.after,
                    error = format!("{error:#}"),
                    "comparing a delivered push: the next poll reads it"
                ),
            }
        }
        if self.used().ci() {
            let attempted: Vec<String> = reads
                .values()
                .flat_map(|read| &read.attempts)
                .map(|attempt| attempt.commit.clone())
                .collect();
            self.ci_schedule.attempted(attempted);
        }
        for (arrived_at, read) in reads {
            self.observe(read, Read::Delivered { arrived_at }, now)
                .await?;
        }
        let mut read = Changes::default();
        if open_pulls {
            read.items = self
                .store
                .open_pulls()
                .await
                .context("reading the open pull requests")?;
        }
        let open: BTreeSet<Number> = read.items.iter().map(ItemRead::number).collect();
        for number in named.difference(&open).copied() {
            read.items.extend(
                self.store
                    .item(number)
                    .await
                    .with_context(|| format!("reading {number}"))?,
            );
        }
        let mut arrived_at = last_item_arrival;
        if used.checks_completed() {
            arrived_at = arrived_at.max(self.read_delivered_heads(&mut read, &ci_commits).await);
        }
        let Some(arrived_at) = arrived_at else {
            return Ok(Items(0));
        };
        let items = Items(read.items.len());
        self.observe(read, Read::Delivered { arrived_at }, now)
            .await?;
        Ok(items)
    }

    /// Reads into `read` the checks on the head of each open pull request
    /// whose head, as Linewright last read it or as `read` shows it, is
    /// among `commits`, each given with when the last delivery for it
    /// arrived, and returns when the last delivery for those heads arrived:
    /// a commit that is no such head reads nothing
    /// ([`Factory::read_head_checks`]). A head whose checks fail to read is
    /// due at the next poll.
    async fn read_delivered_heads(
        &mut self,
        read: &mut Changes,
        commits: &BTreeMap<String, Timestamp>,
    ) -> Option<Timestamp> {
        self.saw_heads(&read.items);
        let due = self.heads.of(|commit| commits.contains_key(commit));
        let arrived_at = due
            .iter()
            .filter_map(|(_, head)| commits.get(head))
            .max()
            .copied()?;
        let mut unread: BTreeSet<String> = due.iter().map(|(_, head)| head.clone()).collect();
        for (head, _) in self.read_head_checks(read, due).await {
            unread.remove(&head);
        }
        self.ci_schedule.attempted(unread);
        Some(arrived_at)
    }

    /// Takes in the heads of the pull requests of `items`.
    fn saw_heads(&mut self, items: &[ItemRead]) {
        for item in items {
            if let ItemRead::Pull(pull) = item {
                self.heads
                    .saw(item.number(), &pull.head_commit, item.openness());
            }
        }
    }

    /// Derives the events that `read`, begun at `began`, shows, marks the
    /// board's items that it read as changed, keeps those marks, records
    /// that a person acted, now, on each item on which the read shows a
    /// person's event, then keeps what Linewright saw with it, and keeps the
    /// events. Fails where any of them cannot be kept.
    async fn observe(&mut self, read: Changes, scope: Read, began: Timestamp) -> Result<()> {
        for item in &read.items {
            self.pipeline.saw(item);
        }
        self.saw_heads(&read.items);
        let items_read: BTreeSet<Number> = read.items.iter().map(ItemRead::number).collect();
        if !items_read.is_empty() {
            let mut board_items = self.board_items.clone();
            board_items.changed(items_read.iter().copied());
            self.keep_board_items(board_items).await?;
        }
        self.pipeline
            .cancel_stopped(&read.items, &self.linewright, self.clock.now())
            .await?;
        self.pipeline.discard_closed(&read.items).await?;
        let events::Observation {
            observed,
            events,
            acted,
        } = events::observe(
            &self.observed,
            read,
            Observing {
                linewright: &self.linewright,
                now: began,
                read: scope,
                used: &self.used(),
            },
        );
        let seen_at = self.clock.now();
        for item in acted {
            self.pipeline.runs.person_acted(item, seen_at).await?;
        }
        self.observed_record.keep(&self.observed, &observed).await?;
        self.observed = observed;
        let clock = self.clock.clone();
        timed(
            clock.as_ref(),
            Step::ReadingEventItems,
            self.read_linked(&events, &items_read),
        )
        .await;
        for event in &events {
            info!(
                event = %event.name(),
                item = event.item.map(|item| item.to_string()),
                at = %event.at.to_rfc3339(),
                "event"
            );
        }
        self.pipeline
            .new
            .extend(events.iter().map(|event| engine::Event {
                json: event.json.clone(),
                item: event.item.map(Item::number),
                schedule: None,
                at: event.at,
                facts: event.facts.clone(),
            }));
        self.events.extend(events);
        Ok(())
    }

    /// Reads each item of `events` that is not among `items_read`, those of
    /// the read of what changed: the pull request that the store links to a
    /// workflow run. Returns how many the store answered for.
    async fn read_linked(
        &mut self,
        events: &[events::Event],
        items_read: &BTreeSet<Number>,
    ) -> Items {
        let unread: BTreeSet<Number> = events
            .iter()
            .filter_map(|event| event.item.map(Item::number))
            .filter(|n| !items_read.contains(n))
            .collect();
        let mut answered = 0;
        for n in unread {
            let item = self.store.item(n).await;
            if item.is_ok() {
                answered += 1;
            }
            match item {
                Ok(Some(item)) => self.pipeline.saw(&item),
                Ok(None) => {}
                Err(error) => {
                    warn!(item = %n, error = format!("{error:#}"), "reading an event's item");
                }
            }
        }
        Items(answered)
    }

    /// The holds in force over the runs.
    fn holds(&self) -> Vec<Hold> {
        let mut holds = Vec::new();
        if self.memory.drain.is_some() {
            holds.push(Hold::Drain);
        }
        for (harness, held) in &self.memory.usage_limits {
            holds.push(Hold::UsageLimit {
                harness: *harness,
                resets_at: held.resets_at,
            });
        }
        if let Some(until) = self.daily_cost_until {
            holds.push(Hold::DailyCost { until });
        }
        if self.memory.awaits_environment {
            holds.push(Hold::Environment);
        }
        if self.pipeline.files.is_none() {
            holds.push(Hold::Files);
        }
        holds
    }

    /// Hands the events that are new or wait to the engine, and starts the
    /// runs that it says and goes on with those that it says. While
    /// Linewright never had files that it could use, every event waits.
    /// The waits of the runs that `reads` covers end where the store shows
    /// what they wait for, or fail past their deadlines.
    async fn dispatch(&mut self, reads: WaitReads) -> Result<()> {
        let now = self.clock.now();
        self.daily_cost_until = self.daily_cost_until(now).await?;
        let holds = self.holds();
        self.pipeline.dispatch(&holds, now, &reads).await
    }

    /// When the daily cost limit ends, where it is in force at `now`.
    async fn daily_cost_until(&self, now: Timestamp) -> Result<Option<Timestamp>> {
        let Some(limit) = self.max_daily_cost else {
            return Ok(None);
        };
        Ok(self
            .pipeline
            .runs
            .day_cost_of(limit, now)
            .await?
            .held_until())
    }

    /// Reads again what the board shows of the items of Linewright's work,
    /// of the parent issues and of the pull requests that close them, as
    /// [`BoardItems::to_read`] and [`board::read_with`] choose, each wave of
    /// them at once, and keeps what it read. An item that does not read is
    /// logged and kept as last read, to be read again at the next poll.
    /// Returns how many items the store answered for. Fails where what it
    /// read cannot be kept.
    async fn read_board_items(&mut self) -> Result<Items> {
        let recorded = self.pipeline.runs.read().await?;
        let work = board::work_items(&recorded, &self.waiting());
        let mut board_items = self.board_items.clone();
        let mut wave = board_items.to_read(&work);
        let mut read: BTreeSet<Number> = BTreeSet::new();
        let mut answered = 0;
        while !wave.is_empty() {
            read.extend(wave.iter().copied());
            let reads = join_all(wave.iter().map(|n| self.store.any_item(*n))).await;
            answered += reads.iter().filter(|item| item.is_ok()).count();
            let mut read_with: BTreeSet<Number> = BTreeSet::new();
            for (n, item) in wave.into_iter().zip(reads) {
                match item {
                    Ok(None) => board_items.read(n, None),
                    Ok(Some(item)) => {
                        let item = ItemSeen::of(&item);
                        read_with.extend(board::read_with(&item));
                        board_items.read(n, Some(item));
                    }
                    Err(error) => {
                        warn!(item = %n, error = format!("{error:#}"), "reading an item for the board");
                        board_items.failed(n);
                    }
                }
            }
            wave = read_with.difference(&read).copied().collect();
        }
        self.keep_board_items(board_items).await?;
        Ok(Items(answered))
    }

    /// Keeps `board_items` as what the board last read, in the database and
    /// then in memory.
    async fn keep_board_items(&mut self, board_items: BoardItems) -> Result<()> {
        self.board_record
            .keep(&self.board_items, &board_items)
            .await?;
        self.board_items = board_items;
        Ok(())
    }

    /// The events that wait, and why.
    fn waiting(&self) -> Vec<Waiting> {
        self.pipeline
            .waiting
            .iter()
            .map(|waits| Waiting {
                item: waits.event.item,
                at: waits.since,
                why: waits.why.clone(),
                next: waits.next,
            })
            .collect()
    }

    /// The resumed runs that the last dispatch held back, and what holds
    /// each back.
    fn held_back(&self) -> BTreeMap<RunId, board::HeldBackRun> {
        self.pipeline
            .resumes
            .iter()
            .filter_map(|(run, resumed)| {
                let (held_back, next) = resumed.held_back?;
                let held = match held_back {
                    HeldBack::Hold(hold) => Held::Paused(hold),
                    HeldBack::Queued => Held::Queued,
                };
                Some((*run, board::HeldBackRun { held, next }))
            })
            .collect()
    }

    /// The events seen since `serve` started, in the order in which they
    /// happened.
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Takes in what `deliveries`, each with when it arrived, show, and
    /// starts the runs that their events start. Reads Linewright's files
    /// again only where they gave an event. The waits it reads are those of
    /// the pull requests and commits that the deliveries name, and after a
    /// push to the default branch every one. Beside them, it reads only the
    /// checks on the open pull requests' heads that CI deliveries are for:
    /// the next poll catches up on the rest. Once a poll has succeeded, and
    /// otherwise polls.
    pub async fn refresh(&mut self, deliveries: Vec<(Delivered, Timestamp)>) -> Result<()> {
        let Some(kept) = self.kept.clone() else {
            return self.cycle().await;
        };
        self.environment.take_ended().await;
        let clock = self.clock.clone();
        let clock = clock.as_ref();
        let reads = WaitReads::of(&deliveries, &self.settings.default_branch);
        let seen = self.events.len();
        timed(
            clock,
            Step::ReadingDelivered,
            self.read_delivered(deliveries),
        )
        .await?;
        if self.events.len() > seen {
            timed(clock, Step::ReadingFiles, self.read_files(kept.taken_at)).await?;
        }
        timed(clock, Step::Dispatching, self.dispatch(reads)).await?;
        Ok(())
    }

    /// `error` as it may be shown: its chain, with the secrets redacted.
    fn redacted(&self, error: &anyhow::Error) -> String {
        self.secrets.redaction().apply(&format!("{error:#}"))
    }

    /// A refresh never races a poll: one still running when the poll falls
    /// due finishes first. A poll that is due goes before the deliveries and
    /// builds waiting; a stop, a drain and a rebuild asked for go before it.
    /// A poll reads what the deliveries waiting for it name, but for CI
    /// deliveries, whose changes and pull request heads are taken in after
    /// it, once a poll has succeeded. Only polls count among the polls failed: a refresh
    /// that fails leaves the next poll to catch up on what it reads. When the
    /// daily cost limit ends, the runs it held start then.
    pub async fn serve(
        &mut self,
        poll_interval: Duration,
        pending: &Pending,
        publish: &Publish,
    ) -> ServeEnd {
        let ends = self.ends.clone();
        let clock = self.clock.clone();
        let stopping = ends.stopping();
        let draining = ends.draining();
        let mut failed = None;
        let mut rebuilds_asked = publish.environment.asked.lock().await;
        let mut failed_runs_asked = publish.failed_runs.asked.lock().await;
        let mut cadence = Cadence::new(clock.clone(), poll_interval);
        while !stopping.is_cancelled() {
            let changes: Vec<(Delivered, Timestamp)> = pending
                .take()
                .into_iter()
                .filter(|(delivered, _)| matches!(delivered, Delivered::Ci(_)))
                .collect();
            let started = clock.now();
            let next_poll = cadence.start(started);
            self.environment.take_ended().await;
            let poll = match self.poll(started).await {
                Ok(()) => Poll::Succeeded,
                Err(e) => {
                    let error = self.redacted(&e);
                    error!(error, "poll failed");
                    Poll::Failed {
                        at: self.clock.now(),
                        error,
                    }
                }
            };
            failed = FailedPolls::after(failed, poll);
            if !changes.is_empty()
                && self.kept.is_some()
                && let Err(e) = self.refresh(changes).await
            {
                error!(error = format!("{e:#}"), "acting on deliveries failed");
            }
            self.tick_benchmark_runs().await;
            publish.polling.send_replace(Some(Polling {
                next: next_poll,
                failed: failed.clone(),
            }));
            publish.served.send_replace(self.served(next_poll));
            publish.environment.tally(self.environment.tally());
            publish.benchmark_runs.shown(self.benchmark_runs.shown());
            loop {
                if self
                    .memory
                    .drained(self.benchmark_runs.in_flight() + self.pipeline.working())
                {
                    info!("drained: no run works, and no trial or scorer is in flight");
                    take_no_more(&mut failed_runs_asked);
                    self.environment.exit().await;
                    return ServeEnd::Drained;
                }
                let daily_cost_ends = self.daily_cost_until;
                tokio::select! {
                    biased;
                    () = stopping.cancelled() => break,
                    () = draining.cancelled(), if self.memory.drain.is_none() => {
                        self.note_drain();
                    }
                    () = ends.deadline_passed(clock.as_ref()) => {}
                    Some(reply) = rebuilds_asked.recv() => {
                        let _ = reply.send(self.environment.rebuild());
                    }
                    Some(asked) = failed_runs_asked.recv() => {
                        let answer = match asked.act {
                            FailedRunAct::Resume => self.resume(asked.run).await,
                            FailedRunAct::Discard => self.discard(asked.run).await,
                        };
                        let _ = asked.reply.send(answer);
                    }
                    () = cadence.due() => break,
                    () = at_or_never(clock.as_ref(), daily_cost_ends) => {
                        self.daily_cost_until = None;
                        if let Err(e) = self.dispatch(WaitReads::none()).await {
                            error!(
                                error = self.redacted(&e),
                                "starting the runs that the daily cost limit held failed; the \
                                 next poll catches up"
                            );
                        }
                    }
                    Some(ended) = self.benchmark_runs.join_next(), if self.benchmark_runs.in_flight() > 0 => {
                        self.benchmark_runs.finished(ended).await;
                    }
                    Some(drove) = self.pipeline.running.join_next(), if self.pipeline.working() > 0 => {
                        self.run_ended(drove).await;
                    }
                    () = publish.benchmark_runs.changed() => {}
                    Ok(()) = self.usage_limit.changed() => {
                        self.take_usage_limit();
                    }
                    end = self.environment.next_build_end(), if self.environment.is_building() => {
                        self.environment.ended(end);
                        self.memory.awaits_environment = !self.environment.ready();
                    }
                    deliveries = pending.next() => {
                        if let Err(e) = self.refresh(deliveries).await {
                            error!(
                                error = format!("{e:#}"),
                                "acting on deliveries failed"
                            );
                        }
                    }
                }
                self.tick_benchmark_runs().await;
                publish.served.send_replace(self.served(next_poll));
                publish.environment.tally(self.environment.tally());
                publish.benchmark_runs.shown(self.benchmark_runs.shown());
            }
        }
        take_no_more(&mut failed_runs_asked);
        self.environment.exit().await;
        ServeEnd::Stop
    }

    /// Starts what the plan says of the benchmark runs, but for the steps
    /// that a drain or a usage limit holds.
    async fn tick_benchmark_runs(&mut self) {
        let in_force = InForce::of(&self.memory);
        self.benchmark_runs
            .tick(|next| Gate::at(&in_force, false, next))
            .await;
    }

    /// Takes a drain asked for into memory, once.
    fn note_drain(&mut self) {
        if !self.ends.draining().is_cancelled() || self.memory.drain.is_some() {
            return;
        }
        self.memory.drain = Some(Drain {
            since: self.clock.now(),
        });
        self.environment.drain();
        info!("drain begins: no trial or scorer starts; waiting for those in flight");
    }

    fn served(&self, next_poll: Timestamp) -> Option<Served> {
        let kept = self.kept.as_ref()?;
        Some(
            Served::new(
                View {
                    polls: Polls {
                        last: kept.taken_at,
                        next: next_poll,
                    },
                    memory: self.memory.clone(),
                    unusable: self
                        .pipeline
                        .problems
                        .iter()
                        .map(repo_files::unusable)
                        .collect(),
                    work: Work {
                        items: self
                            .board_items
                            .seen()
                            .map(|(n, seen)| (n, seen.clone()))
                            .collect(),
                        waiting: self.waiting(),
                        holds: self.holds(),
                        held_back: self.held_back(),
                        linewright: self.linewright.clone(),
                        default_branch: self.settings.default_branch.clone(),
                        require_label: self.pipeline.require_label.clone(),
                        done_window: self.done_window,
                    },
                },
                self.store.clone(),
                self.secrets.redaction().clone(),
                self.work
                    .for_session(&kept.repo.settings, &Environments::default())
                    .chosen(),
            )
            .with_files(self.pipeline.files.clone()),
        )
    }

    /// The `setup` table as `repo` gives it.
    fn setup_read(&self, repo: &RepoLayer) -> SetupRead {
        let unusable = repo
            .unusable
            .iter()
            .any(|file| file.path == repo_files::CONFIG);
        if unusable {
            SetupRead::Unusable
        } else {
            SetupRead::Given(self.work.setup(&repo.settings))
        }
    }

    /// Gives the environment the `setup` table `repo` holds.
    async fn poll_environment(&mut self, repo: &RepoLayer) {
        let read = self.setup_read(repo);
        self.environment.poll(read, self.clock.now()).await;
    }

    /// Linewright's files on the default branch as they are now.
    async fn read_repo_files(&self) -> Result<(Arc<RepoLayer>, FilesRead)> {
        let (repo, read) =
            RepoLayer::read_with_files(self.store.as_ref(), &self.settings.default_branch)
                .await
                .context("reading Linewright's files in the repository")?;
        Ok((Arc::new(repo), read))
    }

    /// Checks `read`, Linewright's files, as one whole: where they have no
    /// problem, runs start from them from now on; where they have one,
    /// from the last that Linewright could use. Each problem that is new is
    /// logged.
    fn check_files(&mut self, read: &FilesRead) {
        let pipeline = &mut self.pipeline;
        if pipeline
            .files
            .as_ref()
            .is_some_and(|files| files.read() == read)
        {
            pipeline.problems.clear();
            return;
        }
        match pipeline::check(read, Some(&pipeline.shell.operator_env)) {
            Ok(files) => {
                if pipeline.files.is_none() || !pipeline.problems.is_empty() {
                    info!("runs start from the repository's files as they are now");
                }
                pipeline.files = Some(Arc::new(files));
                pipeline.problems.clear();
            }
            Err(problems) => {
                for problem in &problems {
                    if !pipeline.problems.contains(problem) {
                        warn!(
                            problem = %repo_files::unusable(problem).path,
                            error = problem.text,
                            "a file of the repository's cannot be used"
                        );
                    }
                }
                pipeline.problems = problems;
            }
        }
    }

    pub fn is_idle(&self) -> bool {
        self.benchmark_runs.in_flight() == 0 && self.pipeline.working() == 0
    }

    /// Takes in the end of a run's drive, and hands the events that waited
    /// for it to the engine.
    async fn run_ended(&mut self, drove: Result<Drove, tokio::task::JoinError>) {
        self.pipeline.drive_ended(drove, self.clock.now()).await;
        if let Err(error) = self.dispatch(WaitReads::none()).await {
            error!(
                error = self.redacted(&error),
                "starting the runs that waited failed; the next poll catches up"
            );
        }
        if let Err(error) = self.read_board_items().await {
            error!(
                error = self.redacted(&error),
                "reading the board's items failed; the next poll catches up"
            );
        }
    }

    /// Resumes the failed run `id`, which goes on at once where no hold
    /// and no `max-runs` keeps it from going on, and else once none does.
    ///
    /// # Errors
    ///
    /// Where there is no such run, it is not failed, it was discarded, or
    /// another run holds its item; or the record fails.
    pub async fn resume(&mut self, id: RunId) -> Result<(), NotDone> {
        self.pipeline.resume(id, self.clock.now()).await?;
        if let Err(error) = self.dispatch(WaitReads::none()).await {
            error!(
                error = self.redacted(&error),
                "the resumed run did not go on; the next poll catches up"
            );
        }
        Ok(())
    }

    /// Discards the failed run `id`, removing its clone.
    ///
    /// # Errors
    ///
    /// Where there is no such run, it is not failed or it was discarded; or
    /// the record fails.
    pub async fn discard(&mut self, id: RunId) -> Result<(), NotDone> {
        self.pipeline.discard(id).await
    }

    /// Waits for the drive of a run to end, and takes in its end: `false`
    /// where no run's drive is going.
    pub async fn next_run_end(&mut self) -> bool {
        let Some(drove) = self.pipeline.running.join_next().await else {
            return false;
        };
        self.run_ended(drove).await;
        true
    }

    /// Waits until no run works, no trial or scorer is in flight and no
    /// build is in progress.
    pub async fn settle(&mut self) {
        loop {
            if let Some(drove) = self.pipeline.running.join_next().await {
                self.run_ended(drove).await;
            } else if self.benchmark_runs.in_flight() > 0 {
                self.benchmark_runs.next_finished().await;
            } else if self.environment.is_building() {
                self.environment.settle().await;
            } else {
                return;
            }
        }
    }

    /// Ends the session of each working run once the action in progress is
    /// done, and waits for their drives: the runs stay in flight, and go on
    /// at the next start.
    pub async fn stop(&mut self) {
        self.pipeline.exit();
        while let Some(drove) = self.pipeline.running.join_next().await {
            self.pipeline.drive_ended(drove, self.clock.now()).await;
        }
        self.environment.exit().await;
        self.benchmark_runs.cancel_all();
        self.settle().await;
    }

    /// Takes the usage limits' holds as the sessions' waits make them now.
    fn take_usage_limit(&mut self) {
        let held = self.usage_limit.borrow_and_update().clone();
        if held == self.memory.usage_limits {
            return;
        }
        for (harness, limit) in &held {
            if self.memory.usage_limits.get(harness) != Some(limit) {
                info!(
                    %harness,
                    resets_at = limit.resets_at.map(|at| at.to_rfc3339()),
                    "usage limit in force; no session on its harness starts while a session waits for it"
                );
            }
        }
        for harness in self.memory.usage_limits.keys() {
            if !held.contains_key(harness) {
                info!(
                    %harness,
                    "no session waits for the usage limit; sessions on its harness start again"
                );
            }
        }
        self.memory.usage_limits = held;
    }
}

/// Refuses each request about a failed run that `asked` holds, and each
/// one sent from now on, as `serve` exits.
fn take_no_more(asked: &mut tokio::sync::mpsc::UnboundedReceiver<crate::api::FailedRunAsked>) {
    asked.close();
    while let Ok(request) = asked.try_recv() {
        let _ = request.reply.send(Err(NotDone::Exiting));
    }
}

impl Pipelines {
    /// Takes in what the store shows of `item` now.
    fn saw(&mut self, item: &ItemRead) {
        let (observed, start) = match item {
            ItemRead::Issue(issue) => (
                engine::ItemObserved {
                    kind: engine::ObservedKind::Issue,
                    openness: item.openness(),
                    labels: issue.json.labels.clone(),
                    assignees: issue.assignees.clone(),
                    open_blockers: vec![],
                    author: issue.json.author.clone(),
                },
                StartFacts::Issue {
                    title: issue.json.title.clone(),
                },
            ),
            ItemRead::Pull(pull) => (
                engine::ItemObserved {
                    kind: engine::ObservedKind::PullRequest {
                        head: crate::git::CommitId::from(pull.head_commit.as_str()),
                    },
                    openness: item.openness(),
                    labels: pull.labels.clone(),
                    assignees: pull.assignees.clone(),
                    open_blockers: vec![],
                    author: pull.json.author.clone(),
                },
                StartFacts::Pull {
                    head: pull.json.head.clone(),
                },
            ),
        };
        self.items.insert(item.number(), observed);
        self.starts.insert(item.number(), start);
    }

    /// Whether `event` starts a run of an entry of `pipeline`'s `on`, as its
    /// item was last read.
    fn fits_an_entry(&self, pipeline: &Pipeline, event: &engine::Event) -> bool {
        let item = event.item.and_then(|n| Some((n, self.items.get(&n)?)));
        engine::first_entry(pipeline, event, item).is_some()
    }

    /// How many runs work.
    fn working(&self) -> usize {
        self.running.len()
    }

    /// Reads what a run's start reads beyond what changed of each open issue
    /// that an event is about: the open issues that block it.
    async fn read_start_facts(
        &mut self,
        pipeline: &Pipeline,
        events: &[engine::Event],
    ) -> Result<()> {
        let store = self.shell.sessions.store.clone();
        let open: BTreeSet<Number> = events
            .iter()
            .filter(|event| self.fits_an_entry(pipeline, event))
            .filter_map(|event| event.item)
            .filter(|n| {
                self.items
                    .get(n)
                    .is_some_and(|item| item.openness.is_open())
            })
            .collect();
        for n in open {
            if self
                .items
                .get(&n)
                .is_some_and(|item| item.kind.item_kind() == ItemKind::PullRequest)
            {
                continue;
            }
            let blockers = match store
                .issue(n)
                .await
                .with_context(|| format!("reading what blocks {n}"))?
            {
                IssueRead::Held { issue, .. } => issue.open_blockers(),
                IssueRead::LeftOut { .. } | IssueRead::Closed(_) | IssueRead::Gone => vec![],
            };
            if let Some(item) = self.items.get_mut(&n) {
                item.open_blockers = blockers;
            }
        }
        Ok(())
    }

    /// What the run `state`, of `files` and the operator's `operator_env`,
    /// does next after `happened` at `now`.
    fn next_of(
        &self,
        state: &RunState,
        files: &Files,
        operator_env: &OperatorEnv,
        happened: Happened,
        now: Timestamp,
    ) -> Next {
        let stage = engine::next_stage(state, files.pipeline(), happened, now);
        run::next_at(&self.shell, files, operator_env, stage.as_ref())
    }

    /// Hands the events that are new or wait to the engine under `holds` at
    /// `now`, and does what it decides.
    async fn dispatch(&mut self, holds: &[Hold], now: Timestamp, reads: &WaitReads) -> Result<()> {
        let (held, go_on): (Vec<run::Begun>, Vec<run::Begun>) = std::mem::take(&mut self.restarts)
            .into_iter()
            .partition(|restart| {
                let next = self.next_of(
                    &restart.state,
                    &restart.files,
                    &restart.operator_env,
                    Happened::Restarted,
                    now,
                );
                engine::first_hold(holds, next, true).is_some()
            });
        self.restarts = held;
        for restart in go_on {
            self.spawn(restart);
        }
        for recorded in self.runs.in_flight().await? {
            if let Some(run) = self.in_flight.get_mut(&recorded.id) {
                run.pull = run.pull.or(recorded.pull);
            }
        }
        self.end_waits(now, reads).await;
        let files = self.files.clone();
        let waiting: Vec<engine::WaitedEvent> = self
            .waiting
            .iter()
            .cloned()
            .map(engine::WaitedEvent::from)
            .collect();
        if let Some(files) = &files {
            let mut all: Vec<engine::Event> =
                waiting.iter().map(|waited| waited.event.clone()).collect();
            all.extend(self.new.iter().cloned());
            self.read_start_facts(files.pipeline(), &all).await?;
        }
        let limits = self.limits(files.as_deref(), &waiting).await?;
        let new = std::mem::take(&mut self.new);
        let runs = self.runs_in_flight();
        let ready: Vec<Ready> = self
            .waits
            .iter()
            .filter_map(|(run, waiter)| {
                let ended = waiter.ended.as_ref()?;
                let state = self.in_flight.get(run)?;
                Some(Ready {
                    run: *run,
                    at: ended.at,
                    next: self.next_of(
                        state,
                        &waiter.parked.files,
                        &waiter.parked.operator_env,
                        Happened::WaitEnded(ended.outcome.clone()),
                        now,
                    ),
                })
            })
            .chain(self.resumes.iter().map(|(run, resumed)| Ready {
                run: *run,
                at: resumed.at,
                next: self.next_of(
                    &resumed.state,
                    &resumed.begun.files,
                    &resumed.begun.operator_env,
                    Happened::Resumed,
                    now,
                ),
            }))
            .collect();
        let first_steps: BTreeMap<NonZeroU32, Next> =
            files.as_ref().map_or_else(BTreeMap::new, |files| {
                (1..=files.pipeline().on().len())
                    .filter_map(|n| NonZeroU32::new(u32::try_from(n).ok()?))
                    .map(|entry| {
                        let stage = engine::entry_stage(files.pipeline(), entry);
                        let next = run::next_at(
                            &self.shell,
                            files,
                            &self.shell.operator_env,
                            stage.as_ref(),
                        );
                        (entry, next)
                    })
                    .collect()
            });
        let dispatched = engine::dispatch(&Dispatching {
            pipeline: files.as_ref().map(|files| files.pipeline()),
            new: &new,
            waiting: &waiting,
            runs: &runs,
            ready: &ready,
            observed: &self.items,
            holds,
            first_steps: &first_steps,
            require_label: self.require_label.as_deref(),
            max_runs: self.max_runs,
            schedules: &self.schedules,
            limits: &limits,
            now,
        });
        self.schedules.extend(dispatched.schedules);
        self.refuse(&dispatched.refused, now).await;
        self.waiting = dispatched.wait;
        let held_back: BTreeMap<RunId, HeldBack> = dispatched.held_back.into_iter().collect();
        for (id, resumed) in &mut self.resumes {
            let next = ready
                .iter()
                .find(|ready| ready.run == *id)
                .map_or(Next::NoSession, |ready| ready.next);
            resumed.held_back = held_back.get(id).map(|why| (*why, next));
        }
        for id in dispatched.go_on {
            match self.resumes.remove(&id) {
                Some(resumed) => self.resumed_goes_on(resumed, now).await?,
                None => self.go_on(id),
            }
        }
        if let Some(files) = files {
            let mut starts = dispatched.start.into_iter();
            while let Some(start) = starts.next() {
                let (event, entry) = (start.event.clone(), start.entry);
                if let Err(error) = self.start(&files, start, now).await {
                    let queued = |waits: engine::Event, of| engine::Waits {
                        since: waits.at,
                        event: waits,
                        entry: Some(of),
                        why: engine::Why::Queued,
                        next: first_steps.get(&of).copied().unwrap_or(Next::NoSession),
                    };
                    let waits_already = |unstarted: &engine::Waits| {
                        self.waiting.iter().any(|waits| {
                            waits.entry == unstarted.entry
                                && waits.event.item == unstarted.event.item
                        })
                    };
                    let unstarted: Vec<engine::Waits> = [queued(event, entry)]
                        .into_iter()
                        .chain(starts.map(|later| queued(later.event, later.entry)))
                        .filter(|unstarted| !waits_already(unstarted))
                        .collect();
                    self.waiting.extend(unstarted);
                    self.waiting.sort_by_key(|waits| waits.event.at);
                    return Err(error);
                }
            }
        }
        self.keep_schedules().await;
        Ok(())
    }

    /// What the entries' limits of `files` count on the items of the
    /// events of `waiting` and of the new events: nothing where no entry
    /// has a limit.
    async fn limits(
        &self,
        files: Option<&Files>,
        waiting: &[engine::WaitedEvent],
    ) -> Result<engine::Limits> {
        if !files.is_some_and(|files| files.pipeline().has_limits()) {
            return Ok(engine::Limits::new());
        }
        let items: BTreeSet<Number> = waiting
            .iter()
            .map(|waited| &waited.event)
            .chain(&self.new)
            .filter_map(|event| event.item)
            .collect();
        self.runs.limits(&items).await
    }

    /// Records each of `refused` at `now`, and, on the item of each that
    /// has a comment, posts the comment and adds `ready-for-human`. A
    /// refusal that cannot be recorded posts nothing, so that the comment
    /// comes at most once.
    async fn refuse(&self, refused: &[engine::Refusal], now: Timestamp) {
        let store = self.shell.sessions.store.as_ref();
        for refusal in refused {
            let item = refusal.item;
            info!(item = %item, "an entry's limit refuses an event");
            if let Err(error) = self.runs.limit_refused(&refusal.entry, item, now).await {
                warn!(item = %item, error = format!("{error:#}"), "recording a refusal");
                continue;
            }
            let Some(comment) = &refusal.comment else {
                continue;
            };
            run::hand_to_person(store, item, comment).await;
        }
    }

    /// Records each schedule's last time that changed, but for a schedule
    /// whose event waits: a restart then starts the run of that time.
    async fn keep_schedules(&mut self) {
        for (schedule, last) in &self.schedules {
            let waits = self
                .waiting
                .iter()
                .any(|waits| waits.event.schedule == Some(schedule.entry));
            if waits || self.schedules_kept.get(schedule) == Some(last) {
                continue;
            }
            match self.runs.schedule_ran(schedule, *last).await {
                Ok(()) => {
                    self.schedules_kept.insert(schedule.clone(), *last);
                }
                Err(error) => {
                    warn!(
                        error = format!("{error:#}"),
                        "recording a schedule's last time"
                    );
                }
            }
        }
    }

    /// Records the run `start`, from `files`, takes its item and starts its
    /// drive.
    async fn start(&mut self, files: &Arc<Files>, start: Start, now: Timestamp) -> Result<()> {
        let kept: crate::runs::Files = files
            .read()
            .paths()
            .map(|path| {
                let text = String::from_utf8_lossy(files.read().get(path).unwrap_or_default());
                (path.to_string(), text.into_owned())
            })
            .collect();
        let files_id = self.runs.keep_files(&kept).await?;
        let branch = self.branch_for(&start).await?;
        let id = self
            .runs
            .begin(&Begin {
                entry_key: Some(start.entry_key.clone()),
                started_by: StartedBy {
                    event: serde_json::to_value(&start.event.json)
                        .context("writing an event as JSON")?,
                    entry: start.entry,
                },
                item: start.item.map(|number| StartedItem {
                    number,
                    at_start: self
                        .items
                        .get(&number)
                        .map_or(AtStart::Open, |item| AtStart::of(item.openness)),
                }),
                pull: start.pull,
                branch: branch.clone(),
                files: files_id,
                operator_env: self.shell.operator_env.clone(),
                at: now,
            })
            .await?;
        info!(
            run = %id,
            item = start.item.map(|n| n.to_string()),
            event = EventName::of(&start.event.json).name(),
            "a run starts"
        );
        let state = RunState {
            id,
            entry: start.entry,
            item: start.item,
            pull: start.pull,
            root: Root::Pipeline,
            at: At::Acting(After::Entry),
            failed: false,
        };
        run::record_input(
            &self.shell,
            &state,
            branch.as_deref(),
            &start.event.json,
            run::InputAt::Start,
        )
        .await;
        let store = &self.shell.sessions.store;
        if let Some(item) = start.item {
            if let Err(error) = store.assign(item).await {
                warn!(run = %id, error = format!("{error:#}"), "assigning Linewright");
            }
            if let Err(error) = store.remove_label(item, label::READY_FOR_HUMAN).await {
                warn!(run = %id, error = format!("{error:#}"), "removing `ready-for-human`");
            }
        }
        self.in_flight.insert(id, state.clone());
        self.spawn(run::Begun {
            state,
            files: files.clone(),
            operator_env: Arc::new(self.shell.operator_env.clone()),
            event: start.event.json,
            branch,
            whence: run::Whence::Start,
        });
        Ok(())
    }

    /// Ends the wait of each waiting run whose pull request `reads` covers,
    /// as the store shows it at `now`: with the outcome that it shows, or,
    /// past the wait's deadline, failing the run. A wait that ended and
    /// whose run has not gone on yet ends as the store shows it now.
    async fn end_waits(&mut self, now: Timestamp, reads: &WaitReads) {
        let waiting: Vec<(RunState, Arc<Files>)> = self
            .in_flight
            .values()
            .filter(|run| run.waiting() && run.pull.is_some() && reads.covers(run))
            .filter_map(|run| {
                let waiter = self.waits.get(&run.id)?;
                Some((run.clone(), Arc::clone(&waiter.parked.files)))
            })
            .collect();
        for (run, files) in waiting {
            let Some(pull) = run.pull else {
                continue;
            };
            let store = &self.shell.sessions.store;
            let read = match engine::waits_for(&run, files.pipeline()) {
                Ok(WaitFor::Checks) => store.head_checks(pull).await.map(WaitRead::Checks),
                Ok(WaitFor::MergeAllowed) => store.pull(pull).await.map(WaitRead::merge),
                Err(mismatch) => {
                    warn!(run = %run.id, error = %mismatch, "reading what a run waits for");
                    continue;
                }
            };
            let read = match &read {
                Ok(read) => Ok(read),
                Err(error) => {
                    warn!(run = %run.id, pull = %pull, error = format!("{error:#}"), "reading the pull request that a run waits for");
                    let ended = self
                        .waits
                        .get(&run.id)
                        .is_some_and(|waiter| waiter.ended.is_some());
                    match RequestFailed::in_chain(error) {
                        Some(failed) if !ended => Err(failed),
                        _ => continue,
                    }
                }
            };
            match engine::waited(&run, files.pipeline(), read, now) {
                Ok(Waited::Ended(outcome)) => {
                    if let Some(waiter) = self.waits.get_mut(&run.id) {
                        let at = waiter.ended.as_ref().map_or(now, |ended| ended.at);
                        waiter.ended = Some(WaitEnd { outcome, at });
                    }
                }
                Ok(Waited::Waits) => {
                    if let Some(waiter) = self.waits.get_mut(&run.id) {
                        waiter.ended = None;
                    }
                }
                Ok(Waited::Failed(reason)) => {
                    if let Err(error) =
                        run::fail(&self.shell, run.id, run.item, &reason, None).await
                    {
                        warn!(run = %run.id, error = format!("{error:#}"), "failing a run past its wait's deadline");
                        continue;
                    }
                    self.ended(run.id, run.on()).await;
                }
                Err(mismatch) => warn!(error = %mismatch, "ending a wait"),
            }
        }
    }

    /// Has the waiting run `id`, whose wait ended, go on from its wait,
    /// working from then on.
    fn go_on(&mut self, id: RunId) {
        let Some(waiter) = self.waits.get_mut(&id) else {
            return;
        };
        let (Some(ended), Some(state)) = (waiter.ended.take(), self.in_flight.get_mut(&id)) else {
            return;
        };
        let waiting = state.clone();
        if let At::Waiting { position, .. } = &state.at {
            state.at = At::Acting(After::Outcome {
                position: position.clone(),
                outcome: ended.outcome.clone(),
            });
        }
        let parked = waiter.parked.clone();
        self.spawn(run::Begun {
            state: waiting,
            files: parked.files,
            operator_env: parked.operator_env,
            event: parked.event,
            branch: parked.branch,
            whence: run::Whence::WaitEnded {
                outcome: ended.outcome,
                visit: parked.visit,
                taken: parked.taken,
            },
        });
    }

    /// Starts the drive of `begun`, and keeps what stops it.
    fn spawn(&mut self, begun: run::Begun) {
        let (stopping, stops) = Stopping::new();
        self.stopping.insert(begun.state.id, stopping);
        self.running
            .spawn(run::drive(self.shell.clone(), begun, stops));
    }

    /// Has each working run's drive stop, its session ended once the action
    /// in progress is done; the runs stay in flight.
    fn exit(&mut self) {
        for stopping in self.stopping.values() {
            stopping.stop(Stop::Exit);
        }
        self.restarts.clear();
    }

    /// Takes up the runs that the record has in flight, as a start finds
    /// them: a waiting run waits on, and a working run's drive goes on
    /// from where it was at the next dispatch. Then each run that a person
    /// resumed is taken up again, to go on once it may.
    async fn restore(&mut self) -> Result<()> {
        for recorded in self.runs.in_flight().await? {
            let id = recorded.id;
            if let Err(error) = self.restore_one(recorded).await {
                warn!(
                    run = %id,
                    error = format!("{error:#}"),
                    "the run in flight cannot be taken up again; it stays in flight"
                );
            }
        }
        self.restore_resumes().await?;
        Ok(())
    }

    /// Takes up `recorded` in flight again.
    async fn restore_one(&mut self, recorded: InFlight) -> Result<()> {
        let id = recorded.id;
        let taken = self.take_up(recorded).await?;
        let state = taken.begun.state.clone();
        self.in_flight.insert(id, state.clone());
        if state.waiting() {
            let visit = taken.visit.context("a waiting run came to its wait")?;
            self.waits.insert(
                id,
                Waiter {
                    parked: run::Parked {
                        files: taken.begun.files,
                        operator_env: taken.begun.operator_env,
                        event: taken.begun.event,
                        branch: taken.begun.branch,
                        visit,
                        taken: taken.head,
                    },
                    ended: None,
                },
            );
            return Ok(());
        }
        info!(run = %id, at = ?state.at, "a run that a restart left working goes on");
        self.restarts.push(taken.begun);
        Ok(())
    }

    /// What the record keeps of `recorded`, which is in flight, for its
    /// drive to go on from where it was: from its start, from its stage, or
    /// from the actions of its stage's outcome. Its files are checked
    /// against the operator's settings that it keeps, and a problem is an
    /// error, not a failure of the run: the record and the release
    /// disagree.
    async fn take_up(&self, recorded: InFlight) -> Result<Taken> {
        let id = recorded.id;
        let started_by = recorded.started_by.clone();
        let kept = self
            .runs
            .files(recorded.files)
            .await?
            .context("the record lacks the run's files")?;
        let read = FilesRead::new(
            kept.into_iter()
                .map(|(path, text)| (path, text.into_bytes())),
        );
        let files = match pipeline::check(&read, Some(&recorded.operator_env)) {
            Ok(files) => Arc::new(files),
            Err(problems) => anyhow::bail!(
                "the run's kept files do not pass with the operator's settings that it keeps: {}",
                problems
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        };
        let event: EventJson =
            serde_json::from_value(started_by.event).context("reading what started the run")?;
        let stage = match &recorded.at {
            Some((visit, at, since)) => {
                let outcome = recorded
                    .stage_outcome
                    .as_deref()
                    .or_else(|| {
                        recorded
                            .result
                            .as_ref()
                            .and_then(|result| result["outcome"].as_str())
                    })
                    .map(Outcome::new);
                let stood = match (&at.standing, outcome) {
                    (Standing::Working, Some(outcome)) => engine::Stood::Accepted(outcome),
                    (Standing::Waiting(_), Some(outcome)) => engine::Stood::WaitEnded(outcome),
                    (Standing::Working, None) => engine::Stood::Working,
                    (Standing::Waiting(commit), None) => engine::Stood::Waiting(commit.clone()),
                };
                Some((
                    *visit,
                    engine::Kept {
                        position: Position {
                            stage: StageName::new(&at.stage)
                                .with_context(|| format!("`{}` is not a stage's name", at.stage))?,
                            frames: at.frames.clone(),
                        },
                        since: *since,
                        stood,
                    },
                ))
            }
            None => None,
        };
        let at = engine::at_restart(id, stage.as_ref().map(|(_, last)| last), files.pipeline())?;
        let came_as = stage.as_ref().map(|(visit, _)| *visit);
        Ok(Taken {
            begun: run::Begun {
                state: RunState {
                    id,
                    entry: started_by.entry,
                    item: recorded.item.map(|item| item.number),
                    pull: recorded.pull,
                    root: Root::Pipeline,
                    at,
                    failed: false,
                },
                files,
                operator_env: Arc::new(recorded.operator_env),
                event,
                branch: recorded.branch,
                whence: run::Whence::Restart(Restored {
                    stage: stage.map(|(visit, _)| KeptStage {
                        visit,
                        result: recorded.result,
                        ended: recorded.stage_outcome.is_some(),
                        cost: recorded.stage_cost,
                    }),
                    clone: recorded.clone,
                    taken: recorded.taken.clone(),
                }),
            },
            visit: came_as,
            head: recorded.taken,
        })
    }

    /// Takes a person's resume of the failed run `id` at `now`: the record
    /// keeps it resuming, and it goes on once a dispatch lets it, also after
    /// a restart; only then does the record have it in flight again.
    async fn resume(&mut self, id: RunId, now: Timestamp) -> Result<(), NotDone> {
        let recorded = self.failed(id).await?;
        if self.stopping.contains_key(&id) {
            return Err(NotDone::NotFailed(id));
        }
        if self.resumes.contains_key(&id) {
            return Ok(());
        }
        let held = recorded.held();
        let runs = self.runs_in_flight();
        if let Some((other, item)) = engine::holder(&runs, id, &held) {
            return Err(NotDone::Held { other, item });
        }
        let begun = self.resumed_from(id).await.map_err(NotDone::Error)?;
        let since = self
            .runs
            .ask_resume(id, now)
            .await
            .map_err(NotDone::Error)?
            .map_err(|not| NotDone::of(id, not))?;
        info!(run = %id, "a person resumed the failed run; it goes on once it may");
        self.queue_resume(id, begun, since);
        Ok(())
    }

    /// Has the resumed run `id`, which goes on from `begun`, go on once a
    /// dispatch lets it, in its place since `since`.
    fn queue_resume(&mut self, id: RunId, begun: run::Begun, since: Timestamp) {
        self.resumes.insert(
            id,
            Resumed {
                state: begun.state.clone(),
                begun,
                at: since,
                held_back: None,
            },
        );
    }

    /// What the failed run `id` goes on from once it is resumed.
    async fn resumed_from(&mut self, id: RunId) -> Result<run::Begun> {
        let kept = self
            .runs
            .as_it_goes_on(id)
            .await?
            .with_context(|| format!("the record has no run {id}"))?;
        let mut begun = self.take_up(kept).await?.begun;
        begun.state.failed = true;
        if let run::Whence::Restart(restored) = begun.whence {
            begun.whence = run::Whence::Resume(restored);
        }
        Ok(begun)
    }

    /// Takes up each failed run that the record has resuming, as it was
    /// before a restart: it goes on once a dispatch lets it, in its place
    /// since a person resumed it. One that cannot be taken up is kept
    /// failed, no longer resuming, so that it holds nothing.
    async fn restore_resumes(&mut self) -> Result<()> {
        for (id, since) in self.runs.resuming().await? {
            match self.resumed_from(id).await {
                Ok(begun) => {
                    info!(run = %id, "the resumed run goes on once it may");
                    self.queue_resume(id, begun, since);
                }
                Err(error) => {
                    warn!(
                        run = %id,
                        error = format!("{error:#}"),
                        "the resumed run cannot be taken up again; it stays failed until a person resumes it again"
                    );
                    self.runs.keep_failed(id).await?;
                }
            }
        }
        Ok(())
    }

    /// Has the resumed run `resumed` go on at `now`: the record has it in
    /// flight again, Linewright takes its item and `ready-for-human` comes
    /// off it. It holds what it is on until its drive ends, at a wait too.
    async fn resumed_goes_on(&mut self, resumed: Resumed, now: Timestamp) -> Result<()> {
        let id = resumed.state.id;
        let cancelled = match self.runs.resume(id, now).await? {
            Ok(cancelled) => cancelled,
            Err(not) => {
                warn!(run = %id, reason = %not, "the resumed run does not go on");
                return Ok(());
            }
        };
        let store = &self.shell.sessions.store;
        if let Some(item) = resumed.state.item {
            if let Err(error) = store.assign(item).await {
                warn!(run = %id, error = format!("{error:#}"), "assigning Linewright");
            }
            if let Err(error) = store.remove_label(item, label::READY_FOR_HUMAN).await {
                warn!(run = %id, error = format!("{error:#}"), "removing `ready-for-human`");
            }
        }
        let mut state = resumed.state;
        state.failed = false;
        if let At::Waiting { position, .. } = &state.at {
            state.at = At::Working(position.clone());
        }
        let pull = state.pull;
        self.in_flight.insert(id, state);
        self.forget_superseded(cancelled, pull).await;
        info!(run = %id, "the resumed run goes on");
        self.spawn(resumed.begun);
        Ok(())
    }

    /// Discards the failed run `id`: the record keeps it failed, never to
    /// be resumed, and its clone is removed.
    async fn discard(&mut self, id: RunId) -> Result<(), NotDone> {
        self.failed(id).await?;
        let clone = self.runs.clone_of(id).await.map_err(NotDone::Error)?;
        self.runs
            .discard(id)
            .await
            .map_err(NotDone::Error)?
            .map_err(|not| NotDone::of(id, not))?;
        self.resumes.remove(&id);
        info!(run = %id, "the failed run is discarded");
        if let Some(name) = clone {
            self.runs
                .keep_clone(id, None)
                .await
                .map_err(NotDone::Error)?;
            match Workspace::reopen(&self.shell.sessions, &name).await {
                Ok(reopened) => drop(reopened),
                Err(error) => {
                    warn!(run = %id, clone = name, error = format!("{error:#}"), "removing the clone of a discarded run");
                }
            }
        }
        Ok(())
    }

    /// The run `id`, which is failed and not discarded.
    async fn failed(&self, id: RunId) -> Result<crate::runs::Recorded, NotDone> {
        let recorded = self
            .runs
            .get(id)
            .await
            .map_err(NotDone::Error)?
            .ok_or(NotDone::NoSuchRun(id))?;
        match recorded.state {
            crate::runs::State::Failed {
                then: AfterFailing::Discarded,
                ..
            } => Err(NotDone::Discarded(id)),
            crate::runs::State::Failed { .. } => Ok(recorded),
            crate::runs::State::Working { .. }
            | crate::runs::State::Waiting
            | crate::runs::State::Done { .. }
            | crate::runs::State::Cancelled { .. } => Err(NotDone::NotFailed(id)),
        }
    }

    /// Discards each failed run not yet discarded whose item `items`, read
    /// now, show closed since the run started, but for a run whose own
    /// writes closed it.
    async fn discard_closed(&mut self, items: &[ItemRead]) -> Result<()> {
        for item in items.iter().filter(|item| !item.is_open()) {
            let (runs, _) = self
                .runs
                .list(&Query {
                    item: Some(item.number()),
                    ..Query::default()
                })
                .await?;
            let failed = runs.into_iter().filter(|run| {
                run.item_number() == Some(item.number())
                    && run.state.failed_not_discarded()
                    && run.closing(item.number(), item.openness()) == Closing::SinceStart
            });
            for run in failed {
                if self.closed_by(run.id, item.number()).await? {
                    continue;
                }
                match self.discard(run.id).await {
                    Ok(()) => {
                        info!(run = %run.id, item = %item.number(), "the failed run's item is closed");
                    }
                    Err(error) => {
                        warn!(run = %run.id, error = %error, "discarding the failed run of a closed item");
                    }
                }
            }
        }
        Ok(())
    }

    /// Cancels each run that a person stopped, as `items`, read now, show
    /// what the runs in flight are on: a working run once the actions in
    /// progress are done, any other at once.
    async fn cancel_stopped(
        &mut self,
        items: &[ItemRead],
        linewright: &Login,
        now: Timestamp,
    ) -> Result<()> {
        if self.in_flight.is_empty() {
            return Ok(());
        }
        let mut records = BTreeMap::new();
        for recorded in self.runs.in_flight().await? {
            if let Some(run) = self.in_flight.get_mut(&recorded.id) {
                run.pull = run.pull.or(recorded.pull);
            }
            records.insert(recorded.id, recorded);
        }
        let runs: Vec<RunState> = self.in_flight.values().cloned().collect();
        let mut read = BTreeMap::new();
        for item in items {
            let number = item.number();
            let assigned = item.assignees().contains(linewright);
            for run in runs.iter().filter(|run| run.on().any(|on| on == number)) {
                let was_assigned = self.assigned.contains(&(run.id, number));
                if assigned {
                    self.assigned.insert((run.id, number));
                }
                let closing = records.get(&run.id).map_or(Closing::Open, |recorded| {
                    recorded.closing(number, item.openness())
                });
                let closed_by_the_run =
                    closing == Closing::SinceStart && self.closed_by(run.id, number).await?;
                read.insert(
                    (run.id, number),
                    HeldRead {
                        closing,
                        closed_by_the_run,
                        assigned,
                        was_assigned,
                    },
                );
            }
        }
        for id in engine::stopped(&runs, &read) {
            if let Some(stopping) = self.stopping.get(&id) {
                info!(
                    run = %id,
                    "a person stopped the run: it is cancelled once the actions in progress are done"
                );
                stopping.stop(Stop::Cancel);
                continue;
            }
            self.restarts.retain(|restart| restart.state.id != id);
            if self.cancel_undriven(id, now).await? {
                info!(run = %id, "a person stopped the run: it is cancelled");
            }
        }
        Ok(())
    }

    /// Whether the writes that run `run` began closed or merged `number`.
    async fn closed_by(&self, run: RunId, number: Number) -> Result<bool> {
        let begun: Vec<Write> = self
            .runs
            .writes(run)
            .await?
            .into_iter()
            .filter_map(|journalled| serde_json::from_value(journalled.intent).ok())
            .collect();
        Ok(operations::closed_by(&begun, number))
    }

    /// Cancels the run `id` in flight, which no drive drives, letting go of
    /// what it was on and removing its clone: `false` where it is not in
    /// flight.
    async fn cancel_undriven(&mut self, id: RunId, now: Timestamp) -> Result<bool> {
        let Some(run) = self.in_flight.get(&id).cloned() else {
            return Ok(false);
        };
        let clone = self
            .runs
            .in_flight()
            .await?
            .into_iter()
            .find(|recorded| recorded.id == id)
            .and_then(|recorded| recorded.clone);
        self.runs.cancel(id, now).await?;
        self.ended(id, run.on()).await;
        if let Some(name) = clone {
            match Workspace::reopen(&self.shell.sessions, &name).await {
                Ok(reopened) => drop(reopened),
                Err(error) => {
                    warn!(run = %id, clone = name, error = format!("{error:#}"), "removing the clone of a cancelled run");
                }
            }
        }
        Ok(true)
    }

    /// The branch that the run `start` works on: its pull request's, or for
    /// an issue the one an earlier run on it made, or else a new one named
    /// for it; `None` for the default branch.
    async fn branch_for(&self, start: &Start) -> Result<Option<String>> {
        if let Some(pull) = start.pull {
            let open = self
                .items
                .get(&pull)
                .is_some_and(|item| item.openness.is_open());
            return Ok(match self.starts.get(&pull) {
                Some(StartFacts::Pull { head }) if open => Some(head.clone()),
                Some(StartFacts::Pull { .. } | StartFacts::Issue { .. }) | None => None,
            });
        }
        let Some(issue) = start.item else {
            return Ok(None);
        };
        let (earlier, _) = self
            .runs
            .list(&Query {
                item: Some(issue),
                ..Query::default()
            })
            .await?;
        if let Some(branch) = earlier.into_iter().find_map(|run| run.branch) {
            return Ok(Some(branch));
        }
        let title = match self.starts.get(&issue) {
            Some(StartFacts::Issue { title }) => title.as_str(),
            _ => "",
        };
        Ok(Some(run::branch_name(issue, title)))
    }

    /// Forgets the run `id`, which is no longer in flight.
    fn forget(&mut self, id: RunId) {
        self.in_flight.remove(&id);
        self.waits.remove(&id);
        self.assigned.retain(|(held_by, _)| *held_by != id);
    }

    /// Forgets the run `id`, which ended, and unassigns Linewright from
    /// each item of `on`, what it was on, that no other run in flight is
    /// on.
    async fn ended(&mut self, id: RunId, on: impl IntoIterator<Item = Number>) {
        self.forget(id);
        let let_go = engine::let_go(&self.runs_in_flight(), id, on);
        run::let_go(self.shell.sessions.store.as_ref(), id, let_go).await;
    }

    /// Forgets the runs `cancelled`, which the record has cancelled as a
    /// later wait on the pull request `pull` came, and unassigns
    /// Linewright from each item that they were on and no other run in
    /// flight is on.
    async fn forget_superseded(&mut self, cancelled: Vec<RunId>, pull: Option<Number>) {
        for id in cancelled {
            let on: Vec<Number> = self
                .in_flight
                .get(&id)
                .map(|run| run.on().collect())
                .unwrap_or_default();
            self.restarts.retain(|restart| restart.state.id != id);
            self.ended(id, on).await;
            match pull {
                Some(pull) => info!(run = %id, "a later wait on {pull} cancelled the run"),
                None => info!(run = %id, "a later wait on its pull request cancelled the run"),
            }
        }
    }

    /// The runs in flight, the queued resumes among them.
    fn runs_in_flight(&self) -> Vec<RunState> {
        self.in_flight
            .values()
            .chain(self.resumes.values().map(|resumed| &resumed.state))
            .cloned()
            .collect()
    }

    /// Takes in the end of a run's drive at `now`. A run whose drive
    /// stopped on an error stays in flight, holding what it held, and a run
    /// that a person stopped as its drive ended is cancelled.
    async fn drive_ended(&mut self, drove: Result<Drove, tokio::task::JoinError>, now: Timestamp) {
        let drove = match drove {
            Ok(drove) => drove,
            Err(error) => {
                error!(error = %error, "a run's drive ended unexpectedly");
                return;
            }
        };
        let id = drove.state.id;
        let stop = self
            .stopping
            .remove(&id)
            .and_then(|stopping| stopping.stopped());
        if !drove.state.waiting() {
            self.waits.remove(&id);
        }
        match drove.driven {
            Ok(Driven::Waiting { parked, cancelled }) => {
                self.waits.insert(
                    id,
                    Waiter {
                        parked: *parked,
                        ended: None,
                    },
                );
                let pull = drove.state.pull;
                self.in_flight.insert(id, drove.state);
                self.forget_superseded(cancelled, pull).await;
                if stop == Some(Stop::Cancel)
                    && let Err(error) = self.cancel_undriven(id, now).await
                {
                    warn!(run = %id, error = format!("{error:#}"), "cancelling a stopped run");
                }
            }
            Ok(Driven::Stopped) | Err(_) => {
                self.in_flight.insert(id, drove.state);
                if stop == Some(Stop::Cancel)
                    && let Err(error) = self.cancel_undriven(id, now).await
                {
                    warn!(run = %id, error = format!("{error:#}"), "cancelling a stopped run");
                }
            }
            Ok(Driven::Done | Driven::Failed | Driven::Cancelled) => {
                self.ended(id, drove.state.on()).await;
            }
        }
    }
}

/// Returns once `clock` reaches `at`, and never where `at` is `None`.
async fn at_or_never(clock: &dyn Clock, at: Option<Timestamp>) {
    match at {
        Some(at) => clock.sleep_until(at).await,
        None => std::future::pending().await,
    }
}
