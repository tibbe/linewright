use std::num::NonZeroU64;
use std::path::Path;
use std::sync::Arc;

use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::cli::REPO;
use super::clock::FakeClock;
use super::harness::{ScriptedHarness, every_harness, programs};
use crate::api::{Publish, Served};
use crate::checks::{Check, CheckRun, CommitChecks, JobId, NonBlank, Reporter, WorkflowId};
use crate::clock::Clock as _;
use crate::database::{Database, UpgradeSettings};
use crate::domain::{CheckState, Issue, Login, MergeMethod, MergeMethods, Number, label};
use crate::factory::{Factory, FactoryConfig, ServeEnd, SessionToken};
use crate::git::CommitId;
use crate::redaction::Redaction;
use crate::secrets::Secrets;
use crate::status::{FailedPolls, Polling, View};
use crate::store::Store;
use crate::store::local::{CheckRecord, LocalStore, Seed};
use crate::variable_names::VariableNames;
use crate::webhook::{Delivered, Pending};
use crate::work_settings::{Environments, Maintenance, Model, Partial, WorkSettings};

pub const LINEWRIGHT: &str = "factory";

/// The model the operator's file of a `World` sets.
pub const MODEL: &str = "claude/claude-opus-5-5";

/// The commit a `World`'s Linewright says it is built from.
pub const COMMIT: &str = "test";

/// The model `text` gives, as `HARNESS/MODEL`.
pub fn model(text: &str) -> Model {
    Model::new(text).unwrap()
}

/// The label a factory requires when set to require one.
pub const REQUIRED: &str = "linewright";

/// The secrets of an environment holding `variables`, each named in
/// `secrets`.
pub fn secrets_of(variables: &[(&str, &str)]) -> Secrets {
    let names = VariableNames::new(
        "secrets",
        variables.iter().map(|(name, _)| name.to_string()),
    )
    .unwrap();
    Secrets::of(
        &names,
        variables
            .iter()
            .map(|(name, value)| (name.into(), value.into())),
        &programs(),
    )
    .unwrap()
}

/// The secrets of an environment holding `variables`, with no `secrets`
/// setting.
pub fn secrets_unnamed(variables: &[(&str, &str)]) -> Secrets {
    Secrets::of(
        &VariableNames::default(),
        variables
            .iter()
            .map(|(name, value)| (name.into(), value.into())),
        &programs(),
    )
    .unwrap()
}

/// The redaction of an environment holding `variables`.
pub fn redaction_of(variables: &[(&str, &str)]) -> Redaction {
    secrets_of(variables).redaction().clone()
}

pub struct World {
    pub store: Arc<LocalStore>,
    pub harness: Arc<ScriptedHarness>,
    pub clock: Arc<FakeClock>,
    pub factory: Box<Factory>,
    /// What its factory winds up before it exits.
    pub winding_up: crate::winding_up::WindingUp,
    pub dir: tempfile::TempDir,
    /// The work directory its factory was started with: `work` under `dir`
    /// unless the start set another.
    pub work_dir: std::path::PathBuf,
}

pub struct Repository {
    pub linear_history: bool,
    /// Its rules require branches up to date before a merge.
    pub requires_up_to_date: bool,
    pub allowed_merge_methods: MergeMethods,
    /// GitHub tokens that cannot read the repository.
    pub unreadable_by: Vec<&'static str>,
    /// The labels the repository has before Linewright starts.
    pub labels: Vec<label::Label>,
    /// The pipeline file on its default branch, if it has one.
    pub pipeline: Option<&'static str>,
}

impl Repository {
    /// One whose rules require branches up to date before a merge.
    pub fn requiring_up_to_date() -> Repository {
        Repository {
            requires_up_to_date: true,
            ..Repository::default()
        }
    }

    pub fn allowing(methods: impl IntoIterator<Item = MergeMethod>) -> Repository {
        Repository {
            allowed_merge_methods: methods.into_iter().collect(),
            ..Repository::default()
        }
    }
}

impl Default for Repository {
    fn default() -> Repository {
        Repository {
            linear_history: false,
            requires_up_to_date: false,
            allowed_merge_methods: MergeMethods::all(),
            unreadable_by: vec![],
            labels: vec![],
            pipeline: Some(IDLE_PIPELINE),
        }
    }
}

