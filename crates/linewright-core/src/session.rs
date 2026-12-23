use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::attachments::Dir;
use crate::bash_command;
use crate::clock::Clock;
use crate::clones::{CloneDir, Clones};
use crate::domain::Timestamp;
use crate::environment;
use crate::git;
use crate::harness::{
    GhReach, Harnesses, NextTurn, Purpose, Reporter, SessionError, SessionRef, SessionSpec, Turn,
};
use crate::prompts;
use crate::redaction::Redaction;
use crate::results::{self, ParseError, ResultObject};
use crate::runs::{Ran, UnexpectedEnd};
use crate::secrets::Secrets;
use crate::store::json::NonEmpty;
use crate::store::{Identity, Store};
use crate::transcript::{self, MaintenanceStatus};
use crate::usage_limit::{Deadline, UsageLimitWaits, Waits};
use crate::work_settings::{Effort, Maintenance, MaintenanceCommand, SessionSettings};

mod origin;

pub use origin::{
    AfterRefusal, Earlier, EarlierFrom, FreshReason, SessionOrigin, Staleness, origin,
};

/// The parts every session shares, whatever it is for.
pub(crate) struct Sessions {
    /// Fetched from and cloned.
    pub store: Arc<dyn Store>,
    pub harnesses: Harnesses,
    /// The `bash` that runs the maintenance command.
    pub bash: PathBuf,
    pub clock: Arc<dyn Clock>,
    pub identity: Identity,
    pub default_branch: String,
    pub secrets: Secrets,
    pub clones: Clones,
    /// What each session's clone starts from.
    pub environment: environment::Source,
    /// How the `gh` of each session and maintenance command reaches GitHub.
    pub gh: GhReach,
    pub result_retries: u32,
    /// Where each session's waits for the usage limit hold runs.
    pub usage_limit: UsageLimitWaits,
}

/// Where the records of sessions go, and what keeps what each ran.
#[async_trait::async_trait]
pub(crate) trait RecordsSessions: Sync {
    /// A new directory, made now, for the record of a session of `purpose`
    /// that starts `now`.
    fn record_dir(&self, purpose: &Purpose, now: Timestamp) -> Result<PathBuf>;

    /// Records the session whose record is in `dir`, run with `ran`, as it
    /// starts, and gives what records what the harness reports of it.
    ///
    /// # Errors
    ///
    /// When the session cannot be recorded.
    async fn session(&self, dir: &Path, ran: Ran) -> Result<Reporter>;
}

impl Sessions {
    /// The effort the program of a session run with `settings` is given:
    /// its resolved effort, as its harness maps it to its model's levels.
    fn effort(&self, settings: &SessionSettings) -> Option<Effort> {
        let model = &settings.model.value;
        let harness = self.harnesses.get(model.harness());
        harness.effort(model.name(), settings.effort.value)
    }
}

/// What a session works with that is not shared by every session.
#[derive(Clone, Copy)]
pub(crate) struct SessionCtx<'a> {
    pub settings: &'a SessionSettings,
    pub cancel: &'a Cancellation,
    pub records: &'a dyn RecordsSessions,
}

pub(crate) enum Failure {
    /// Its error is a [`CannotContinue`] where the harness could not go on
    /// from the copy of a session it was given.
    Infrastructure(anyhow::Error),
    /// The session ended unexpectedly.
    Ended(Ended),
    Cancelled,
}

/// The harness could not go on from the copy of a session it was given,
/// for the reason it gave, and ran no turn of the new session.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub(crate) struct CannotContinue(pub String);

impl CannotContinue {
    /// The reason that `failure` gives, where the harness could not go on
    /// from the copy of a session.
    pub(crate) fn of(failure: &Failure) -> Option<&str> {
        match failure {
            Failure::Infrastructure(error) => error
                .downcast_ref::<CannotContinue>()
                .map(|cannot| cannot.0.as_str()),
            Failure::Ended(_) | Failure::Cancelled => None,
        }
    }
}

/// How many of a log's last lines a log tail gives.
const TAIL_LINES: usize = 40;

/// The end of a log, and what it is the end of. Its text is never empty.
#[derive(Debug, PartialEq, Eq)]
pub struct LogTail {
    of: Logged,
    text: String,
}

/// What a log tail is the end of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Logged {
    Session,
    Maintenance,
}

impl LogTail {
    /// The last lines of the session's log `text`, unless it holds nothing.
    pub fn session(text: &str) -> Option<LogTail> {
        LogTail::new(Logged::Session, &tail(text))
    }

    /// The last lines of the maintenance command's `output`, unless it holds
    /// nothing.
    pub fn maintenance(output: &str) -> Option<LogTail> {
        LogTail::new(Logged::Maintenance, &tail(output))
    }

    fn new(of: Logged, text: &str) -> Option<LogTail> {
        let text = text.trim();
        (!text.is_empty()).then(|| LogTail {
            of,
            text: text.to_string(),
        })
    }

