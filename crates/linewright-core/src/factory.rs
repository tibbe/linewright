//! `serve`'s work: it polls, reading what changed in the store as events,
//! builds the environment and runs the benchmark runs. It starts no run of
//! the pipeline, and writes nothing to the repository.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use tracing::{error, info, warn};

use crate::api::{Publish, Served};
use crate::benchmark_runs::plan::Gate;
use crate::benchmark_runs::runner::BenchmarkRunsRunner;
use crate::benchmarks::BenchmarkRuns;
use crate::cadence::Cadence;
use crate::clock::Clock;
use crate::clones::Clones;
use crate::database::Database;
use crate::domain::{Login, MergeMethod, Timestamp};
use crate::ending::Ends;
use crate::environment::{self, Environment, SetupRead};
use crate::harness::Harness;
use crate::holds::{Drain, InForce, Memory};
use crate::repo_files::{self, RepoLayer};
use crate::secrets::Secrets;
use crate::status::{FailedPolls, Poll, Polling, Polls, View};
use crate::store::changes::{Changes, Watched};
use crate::store::events::{self, ATTEMPTS_KEPT, Answered, Event, Observed, Observing, Read};
use crate::store::observed::ObservedRecord;
use crate::store::{RepoSettings, SESSION_TOKEN_VARIABLE, Store};
use crate::usage_limit::{UsageLimitHeld, UsageLimitWaits};
use crate::webhook::{Pending, Subject};
use crate::winding_up::WindingUp;
use crate::work_settings::{Environments, SessionWork};

