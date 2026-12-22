//! Scoring a trial's output against the criteria of its task, in a
//! session of the scorer's own.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use tracing::{error, warn};

use super::{
    COMMITS, OUTCOME, OwnDir, SessionSpent, Setting, TASK, Under, Unrun, WRITES, in_own_dir,
    write_build, write_whole_new,
};
use crate::benchmarks::ScoreFigures;
use crate::cost::SessionCost;
use crate::domain::Timestamp;
use crate::engine::Next;
use crate::factory::FactoryConfig;
use crate::git;
use crate::harness::{Harnesses, NextTurn, Purpose, Reporter};
use crate::logs::{Followed, FollowedSession, SessionOf};
use crate::prompts::{self, Facts};
use crate::repo_files::{self, RepoLayer};
use crate::results::{self, Correctness, Leak, ParseError, ScorerResult};
use crate::runs::{Ending, OutcomeName, Ran, RunId, SessionReports, State, UnexpectedEnd};
use crate::session::{
    self, Beside, Cancellation, Ended, Failure, LogTail, RecordsSessions, SessionCtx, Sessions,
    converse, infra, lock_set_whole, open_session, parse_retry, retries_infrastructure_failure,
};
use crate::store::Blob;
use crate::task::Task;
use crate::work_settings::SessionSettings;
use crate::{COMMAND, version_and_commit};

mod copy;

pub use copy::TrialCopy;

/// The part of an output that holds its score.
pub const SCORE: &str = "score.json";

/// How a trial's run ended, of the endings a scorer scores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scoreable {
    Done,
    /// It came to a wait.
    Waiting,
}

/// The output of a trial that a scorer can score: its run ended done or
/// came to a wait, and it was run from the task it is scored against.
#[derive(Clone, Debug)]
pub struct ScoreableTrial {
    /// Absolute.
    dir: PathBuf,
    outcome: Scoreable,
    /// The branch of the trial's last push that its commits hold, if any.
    pushed: Option<String>,
}

/// Why an output cannot be scored.
#[derive(Debug, thiserror::Error)]
pub enum ScoreRefusal {
    #[error("the output's directory cannot be used: {0}")]
    Unusable(std::io::Error),
    #[error("the output has no `{OUTCOME}` part")]
    NoOutcome,
    #[error(
        "the trial's outcome is `{0}`: only a trial whose run ended done or came to a wait is scored"
    )]
    Outcome(String),
    #[error("the output has no `{TASK}` part, which names the run its task was captured from")]
    NoTask,
    #[error("the output's `{TASK}` part names the run {named}, not {task}, the run of the task")]
    OtherRun { named: String, task: RunId },
    #[error("the output's `{part}` part cannot be read: {error}")]
    Unreadable { part: &'static str, error: String },
    #[error("the output already holds a score, `{SCORE}`")]
    Scored,
}