    pub fn logged(&self) -> Logged {
        self.of
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

pub(crate) fn tail(text: &str) -> String {
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(TAIL_LINES)..].join("\n")
}

/// Whether a session that failed on its infrastructure, having tried again
/// `retries` times, tries again: once.
pub fn retries_infrastructure_failure(retries: u32) -> bool {
    retries < 1
}

/// How a session ended unexpectedly, and the end of the log that shows it.
#[derive(Debug, PartialEq, Eq)]
pub struct Ended {
    pub end: UnexpectedEnd,
    pub log_tail: Option<LogTail>,
}

impl Ended {
    /// A session's end for `end`, with no log.
    pub(crate) fn without_log(end: UnexpectedEnd) -> Ended {
        Ended {
            end,
            log_tail: None,
        }
    }
}

impl From<Ended> for Failure {
    fn from(ended: Ended) -> Failure {
        Failure::Ended(ended)
    }
}

/// A session's cancellation: a cancelled session ends at once.
#[derive(Clone, Default)]
pub struct Cancellation(CancellationToken);

impl Cancellation {
    /// A cancellation that `token`'s cancels too.
    pub(crate) fn within(token: &CancellationToken) -> Cancellation {
        Cancellation(token.child_token())
    }

    pub(crate) fn cancel(&self) {
        self.0.cancel();
    }

    pub(crate) async fn cancelled(&self) {
        self.0.cancelled().await;
    }
}

pub(crate) fn infra(error: anyhow::Error) -> Failure {
    Failure::Infrastructure(error)
}

/// A clone, removed when dropped.
pub(crate) struct Workspace {
    /// What the maintenance command left running, ended before the clone is
    /// removed.
    leftovers: Option<bash_command::Leftovers>,
    clone_dir: CloneDir,
    pub(crate) dir: PathBuf,
    scratch: PathBuf,
}

impl Workspace {
    /// A session's clone in `clone_dir`: a copy of the environment with
    /// `branch` checked out in it, or a plain clone of `branch` without an
    /// environment.
    async fn make(sessions: &Sessions, clone_dir: CloneDir, branch: &str) -> Result<Workspace> {
        let Some(lease) = sessions.environment.lease() else {
            return Workspace::clone_in(sessions, clone_dir, branch).await;
        };
        Workspace::create(sessions, clone_dir, async |dir| {
            lease.copy_to(dir).await?;
            drop(lease);
            git::configure(dir, &[KEEPS_REFLOGS]).await?;
            sessions
                .store
                .fetch(dir)
                .await
                .context("fetching into the copy of the environment")?;
            git::check_out_fresh(dir, branch).await
        })
        .await
    }

    /// A plain clone of `branch` in `clone_dir`.
    async fn clone_in(sessions: &Sessions, clone_dir: CloneDir, branch: &str) -> Result<Workspace> {
        Workspace::create(sessions, clone_dir, async |dir| {
            sessions
                .store
                .clone_repo(dir, branch, &[KEEPS_REFLOGS])
                .await
        })
        .await
    }

    /// The directory a clone for `purpose` is made in, its repository in
    /// [`Workspace::repo_in`].
    async fn clone_dir(sessions: &Sessions, purpose: &Purpose) -> Result<CloneDir> {
        sessions.clones.make(&purpose_name(purpose)).await
    }

    /// A new, empty directory beside the clone's repository, removed with
    /// the clone.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made.
    pub(crate) fn make_beside(&self, beside: Beside) -> Result<PathBuf> {
        let dir = self.clone_dir.path().join(beside.name());
        std::fs::create_dir(&dir)
            .with_context(|| format!("making {} beside the clone", beside.name()))?;
        Ok(dir)
    }

    /// Where the repository of a clone made in `clone_dir` is.
    fn repo_in(clone_dir: &Path) -> PathBuf {
        clone_dir.join("repo")
    }

    /// A new workspace in `clone_dir`, whose repository `fill` makes at the
    /// path it is given, which does not exist yet. The repository is then
    /// given [`clone_config`], and the workspace a scratch directory.
    async fn create(
        sessions: &Sessions,
        clone_dir: CloneDir,
        fill: impl AsyncFnOnce(&Path) -> Result<()>,
    ) -> Result<Workspace> {
        let dir = Workspace::repo_in(clone_dir.path());
        fill(&dir).await?;
        git::configure(&dir, &clone_config(sessions)).await?;
        let scratch = clone_dir.path().join("tmp");
        tokio::fs::create_dir(&scratch)
            .await
            .context("creating a scratch directory")?;
        Ok(Workspace {
            leftovers: None,
            clone_dir,
            dir,
            scratch,
        })
    }
}

/// A directory that a clone's directory holds beside its repository and its
/// scratch directory.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Beside {
    /// A scorer's copy of the trial it scores.
    Trial,
}

impl Beside {
    fn name(self) -> &'static str {
        match self {
            Beside::Trial => "trial",
        }
    }
}

