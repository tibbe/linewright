use std::fs::{DirBuilder, File, Permissions, TryLockError};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use axum::body::Bytes;
use axum::extract::{Path as Resource, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::Event;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};
use futures_util::StreamExt as _;
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use sha2::Digest;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;
use tracing::{error, info};

use crate::benchmark_runs::runner::BenchmarkRunsShown;
use crate::environment::shown::{self as environment_shown, Followed, FollowingBuild};
use crate::environment::{self, BuildId, BuildTally, RebuildTaken, Tallied};
use crate::factory::NotDone;
use crate::listening::Listening;
use crate::logs::{self, FollowQuery, Following, LogsError, NoSuchRun, Which};
use crate::runs::{self, ListError, RepoWorkDir, RunId, Runs};
use crate::webhook::Tally;
use linewright_core::clock::Clock;
use linewright_core::domain::Number;
use linewright_core::drain::{Asked, Exiting, Taken, Was};
use linewright_core::ending::{self, Ends, StopBy};
use linewright_core::explain;
use linewright_core::pipeline::Files;
use linewright_core::redaction::Redaction;
use linewright_core::status::{
    self, Polling, Serving, Status, StatusSources, TrialsInFlight, View,
};
use linewright_core::store::Store;
use linewright_core::transcript::{self, FollowedLine, Upto};
use linewright_core::winding_up::Remaining;
use linewright_core::work_settings::Partial;
use linewright_db::benchmarks::{BenchmarkRunId, BenchmarkRuns, Shown};

mod acting;

pub use acting::{
    AbsolutePath, BenchmarkAsked, CancelledAnswer, CaptureAsked, Captured, ConfigurationAsked,
    Edited, FailedRunAnswer, LaunchAsked, LaunchedAnswer, Removed, RenameAsked, Renamed,
    RenamedConfiguration, TaskChangeAsked, no_such_benchmark, no_such_benchmark_run,
};

pub fn socket_dir(runtime_dir: Option<PathBuf>, temp_dir: &Path, uid: u32) -> PathBuf {
    match runtime_dir.filter(|dir| !dir.as_os_str().is_empty()) {
        Some(dir) => dir.join("linewright"),
        None => temp_dir.join(format!("linewright-{uid}")),
    }
}

/// The socket for `repo` in `dir`: the same for any case of `repo`, as
/// GitHub's repository names are case-insensitive, and short whatever
/// `repo`'s length.
pub fn socket_path(dir: &Path, repo: &str) -> PathBuf {
    let digest = sha2::Sha256::digest(repo.to_lowercase().as_bytes());
    dir.join(format!("{}.sock", &hex::encode(digest)[..16]))
}

#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    #[error("a `serve` already runs for {repo} on this host; stop it first (its socket is {path})")]
    AlreadyServing { repo: String, path: String },
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub struct Claimed {
    listener: UnixListener,
    path: PathBuf,
    /// Locked while held.
    lock: File,
}

/// How long a lock held only by [`is_claimed`] looking at it is waited out.
const WAITS_OUT_LOOKING_FOR: std::time::Duration = std::time::Duration::from_secs(1);
/// How soon the lock is tried again while only looking holds it.
const TRIES_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_millis(1);

/// Claims `repo` on this host for this process, until it ends however it
/// ends: a claim left by a `serve` that has ended never blocks the next.
pub fn claim(dir: &Path, repo: &str) -> Result<Claimed, ClaimError> {
    claim_looking_again(dir, repo, waiting_out_a_look())
}

/// Every [`TRIES_AGAIN_AFTER`], whether to try the lock again, until
/// [`WAITS_OUT_LOOKING_FOR`] has passed.
#[expect(
    clippy::disallowed_methods,
    reason = "a look at the lock by another process, which nothing announces the end of"
)]
fn waiting_out_a_look() -> impl FnMut() -> bool {
    let looked_until = std::time::Instant::now() + WAITS_OUT_LOOKING_FOR;
    move || {
        if std::time::Instant::now() >= looked_until {
            return false;
        }
        std::thread::sleep(TRIES_AGAIN_AFTER);
        true
    }
}

/// As [`claim`], trying the lock again while only a look at it by
/// [`is_claimed`] holds it, for as long as `again`, asked before each try,
/// says to.
///
/// # Errors
///
/// As [`claim`]'s, and that the lock stays locked once `again` says not to
/// try it again.
pub fn claim_looking_again(
    dir: &Path,
    repo: &str,
    mut again: impl FnMut() -> bool,
) -> Result<Claimed, ClaimError> {
    private_dir(dir)?;
    let path = socket_path(dir, repo);
    let lock_path = lock_path(dir, repo);
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .with_context(|| format!("opening {}", lock_path.display()))?;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) => {
                if is_claimed(dir, repo)? {
                    return Err(ClaimError::AlreadyServing {
                        repo: repo.to_string(),
                        path: path.display().to_string(),
                    });
                }
                if !again() {
                    Err(anyhow::anyhow!(
                        "{} stays locked, though not by a `serve`",
                        lock_path.display()
                    ))?;
                }
            }
            Err(TryLockError::Error(e)) => {
                Err(e).with_context(|| format!("locking {}", lock_path.display()))?;
            }
        }
    }
    remove_if_present(&path)?;
    let listener =
        UnixListener::bind(&path).with_context(|| format!("listening on {}", path.display()))?;
    std::fs::set_permissions(&path, Permissions::from_mode(0o600))
        .with_context(|| format!("restricting {} to its owner", path.display()))?;
    Ok(Claimed {
        listener,
        path,
        lock,
    })
}

/// Whether a `serve` holds the claim on `repo` on this host. Looking keeps
/// no `serve` from claiming it.
pub fn is_claimed(dir: &Path, repo: &str) -> Result<bool> {
    let lock_path = lock_path(dir, repo);
    let lock = match File::open(&lock_path) {
        Ok(lock) => lock,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e).with_context(|| format!("opening {}", lock_path.display())),
    };
    match lock.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => {
            Err(e).with_context(|| format!("looking at the lock on {}", lock_path.display()))
        }
    }
}

fn lock_path(dir: &Path, repo: &str) -> PathBuf {
    socket_path(dir, repo).with_extension("lock")
}

fn remove_if_present(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

fn private_dir(dir: &Path) -> Result<()> {
    match DirBuilder::new().recursive(false).mode(0o700).create(dir) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("creating {}", dir.display())),
    }
    let metadata =
        std::fs::symlink_metadata(dir).with_context(|| format!("reading {}", dir.display()))?;
    if !metadata.is_dir() || metadata.uid() != rustix::process::getuid().as_raw() {
        bail!("{} is not a directory of this user's", dir.display());
    }
    if metadata.mode() & 0o077 != 0 {
        bail!(
            "{} is open to other users: make it readable by its owner only",
            dir.display()
        );
    }
    Ok(())
}