impl ScoreableTrial {
    /// The output in `dir`, run from `task`.
    ///
    /// # Errors
    ///
    /// When the output's outcome is missing or other than done or waiting,
    /// its `task` part is missing or names a run other than `task`'s,
    /// it holds a score, or a part cannot be read.
    pub async fn open(dir: &Path, task: &Task) -> Result<ScoreableTrial, ScoreRefusal> {
        let dir = std::path::absolute(dir).map_err(ScoreRefusal::Unusable)?;
        let ended = read_part(&dir, OUTCOME)?.ok_or(ScoreRefusal::NoOutcome)?;
        let outcome = match serde_json::from_value(serde_json::Value::String(ended.clone())) {
            Ok(OutcomeName::Ended(Ending::Done)) => Scoreable::Done,
            Ok(OutcomeName::Ended(Ending::Waiting)) => Scoreable::Waiting,
            Ok(_) | Err(_) => return Err(ScoreRefusal::Outcome(ended)),
        };
        let named = read_part(&dir, TASK)?.ok_or(ScoreRefusal::NoTask)?;
        if named.parse::<RunId>() != Ok(task.run()) {
            return Err(ScoreRefusal::OtherRun {
                named,
                task: task.run(),
            });
        }
        match std::fs::symlink_metadata(dir.join(SCORE)) {
            Ok(_) => return Err(ScoreRefusal::Scored),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(ScoreRefusal::Unreadable {
                    part: SCORE,
                    error: e.to_string(),
                });
            }
        }
        let unreadable = |error: anyhow::Error| ScoreRefusal::Unreadable {
            part: WRITES,
            error: format!("{error:#}"),
        };
        let mut pushed = None;
        for branch in pushes(&dir.join(WRITES))
            .map_err(unreadable)?
            .into_iter()
            .rev()
        {
            if holds(&dir.join(COMMITS), &branch).await {
                pushed = Some(branch);
                break;
            }
        }
        Ok(ScoreableTrial {
            dir,
            outcome,
            pushed,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn outcome(&self) -> Scoreable {
        self.outcome
    }
}

/// The text of the output's part `name`, its trailing white space trimmed,
/// or `None` when there is none.
fn read_part(dir: &Path, name: &'static str) -> Result<Option<String>, ScoreRefusal> {
    match std::fs::read_to_string(dir.join(name)) {
        Ok(text) => Ok(Some(text.trim_end().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ScoreRefusal::Unreadable {
            part: name,
            error: e.to_string(),
        }),
    }
}

/// A push, as the writes keep it.
#[derive(Deserialize)]
struct Push {
    branch: String,
}

/// The branch of each push kept in the writes in `writes`, in the order
/// they were made.
fn pushes(writes: &Path) -> Result<Vec<String>> {
    let entries = match std::fs::read_dir(writes) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut pushes = vec![];
    for entry in entries {
        let name = entry?.file_name().to_string_lossy().into_owned();
        let number = name
            .strip_suffix("-push.json")
            .and_then(|number| number.parse::<u32>().ok());
        if let Some(number) = number {
            pushes.push((number, name));
        }
    }
    pushes.sort();
    pushes
        .into_iter()
        .map(|(_, name)| {
            let text = std::fs::read_to_string(writes.join(&name))?;
            let push: Push = serde_json::from_str(&text).with_context(|| name.clone())?;
            Ok(push.branch)
        })
        .collect()
}

/// Whether the bare repository `repository` holds `branch`: a push the
/// writes keep is kept before it is made, and it may then have failed.
async fn holds(repository: &Path, branch: &str) -> bool {
    git::git(
        repository,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .await
    .is_ok()
}

/// The record of a scorer's session: its directory under the output's
/// `scorer/`, and what the session ran with and what it cost once it is
/// opened. It is removed when dropped, unless the score that names it
/// is kept.
#[derive(Debug)]
pub struct ScorerRecord {
    /// Absolute.
    dir: PathBuf,
    /// Relative to the output.
    relative: PathBuf,
    /// When it was made, to the second, as its name gives it: its session
    /// starts then.
    started_at: Timestamp,
    session: Arc<Mutex<Option<SessionReports>>>,
    kept: bool,
}

impl ScorerRecord {
    /// A new, empty directory for the record of a scorer of `scoreable`,
    /// made `now`.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made.
    pub fn make(scoreable: &ScoreableTrial, now: Timestamp) -> Result<ScorerRecord> {
        let dir = session::new_record_dir(&scoreable.dir, &Purpose::Scorer, now)
            .context("making the record of the scorer's session")?;
        let relative = dir
            .strip_prefix(&scoreable.dir)
            .context("the scorer's record is in the output")?
            .to_path_buf();
        Ok(ScorerRecord {
            started_at: session::record_made(&dir).unwrap_or(now),
            dir,
            relative,
            session: Arc::default(),
            kept: false,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// What the scorer's session spends, readable once the record is gone.
    pub fn spent(&self) -> ScorerSpent {
        ScorerSpent {
            started_at: self.started_at,
            session: self.session.clone(),
        }
    }

    /// Empties the record for the session's retry.
    fn restart(&self) -> Result<()> {
        std::fs::remove_dir_all(&self.dir)
            .and_then(|()| std::fs::create_dir(&self.dir))
            .context("emptying the record of the scorer's session")
    }
}

impl Drop for ScorerRecord {
    fn drop(&mut self) {
        if !self.kept {
            discard(&self.dir);
        }
    }
}

/// What a scorer's session spent, as its record reports it.
#[derive(Clone, Debug)]
pub struct ScorerSpent {
    started_at: Timestamp,
    session: Arc<Mutex<Option<SessionReports>>>,
}

impl ScorerSpent {
    /// The session, starting when its record was made, with what it cost
    /// so far: `None` before it opened, or once its score took it.
    pub fn session(&self) -> Option<SessionSpent> {
        lock_set_whole(&self.session)
            .as_ref()
            .map(|session| SessionSpent {
                started_at: self.started_at,
                money: session.cost().usd(),
            })
    }
}

/// What a benchmark run's results need of the score the output in `dir`
/// holds, if it holds one.
///
/// # Errors
///
/// When it cannot be read, or does not read as a score.
pub fn kept(dir: &Path) -> Result<Option<ScoreFigures>> {
    read(dir)?
        .map(|kept| {
            let record = dir.join(&kept.session.record);
            Ok(ScoreFigures {
                correctness: kept.correctness.verdict,
                leak: kept.leak.found(),
                scorer: SessionSpent {
                    started_at: record_started(&record)?,
                    money: kept.session.cost.usd(),
                },
            })
        })
        .transpose()
}

/// A score the output in a directory holds, as it reads.
#[derive(Debug, Deserialize)]
pub struct KeptScore {
    pub correctness: Correctness,
    pub leak: Leak,
    session: KeptScorerSession,
}

#[derive(Debug, Deserialize)]
struct KeptScorerSession {
    record: PathBuf,
    #[serde(flatten)]
    ran: Ran,
    cost: SessionCost,
}

/// The score the output in `dir` holds, if it holds one.
///
/// # Errors
///
/// When it cannot be read, or does not read as a score.
pub fn read(dir: &Path) -> Result<Option<KeptScore>> {
    let path = dir.join(SCORE);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    serde_json::from_str(&text)
        .map(Some)
        .with_context(|| format!("reading {}", path.display()))
}

/// The scorer of the output in `dir` as its transcript follows it, as a run
/// `id` of one session: ended once the output holds its score, and in
/// flight, working in its session, while it holds none and the scorer's
/// record is there. `None` when there is neither.
///
/// # Errors
///
/// When the score or the scorers' directory cannot be read.
pub fn followed(dir: &Path, id: &RunId) -> Result<Option<Followed>> {
    let modified = |path: &Path| -> Result<Timestamp> {
        let at = std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .with_context(|| format!("reading {}", path.display()))?;
        Ok(at.into())
    };
    if let Some(kept) = read(dir)? {
        let record = dir.join(&kept.session.record);
        return Ok(Some(Followed {
            id: *id,
            started_at: record_started(&record)?,
            state: State::Done {
                at: modified(&dir.join(SCORE))?,
            },
            sessions: vec![FollowedSession {
                dir: record,
                of: SessionOf::Scorer {
                    ran: Some(kept.session.ran),
                },
            }],
        }));
    }
    let scorers = dir.join(session::purpose_name(&Purpose::Scorer));
    let entries = match std::fs::read_dir(&scorers) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", scorers.display())),
    };
    let mut records = Vec::new();
    for entry in entries {
        let path = entry
            .with_context(|| format!("reading {}", scorers.display()))?
            .path();
        if path.is_dir() {
            records.push(path);
        }
    }
    records.sort();
    let Some(record) = records.pop() else {
        return Ok(None);
    };
    Ok(Some(Followed {
        id: *id,
        started_at: record_started(&record)?,
        state: State::Working { session: Some(1) },
        sessions: vec![FollowedSession {
            dir: record,
            of: SessionOf::Scorer { ran: None },
        }],
    }))
}

/// When the scorer whose record is in `dir` started: as the record's name
/// gives it ([`session::new_record_dir`]), else when the record was last
/// modified.
///
/// # Errors
///
/// When the record's name gives no time and the record cannot be read.
fn record_started(dir: &Path) -> Result<Timestamp> {
    if let Some(at) = session::record_made(dir) {
        return Ok(at);
    }
    let at = std::fs::metadata(dir)
        .and_then(|metadata| metadata.modified())
        .with_context(|| format!("reading {}", dir.display()))?;
    Ok(at.into())
}

/// Removes the records of scorers of `scoreable` that kept no score, such
/// as one a stop left behind.
pub fn discard_unkept(scoreable: &ScoreableTrial) {
    let scorers = scoreable.dir.join(session::purpose_name(&Purpose::Scorer));
    match std::fs::remove_dir_all(&scorers) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            warn!(dir = %scorers.display(), error = %e, "removing the scorers' records failed");
        }
        _ => {}
    }
}

/// Removes the scorer's record in `dir`, and the output's `scorer/` with it
/// when that holds no other, logging when it cannot.
fn discard(dir: &Path) {
    let mut removed = std::fs::remove_dir_all(dir);
    for _ in 0..2 {
        match &removed {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                removed = std::fs::remove_dir_all(dir);
            }
            _ => break,
        }
    }
    match removed {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            warn!(dir = %dir.display(), error = %e, "removing the scorer's record failed");
        }
        _ => {
            if let Some(scorers) = dir.parent() {
                let _ = std::fs::remove_dir(scorers);
            }
        }
    }
}

/// The scorer's one session is recorded in the record's directory, and what
/// it ran with and what it cost are kept for its score, as the run's
/// record keeps a session's.
#[async_trait::async_trait]
impl RecordsSessions for ScorerRecord {
    fn record_dir(&self, _purpose: &Purpose, _now: Timestamp) -> Result<PathBuf> {
        Ok(self.dir.clone())
    }

    async fn session(&self, _dir: &Path, settings: &SessionSettings) -> Result<Reporter> {
        *lock_set_whole(&self.session) = Some(SessionReports::new(Ran::new(settings)));
        let (reported, ended) = (self.session.clone(), self.session.clone());
        Ok(Reporter::new(move |report| {
            if let Some(session) = lock_set_whole(&reported).as_mut() {
                session.reported(report);
            }
        })
        .ending(move |time| {
            if let Some(session) = lock_set_whole(&ended).as_mut() {
                session.ended(time);
            }
        }))
    }
}

/// What a scorer decided about a trial, made only from its accepted
/// result. Kept as `score.json` in the output, its record with it.
#[derive(Debug, Serialize)]
pub struct Score {
    correctness: Correctness,
    leak: Leak,
    session: ScorerSession,
    /// The version of Linewright that ran the scorer.
    linewright: String,
    #[serde(skip)]
    record: ScorerRecord,
}

/// The scorer's session: where its record is, relative to the output, what
/// it ran with and what it cost.
#[derive(Debug, Serialize)]
struct ScorerSession {
    record: PathBuf,
    #[serde(flatten)]
    ran: Ran,
    cost: SessionCost,
}

impl Score {
    /// What a benchmark run's results need of it.
    pub fn figures(&self) -> ScoreFigures {
        ScoreFigures {
            correctness: self.correctness.verdict,
            leak: self.leak.found(),
            scorer: SessionSpent {
                started_at: self.record.started_at,
                money: self.session.cost.usd(),
            },
        }
    }
}

/// Why a scorer made no score: every reason but the signal, which ends the
/// command before it has one. `Display` gives the reason.
#[derive(Debug)]
pub enum Unscored {
    GaveUp(String),
    /// Its session ended unexpectedly.
    Ended(Ended),
    /// The build of its environment failed: the tail of the build's log, if
    /// its setup command ran.
    BuildFailed {
        log_tail: Option<LogTail>,
    },
    /// Its score could not be written: what the file system gave.
    NotKept(std::io::Error),
    /// Any other cause, but a cancel or a restart. Shown without its cause,
    /// which [`Unscored::told`] logs.
    Unexpected(anyhow::Error),
    /// Its session was cancelled, by a cancel or a restart, whose trial
    /// never shows why its scorer made no score. Worded as `Unexpected`,
    /// and not logged.
    Cancelled,
}

impl Unscored {
    /// The words to report, the cause of an [`Unscored::Unexpected`]
    /// logged first.
    pub fn told(self) -> String {
        if let Unscored::Unexpected(cause) = &self {
            error!(
                error = format!("{cause:#}"),
                "the scorer stopped unexpectedly"
            );
        }
        self.to_string()
    }
}

impl fmt::Display for Unscored {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unscored::GaveUp(reason) => write!(f, "The scorer gave up: {reason}"),
            Unscored::Ended(Ended { end, log_tail }) => {
                write!(f, "The scorer's session ended without a score: {end}")?;
                match log_tail {
                    Some(tail) => write!(f, "\n\n{}", tail.text()),
                    None => Ok(()),
                }
            }
            Unscored::BuildFailed { log_tail } => {
                write!(f, "The scorer's environment could not be built.")?;
                match log_tail {
                    Some(tail) => write!(f, "\n\n{}", tail.text()),
                    None => Ok(()),
                }
            }
            Unscored::NotKept(error) => write!(f, "The score could not be kept: {error}"),
            Unscored::Unexpected(_) | Unscored::Cancelled => {
                write!(f, "The scorer stopped unexpectedly.")
            }
        }
    }
}