/// The git setting that has a clone log its branch's updates from
/// its checkout on, whatever the environment or the host's git config say.
const KEEPS_REFLOGS: (&str, &str) = ("core.logAllRefUpdates", "true");

/// The git settings of every clone Linewright makes: Linewright's identity, and
/// no maintenance git starts by itself.
fn clone_config(sessions: &Sessions) -> [(&str, &str); 3] {
    [
        ("user.name", sessions.identity.name.as_str()),
        ("user.email", sessions.identity.email.as_str()),
        ("maintenance.auto", "false"),
    ]
}

impl Workspace {
    /// Keeps the clone once dropped, ending only what its maintenance
    /// command left running.
    pub(crate) fn keep(mut self) {
        self.clone_dir.keep();
    }

    /// The clone's name under `clones`.
    pub(crate) fn name(&self) -> String {
        self.clone_dir.name()
    }

    /// The clone named `name` that a run made earlier, taken up again with
    /// its work as it was left: `None` where it is not there, or holds no
    /// repository.
    ///
    /// # Errors
    ///
    /// When it cannot be locked.
    pub(crate) async fn reopen(sessions: &Sessions, name: &str) -> Result<Option<Workspace>> {
        let Some(clone_dir) = sessions.clones.reopen(name).await? else {
            return Ok(None);
        };
        let dir = Workspace::repo_in(clone_dir.path());
        if !dir.join(".git").exists() {
            return Ok(None);
        }
        let scratch = clone_dir.path().join("tmp");
        tokio::fs::create_dir_all(&scratch)
            .await
            .context("creating a scratch directory")?;
        Ok(Some(Workspace {
            leftovers: None,
            clone_dir,
            dir,
            scratch,
        }))
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        if let Some(leftovers) = self.leftovers.take() {
            self.clone_dir.then_remove(move || leftovers.end());
        }
    }
}

pub fn purpose_name(purpose: &Purpose) -> String {
    match purpose {
        Purpose::Scorer => "scorer".into(),
        Purpose::Stage(stage) => format!("stage-{stage}"),
    }
}