/// A pipeline file that Linewright can use, which starts no run.
pub const IDLE_PIPELINE: &str = "workers: {}\non: []\nstages: {}\n";

/// An empty local store at `root` of `REPO`, with `repository`'s settings.
pub async fn local_store(
    root: &Path,
    repository: &Repository,
    clock: Arc<FakeClock>,
) -> LocalStore {
    LocalStore::create(
        root,
        Seed {
            repo: REPO.parse().unwrap(),
            default_branch: "main".into(),
            linewright: Login::new(LINEWRIGHT),
            issue_types: None,
            linear_history: repository.linear_history,
            requires_up_to_date: repository.requires_up_to_date,
            allowed_merge_methods: repository.allowed_merge_methods.clone(),
        },
        clock,
    )
    .await
    .unwrap()
}

/// The config a world's factory starts with, over the database of
/// `work_dir`, which it makes.
pub async fn config(work_dir: &Path) -> FactoryConfig {
    let database = Database::upgrade(work_dir, &UpgradeSettings::for_tests())
        .await
        .unwrap_or_else(|e| panic!("opening the database: {e:#}"));
    config_over(work_dir, database)
}

fn config_over(work_dir: &Path, database: Database) -> FactoryConfig {
    FactoryConfig {
        max_runs: 4,
        max_daily_cost: None,
        done_window: chrono::TimeDelta::days(7),
        require_label: None,
        operator_env: crate::session_env::OperatorEnv::default(),
        linewright_env: crate::run::LinewrightEnv::default(),
        max_trials: 1,
        result_retries: 1,
        bash: bash(),
        work: WorkSettings {
            file: Partial {
                model: Some(model(MODEL)),
                session_timeout: Some(std::time::Duration::from_mins(30)),
                ..Partial::default()
            },
            ..WorkSettings::default()
        }
        .for_sessions()
        .expect("the operator's file sets a model"),
        scorer: std::sync::Arc::default(),
        environments: Environments::default(),
        trial_environments: Environments::default(),
        trial_linewright_env: crate::run::LinewrightEnv::default(),
        work_dir: work_dir.to_path_buf(),
        database,
        upgrade: UpgradeSettings::for_tests(),
        session_token: SessionToken::Separate("session-token".into()),
        secrets: Secrets::default(),
        ends: crate::ending::Ends::new(),
        winding_up: crate::winding_up::WindingUp::new(Arc::new(FakeClock::new())),
        commit: COMMIT,
    }
}

/// `amount` dollars.
///
/// # Panics
///
/// Where `amount` is negative or not finite.
pub fn dollars(amount: f64) -> crate::cost::Money {
    crate::cost::Usd::new(amount)
        .expect("an amount of dollars")
        .into()
}

/// A `max-daily-cost` of `amount` dollars.
///
/// # Panics
///
/// Where `amount` is not above zero.
pub fn daily_limit(amount: f64) -> crate::daily_cost::Limit {
    crate::daily_cost::Limit::new(dollars(amount)).expect("a limit above zero")
}

/// The `bash` on the path.
pub fn bash() -> std::path::PathBuf {
    std::env::var_os("PATH")
        .iter()
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join("bash"))
        .find(|candidate| candidate.is_file())
        .expect("`bash` is on the path")
}

impl World {
    pub async fn new() -> World {
        World::with(|_| {}).await
    }

    pub async fn with(adjust: impl FnOnce(&mut FactoryConfig)) -> World {
        World::with_repository(Repository::default(), adjust).await
    }

    pub async fn with_repository(
        repository: Repository,
        adjust: impl FnOnce(&mut FactoryConfig),
    ) -> World {
        World::start(repository, adjust).await.unwrap()
    }

    pub async fn start(
        repository: Repository,
        adjust: impl FnOnce(&mut FactoryConfig),
    ) -> anyhow::Result<World> {
        World::start_on(repository, |_, scripted| every_harness(scripted), adjust).await
    }