impl std::error::Error for Unscored {}

impl From<Failure> for Unscored {
    fn from(failure: Failure) -> Unscored {
        match failure {
            Failure::Ended(ended) => Unscored::Ended(ended),
            Failure::Infrastructure(error) => Unscored::Unexpected(error),
            Failure::Cancelled => Unscored::Cancelled,
        }
    }
}

/// What a scorer of a trial of `task`, with `config`, does first: a session
/// on the harness of the model that the `scorer` mapping resolves to, with
/// the settings of `config.yaml` on the task's default branch; no session
/// where that file cannot be used, which fails the scorer as it prepares.
/// `None` where the task's repository cannot be read now.
pub async fn first_session(task: &Task, config: &FactoryConfig) -> Option<Next> {
    let default_branch = &task.properties().settings.default_branch;
    let head = task.heads().get(default_branch)?;
    let read = git::object(
        task.repository(),
        &format!("{}:{}", head.as_str(), repo_files::CONFIG),
    )
    .await
    .ok()?;
    let files = read
        .map(|(_, bytes)| {
            let blob = String::from_utf8(bytes).map_or(Blob::Binary, Blob::Text);
            (repo_files::CONFIG.to_string(), blob)
        })
        .into_iter()
        .collect();
    let repo = RepoLayer::parse(files);
    if !repo.unusable.is_empty() {
        return Some(Next::NoSession);
    }
    let resolved = config
        .work
        .for_scorer(&config.scorer, &repo.settings, &config.operator_env);
    Some(Next::Session(resolved.model.value.harness()))
}