/// A new directory, made now, in `sessions_dir` for the record of a session
/// of `purpose` that starts `now`.
pub(crate) fn new_record_dir(
    sessions_dir: &Path,
    purpose: &Purpose,
    now: Timestamp,
) -> Result<PathBuf> {
    let parent = sessions_dir.join(purpose_name(purpose));
    std::fs::create_dir_all(&parent).context("creating the sessions directory")?;
    let kind = purpose_name(purpose);
    let base = format!("{}-{kind}", now.format("%Y%m%dT%H%M%SZ"));
    for n in 1.. {
        let dir = if n == 1 {
            parent.join(&base)
        } else {
            parent.join(format!("{base}-{n}"))
        };
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}

/// When the session whose record is in `dir` started, to the second, as
/// the record's name gives it ([`new_record_dir`]), if it does.
pub(crate) fn record_made(dir: &Path) -> Option<Timestamp> {
    let name = dir.file_name()?.to_str()?;
    let stamp = name.get(..16)?;
    chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ")
        .ok()
        .map(|at| at.and_utc())
}

/// Why a result goes back to its session.
pub(crate) enum Rejection {
    /// Sent back for these reasons, counted against `result-retries`.
    Retry(NonEmpty<String>),
}

/// Sends a result that does not parse back to the session with its `error`.
pub(crate) fn parse_retry(error: &ParseError) -> Rejection {
    Rejection::Retry(prompts::parse_reasons(error))
}

/// How many results a session has sent back, out of the `result-retries`
/// allowed: it decides, for each result that is not accepted, between
/// sending it back and giving up.
pub(crate) struct SendBacks {
    allowed: u32,
    sent: u32,
}

impl SendBacks {
    pub(crate) fn new(result_retries: u32) -> SendBacks {
        SendBacks {
            allowed: result_retries,
            sent: 0,
        }
    }

    /// The follow-up prompt that sends back a result not accepted for
    /// `reasons`, or, once `result-retries` results have gone back,
    /// `NotAccepted` with `reasons` joined by "; ".
    pub(crate) fn send_back(
        &mut self,
        reasons: &NonEmpty<String>,
    ) -> Result<String, UnexpectedEnd> {
        if self.sent >= self.allowed {
            return Err(UnexpectedEnd::NotAccepted {
                why: prompts::joined(reasons),
            });
        }
        self.sent += 1;
        Ok(prompts::result_error(reasons))
    }
}

/// Runs a session until `accept` takes the result its turn's last message
/// gives. A last message that is no result, and a result `accept` rejects,
/// go back to the session, at most `result-retries` times. The session's end is
/// in its transcript once it returns, however it ends.
pub(crate) async fn converse<T>(
    sessions: &Sessions,
    ctx: SessionCtx<'_>,
    spec: &mut SessionSpec,
    first: NextTurn,
    accept: impl Fn(&ResultObject) -> Result<T, Rejection>,
) -> Result<(T, Turn), Failure> {
    let conversed = conversation(sessions, ctx, spec, first, accept).await;
    end(sessions, &spec.record, &spec.report, spec.waits.deadline());
    conversed
}

/// Ends the session whose record is `record` now: writes its end there, or
/// else logs that it is not written, as the session has ended either way,
/// and reports to `report` the time its `deadline` counted.
pub(crate) fn end(sessions: &Sessions, record: &Path, report: &Reporter, deadline: &Deadline) {
    if let Err(unrecorded) = append_event(record, &transcript::session_ended(sessions.clock.now()))
    {
        warn!(
            error = format!("{unrecorded:#}"),
            "the session's end is not recorded"
        );
    }
    report.ended(deadline.counted());
}

/// [`converse`], up to the session's end.
async fn conversation<T>(
    sessions: &Sessions,
    ctx: SessionCtx<'_>,
    spec: &mut SessionSpec,
    first: NextTurn,
    accept: impl Fn(&ResultObject) -> Result<T, Rejection>,
) -> Result<(T, Turn), Failure> {
    let mut send_backs = SendBacks::new(sessions.result_retries);
    let mut turn = take_turn(sessions, ctx, spec, first).await?;
    loop {
        let read = results::read(&turn.message, sessions.secrets.redaction())
            .map_err(|error| parse_retry(&error));
        let reasons = match read.and_then(|object| Ok((accept(&object)?, object))) {
            Ok((result, object)) => {
                record(spec, "result.json", &object.pretty());
                return Ok((result, turn));
            }
            Err(Rejection::Retry(reasons)) => reasons,
        };
        let followup = match send_backs.send_back(&reasons) {
            Ok(followup) => followup,
            Err(end) => {
                let session_log = scrub(&turn.message, &spec.dir);
                return Err(Ended {
                    end,
                    log_tail: LogTail::session(&session_log),
                }
                .into());
            }
        };
        let step = NextTurn::Resume {
            session: SessionRef::Id(turn.session.clone()),
            prompt: followup,
        };
        turn = take_turn(sessions, ctx, spec, step).await?;
    }
}

pub(crate) fn record(spec: &SessionSpec, name: &str, text: &str) {
    let _ = std::fs::write(spec.record.join(name), text);
}

/// Records the prompt of `spec` in its record's file `name`, as its
/// stage's where it has one.
fn record_prompt(spec: &SessionSpec, name: &str) {
    if let Purpose::Stage(stage) = &spec.purpose {
        let _ = transcript::record_prompt_stage(&spec.record, name, stage);
    }
    record(spec, name, &spec.prompt);
}

pub(crate) async fn take_turn(
    sessions: &Sessions,
    ctx: SessionCtx<'_>,
    spec: &mut SessionSpec,
    mut next: NextTurn,
) -> Result<Turn, Failure> {
    let subject = purpose_name(&spec.purpose);
    let dir = spec.dir.clone();
    let ended = |end, log_tail: &str| -> Failure {
        Ended {
            end,
            log_tail: LogTail::session(&scrub(log_tail, &dir)),
        }
        .into()
    };
    let harness = sessions.harnesses.get(spec.model.harness()).clone();
    loop {
        let turn = match &next {
            NextTurn::Start => {
                record_prompt(spec, transcript::BRIEF);
                cancellable(ctx, harness.start(spec)).await?
            }
            NextTurn::Prompt { session } => {
                record_prompt(spec, &followup_name(&spec.record));
                cancellable(ctx, harness.resume(spec, session, &spec.prompt)).await?
            }
            NextTurn::Resume { session, prompt } => {
                record(spec, &followup_name(&spec.record), prompt);
                cancellable(ctx, harness.resume(spec, session, prompt)).await?
            }
        };
        let (limit, session) = match turn {
            Ok(turn) => return Ok(turn),
            Err(SessionError::UsageLimit { limit, session }) => (limit, session),
            Err(SessionError::NotInstalled(missing)) => {
                warn!(subject, %missing, "the harness is not installed");
                return Err(Ended::without_log(UnexpectedEnd::NotInstalled(missing)).into());
            }
            Err(SessionError::Infrastructure(reason)) => {
                return Err(infra(anyhow::anyhow!(reason)));
            }
            Err(SessionError::CannotContinue(reason)) => {
                warn!(subject, reason, "the harness cannot continue the session");
                return Err(infra(CannotContinue(reason).into()));
            }
            Err(SessionError::TimedOut { log_tail }) => {
                return Err(ended(timed_out(ctx.settings), &log_tail));
            }
            Err(SessionError::Errored {
                kind,
                result,
                log_tail,
            }) => {
                warn!(
                    subject,
                    kind, result, "the harness ended the session with an error"
                );
                return Err(ended(UnexpectedEnd::HarnessError { kind }, &log_tail));
            }
            Err(SessionError::NoResult { why, log_tail }) => {
                warn!(subject, why, "the harness stopped without a result");
                return Err(ended(UnexpectedEnd::NoResult, &log_tail));
            }
        };
        let resets_at = limit.resets_at;
        let now = sessions.clock.now();
        let until = limit.wait_until(now);
        warn!(subject, %resets_at, "session refused for the usage limit");
        info!(subject, %resets_at, %until, "waiting out the usage limit");
        let (waiting, line) = spec.waits.begin(now, Some(resets_at));
        append_event(&spec.record, &line)
            .context("writing the wait for the usage limit")
            .map_err(infra)?;
        cancellable(ctx, sessions.clock.sleep_until(until)).await?;
        append_event(&spec.record, &waiting.end(sessions.clock.now()))
            .context("writing the end of the wait for the usage limit")
            .map_err(infra)?;
        info!(subject, %resets_at, "usage limit reset; resuming the session");
        next = NextTurn::Resume {
            session: SessionRef::Id(session),
            prompt: prompts::usage_limit_reset(),
        };
    }
}

/// The output of `turn`, unless `ctx` is cancelled first.
async fn cancellable<T>(ctx: SessionCtx<'_>, turn: impl Future<Output = T>) -> Result<T, Failure> {
    tokio::select! {
        biased;
        () = ctx.cancel.cancelled() => Err(Failure::Cancelled),
        output = turn => Ok(output),
    }
}

fn followup_name(record: &Path) -> String {
    let n = (1..=usize::MAX)
        .find(|n| !record.join(transcript::followup_file(*n)).exists())
        .expect("a session has fewer follow-ups than numbers");
    transcript::followup_file(n)
}

/// Why a session's clone was not made.
enum Unmade {
    Cancelled,
    /// The session's deadline came first.
    TimedOut,
    Failed(anyhow::Error),
}

impl Unmade {
    /// The error the clone's entry shows: a failure's chain, redacted and
    /// with the clone's repository `repo`, once known, shown as `.`.
    fn shown(&self, redaction: &Redaction, repo: Option<&Path>) -> String {
        match self {
            Unmade::Cancelled => "cancelled".into(),
            Unmade::TimedOut => "timed out".into(),
            Unmade::Failed(error) => {
                let shown = redaction.apply(&format!("{error:#}"));
                match repo {
                    Some(repo) => scrub(&shown, repo),
                    None => shown,
                }
            }
        }
    }

    /// How the session ends.
    fn failure(self, settings: &SessionSettings) -> Failure {
        match self {
            Unmade::Cancelled => Failure::Cancelled,
            Unmade::TimedOut => Ended::without_log(timed_out(settings)).into(),
            Unmade::Failed(error) => infra(error.context("making the session's clone")),
        }
    }
}

/// The end of a session that reached the timeout `settings` give it.
fn timed_out(settings: &SessionSettings) -> UnexpectedEnd {
    UnexpectedEnd::TimedOut {
        after: settings.session_timeout.value,
        setting: settings.timeout_setting,
    }
}

/// When something that started `at` and took `duration` ended.
fn ended_after(at: Timestamp, duration: std::time::Duration) -> Timestamp {
    at + chrono::TimeDelta::from_std(duration).unwrap_or(chrono::TimeDelta::MAX)
}

/// Appends the `line` Linewright writes to the transcript of the session
/// whose record is `record`.
pub(crate) fn append_event(record: &Path, line: &str) -> Result<()> {
    let mut transcript = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(record.join(transcript::OUTPUT))
        .context("opening the session's transcript")?;
    writeln!(transcript, "{line}").context("writing to the session's transcript")
}

pub(crate) fn scrub(text: &str, dir: &Path) -> String {
    text.replace(&dir.to_string_lossy().into_owned(), ".")
}

/// A session opened in its clone, whose prompt is still to be filled.
pub(crate) struct Opened<'a> {
    settings: &'a SessionSettings,
    purpose: Purpose,
    pub(crate) record: PathBuf,
    attachments: Dir,
    report: Reporter,
    dir: PathBuf,
    scratch: PathBuf,
    gh: GhReach,
    /// Its waits for the usage limit, and when it times out, the making of
    /// its clone and its maintenance command included.
    waits: Waits,
    effort: Option<Effort>,
}