    /// A world whose factory runs its sessions on the harnesses that
    /// `harnesses` makes, given the world's clock and its scripted harness.
    ///
    /// # Panics
    ///
    /// When the world cannot start.
    pub async fn on_harnesses(
        harnesses: impl FnOnce(Arc<FakeClock>, &Arc<ScriptedHarness>) -> crate::harness::Harnesses,
        adjust: impl FnOnce(&mut FactoryConfig),
    ) -> World {
        World::start_on(Repository::default(), harnesses, adjust)
            .await
            .unwrap()
    }

    async fn start_on(
        repository: Repository,
        harnesses: impl FnOnce(Arc<FakeClock>, &Arc<ScriptedHarness>) -> crate::harness::Harnesses,
        adjust: impl FnOnce(&mut FactoryConfig),
    ) -> anyhow::Result<World> {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::new());
        let store =
            Arc::new(local_store(&dir.path().join("store"), &repository, clock.clone()).await);
        let mut files = vec![
            ("README.md", "# Widgets\n"),
            ("docs/spec.md", "# Spec\n\nWidgets exist.\n"),
            ("src/widgets.txt", "widget\n"),
        ];
        files.extend(
            repository
                .pipeline
                .map(|pipeline| (".linewright/pipeline.yaml", pipeline)),
        );
        store
            .commit("maintainer", "main", &files, "Start")
            .await
            .unwrap();
        for token in repository.unreadable_by {
            store.refuse_reads_by(token);
        }
        for label in &repository.labels {
            Store::create_label(&*store, label).await.unwrap();
        }
        let harness = Arc::new(ScriptedHarness::default());
        let mut config = config(&dir.path().join("work")).await;
        config.winding_up = crate::winding_up::WindingUp::new(clock.clone());
        adjust(&mut config);
        let winding_up = config.winding_up.clone();
        config.database =
            Database::upgrade(&config.work_dir, &UpgradeSettings::for_tests()).await?;
        let work_dir = config.work_dir.clone();
        let factory = Factory::start(
            store.clone(),
            harnesses(clock.clone(), &harness),
            clock.clone(),
            config,
        )
        .await?;
        Ok(World {
            store,
            harness,
            clock,
            factory: Box::new(factory),
            winding_up,
            dir,
            work_dir,
        })
    }

    pub async fn restart(&mut self, adjust: impl FnOnce(&mut FactoryConfig)) {
        let mut config = config(&self.dir.path().join("work")).await;
        config.winding_up = crate::winding_up::WindingUp::new(self.clock.clone());
        adjust(&mut config);
        self.winding_up = config.winding_up.clone();
        config.database = Database::upgrade(&config.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap();
        self.work_dir.clone_from(&config.work_dir);
        *self.factory = Factory::start(
            self.store.clone(),
            every_harness(&self.harness),
            self.clock.clone(),
            config,
        )
        .await
        .unwrap();
    }

    /// Stops `serve` as SIGQUIT does, its working runs' sessions ended, and
    /// starts it again on the same work directory.
    pub async fn stop_and_restart(&mut self) {
        self.factory.stop().await;
        self.restart(|_| {}).await;
    }

    /// Stops `serve`, has `change` change its work directory while no
    /// Linewright process has it open, as an operator's upgrade does, and
    /// starts `serve` again on it.
    pub async fn restart_changed(mut self, change: impl AsyncFnOnce(&Path)) -> World {
        self.factory.stop().await;
        let World {
            store,
            harness,
            clock,
            factory: stopped,
            dir,
            work_dir,
            ..
        } = self;
        drop(stopped);
        change(&work_dir).await;
        let mut config = config(&work_dir).await;
        config.winding_up = crate::winding_up::WindingUp::new(clock.clone());
        let winding_up = config.winding_up.clone();
        let factory = Factory::start(
            store.clone(),
            every_harness(&harness),
            clock.clone(),
            config,
        )
        .await
        .unwrap();
        World {
            store,
            harness,
            clock,
            factory: Box::new(factory),
            winding_up,
            dir,
            work_dir,
        }
    }

    /// One poll, and every build it started run to its end.
    pub async fn poll(&mut self) {
        self.factory.cycle().await.unwrap();
        self.factory.settle().await;
    }

    /// One refresh with `delivered`, arriving now, and every run and build it
    /// started run to its end. Panics if the refresh fails.
    pub async fn deliver(&mut self, delivered: Delivered) {
        let now = self.clock.now();
        self.factory.refresh(vec![(delivered, now)]).await.unwrap();
        self.factory.settle().await;
    }

    /// A person's pull request that closes `issue`.
    pub async fn persons_pull_closing(&self, issue: Number) -> Number {
        self.store
            .open_pull_as(
                "alice",
                &format!("alice-closes-{}", issue.0),
                "Do the thing",
                &format!("Closes {issue}"),
                &[("src/thing.txt", "thing\n")],
            )
            .await
            .unwrap()
    }

    pub fn issue(&self, number: Number) -> Issue {
        self.store.issue(number).unwrap()
    }
}