/// Runs a scorer of `scoreable`, the output of a trial of `task`, with
/// `config` and `harnesses`, in the setting a trial of `task` has, its
/// session recorded in `record`. Its clone has the branch the trial
/// pushed last checked out, from the output's commits, or the task's
/// default branch when it pushed none. A session that fails on its
/// infrastructure is retried once, as a stage's is. `under` cancels the
/// scorer's session, and says what it does at the usage limit.
///
/// # Errors
///
/// When the scorer gives up, its session fails, times out or ends with no
/// result accepted, the usage limit is reached, or the setting cannot be
/// prepared. The record is removed then, and a failure's error is redacted.
pub async fn run(
    task: &Task,
    scoreable: &ScoreableTrial,
    record: ScorerRecord,
    harnesses: Harnesses,
    config: FactoryConfig,
    under: &Under,
) -> Result<Score, Unscored> {
    let redaction = config.secrets.redaction().clone();
    let version = version_and_commit(config.commit);
    let (work_dir, winding_up) = (config.work_dir.clone(), config.winding_up.clone());
    let scored = in_own_dir(&work_dir, winding_up, "scorer", async |own| {
        scorer_in(task, scoreable, &record, harnesses, &config, under, own).await
    })
    .await
    .map_err(Unscored::Unexpected)
    .flatten()
    .map_err(|unscored| match unscored {
        Unscored::Unexpected(error) => {
            Unscored::Unexpected(anyhow!(redaction.apply(&format!("{error:#}"))))
        }
        unscored @ (Unscored::GaveUp(_)
        | Unscored::Ended(_)
        | Unscored::BuildFailed { .. }
        | Unscored::NotKept(_)
        | Unscored::Cancelled) => unscored,
    })?;
    let (correctness, leak) = scored;
    let session = lock_set_whole(&record.session)
        .take()
        .ok_or_else(|| Unscored::Unexpected(anyhow!("the scorer's session is not recorded")))?;
    Ok(Score {
        correctness,
        leak,
        session: ScorerSession {
            record: record.relative.clone(),
            ran: session.ran().clone(),
            cost: session.cost(),
        },
        linewright: format!("{COMMAND} {version}"),
        record,
    })
}