/// Opens the session of `purpose`, with its record and its attachments
/// directory, recorded in `ctx`'s records, then makes its clone of `branch`
/// and runs `check_out` on it, then runs its maintenance command. Making the
/// clone, `check_out` included, and the maintenance command count against the
/// session's timeout. Each is an entry in the session's transcript, its start
/// and end written there whether or not the agent starts, and the session's end
/// too when it fails once its record is made.
pub(crate) async fn open_session<'a, T>(
    sessions: &Sessions,
    ctx: SessionCtx<'a>,
    purpose: Purpose,
    branch: &str,
    check_out: impl AsyncFnOnce(&Path) -> Result<T>,
) -> Result<(Opened<'a>, Workspace, T), Failure> {
    let record = ctx
        .records
        .record_dir(&purpose, sessions.clock.now())
        .map_err(infra)?;
    let settings = ctx.settings;
    let effort = sessions.effort(settings);
    let report = ctx
        .records
        .session(&record, Ran::new(settings, effort))
        .await
        .map_err(infra)?;
    let waits = sessions.usage_limit.session(
        sessions.clock.clone(),
        settings.session_timeout.value,
        settings.model.value.harness(),
    );
    let opened = open_in(
        sessions,
        ctx,
        purpose,
        branch,
        check_out,
        Begun {
            record: record.clone(),
            report: report.clone(),
            waits: waits.clone(),
            effort,
        },
    )
    .await;
    if opened.is_err() {
        end(sessions, &record, &report, waits.deadline());
    }
    opened
}