pub fn labels(issue: &Issue) -> Vec<&str> {
    let mut labels: Vec<&str> = issue.labels.iter().map(String::as_str).collect();
    labels.sort_unstable();
    labels
}

pub fn last_comment(issue: &Issue) -> &str {
    &issue.comments.last().expect("the issue has a comment").body
}

/// A commit status `name` in `state`, with `log`.
pub fn check(name: &str, state: CheckState, log: &str) -> CheckRecord {
    CheckRecord {
        check: status_check(name, state),
        log: log.into(),
    }
}

/// A check `name` in `state` that the GitHub Actions job `job` reported,
/// in a workflow run of the first workflow that `pull_request` triggered.
pub fn job_check(name: &str, job: u64, state: CheckState) -> Check {
    Check {
        reporter: Reporter::Job {
            job: JobId(NonZeroU64::new(job).expect("a job's ID is above 0")),
            workflow: WorkflowId(NonZeroU64::MIN),
            event: NonBlank::new("pull_request").expect("an event's name is not blank"),
        },
        ..status_check(name, state)
    }
}

/// A commit status `name` in `state`, as the store gives it.
pub fn status_check(name: &str, state: CheckState) -> Check {
    Check {
        name: NonBlank::new(name).expect("a check's name is not blank"),
        reporter: Reporter::Status,
        state,
        description: None,
        url: None,
    }
}

/// The commit statuses on `commit`, each a name in a state.
pub fn statuses_on(commit: &str, checks: &[(&str, CheckState)]) -> CommitChecks {
    checks_on(
        commit,
        checks
            .iter()
            .map(|(name, state)| status_check(name, *state)),
    )
}

/// The checks on `commit`, each run once, in the order given: of two runs
/// with one source and name, the later is the latest.
pub fn checks_on(commit: &str, checks: impl IntoIterator<Item = Check>) -> CommitChecks {
    let runs = (1..).zip(checks).map(|(id, check)| CheckRun { id, check });
    CommitChecks::from_runs(CommitId::from(commit), runs)
}

/// A check run `name` in `state` that GitHub names no app for: a source
/// apart from every commit status.
pub fn no_app_check(name: &str, state: CheckState) -> Check {
    Check {
        reporter: Reporter::NoApp,
        ..status_check(name, state)
    }
}

/// A session held open until released, from [`gate`].
pub struct Gate {
    release: std::sync::mpsc::Sender<()>,
    begun: tokio::sync::mpsc::UnboundedReceiver<()>,
}

impl Gate {
    /// Returns once the session has begun.
    pub async fn begun(&mut self) {
        self.begun.recv().await.unwrap();
    }

    /// Lets the session go on.
    pub fn release(&self) {
        self.release.send(()).unwrap();
    }
}