/// [`run`], in the scorer's own directory `own`.
async fn scorer_in(
    task: &Task,
    scoreable: &ScoreableTrial,
    record: &ScorerRecord,
    harnesses: Harnesses,
    config: &FactoryConfig,
    under: &Under,
    own: OwnDir<'_>,
) -> Result<(Correctness, Leak), Unscored> {
    let repository = own.path.join(COMMITS);
    let built = Mutex::new(None);
    let prepared = Setting::prepare(
        task,
        config,
        &under.clock,
        &own.path.join("store"),
        &repository,
        |build| {
            *lock_set_whole(&built) = Some(build.clone());
            Ok(())
        },
    )
    .await;
    let built = lock_set_whole(&built).take();
    let setting = match (prepared, built) {
        (Ok(setting), built) => {
            if let Some(build) = built {
                write_build(record.dir(), &build)
                    .context("writing the build's output")
                    .map_err(Unscored::Unexpected)?;
            }
            setting
        }
        (Err(Unrun::BuildFailed(failed)), _) => {
            warn!(
                why = failed.why,
                "the build of the scorer's environment failed"
            );
            return Err(Unscored::BuildFailed {
                log_tail: failed
                    .output
                    .and_then(|build| LogTail::maintenance(&build.output)),
            });
        }
        (Err(Unrun::Refused(refused)), _) => return Err(Unscored::Unexpected(refused.into())),
        (Err(Unrun::Failed(e)), built) => {
            if let Some(build) = built {
                error!(
                    output = build.output,
                    "the build of the scorer's environment"
                );
            }
            return Err(Unscored::Unexpected(e));
        }
    };
    if let Some(branch) = &scoreable.pushed {
        fetch_pushed(&repository, &scoreable.dir.join(COMMITS), branch)
            .await
            .map_err(Unscored::Unexpected)?;
    }
    let sessions = setting.sessions(
        task,
        setting.store.clone(),
        harnesses,
        config,
        own.clones(),
        &under.usage_limit,
    );
    let resolved =
        config
            .work
            .for_scorer(&config.scorer, &setting.repo.settings, &config.operator_env);
    let given = config
        .linewright_env
        .given(&resolved.session_env, resolved.model.value.harness());
    let settings = resolved.settings(given);
    let mut retries = 0;
    let result = loop {
        match session(task, scoreable, record, &sessions, &settings, &under.cancel).await {
            Err(Failure::Infrastructure(error)) if retries_infrastructure_failure(retries) => {
                retries += 1;
                let error = config.secrets.redaction().apply(&format!("{error:#}"));
                warn!(
                    error,
                    "the scorer's session failed on its infrastructure; retrying once"
                );
                record.restart().map_err(Unscored::Unexpected)?;
            }
            Err(Failure::Infrastructure(error)) => {
                let error = config.secrets.redaction().apply(&format!("{error:#}"));
                let end = UnexpectedEnd::Infrastructure { error };
                return Err(Unscored::Ended(Ended::without_log(end)));
            }
            ended => break ended?,
        }
    };
    drop(setting);
    match result {
        ScorerResult::Scored { correctness, leak } => Ok((correctness, leak)),
        ScorerResult::GaveUp { reason } => Err(Unscored::GaveUp(reason)),
    }
}