#[derive(Clone)]
pub struct Served {
    view: View,
    store: Arc<dyn Store>,
    redaction: Redaction,
    session_settings: Partial,
    files: Option<Arc<Files>>,
}

impl Served {
    /// `view`, with the store it was read from, the redaction of
    /// Linewright's secrets, and the session settings of the whole pipeline
    /// with the repository's files as last read.
    pub fn new(
        view: View,
        store: Arc<dyn Store>,
        redaction: Redaction,
        session_settings: Partial,
    ) -> Served {
        Served {
            view,
            store,
            redaction,
            session_settings,
            files: None,
        }
    }

    /// It, with `files` as the last files of the repository's that
    /// Linewright could use.
    #[must_use]
    pub fn with_files(self, files: Option<Arc<Files>>) -> Served {
        Served { files, ..self }
    }

    /// The repository's default branch.
    pub fn default_branch(&self) -> &str {
        &self.view.work.default_branch
    }

    /// The last files of the repository's that Linewright could use, `None`
    /// while it never could.
    pub fn files(&self) -> Option<&Arc<Files>> {
        self.files.as_ref()
    }

    /// The model, effort and session timeout of the whole pipeline with the
    /// repository's files as last read.
    pub fn session_settings(&self) -> &Partial {
        &self.session_settings
    }

    pub fn store(&self) -> &dyn Store {
        &*self.store
    }

    pub fn redaction(&self) -> &Redaction {
        &self.redaction
    }

    pub fn view(&self) -> View {
        self.view.clone()
    }
}

/// What `serve` publishes for the local API to answer from.
pub struct Publish {
    pub served: watch::Sender<Option<Served>>,
    pub polling: watch::Sender<Option<Polling>>,
    pub environment: EnvironmentPublish,
    pub benchmark_runs: BenchmarkRunsPublish,
    pub failed_runs: FailedRunsPublish,
}

/// The local API's links to what `serve` publishes.
pub struct Links {
    pub served: watch::Receiver<Option<Served>>,
    pub polling: watch::Receiver<Option<Polling>>,
    pub environment: EnvironmentLink,
    pub benchmark_runs: BenchmarkRunsLink,
    pub failed_runs: FailedRunsLink,
}

impl Publish {
    /// The senders, and the local API's links to them.
    pub fn new() -> (Publish, Links) {
        let (served, served_from) = watch::channel(None);
        let (polling, polling_from) = watch::channel(None);
        let (environment, environment_link) = EnvironmentPublish::new();
        let (benchmark_runs, benchmark_runs_link) = BenchmarkRunsPublish::new();
        let (failed_runs, failed_runs_link) = FailedRunsPublish::new();
        (
            Publish {
                served,
                polling,
                environment,
                benchmark_runs,
                failed_runs,
            },
            Links {
                served: served_from,
                polling: polling_from,
                environment: environment_link,
                benchmark_runs: benchmark_runs_link,
                failed_runs: failed_runs_link,
            },
        )
    }
}

/// `serve`'s end of [`BenchmarkRunsLink`].
pub struct BenchmarkRunsPublish {
    shown: watch::Sender<BenchmarkRunsShown>,
    changed: Arc<Notify>,
}

impl BenchmarkRunsPublish {
    fn new() -> (BenchmarkRunsPublish, BenchmarkRunsLink) {
        let (shown, shown_from) = watch::channel(BenchmarkRunsShown::default());
        let changed = Arc::new(Notify::new());
        (
            BenchmarkRunsPublish {
                shown,
                changed: changed.clone(),
            },
            BenchmarkRunsLink {
                shown: shown_from,
                changed,
            },
        )
    }

    /// Publishes `shown`, if it changed.
    pub fn shown(&self, shown: BenchmarkRunsShown) {
        self.shown.send_if_modified(|published| {
            let changed = *published != shown;
            if changed {
                *published = shown;
            }
            changed
        });
    }

    /// Waits until a benchmark run is said to have changed since this was
    /// last waited for.
    pub async fn changed(&self) {
        self.changed.notified().await;
    }
}

/// How the local API tells `serve` that a benchmark run changed, and learns
/// how `serve` shows the benchmark runs.
#[derive(Clone)]
pub struct BenchmarkRunsLink {
    shown: watch::Receiver<BenchmarkRunsShown>,
    changed: Arc<Notify>,
}

impl BenchmarkRunsLink {
    /// How `serve` shows the benchmark runs, as it last published.
    pub fn shown(&self) -> BenchmarkRunsShown {
        self.shown.borrow().clone()
    }

    /// The trials and scorers in flight, as `serve` last published.
    pub fn trials_in_flight(&self) -> TrialsInFlight {
        let shown = self.shown.borrow();
        TrialsInFlight {
            in_flight: shown.in_flight,
            max_trials: shown.max_trials,
        }
    }

    /// Tells `serve` that a benchmark run changed, such as one launched or
    /// cancelled, so that it acts on it before its next poll.
    pub fn changed(&self) {
        self.changed.notify_one();
    }
}

/// Linked to no `serve`: it shows no benchmark run.
impl Default for BenchmarkRunsLink {
    fn default() -> BenchmarkRunsLink {
        BenchmarkRunsPublish::new().1
    }
}

/// What a person asks `serve` to do with a failed run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailedRunAct {
    Resume,
    Discard,
}

impl FailedRunAct {
    /// The last segment of the path that asks for it, such as `resume`.
    pub fn verb(self) -> &'static str {
        match self {
            FailedRunAct::Resume => "resume",
            FailedRunAct::Discard => "discard",
        }
    }

    /// The action that it is.
    pub fn action(self) -> crate::actions::Action {
        match self {
            FailedRunAct::Resume => crate::actions::Action::ResumeRun,
            FailedRunAct::Discard => crate::actions::Action::DiscardRun,
        }
    }

    /// What is said once it is done to run `id`, such as "Resumed run
    /// 1234."
    pub fn done(self, id: RunId) -> String {
        match self {
            FailedRunAct::Resume => format!("Resumed run {id}."),
            FailedRunAct::Discard => format!("Discarded run {id}."),
        }
    }
}

/// A request about the failed run `run`, answered once `serve` has taken
/// it.
pub struct FailedRunAsked {
    pub run: RunId,
    pub act: FailedRunAct,
    pub reply: oneshot::Sender<Result<(), NotDone>>,
}

/// `serve`'s end of [`FailedRunsLink`].
pub struct FailedRunsPublish {
    pub asked: tokio::sync::Mutex<mpsc::UnboundedReceiver<FailedRunAsked>>,
}