/// A session recorded, with its deadline set, whose clone is still to be
/// made.
#[derive(Clone)]
struct Begun {
    record: PathBuf,
    report: Reporter,
    waits: Waits,
    /// The effort its program is given.
    effort: Option<Effort>,
}

/// [`open_session`], once it is [`Begun`].
async fn open_in<'a, T>(
    sessions: &Sessions,
    ctx: SessionCtx<'a>,
    purpose: Purpose,
    branch: &str,
    check_out: impl AsyncFnOnce(&Path) -> Result<T>,
    begun: Begun,
) -> Result<(Opened<'a>, Workspace, T), Failure> {
    let attachments = Dir::create(&begun.record)
        .context("creating the attachments directory")
        .map_err(infra)?;
    let (mut ws, checked_out) =
        make_clone(sessions, ctx, &purpose, branch, check_out, &begun).await?;
    maintain(sessions, ctx, &purpose, &begun, &mut ws).await?;
    let opened = Opened::new(sessions, ctx.settings, purpose, begun, attachments, &ws);
    Ok((opened, ws, checked_out))
}

/// Opens a session of a run's agent stage, of `purpose`: in `record`, the
/// record of the worker's session that it goes on in, or in a new record
/// where it is `None`; in the run's `clone`, made of `branch`, on the new
/// branch `new_branch` made from it where one is given, then the
/// maintenance command run in it, where the run has none yet. The session's
/// timeout counts from `counted`, what it counted in the worker's earlier
/// stages. Making the clone and the maintenance command count against it,
/// and are entries in the session's transcript; the session's end is written
/// there too when it fails before its agent starts.
pub(crate) async fn open_in_run<'a>(
    sessions: &Sessions,
    ctx: SessionCtx<'a>,
    purpose: Purpose,
    record: Option<PathBuf>,
    clone: &mut Option<Workspace>,
    (branch, new_branch): (&str, Option<&str>),
    counted: Duration,
) -> Result<Opened<'a>, Failure> {
    let record = match record {
        Some(record) => record,
        None => ctx
            .records
            .record_dir(&purpose, sessions.clock.now())
            .map_err(infra)?,
    };
    let settings = ctx.settings;
    let effort = sessions.effort(settings);
    let report = ctx
        .records
        .session(&record, Ran::new(settings, effort))
        .await
        .map_err(infra)?;
    let waits = sessions.usage_limit.session(
        sessions.clock.clone(),
        settings.session_timeout.value.saturating_sub(counted),
        settings.model.value.harness(),
    );
    let begun = Begun {
        record: record.clone(),
        report: report.clone(),
        waits: waits.clone(),
        effort,
    };
    let opened = async {
        let attachments = Dir::create(&begun.record)
            .context("creating the attachments directory")
            .map_err(infra)?;
        let ws = match clone {
            Some(ws) => ws,
            None => {
                let (mut ws, ()) = make_clone(
                    sessions,
                    ctx,
                    &purpose,
                    branch,
                    async |dir: &Path| {
                        if let Some(new_branch) = new_branch {
                            git::git(dir, &["checkout", "--quiet", "-b", new_branch]).await?;
                        }
                        Ok(())
                    },
                    &begun,
                )
                .await?;
                let maintained = maintain(sessions, ctx, &purpose, &begun, &mut ws).await;
                let ws = clone.insert(ws);
                maintained?;
                ws
            }
        };
        Ok(Opened::new(
            sessions,
            settings,
            purpose,
            begun.clone(),
            attachments,
            ws,
        ))
    }
    .await;
    if opened.is_err() {
        end(sessions, &record, &report, waits.deadline());
    }
    opened
}