/// The scorer's session in `sessions`, recorded in `record`, on what the
/// trial left, cancelled by `cancel`: sent the filled `prompts/scorer.md`,
/// until its result is accepted.
async fn session(
    task: &Task,
    scoreable: &ScoreableTrial,
    record: &ScorerRecord,
    sessions: &Sessions,
    settings: &SessionSettings,
    cancel: &Cancellation,
) -> Result<ScorerResult, Failure> {
    let ctx = SessionCtx {
        settings,
        cancel,
        records: record,
    };
    let branch = scoreable
        .pushed
        .as_deref()
        .unwrap_or(&sessions.default_branch);
    let (opened, ws, ()) =
        open_session(sessions, ctx, Purpose::Scorer, branch, async |_| Ok(())).await?;
    let copying = async { TrialCopy::make(scoreable, &ws.make_beside(Beside::Trial)?).await };
    let copy = copying
        .await
        .context("copying the trial for the scorer")
        .map_err(|error| opened.ended(sessions, infra(error)))?;
    let repo = &task.properties().settings;
    let target = task.target().words();
    let (mut spec, _attachments) = opened.spec(|attachments| {
        prompts::scorer(
            &Facts {
                repo: &repo.repo,
                default_branch: &sessions.default_branch,
                attachments,
            },
            &target,
            task.criteria().as_str(),
            &copy,
            &results::scorer_schema(),
        )
    });
    let (result, _) = converse(sessions, ctx, &mut spec, NextTurn::Start, |result| {
        results::parse_scorer(result)
            .map_err(|mismatches| parse_retry(&ParseError::Schema(mismatches)))
    })
    .await?;
    Ok(result)
}