impl FailedRunsPublish {
    fn new() -> (FailedRunsPublish, FailedRunsLink) {
        let (ask, asked) = mpsc::unbounded_channel();
        (
            FailedRunsPublish {
                asked: tokio::sync::Mutex::new(asked),
            },
            FailedRunsLink { ask },
        )
    }
}

/// How a person's request to resume or discard a failed run reaches
/// `serve`.
#[derive(Clone)]
pub struct FailedRunsLink {
    ask: mpsc::UnboundedSender<FailedRunAsked>,
}

impl FailedRunsLink {
    /// Asks `serve` to do `act` with the failed run `run`, answering once
    /// it has taken the request.
    ///
    /// # Errors
    ///
    /// As `serve` refuses it, and [`NotDone::Exiting`] where `serve` takes
    /// no request.
    pub async fn ask(&self, run: RunId, act: FailedRunAct) -> Result<(), NotDone> {
        let (reply, taken) = oneshot::channel();
        self.ask
            .send(FailedRunAsked { run, act, reply })
            .map_err(|_| NotDone::Exiting)?;
        taken.await.unwrap_or(Err(NotDone::Exiting))
    }
}

/// Linked to no `serve`: every request is refused, as `serve` exits.
impl Default for FailedRunsLink {
    fn default() -> FailedRunsLink {
        FailedRunsPublish::new().1
    }
}

/// A rebuild asked of `serve`, answered once taken.
pub type RebuildAsked = oneshot::Sender<RebuildTaken>;

/// `serve`'s end of [`EnvironmentLink`].
pub struct EnvironmentPublish {
    tally: watch::Sender<BuildTally>,
    pub asked: tokio::sync::Mutex<mpsc::UnboundedReceiver<RebuildAsked>>,
}

impl EnvironmentPublish {
    fn new() -> (EnvironmentPublish, EnvironmentLink) {
        let (tally, tally_from) = watch::channel(BuildTally::default());
        let (ask, asked) = mpsc::unbounded_channel();
        (
            EnvironmentPublish {
                tally,
                asked: tokio::sync::Mutex::new(asked),
            },
            EnvironmentLink {
                ask,
                tally: tally_from,
            },
        )
    }

    /// Publishes `tally`, if it changed.
    pub fn tally(&self, tally: &BuildTally) {
        self.tally.send_if_modified(|published| {
            let changed = published != tally;
            if changed {
                published.clone_from(tally);
            }
            changed
        });
    }
}

/// How the local API asks `serve` for a rebuild, and learns how the builds
/// it started ended.
#[derive(Clone)]
pub struct EnvironmentLink {
    ask: mpsc::UnboundedSender<RebuildAsked>,
    tally: watch::Receiver<BuildTally>,
}

/// Linked to no `serve`: a rebuild asked is refused.
impl Default for EnvironmentLink {
    fn default() -> EnvironmentLink {
        EnvironmentPublish::new().1
    }
}

#[derive(Clone)]
pub struct Sources {
    pub serving: Serving,
    /// `None` until the first poll that succeeds.
    pub served: watch::Receiver<Option<Served>>,
    /// `None` until the first poll ends, whether or not it succeeded.
    pub polling: watch::Receiver<Option<Polling>>,
    /// Set with webhooks on.
    pub deliveries: Option<Tally>,
    pub clock: Arc<dyn Clock>,
    pub work_dir: RepoWorkDir,
    /// The runs of `serve`'s work directory.
    pub runs: Runs,
    /// What a drain asked for goes through.
    pub ends: Ends,
    pub environment: EnvironmentLink,
    pub benchmark_runs: BenchmarkRunsLink,
    /// How a resume or a discard of a failed run reaches `serve`.
    pub failed_runs: FailedRunsLink,
    /// What `serve` waits for before it exits.
    pub exiting: watch::Receiver<Vec<Remaining>>,
}

/// The local API, under `/api/`, answering only requests whose `Host` is
/// local. `stopping` ends the event streams.
pub fn router(sources: Sources, stopping: CancellationToken) -> Router {
    let api = Router::new()
        .route("/status", get(answer_status))
        .route("/runs", get(answer_runs))
        .route("/items/{number}", get(answer_item))
        .route("/logs", get(answer_logs))
        .route("/logs/follow", get(follow_logs))
        .route("/environment", get(answer_environment))
        .route("/environment/follow", get(follow_environment))
        .route("/environment/rebuild", post(take_rebuild))
        .route("/environment/rebuild/{build}", get(answer_rebuild))
        .route("/benchmark-runs/{id}", get(answer_benchmark_run))
        .route("/drain", post(answer_drain))
        .route("/exiting", get(answer_exiting))
        .merge(acting::routes());
    Router::new()
        .nest("/api", api)
        .fallback(no_such_resource)
        .layer(middleware::from_fn(local_only))
        .layer(Extension(stopping))
        .with_state(sources)
}

async fn no_such_resource() -> Response {
    error_response(StatusCode::NOT_FOUND, "no such resource")
}

pub struct Api {
    path: PathBuf,
    /// Ends the event streams.
    stopping: CancellationToken,
    listening: Listening,
    /// Held until the socket is removed.
    lock: File,
    /// True once the socket refuses connections.
    refusing: watch::Receiver<bool>,
}

impl Api {
    pub fn serve(claimed: Claimed, sources: Sources) -> Api {
        let Claimed {
            listener,
            path,
            lock,
        } = claimed;
        let stopping = CancellationToken::new();
        let router = router(sources, stopping.clone());
        let (refused, refusing) = watch::channel(false);
        let listener = Closing {
            listener: Some(listener),
            refused,
        };
        let listening = Listening::spawn(listener, router, "answering on the local API");
        info!(socket = %path.display(), "answering the monitoring commands and `drain`");
        Api {
            path,
            stopping,
            listening,
            lock,
            refusing,
        }
    }

    /// Returns once the socket refuses connections, as it does from early in
    /// [`Api::stop`], while the answers being given end and the claim is
    /// still held.
    pub fn refusing(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut refusing = self.refusing.clone();
        async move {
            let _ = refusing.wait_for(|refusing| *refusing).await;
        }
    }

    pub async fn stop(self) {
        self.stopping.cancel();
        self.listening.stop().await;
        if let Err(e) = remove_if_present(&self.path) {
            error!(
                error = format!("{e:#}"),
                "removing the local API's socket failed"
            );
        }
        drop(self.lock);
    }
}

/// The socket's listener, which says once it is closed.
struct Closing {
    /// `None` once closed.
    listener: Option<UnixListener>,
    refused: watch::Sender<bool>,
}