/// Makes a clone of `branch` for the session of `purpose` that is [`Begun`],
/// and runs `check_out` on it, until the session's deadline: an entry in the
/// session's transcript, its start and end written there either way.
async fn make_clone<T>(
    sessions: &Sessions,
    ctx: SessionCtx<'_>,
    purpose: &Purpose,
    branch: &str,
    check_out: impl AsyncFnOnce(&Path) -> Result<T>,
    begun: &Begun,
) -> Result<(Workspace, T), Failure> {
    let Begun { record, waits, .. } = begun;
    let started_at = sessions.clock.now();
    let started = sessions.clock.instant();
    append_event(record, &transcript::clone_started(started_at))
        .context("writing the clone's start")
        .map_err(infra)?;
    let mut repo = None;
    let making = async {
        let clone_dir = Workspace::clone_dir(sessions, purpose).await?;
        repo = Some(Workspace::repo_in(clone_dir.path()));
        let ws = Workspace::make(sessions, clone_dir, branch).await?;
        let checked_out = check_out(&ws.dir).await?;
        Ok::<_, anyhow::Error>((ws, checked_out))
    };
    let made = tokio::select! {
        biased;
        () = ctx.cancel.cancelled() => Err(Unmade::Cancelled),
        () = waits.deadline().reached() => Err(Unmade::TimedOut),
        made = making => made.map_err(Unmade::Failed),
    };
    let duration = sessions.clock.instant() - started;
    let error = made
        .as_ref()
        .err()
        .map(|unmade| unmade.shown(sessions.secrets.redaction(), repo.as_deref()));
    let ended = append_event(
        record,
        &transcript::clone_ended(
            ended_after(started_at, duration),
            duration.as_secs_f64(),
            error.as_deref(),
        ),
    )
    .context("writing the clone's end");
    match made {
        Ok(made) => {
            ended.map_err(infra)?;
            Ok(made)
        }
        Err(unmade) => {
            if let Err(unrecorded) = ended {
                warn!(
                    error = format!("{unrecorded:#}"),
                    "the clone's end is not recorded"
                );
            }
            Err(unmade.failure(ctx.settings))
        }
    }
}

/// Runs the maintenance command, if any, of the session of `purpose` that is
/// [`Begun`], in `ws`, which was just made.
async fn maintain(
    sessions: &Sessions,
    ctx: SessionCtx<'_>,
    purpose: &Purpose,
    begun: &Begun,
    ws: &mut Workspace,
) -> Result<(), Failure> {
    if let Maintenance::Command(command) = &ctx.settings.maintenance.value {
        run_maintenance(sessions, ctx, purpose, command, begun, ws).await?;
    }
    Ok(())
}

/// Runs the maintenance `command` of the session of `purpose` in `ws`, which
/// keeps what it leaves running, until the deadline of the session `begun`,
/// with its start and end in the session's transcript and its output beside
/// it. It fails as the session would end.
async fn run_maintenance(
    sessions: &Sessions,
    ctx: SessionCtx<'_>,
    purpose: &Purpose,
    command: &MaintenanceCommand,
    begun: &Begun,
    ws: &mut Workspace,
) -> Result<(), Failure> {
    let (record, deadline) = (&begun.record, begun.waits.deadline());
    let settings = ctx.settings;
    let redaction = sessions.secrets.redaction();
    let started_at = sessions.clock.now();
    append_event(
        record,
        &transcript::maintenance_started(started_at, &redaction.apply(command.as_str())),
    )
    .context("writing the maintenance command's start")
    .map_err(infra)?;
    let request = bash_command::Request {
        command: command.as_str(),
        dir: &ws.dir,
        environment: sessions
            .harnesses
            .get(settings.model.value.harness())
            .environment(
                &settings.environment,
                &ws.scratch,
                begun.effort,
                &sessions.gh,
            ),
        deadline: Box::pin(deadline.reached()),
        clock: sessions.clock.as_ref(),
        log: &record.join(transcript::MAINTENANCE_OUTPUT),
    };
    let (ran, leftovers) =
        bash_command::run(&sessions.bash, request, redaction, ctx.cancel.cancelled())
            .await
            .context("running the maintenance command")
            .map_err(infra)?;
    ws.leftovers = Some(leftovers);
    append_event(
        record,
        &transcript::maintenance_ended(
            ended_after(started_at, ran.duration),
            ran.status,
            ran.duration.as_secs_f64(),
        ),
    )
    .context("writing the maintenance command's end")
    .map_err(infra)?;
    match after_maintenance(ran.status) {
        AfterMaintenance::GoesOn => Ok(()),
        AfterMaintenance::GoesOnPastAFailure => {
            warn!(
                subject = purpose_name(purpose),
                status = ran.status.account(),
                "the maintenance command failed; going on to the agent"
            );
            Ok(())
        }
        AfterMaintenance::TimesOut => Err(Ended {
            end: timed_out(settings),
            log_tail: LogTail::maintenance(&scrub(&ran.output, &ws.dir)),
        }
        .into()),
        AfterMaintenance::Cancelled => Err(Failure::Cancelled),
    }
}

/// How a session goes on after its maintenance command.
#[derive(Debug, PartialEq, Eq)]
pub enum AfterMaintenance {
    /// To the agent's first prompt.
    GoesOn,
    /// To the agent's first prompt all the same.
    GoesOnPastAFailure,
    /// It times out: the command was still running at its deadline.
    TimesOut,
    Cancelled,
}