/// Fetches `branch` from the output's commits `commits` into the bare
/// repository `repository`, in place of the branch it holds, if any.
async fn fetch_pushed(repository: &Path, commits: &Path, branch: &str) -> Result<()> {
    let commits = commits
        .to_str()
        .context("the output's commits are at a UTF-8 path")?;
    git::git(
        repository,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "--no-write-fetch-head",
            commits,
            &format!("+refs/heads/{branch}:refs/heads/{branch}"),
        ],
    )
    .await
    .with_context(|| format!("fetching {branch}, the branch the trial pushed, from its commits"))?;
    Ok(())
}

/// Keeps `score` in `scoreable`'s output, so that a reader sees it
/// whole or not at all. It never replaces a score the output holds.
///
/// # Errors
///
/// As [`Unscored::NotKept`] when the score cannot be written, or the
/// output came to hold one since it was opened: nothing of `score` is
/// kept then.
pub fn keep(scoreable: &ScoreableTrial, mut score: Score) -> Result<(), Unscored> {
    let mut text = serde_json::to_string_pretty(&score)
        .context("serializing the score")
        .map_err(Unscored::Unexpected)?;
    text.push('\n');
    let own = score
        .session
        .record
        .file_name()
        .context("the scorer's record has a name")
        .map_err(Unscored::Unexpected)?
        .to_string_lossy()
        .into_owned();
    let path = scoreable.dir.join(SCORE);
    match write_whole_new(&path, &scoreable.dir.join(format!(".{SCORE}-{own}")), text) {
        Ok(()) => {
            score.record.kept = true;
            Ok(())
        }
        Err(e) => Err(Unscored::NotKept(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Live;

    #[test_log::test]
    fn a_scorer_in_flight_works_in_its_one_session() {
        let output = tempfile::tempdir().unwrap();
        let record = output
            .path()
            .join(session::purpose_name(&Purpose::Scorer))
            .join("20261014T120000Z-scorer");
        std::fs::create_dir_all(&record).unwrap();

        let followed = followed(output.path(), &RunId::new(1).unwrap())
            .unwrap()
            .unwrap();

        assert_eq!(followed.live(), Live::InFlight { working: Some(1) });
        assert_eq!(followed.sessions.len(), 1);
    }
}