impl axum::serve::Listener for Closing {
    type Io = <UnixListener as axum::serve::Listener>::Io;
    type Addr = <UnixListener as axum::serve::Listener>::Addr;

    fn accept(&mut self) -> impl Future<Output = (Self::Io, Self::Addr)> + Send {
        axum::serve::Listener::accept(self.listener.as_mut().expect("open until dropped"))
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        axum::serve::Listener::local_addr(self.listener.as_ref().expect("open until dropped"))
    }
}

impl Drop for Closing {
    fn drop(&mut self) {
        drop(self.listener.take());
        self.refused.send_replace(true);
    }
}

async fn answer_status(State(sources): State<Sources>) -> Response {
    json_response(StatusCode::OK, &status_answer(&sources).await)
}

pub(crate) async fn status_answer(sources: &Sources) -> Status {
    let view = view(sources);
    let environment = environment_or_none(sources)
        .await
        .and_then(|answer| answer.environment)
        .map(|environment| environment.shown);
    let runs = sources.runs.read_or_none().await;
    let linewright = linewright_of(
        sources,
        view.as_ref(),
        environment,
        status::working_runs(&runs),
    )
    .await;
    status::status(linewright, view.as_ref(), &runs, sources.clock.now())
}

/// `serve`'s view, `None` before the first poll.
pub(crate) fn view(sources: &Sources) -> Option<View> {
    sources.served.borrow().as_ref().map(Served::view)
}

/// The facts about Linewright of `view` and `environment`, with
/// `working_runs` runs working, and the day's cost as the run record has
/// it now. A day's cost that does not read is logged, and left out.
pub(crate) async fn linewright_of(
    sources: &Sources,
    view: Option<&View>,
    environment: Option<environment_shown::EnvironmentShown>,
    working_runs: usize,
) -> status::Linewright {
    let webhooks = sources.deliveries.as_ref().map(Tally::get);
    let day_cost = match sources.serving.max_daily_cost {
        Some(limit) => sources
            .runs
            .day_cost_of(limit, sources.clock.now())
            .await
            .inspect_err(|e| error!(error = format!("{e:#}"), "reading the day's cost failed"))
            .ok(),
        None => None,
    };
    status::linewright(StatusSources {
        serving: &sources.serving,
        webhooks,
        polling: sources.polling.borrow().as_ref(),
        view,
        environment,
        trials: sources.benchmark_runs.trials_in_flight(),
        drain_deadline: sources.ends.deadline(),
        working_runs,
        day_cost,
    })
}

/// The environment's directory.
pub(crate) fn environment_dir(sources: &Sources) -> PathBuf {
    environment::dir(sources.runs.database().work_dir())
}

/// What is kept of the environment, or nothing when it does not read,
/// which is logged.
pub(crate) async fn environment_or_none(
    sources: &Sources,
) -> Option<environment_shown::EnvironmentAnswer> {
    kept_environment(sources)
        .await
        .inspect_err(|e| error!(error = format!("{e:#}"), "reading the environment failed"))
        .ok()
}

async fn answer_environment(State(sources): State<Sources>) -> Response {
    answer(kept_environment(&sources).await.map_err(Unanswered::Failed))
}

/// What is kept of the environment.
async fn kept_environment(
    sources: &Sources,
) -> anyhow::Result<environment_shown::EnvironmentAnswer> {
    environment_shown::answer(
        &environment_dir(sources),
        Some(sources.runs.database()),
        false,
    )
    .await
}

/// Which build `/environment/follow` follows.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct BuildQuery {
    pub build: BuildId,
}

/// Where a reader of a build's output is: `build` and how far into its
/// output, as an event ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputAt {
    pub build: BuildId,
    pub offset: u64,
}

impl std::str::FromStr for OutputAt {
    type Err = String;

    fn from_str(id: &str) -> Result<OutputAt, String> {
        let not_one = || format!("{id:?} is not an event ID of a build");
        let (build, offset) = id.split_once(':').ok_or_else(not_one)?;
        Ok(OutputAt {
            build: build.parse().map_err(|_| not_one())?,
            offset: offset.parse().map_err(|_| not_one())?,
        })
    }
}

impl std::fmt::Display for OutputAt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.build, self.offset)
    }
}

pub const OUTPUT_EVENT: &str = "output";

/// A build's output as it comes, as [`OUTPUT_EVENT`]s whose data is the
/// text as a JSON string, then its end as an [`END_EVENT`] whose data is
/// the build.
async fn follow_environment(
    State(sources): State<Sources>,
    Extension(stopping): Extension<CancellationToken>,
    Query(query): Query<BuildQuery>,
    headers: HeaderMap,
) -> Response {
    let resumed = match headers.get(LAST_EVENT_ID) {
        None => None,
        Some(id) => match id.to_str().ok().and_then(|id| id.parse::<OutputAt>().ok()) {
            Some(at) if at.build == query.build => Some(at.offset),
            _ => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "`Last-Event-ID` is not an event ID of the build",
                );
            }
        },
    };
    let build = query.build;
    let following = FollowingBuild::start(&environment_dir(&sources), build, resumed.unwrap_or(0));
    let events = futures_util::stream::unfold(Some(following), move |following| {
        let stopping = stopping.clone();
        async move {
            let mut following = following?;
            let next = tokio::select! {
                next = following.next() => next,
                () = stopping.cancelled() => return None,
            };
            let event = match next {
                Ok(Some(Followed::Output { text, to })) => Event::default()
                    .event(OUTPUT_EVENT)
                    .id(OutputAt { build, offset: to }.to_string())
                    .data(serde_json::to_string(&text).expect("a string serializes")),
                Ok(Some(Followed::Ended(shown))) => json_event(END_EVENT, &shown),
                Ok(None) => return None,
                Err(e) => {
                    let e = format!("{e:#}");
                    error!(error = e, "following a build failed");
                    let error = ErrorAnswer {
                        error: e,
                        missing: None,
                    };
                    let error = serde_json::to_string(&error).expect("the answers serialize");
                    return Some((Event::default().event(ERROR_EVENT).data(error), None));
                }
            };
            Some((event, Some(following)))
        }
    })
    .map(Ok::<_, std::convert::Infallible>);
    crate::event_stream::respond(sources.clock.clone(), events)
}

/// Answers once `serve` has taken the rebuild asked for.
async fn take_rebuild(State(sources): State<Sources>) -> Response {
    let (reply, taken) = oneshot::channel();
    if sources.environment.ask.send(reply).is_err() {
        return error_response(
            StatusCode::CONFLICT,
            "`serve` cannot rebuild: it is exiting",
        );
    }
    match taken.await {
        Ok(taken) => json_response(StatusCode::OK, &taken),
        Err(_) => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "`serve` exited before it took the rebuild",
        ),
    }
}