#[derive(Clone, Debug)]
pub struct FactoryConfig {
    /// The ceiling on trials and scorers of benchmark runs in flight.
    pub max_trials: usize,
    pub result_retries: u32,
    /// The `bash` that runs the maintenance command.
    pub bash: PathBuf,
    /// The operator's settings for sessions.
    pub work: SessionWork,
    /// What sessions are given of Linewright's environment.
    pub environments: Environments,
    /// What the sessions of benchmark runs' trials and scorers are given of
    /// it, their `gh` reaching GitHub through a gate.
    pub trial_environments: Environments,
    /// `None` follows the repository's settings.
    pub merge_method: Option<MergeMethod>,
    pub work_dir: PathBuf,
    /// The database of `work_dir`.
    pub database: Database,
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
    /// A drain began and no trial or scorer is in flight any more.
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
    /// The events seen since `serve` started, in the order in which they
    /// happened.
    events: Vec<Event>,
    work: SessionWork,
    /// The trials and scorers of benchmark runs in flight.
    benchmark_runs: BenchmarkRunsRunner,
    /// The usage limit's hold, as the sessions' waits make it.
    usage_limit: tokio::sync::watch::Receiver<Option<UsageLimitHeld>>,
    memory: Memory,
    ends: Ends,
    winding_up: WindingUp,
    environment: Environment,
    kept: Option<Kept>,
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
        harness: Arc<dyn Harness>,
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
            .context("reading the repository's settings")?
            .configured(config.merge_method)?;
        info!(
            account = %identity.login,
            default_branch = %settings.default_branch,
            merge_method = %settings.merge_method,
            "started"
        );
        let usage_limit = UsageLimitWaits::default();
        let benchmark_runs = BenchmarkRunsRunner::new(
            BenchmarkRuns::new(config.database.clone()),
            clock.clone(),
            harness.clone(),
            FactoryConfig {
                environments: config.trial_environments.clone(),
                ..config.clone()
            },
            config.max_trials,
            usage_limit.clone(),
        );
        let environment = Environment::open(
            environment::dir(config.database.work_dir()),
            environment::Builder {
                store: store.clone(),
                harness,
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
        Clones::new(&config.work_dir, config.winding_up.clone()).sweep();
        let observed_record = ObservedRecord::new(config.database.clone());
        let observed = observed_record.load().await?;
        Ok(Factory {
            store,
            clock,
            secrets: config.secrets,
            settings,
            linewright: identity.login,
            observed,
            observed_record,
            events: vec![],
            work: config.work,
            benchmark_runs,
            usage_limit: usage_limit.held(),
            memory: Memory::default(),
            ends: config.ends,
            winding_up: config.winding_up,
            environment,
            kept: None,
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
    /// repository, gives the environment their `setup` table, and reads what
    /// changed in the store since the last read.
    async fn poll(&mut self, now: Timestamp) -> Result<()> {
        self.read_files(now).await?;
        self.read_changes().await
    }

    /// Reads Linewright's files in the repository, as read at `now`, and
    /// gives the environment their `setup` table.
    async fn read_files(&mut self, now: Timestamp) -> Result<()> {
        let repo = self.read_repo_files().await?;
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
            pulls: BTreeSet::new(),
            attempts: self.observed.attempts.keys().copied().collect(),
        }
    }

    /// Reads what changed in the store since the last read.
    async fn read_changes(&mut self) -> Result<()> {
        let read = self
            .store
            .changes(self.observed.cursor(), &self.watched())
            .await
            .context("reading what changed in the store")?;
        self.observe(read, Read::SinceCursor).await
    }

    /// Reads what `subjects`, those of webhook deliveries, name: each item
    /// named, and the workflow runs. A commit or a push names Linewright's
    /// pull requests, which a read of what changed reads, as it does before
    /// Linewright first saw the store.
    async fn read_delivered(&mut self, subjects: BTreeSet<Subject>) -> Result<()> {
        let names_pulls = subjects
            .iter()
            .any(|subject| matches!(subject, Subject::Commit(_) | Subject::Push(_)));
        let Some(cursor) = self.observed.cursor().filter(|_| !names_pulls) else {
            return self.read_changes().await;
        };
        let mut read = Changes::default();
        for subject in subjects {
            match subject {
                Subject::Item(item) => read.items.extend(
                    self.store
                        .item(item.number())
                        .await
                        .with_context(|| format!("reading {item}"))?,
                ),
                Subject::WorkflowRuns => {
                    read.attempts = self
                        .store
                        .completed_attempts(cursor.0 - ATTEMPTS_KEPT, &self.watched().attempts)
                        .await
                        .context("reading the workflow runs")?;
                }
                Subject::Commit(_) | Subject::Push(_) => {}
            }
        }
        self.observe(read, Read::Named).await
    }

    /// Derives the events that `read` shows, keeps what Linewright saw with
    /// it, and keeps the events.
    async fn observe(&mut self, read: Changes, scope: Read) -> Result<()> {
        let (observed, events) = events::observe(
            &self.observed,
            read,
            Observing {
                linewright: &self.linewright,
                default_branch: &self.settings.default_branch,
                answered: &Answered::default(),
                now: self.clock.now(),
                read: scope,
            },
        );
        self.observed_record.keep(&self.observed, &observed).await?;
        self.observed = observed;
        for event in &events {
            info!(
                event = %event.name(),
                item = event.item.map(|item| item.to_string()),
                at = %event.at.to_rfc3339(),
                "event"
            );
        }
        self.events.extend(events);
        Ok(())
    }

    /// The events seen since `serve` started, in the order in which they
    /// happened.
    pub fn events(&self) -> &[Event] {
        &self.events
    }

    /// Reads Linewright's files again, and what `subjects`, those of webhook
    /// deliveries, name: each item named, and the workflow runs; and for a
    /// commit or a push, what changed, which holds Linewright's pull requests.
    /// Once a poll has succeeded, and otherwise polls.
    pub async fn refresh(&mut self, subjects: BTreeSet<Subject>) -> Result<()> {
        let Some(kept) = self.kept.clone() else {
            return self.cycle().await;
        };
        self.environment.take_ended().await;
        self.read_files(kept.taken_at).await?;
        self.read_delivered(subjects).await
    }

    /// `error` as it may be shown: its chain, with the secrets redacted.
    fn redacted(&self, error: &anyhow::Error) -> String {
        self.secrets.redaction().apply(&format!("{error:#}"))
    }

    /// A refresh never races a poll: one still running when the poll falls
    /// due finishes first. A poll that is due goes before the deliveries and
    /// builds waiting; a stop, a drain and a rebuild asked for go before it.
    /// Only polls count among the polls failed: a refresh that fails leaves
    /// the next poll to catch up.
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
        let mut cadence = Cadence::new(poll_interval);
        while !stopping.is_cancelled() {
            pending.take();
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
            self.tick_benchmark_runs().await;
            publish.polling.send_replace(Some(Polling {
                next: next_poll,
                failed: failed.clone(),
            }));
            publish.served.send_replace(self.served(next_poll));
            publish.environment.tally(self.environment.tally());
            publish.benchmark_runs.shown(self.benchmark_runs.shown());
            loop {
                if self.memory.drained(self.benchmark_runs.in_flight()) {
                    info!("drained: no trial or scorer is in flight");
                    self.environment.exit().await;
                    return ServeEnd::Drained;
                }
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
                    () = cadence.due() => break,
                    Some(ended) = self.benchmark_runs.join_next(), if self.benchmark_runs.in_flight() > 0 => {
                        self.benchmark_runs.finished(ended).await;
                    }
                    () = publish.benchmark_runs.changed() => {}
                    Ok(()) = self.usage_limit.changed() => {
                        self.take_usage_limit();
                    }
                    end = self.environment.next_build_end(), if self.environment.is_building() => {
                        self.environment.ended(end);
                        self.memory.awaits_environment = !self.environment.ready();
                    }
                    subjects = pending.next() => {
                        if let Err(e) = self.refresh(subjects).await {
                            error!(
                                error = format!("{e:#}"),
                                "acting on deliveries failed; the next poll catches up"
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
        self.environment.exit().await;
        ServeEnd::Stop
    }

    /// Starts what the plan says of the benchmark runs, none while a drain or
    /// the usage limit holds them.
    async fn tick_benchmark_runs(&mut self) {
        let in_force = InForce::of(&self.memory);
        self.benchmark_runs.tick(Gate::at(&in_force, false)).await;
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
        Some(Served::new(
            View {
                polls: Polls {
                    last: kept.taken_at,
                    next: next_poll,
                },
                memory: self.memory.clone(),
                unusable: kept.repo.unusable.clone(),
            },
            self.store.clone(),
            self.secrets.redaction().clone(),
            self.work
                .for_session(&kept.repo.settings, &Environments::default())
                .chosen(),
        ))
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

    /// Linewright's files on the default branch as they are now, each that
    /// cannot be used logged.
    async fn read_repo_files(&self) -> Result<Arc<RepoLayer>> {
        let repo = RepoLayer::read(self.store.as_ref(), &self.settings.default_branch)
            .await
            .context("reading Linewright's files in the repository")?;
        for file in &repo.unusable {
            warn!(
                path = file.path,
                error = file.error,
                "a file of the repository's cannot be used"
            );
        }
        Ok(Arc::new(repo))
    }

    pub fn is_idle(&self) -> bool {
        self.benchmark_runs.in_flight() == 0
    }

    /// Waits until no trial or scorer is in flight and no build is in
    /// progress.
    pub async fn settle(&mut self) {
        loop {
            if !self.is_idle() {
                self.benchmark_runs.next_finished().await;
            } else if self.environment.is_building() {
                self.environment.settle().await;
            } else {
                return;
            }
        }
    }

    pub async fn stop(mut self) {
        self.environment.exit().await;
        self.benchmark_runs.cancel_all();
        self.settle().await;
    }

    /// Takes the usage limit's hold as the sessions' waits make it now.
    fn take_usage_limit(&mut self) {
        let held = *self.usage_limit.borrow_and_update();
        if held == self.memory.usage_limit {
            return;
        }
        self.memory.usage_limit = held;
        match held {
            Some(UsageLimitHeld { resets_at }) => info!(
                resets_at = resets_at.map(|at| at.to_rfc3339()),
                "usage limit in force; no session starts while a session waits for it"
            ),
            None => info!("no session waits for the usage limit; sessions start again"),
        }
    }
}