/// How a session goes on after its maintenance command ended as `status`.
pub fn after_maintenance(status: MaintenanceStatus) -> AfterMaintenance {
    match status {
        MaintenanceStatus::Exited(0) => AfterMaintenance::GoesOn,
        MaintenanceStatus::Exited(_) | MaintenanceStatus::Signalled(_) => {
            AfterMaintenance::GoesOnPastAFailure
        }
        MaintenanceStatus::TimedOut => AfterMaintenance::TimesOut,
        MaintenanceStatus::Cancelled => AfterMaintenance::Cancelled,
    }
}

impl<'a> Opened<'a> {
    /// The session that is [`Begun`], with its `attachments` directory, in
    /// `ws`.
    fn new(
        sessions: &Sessions,
        settings: &'a SessionSettings,
        purpose: Purpose,
        begun: Begun,
        attachments: Dir,
        ws: &Workspace,
    ) -> Opened<'a> {
        Opened {
            settings,
            purpose,
            record: begun.record,
            attachments,
            report: begun.report,
            dir: ws.dir.clone(),
            scratch: ws.scratch.clone(),
            gh: sessions.gh.clone(),
            waits: begun.waits,
            effort: begun.effort,
        }
    }

    /// `failure`, with the session's end written to its transcript: the
    /// session ends before its agent starts.
    pub(crate) fn ended(&self, sessions: &Sessions, failure: Failure) -> Failure {
        self.end(sessions);
        failure
    }

    /// Ends the session before its agent starts.
    pub(crate) fn end(&self, sessions: &Sessions) {
        end(sessions, &self.record, &self.report, self.waits.deadline());
    }

    /// The session, of a new ID, sent the `prompt` made for its attachments
    /// directory, and that directory.
    pub(crate) fn spec(self, prompt: impl FnOnce(&Path) -> String) -> (SessionSpec, Dir) {
        self.spec_of(uuid::Uuid::new_v4().to_string(), prompt)
    }

    /// As [`Opened::spec`], of the session of ID `session`.
    pub(crate) fn spec_of(
        self,
        session: String,
        prompt: impl FnOnce(&Path) -> String,
    ) -> (SessionSpec, Dir) {
        let Opened {
            settings,
            purpose,
            record,
            attachments,
            report,
            dir,
            scratch,
            gh,
            waits,
            effort,
        } = self;
        let spec = SessionSpec {
            session,
            record,
            attachments: attachments.path().to_path_buf(),
            prompt: prompt(attachments.path()),
            purpose,
            dir,
            scratch,
            model: settings.model.value.clone(),
            effort,
            environment: settings.environment.clone(),
            gh,
            waits,
            report,
        };
        (spec, attachments)
    }
}

/// Locks `mutex`, even if a panic poisoned it: what it holds is set whole,
/// so what a panic left is still sound.
pub(crate) fn lock_set_whole<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reasons(first: &str, rest: &[&str]) -> NonEmpty<String> {
        NonEmpty::new(
            first.to_string(),
            rest.iter().map(ToString::to_string).collect(),
        )
    }

    #[test_log::test]
    fn a_sessions_log_tail_is_its_last_40_lines() {
        let log: Vec<String> = (1..=60).map(|line| format!("line {line}")).collect();

        let tail = LogTail::session(&log.join("\n")).unwrap();

        assert_eq!(tail.text(), log[20..].join("\n"));
    }

    #[test_log::test]
    fn a_session_is_sent_back_as_often_as_allowed_and_then_ends_with_its_last_results_reasons() {
        let mut send_backs = SendBacks::new(2);

        let first = send_backs.send_back(&reasons("it is not a JSON object alone", &[]));
        let second = send_backs.send_back(&reasons(
            "`/outputs`: \"none\" is not of type \"array\"",
            &[],
        ));
        let third = send_backs.send_back(&reasons(
            "no `create_issue` of the result has the `temporary_id` `lw_abc`",
            &["`/leak`: \"calls\" is a required property"],
        ));

        assert_eq!(
            first,
            Ok(
                "Your final message could not be used: it is not a JSON object alone\n\n\
                Answer again with only the result JSON object.\n"
                    .to_string()
            )
        );
        assert_eq!(
            second,
            Ok("Your final message could not be used: `/outputs`: \"none\" is not of type \"array\"\n\n\
                Answer again with only the result JSON object.\n"
                .to_string())
        );
        assert_eq!(
            third,
            Err(UnexpectedEnd::NotAccepted {
                why: "no `create_issue` of the result has the `temporary_id` `lw_abc`; \
                      `/leak`: \"calls\" is a required property"
                    .to_string()
            })
        );
    }

    #[test_log::test]
    fn with_no_retries_the_first_result_not_accepted_ends_the_session() {
        let mut send_backs = SendBacks::new(0);

        assert_eq!(
            send_backs.send_back(&reasons("it is not a JSON object alone", &[])),
            Err(UnexpectedEnd::NotAccepted {
                why: "it is not a JSON object alone".to_string()
            })
        );
    }
}