/// Answers once the `build`th build since `serve` started has ended, with
/// how it ended.
async fn answer_rebuild(
    State(sources): State<Sources>,
    Extension(stopping): Extension<CancellationToken>,
    Resource(build): Resource<Tallied>,
) -> Response {
    let mut tally = sources.environment.tally.clone();
    let ended = tokio::select! {
        ended = tally.wait_for(|now| now.ended.contains_key(&build)) => {
            ended.ok().and_then(|now| now.ended.get(&build).cloned())
        }
        () = stopping.cancelled() => None,
    };
    match ended {
        Some(ended) => json_response(StatusCode::OK, &ended),
        None => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "`serve` stopped before the build ended",
        ),
    }
}

/// How the benchmark run `id` shows: as `serve` shows it while it is open.
async fn answer_benchmark_run(
    State(sources): State<Sources>,
    Resource(id): Resource<String>,
) -> Response {
    let Ok(id) = id.parse::<BenchmarkRunId>() else {
        return no_such_benchmark_run_answer(&id);
    };
    let benchmark_runs = BenchmarkRuns::new(sources.runs.database().clone());
    match benchmark_runs.show(id).await {
        Ok(Some(record)) => {
            let served = sources
                .benchmark_runs
                .shown()
                .benchmark_runs
                .get(&id)
                .cloned();
            json_response(StatusCode::OK, &Shown::of(record.state, served))
        }
        Ok(None) => no_such_benchmark_run_answer(&id),
        Err(e) => {
            error!(error = format!("{e:#}"), "reading a benchmark run failed");
            error_response(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}"))
        }
    }
}

fn no_such_benchmark_run_answer(id: &impl std::fmt::Display) -> Response {
    error_response(StatusCode::NOT_FOUND, &no_such_benchmark_run(id))
}

/// Takes a drain and answers with a [`TAKEN_EVENT`] whose data is the
/// [`Taken`]. If `serve` was not stopping yet, a [`STOP_EVENT`] follows once
/// a stop begins, whose data is what began it, and ends the answer. The
/// answer otherwise ends once `serve` stops answering.
async fn answer_drain(
    State(sources): State<Sources>,
    Extension(stopping): Extension<CancellationToken>,
    Query(asked): Query<Asked>,
) -> Response {
    let deadline = match asked.timeout {
        None => None,
        Some(timeout) => {
            let Some(deadline) = timeout.deadline(sources.clock.now()) else {
                return error_response(StatusCode::BAD_REQUEST, "the timeout is too long");
            };
            Some(deadline)
        }
    };
    let (ending, _) = sources.ends.on(ending::Event::Drain { deadline });
    let Some(was) = Was::of(ending) else {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "`serve` is exiting at once",
        );
    };
    let taken = Taken {
        was,
        serving_since: sources.serving.since,
        runs: vec![],
    };
    let taken = json_event(TAKEN_EVENT, &taken);
    let ends = sources.ends.clone();
    let stop = async move {
        let stop_to_come = async {
            match was {
                Was::Serving | Was::Draining => ends.stop_begun().await,
                Was::Stopping => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            by = stop_to_come => by,
            () = stopping.cancelled() => None,
        }
    };
    let stop = futures_util::stream::once(stop).filter_map(|by: Option<StopBy>| {
        std::future::ready(by.map(|by| json_event(STOP_EVENT, &by)))
    });
    let events = futures_util::stream::once(std::future::ready(taken))
        .chain(stop)
        .map(Ok::<_, std::convert::Infallible>);
    crate::event_stream::respond(sources.clock.clone(), events)
}

/// An event named `name` whose data is `answer` as JSON.
fn json_event(name: &str, answer: &impl serde::Serialize) -> Event {
    Event::default()
        .event(name)
        .data(serde_json::to_string(answer).expect("the answers serialize"))
}

async fn answer_exiting(State(sources): State<Sources>) -> Response {
    let exiting = Exiting {
        serving_since: sources.serving.since,
        waits: sources.exiting.borrow().clone(),
    };
    json_response(StatusCode::OK, &exiting)
}

async fn answer_runs(State(sources): State<Sources>, Query(query): Query<runs::Query>) -> Response {
    answer(runs::answer(Some(&sources.runs), &query, sources.clock.now()).await)
}

async fn answer_logs(State(sources): State<Sources>, Query(which): Query<logs::Which>) -> Response {
    answer(logs::answer(Some(&sources.runs), &which).await)
}

pub const LINE_EVENT: &str = "line";
pub const END_EVENT: &str = "end";
pub const ERROR_EVENT: &str = "error";
pub const TAKEN_EVENT: &str = "taken";
pub const STOP_EVENT: &str = "stop";
const LAST_EVENT_ID: &str = "last-event-id";

async fn follow_logs(
    State(sources): State<Sources>,
    Extension(stopping): Extension<CancellationToken>,
    Query(query): Query<FollowQuery>,
    headers: HeaderMap,
) -> Response {
    let last = headers.get(LAST_EVENT_ID).map(|id| {
        id.to_str()
            .ok()
            .and_then(|id| id.parse::<EventId>().ok())
            .ok_or("`Last-Event-ID` is not an event ID of a transcript")
    });
    let (which, after) = match last {
        None => (query.which, Upto::default()),
        Some(Ok(EventId { run, given })) => (
            Which::Run {
                id: run,
                item: query.which.item(),
            },
            given,
        ),
        Some(Err(e)) => return error_response(StatusCode::BAD_REQUEST, e),
    };
    let started = match Following::start(Some(&sources.runs), &which, query.verbosity, after).await
    {
        Ok(started) => started,
        Err(e) => return answer(Err::<(), _>(e)),
    };
    let events = futures_util::stream::unfold(Some(started), move |following| {
        let stopping = stopping.clone();
        async move {
            let mut following = following?;
            let lines = tokio::select! {
                lines = following.next() => lines,
                () = stopping.cancelled() => return None,
            };
            let events: Vec<Event> = match lines {
                Ok(Some(lines)) => lines
                    .iter()
                    .map(|FollowedLine { given, line }| {
                        let id = EventId {
                            run: *following.run(),
                            given: given.clone(),
                        };
                        Event::default()
                            .event(LINE_EVENT)
                            .id(id.to_string())
                            .data(transcript::wire_line(line))
                    })
                    .collect(),
                Ok(None) => {
                    let end = serde_json::json!({"run": following.run()});
                    let end = Event::default().event(END_EVENT).data(end.to_string());
                    return Some((vec![end], None));
                }
                Err(e) => {
                    let e = format!("{e:#}");
                    error!(error = e, "following a transcript failed");
                    let error = ErrorAnswer {
                        error: e,
                        missing: None,
                    };
                    let error = serde_json::to_string(&error).expect("the answers serialize");
                    return Some((vec![Event::default().event(ERROR_EVENT).data(error)], None));
                }
            };
            Some((events, Some(following)))
        }
    })
    .flat_map(|events| {
        futures_util::stream::iter(events.into_iter().map(Ok::<_, std::convert::Infallible>))
    });
    crate::event_stream::respond(sources.clock.clone(), events)
}