/// The session's end of a [`Gate`], from [`gate`].
pub struct Gatepost {
    begin: tokio::sync::mpsc::UnboundedSender<()>,
    released: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Gatepost {
    /// Says the session has begun, and waits until its [`Gate`] releases it.
    pub fn wait(&self) {
        let _ = self.begin.send(());
        self.released.lock().unwrap().recv().unwrap();
    }
}

/// A [`Gate`] and the [`Gatepost`] a session's script waits at for it.
pub fn gate() -> (Gate, Gatepost) {
    let (release, released) = std::sync::mpsc::channel();
    let (begin, begun) = tokio::sync::mpsc::unbounded_channel();
    let post = Gatepost {
        begin,
        released: std::sync::Mutex::new(released),
    };
    (Gate { release, begun }, post)
}

/// Sets `maintenance` as the maintenance command of every session.
pub fn maintaining_with(config: &mut FactoryConfig, maintenance: &str) {
    edit_work(config, |work| {
        work.pipeline_flags_and_env.maintenance = Some(Maintenance::from(maintenance.to_string()));
    });
}

/// Makes `edit` to the operator's layers that `config`'s settings for
/// sessions are resolved from, and resolves them again.
pub fn edit_work(config: &mut FactoryConfig, edit: impl FnOnce(&mut WorkSettings)) {
    let mut work = config.work.layers().clone();
    edit(&mut work);
    config.work = work
        .for_sessions()
        .expect("the operator's layers set a model");
}

/// A store under `dir` whose default branch, `main`, holds only `files`.
pub async fn store_holding(dir: &Path, files: &[(&str, &str)]) -> LocalStore {
    let store = LocalStore::create(
        dir,
        Seed {
            repo: REPO.parse().unwrap(),
            default_branch: "main".into(),
            linewright: Login::new(LINEWRIGHT),
            issue_types: None,
            linear_history: false,
            requires_up_to_date: false,
            allowed_merge_methods: MergeMethods::all(),
        },
        Arc::new(FakeClock::new()),
    )
    .await
    .unwrap();
    store
        .commit("maintainer", "main", files, "Start")
        .await
        .unwrap();
    store
}

pub struct Serving {
    stopping: CancellationToken,
    draining: CancellationToken,
    handle: JoinHandle<ServeEnd>,
    pub served: tokio::sync::watch::Receiver<Option<Served>>,
    pub polling: tokio::sync::watch::Receiver<Option<Polling>>,
    pub environment: crate::api::EnvironmentLink,
    pub benchmark_runs: crate::api::BenchmarkRunsLink,
    pub failed_runs: crate::api::FailedRunsLink,
}

impl Serving {
    pub fn start(
        mut factory: Box<Factory>,
        poll_interval: std::time::Duration,
        pending: Pending,
    ) -> Serving {
        let stopping = factory.stopping();
        let draining = factory.draining();
        let (publish, links) = Publish::new();
        let handle = tokio::spawn(async move {
            let end = factory.serve(poll_interval, &pending, &publish).await;
            factory.stop().await;
            end
        });
        Serving {
            stopping,
            draining,
            handle,
            served: links.served,
            polling: links.polling,
            environment: links.environment,
            benchmark_runs: links.benchmark_runs,
            failed_runs: links.failed_runs,
        }
    }

    pub fn drain(&self) {
        self.draining.cancel();
    }

    pub fn has_ended(&self) -> bool {
        self.handle.is_finished()
    }

    pub async fn stop(self) -> ServeEnd {
        self.stopping.cancel();
        self.finished().await
    }

    /// Waits for serving to end, however long that takes.
    pub async fn finished(self) -> ServeEnd {
        self.handle.await.unwrap()
    }

    /// The polls failed since the last that succeeded, as last published.
    pub fn failed_polls(&self) -> Option<FailedPolls> {
        self.polling
            .borrow()
            .as_ref()
            .and_then(|polling| polling.failed.clone())
    }

    pub async fn kill(self) {
        self.handle.abort();
        let _ = self.handle.await;
    }
}

/// The view `serve` holds once its first poll took its snapshot.
pub async fn view_served(world: World) -> View {
    let mut serving = Serving::start(
        world.factory,
        std::time::Duration::from_hours(1),
        Pending::default(),
    );
    let served = serving.served.wait_for(Option::is_some).await.unwrap();
    let view = served.as_ref().unwrap().view();
    drop(served);
    serving.stop().await;
    view
}

/// Moves `world`'s clock to just before the agent's events in the recorded
/// transcript (`fixtures/transcript`), so that the sessions that replay it
/// start, with their clones, as the recorded one did.
pub fn before_the_recorded_transcript(world: &World) {
    world.clock.advance(
        super::clock::at("2026-10-13T10:08:58Z") - super::clock::at("2026-10-01T12:00:00Z"),
    );
}