/// Where a followed transcript's line, or what was shown of it, leaves
/// off: the run, and what of its transcript had been given ([`Upto`]). As
/// text, the run, `:`, and what was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EventId {
    pub run: runs::RunId,
    pub given: Upto,
}

impl std::str::FromStr for EventId {
    type Err = String;

    fn from_str(id: &str) -> Result<EventId, String> {
        let (run, given) = id
            .rsplit_once(':')
            .ok_or_else(|| format!("{id:?} is not an event ID"))?;
        Ok(EventId {
            run: run.parse()?,
            given: given.parse()?,
        })
    }
}

impl std::fmt::Display for EventId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.run, self.given)
    }
}

#[derive(Debug)]
pub enum Unanswered {
    NoSuch { missing: Missing, error: String },
    Failed(anyhow::Error),
}

/// Why `serve` gave no explanation of an item.
#[derive(Debug)]
pub enum Unexplained {
    NotPolledYet,
    NoSuchItem(Number),
    /// GitHub did not answer the read of an item that is not managed.
    Unread(anyhow::Error),
    Failed(anyhow::Error),
}

impl Unexplained {
    pub fn status(&self) -> StatusCode {
        match self {
            Unexplained::NotPolledYet => StatusCode::SERVICE_UNAVAILABLE,
            Unexplained::NoSuchItem(_) => StatusCode::NOT_FOUND,
            Unexplained::Unread(_) => StatusCode::BAD_GATEWAY,
            Unexplained::Failed(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl std::fmt::Display for Unexplained {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unexplained::NotPolledYet => {
                f.write_str("`serve` has not polled yet: ask again after its first poll")
            }
            Unexplained::NoSuchItem(number) => {
                write!(f, "there is no issue or pull request {number}")
            }
            Unexplained::Unread(e) | Unexplained::Failed(e) => write!(f, "{e:#}"),
        }
    }
}

impl From<ListError> for Unanswered {
    fn from(e: ListError) -> Unanswered {
        match e {
            ListError::NoRuns(no_runs) => Unanswered::NoSuch {
                missing: Missing::Item,
                error: no_runs.to_string(),
            },
            ListError::Other(e) => Unanswered::Failed(e),
        }
    }
}

impl From<LogsError> for Unanswered {
    fn from(e: LogsError) -> Unanswered {
        match e {
            LogsError::NoSuchRun(no_such) => Unanswered::NoSuch {
                missing: match no_such {
                    NoSuchRun::NoRuns(_) => Missing::Item,
                    NoSuchRun::NoRun(_) | NoSuchRun::NotOf { .. } => Missing::Run,
                },
                error: no_such.to_string(),
            },
            LogsError::Other(e) => Unanswered::Failed(e),
        }
    }
}

fn answer(answer: Result<impl serde::Serialize, impl Into<Unanswered>>) -> Response {
    match answer.map_err(Into::into) {
        Ok(value) => json_response(StatusCode::OK, &value),
        Err(Unanswered::NoSuch { missing, error }) => json_response(
            StatusCode::NOT_FOUND,
            &ErrorAnswer {
                error,
                missing: Some(missing),
            },
        ),
        Err(Unanswered::Failed(e)) => {
            error_response(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}"))
        }
    }
}

async fn answer_item(
    State(sources): State<Sources>,
    Resource(number): Resource<Number>,
) -> Response {
    match item_answer(&sources, number).await {
        Ok(answer) => json_response(StatusCode::OK, &answer),
        Err(e @ Unexplained::NoSuchItem(_)) => json_response(
            e.status(),
            &ErrorAnswer {
                error: e.to_string(),
                missing: Some(Missing::Item),
            },
        ),
        Err(e) => error_response(e.status(), &e.to_string()),
    }
}

/// What `explain` answers of #`number`: as `serve` reads it from GitHub
/// now, with `serve`'s view.
pub(crate) async fn item_answer(
    sources: &Sources,
    number: Number,
) -> Result<explain::Explanation, Unexplained> {
    let served = sources.served.borrow().clone();
    let served = served.ok_or(Unexplained::NotPolledYet)?;
    let recorded = sources.runs.read().await.map_err(Unexplained::Failed)?;
    match served.store.any_item(number).await {
        Ok(Some(read)) => {
            let read = linewright_core::board::ItemSeen::of(&read);
            let seen =
                linewright_core::board::ItemSeen::newer(served.view.work.items.get(&number), &read);
            Ok(explain::explain(
                &served.view,
                &recorded,
                seen,
                sources.clock.now(),
            ))
        }
        Ok(None) => Err(Unexplained::NoSuchItem(number)),
        Err(e) => Err(Unexplained::Unread(e.context(format!("reading {number}")))),
    }
}

/// Refuses a request whose `Host` is not local, such as one a web page
/// sends through a tunnel to the socket under a name it controls.
async fn local_only(request: Request, next: Next) -> Response {
    if !crate::host_name_of(request.headers()).is_some_and(|host| host.is_local()) {
        return error_response(
            StatusCode::FORBIDDEN,
            "only requests whose `Host` is local are answered",
        );
    }
    next.run(request).await
}

fn json_response(status: StatusCode, body: &impl serde::Serialize) -> Response {
    let body = serde_json::to_string(body).expect("the answers serialize");
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

fn error_response(status: StatusCode, message: &str) -> Response {
    json_response(
        status,
        &ErrorAnswer {
            error: message.to_string(),
            missing: None,
        },
    )
}

#[derive(Debug, thiserror::Error)]
pub enum RequestError {
    #[error("`serve` is not running for {repo} on this host: nothing listens on {path}")]
    NotServing { repo: String, path: String },
    #[error("{0}")]
    NotFound(String),
    /// `serve` refused to act, saying why.
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    HungUp(anyhow::Error),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl RequestError {
    /// The exit status of a command `serve` refused this way.
    pub fn exit_code(&self) -> u8 {
        match self {
            RequestError::NotServing { .. } => 3,
            RequestError::NotFound(_) => 4,
            RequestError::Refused(_) | RequestError::HungUp(_) | RequestError::Other(_) => 1,
        }
    }

    fn failed(e: anyhow::Error, hung_up: bool) -> RequestError {
        if hung_up {
            RequestError::HungUp(e)
        } else {
            RequestError::Other(e)
        }
    }
}

pub fn query_string(query: &impl serde::Serialize) -> String {
    serde_urlencoded::to_string(query).expect("a query serializes")
}

pub const ASK_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_millis(100);

/// The most tries of a request while `serve` hangs up on it.
const HANG_UP_TRIES: u32 = 50;

#[derive(Default)]
pub struct HangUps(u32);

impl HangUps {
    pub fn ask_again(&mut self) -> bool {
        self.0 += 1;
        self.0 < HANG_UP_TRIES
    }

    pub fn sent(&mut self) {
        self.0 = 0;
    }
}

/// Not asked again on a hang-up, unlike [`get_answer`]: what was posted
/// may have been taken, its answer lost.
pub async fn post_answer(dir: &Path, repo: &str, resource: &str) -> Result<Bytes, RequestError> {
    ask(dir, repo, hyper::Method::POST, resource).await
}

/// The answer to `method` on `resource` with the JSON `body`, asking `serve`
/// to change something. Not asked again on a hang-up, unlike
/// [`get_answer`]: the change may have been made, its answer lost.
///
/// # Panics
///
/// When `body` does not serialize to JSON.
pub async fn act_answer(
    dir: &Path,
    repo: &str,
    method: hyper::Method,
    resource: &str,
    body: Option<&impl serde::Serialize>,
) -> Result<Bytes, RequestError> {
    let body = body.map(|body| serde_json::to_vec(body).expect("a request serializes"));
    let response = send(connect(dir, repo).await?, method, resource, None, body).await?;
    answer_of(response).await
}

/// A drain `serve` took, and the stop it may become.
pub struct TakenDrain {
    pub taken: Taken,
    pub stop: StopToCome,
}

/// The rest of the answer of the `serve` that took a drain, on that
/// `serve`'s own connection, so that no other `serve` answers it.
pub struct StopToCome(Events);

impl StopToCome {
    /// What began the stop that the drained `serve` began after taking the
    /// drain. `None` once that `serve` stops answering without one or hangs
    /// up, and when its answer cannot be read.
    pub async fn begun(mut self) -> Option<StopBy> {
        loop {
            match self.0.next().await {
                Ok(Some(event)) if event.event == STOP_EVENT => {
                    return serde_json::from_str(&event.data).ok();
                }
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => return None,
            }
        }
    }
}

/// Asks `serve` to drain as `asked`, and gives what it said on taking the
/// drain with the rest of its answer. Not asked again on a hang-up, unlike
/// [`get_answer`]: the drain may have been taken, its answer lost.
///
/// Fails as [`Events::open`] and [`Events::next`] do, and when `serve`'s
/// answer does not begin with the drain taken.
pub async fn take_drain(dir: &Path, repo: &str, asked: &Asked) -> Result<TakenDrain, RequestError> {
    let resource = format!("/api/drain?{}", query_string(asked));
    let mut events = Events::open(dir, repo, hyper::Method::POST, &resource, None).await?;
    let taken = match events.next().await? {
        Some(event) if event.event == TAKEN_EVENT => serde_json::from_str::<Taken>(&event.data)
            .context("reading `serve`'s answer as a drain taken")?,
        Some(event) => Err(anyhow::anyhow!(
            "`serve` answered the drain with {:?} before taking it",
            event.event
        ))?,
        None => Err(anyhow::anyhow!(
            "`serve` ended its answer before taking the drain"
        ))?,
    };
    Ok(TakenDrain {
        taken,
        stop: StopToCome(events),
    })
}

/// The answer to a GET of `resource`, asked again on a hang-up, up to
/// `HANG_UP_TRIES` tries in all.
#[expect(
    clippy::disallowed_methods,
    reason = "serve, another process, hanging up as it stops, which only real time sees through"
)]
pub async fn get_answer(dir: &Path, repo: &str, resource: &str) -> Result<Bytes, RequestError> {
    let mut hang_ups = HangUps::default();
    loop {
        match ask(dir, repo, hyper::Method::GET, resource).await {
            Err(RequestError::HungUp(_)) if hang_ups.ask_again() => {
                tokio::time::sleep(ASK_AGAIN_AFTER).await;
            }
            answer => return answer,
        }
    }
}

async fn ask(
    dir: &Path,
    repo: &str,
    method: hyper::Method,
    resource: &str,
) -> Result<Bytes, RequestError> {
    let response = send(connect(dir, repo).await?, method, resource, None, None).await?;
    answer_of(response).await
}

/// The body of `response`, or what it says went wrong.
async fn answer_of(
    response: hyper::Response<hyper::body::Incoming>,
) -> Result<Bytes, RequestError> {
    let status = response.status();
    let body = response
        .into_body()
        .collect()
        .await
        .map_err(|e| request_error(e, "reading `serve`'s answer"))?
        .to_bytes();
    check(status, &body)?;
    Ok(body)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerEvent {
    pub id: Option<String>,
    pub event: String,
    pub data: String,
}

/// Calls `on_event` for each event of the stream that a GET of `resource`
/// answers, after the event `last_id` if one is given, until it ends.
///
/// Fails as [`Events::open`] and [`Events::next`] do.
pub async fn get_events(
    dir: &Path,
    repo: &str,
    resource: &str,
    last_id: Option<&str>,
    mut on_event: impl FnMut(ServerEvent),
) -> Result<(), RequestError> {
    let mut events = Events::open(dir, repo, hyper::Method::GET, resource, last_id).await?;
    while let Some(event) = events.next().await? {
        on_event(event);
    }
    Ok(())
}

/// An event stream that `serve` answers, read one event at a time. Docs:
/// <https://html.spec.whatwg.org/multipage/server-sent-events.html>.
///
/// Dropping it hangs up the request.
pub struct Events {
    body: hyper::body::Incoming,
    unread: Vec<u8>,
}

impl Events {
    /// Sends `method` on `resource`, after the event `last_id` if one is
    /// given, and reads the answer's head.
    ///
    /// Fails with [`RequestError::NotServing`] when nothing listens, with
    /// what [`check`] makes of an answer whose status is not a success, and
    /// when `serve` does not answer with events.
    pub async fn open(
        dir: &Path,
        repo: &str,
        method: hyper::Method,
        resource: &str,
        last_id: Option<&str>,
    ) -> Result<Events, RequestError> {
        let response = send(connect(dir, repo).await?, method, resource, last_id, None).await?;
        let status = response.status();
        if !status.is_success() {
            let body = response
                .into_body()
                .collect()
                .await
                .context("reading `serve`'s answer")?;
            return Err(refusal(status, &body.to_bytes()));
        }
        let is_events = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"));
        if !is_events {
            Err(anyhow::anyhow!("`serve` did not answer with events"))?;
        }
        Ok(Events {
            body: response.into_body(),
            unread: Vec::new(),
        })
    }

    /// The next event, skipping blocks that hold only comments, or `None`
    /// once the stream ends.
    ///
    /// Fails with the error of an [`ERROR_EVENT`], with
    /// [`RequestError::HungUp`] when `serve` hangs up, and as reading
    /// otherwise fails.
    pub async fn next(&mut self) -> Result<Option<ServerEvent>, RequestError> {
        loop {
            while let Some(end) = self.unread.windows(2).position(|pair| pair == b"\n\n") {
                let block: Vec<u8> = self.unread.drain(..end + 2).collect();
                match parse_event(&String::from_utf8_lossy(&block)) {
                    Some(event) if event.event == ERROR_EVENT => {
                        let error = serde_json::from_str::<ErrorAnswer>(&event.data)
                            .map_or(event.data, |answer| answer.error);
                        Err(anyhow::anyhow!("`serve` could not go on: {error}"))?;
                    }
                    Some(event) => return Ok(Some(event)),
                    None => {}
                }
            }
            let Some(frame) = self.body.frame().await else {
                return Ok(None);
            };
            let frame = frame.map_err(|e| request_error(e, "reading `serve`'s events"))?;
            if let Some(data) = frame.data_ref() {
                self.unread.extend_from_slice(data);
            }
        }
    }
}

/// `None` if `block` holds only comments.
fn parse_event(block: &str) -> Option<ServerEvent> {
    let mut event = ServerEvent {
        event: "message".into(),
        ..ServerEvent::default()
    };
    let mut data: Option<String> = None;
    for line in block.lines() {
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "id" => event.id = Some(value.to_string()),
            "event" => event.event = value.to_string(),
            "data" => match &mut data {
                Some(data) => {
                    data.push('\n');
                    data.push_str(value);
                }
                None => data = Some(value.to_string()),
            },
            _ => {}
        }
    }
    event.data = data?;
    Some(event)
}

async fn connect(dir: &Path, repo: &str) -> Result<UnixStream, RequestError> {
    let path = socket_path(dir, repo);
    match UnixStream::connect(&path).await {
        Ok(stream) => Ok(stream),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            Err(RequestError::NotServing {
                repo: repo.to_string(),
                path: path.display().to_string(),
            })
        }
        Err(e) => {
            let hung_up = hung_up(&e);
            let e = anyhow::Error::new(e).context(format!("connecting to {}", path.display()));
            Err(RequestError::failed(e, hung_up))
        }
    }
}

async fn send(
    stream: UnixStream,
    method: hyper::Method,
    resource: &str,
    last_id: Option<&str>,
    json_body: Option<Vec<u8>>,
) -> Result<hyper::Response<hyper::body::Incoming>, RequestError> {
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .context("talking to `serve`")?;
    let mut connection = tokio::spawn(connection);
    let mut request = hyper::Request::builder()
        .method(method)
        .uri(resource)
        .header(header::HOST, "localhost");
    if let Some(id) = last_id {
        request = request.header(LAST_EVENT_ID, id);
    }
    if json_body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let request = request
        .body(Full::new(Bytes::from(json_body.unwrap_or_default())))
        .context("building the request")?;
    // A request sent as the connection fails can be left unanswered, so
    // the connection ending is a hang-up too:
    // <https://github.com/hyperium/hyper/issues/4202>. The response is
    // preferred, as the connection may end once it has given it.
    tokio::select! {
        biased;
        response = sender.send_request(request) => {
            response.map_err(|e| request_error(e, "asking `serve`"))
        }
        ended = &mut connection => Err(connection_ended(ended, "asking `serve`")),
    }
}

fn connection_ended(
    ended: Result<Result<(), hyper::Error>, tokio::task::JoinError>,
    doing: &'static str,
) -> RequestError {
    match ended {
        Ok(Ok(())) => {
            RequestError::HungUp(anyhow::anyhow!("`serve` hung up unanswered").context(doing))
        }
        Ok(Err(e)) => request_error(e, doing),
        Err(e) => RequestError::Other(anyhow::Error::new(e).context(doing)),
    }
}

fn request_error(e: hyper::Error, doing: &'static str) -> RequestError {
    let hung_up = e.is_canceled()
        || e.is_incomplete_message()
        || std::error::Error::source(&e)
            .and_then(|source| source.downcast_ref::<std::io::Error>())
            .is_some_and(hung_up);
    RequestError::failed(anyhow::Error::new(e).context(doing), hung_up)
}

/// Whether `e` says the peer hung up, as writing to a socket the peer has
/// shut does with `EPIPE` on Linux and `ENOTCONN` on macOS.
fn hung_up(e: &std::io::Error) -> bool {
    matches!(
        e.kind(),
        std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::NotConnected
            | std::io::ErrorKind::UnexpectedEof
    )
}

/// What `serve`'s answer `body` with `status` says went wrong, if anything:
/// [`RequestError::NotFound`] only for what it names as missing, and
/// [`RequestError::Refused`] for a change it refused.
pub fn check(status: StatusCode, body: &Bytes) -> Result<(), RequestError> {
    if !status.is_success() {
        return Err(refusal(status, body));
    }
    if let Ok(ErrorAnswer {
        error,
        missing: Some(_),
    }) = serde_json::from_slice::<ErrorAnswer>(body)
    {
        return Err(RequestError::NotFound(error));
    }
    Ok(())
}

/// What `serve`'s answer `body` with `status`, not a success, says went
/// wrong, as [`check`] reads it.
fn refusal(status: StatusCode, body: &Bytes) -> RequestError {
    match serde_json::from_slice::<ErrorAnswer>(body) {
        Ok(ErrorAnswer {
            error,
            missing: Some(_),
        }) => RequestError::NotFound(error),
        Ok(ErrorAnswer { error, .. }) if status == StatusCode::CONFLICT => {
            RequestError::Refused(error)
        }
        Ok(ErrorAnswer { error, .. }) => {
            RequestError::Other(anyhow::anyhow!("`serve` answered {status}: {error}"))
        }
        Err(_) => RequestError::Other(anyhow::anyhow!(
            "`serve` answered {status}: {}",
            String::from_utf8_lossy(body)
        )),
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ErrorAnswer {
    error: String,
    /// Set when the item or run asked about does not exist: unlike a
    /// resource that does not, such as one a newer client asks of an older
    /// `serve`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    missing: Option<Missing>,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Missing {
    Item,
    Run,
    Benchmark,
    Task,
    BenchmarkRun,
    /// A configuration of a benchmark run.
    Configuration,
}
