use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::clock::Clock;
use crate::cost::TurnSpend;
use crate::domain::Timestamp;
use crate::redaction::Redaction;
use crate::session_env::Given;
use crate::trial::GhConfigDir;
use crate::usage_limit::Waits;
use crate::work_settings::{Effort, Model, ModelName};

/// The supported harnesses. They compare by name, and serialize as it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum HarnessKind {
    Antigravity,
    Claude,
    Codex,
}

impl HarnessKind {
    pub const ALL: [HarnessKind; 3] = [
        HarnessKind::Antigravity,
        HarnessKind::Claude,
        HarnessKind::Codex,
    ];

    /// Its name, as a model's prefix gives it.
    pub const fn name(self) -> &'static str {
        match self {
            HarnessKind::Antigravity => "antigravity",
            HarnessKind::Claude => "claude",
            HarnessKind::Codex => "codex",
        }
    }

    /// Their names, in the order they compare, as a list in a message:
    /// "`a`, `b` and `c`".
    pub fn listed() -> String {
        let mut kinds = HarnessKind::ALL;
        kinds.sort();
        let names = kinds.map(|kind| format!("`{kind}`"));
        match names.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => names.concat(),
        }
    }

    fn index(self) -> usize {
        HarnessKind::ALL
            .iter()
            .position(|kind| *kind == self)
            .expect("`ALL` holds every harness")
    }
}

impl Ord for HarnessKind {
    fn cmp(&self, other: &HarnessKind) -> std::cmp::Ordering {
        self.name().cmp(other.name())
    }
}

impl PartialOrd for HarnessKind {
    fn partial_cmp(&self, other: &HarnessKind) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for HarnessKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A name that is no harness's.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("`{name}`, which is not a harness: the harnesses are {}", HarnessKind::listed(), name = .0)]
pub struct UnknownHarness(pub String);

impl std::str::FromStr for HarnessKind {
    type Err = UnknownHarness;

    fn from_str(name: &str) -> Result<HarnessKind, UnknownHarness> {
        HarnessKind::ALL
            .into_iter()
            .find(|kind| kind.name() == name)
            .ok_or_else(|| UnknownHarness(name.to_string()))
    }
}

/// One value for every harness.
#[derive(Clone, Debug)]
pub struct ByHarness<T>([T; HarnessKind::ALL.len()]);

impl<T> ByHarness<T> {
    /// What `make` makes for each harness, made once each.
    pub fn new(make: impl FnMut(HarnessKind) -> T) -> ByHarness<T> {
        ByHarness(HarnessKind::ALL.map(make))
    }

    /// The value for `kind`.
    pub fn get(&self, kind: HarnessKind) -> &T {
        &self.0[kind.index()]
    }

    /// The values, in the order of [`HarnessKind::ALL`].
    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.0.iter()
    }
}

impl<T: Default> Default for ByHarness<T> {
    fn default() -> ByHarness<T> {
        ByHarness::new(|_| T::default())
    }
}

/// The harness that runs the sessions of each harness.
pub type Harnesses = ByHarness<Arc<dyn Harness>>;

/// The program of each harness.
pub type Programs = ByHarness<Program>;

impl ByHarness<Program> {
    /// The variables of every harness's program.
    pub fn variables(&self) -> impl Iterator<Item = &Variables> {
        self.values().map(|program| &program.variables)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Purpose {
    /// The scorer of a trial.
    Scorer,
    /// The agent stage of a run named so.
    Stage(String),
}

/// How a session's `gh` reaches GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GhReach {
    /// As it is configured on the host.
    Direct,
    /// Through the configuration a trial's gate serves.
    Through(GhConfigDir),
}

impl GhReach {
    /// The configuration of `gh` it goes through, if any.
    pub fn config_dir(&self) -> Option<&Path> {
        match self {
            GhReach::Direct => None,
            GhReach::Through(config) => Some(config.path()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SessionSpec {
    pub purpose: Purpose,
    /// The ID of the session that a turn starts, or forks a copied record
    /// into, fixed before the turn runs.
    pub session: String,
    pub dir: PathBuf,
    /// The temporary directory for every turn: sessions running at once never
    /// share one.
    pub scratch: PathBuf,
    /// The session's record, where the harness keeps the session's
    /// transcript, as [`SessionRef::Record`] takes it, as of the end of
    /// each turn, whatever ended it.
    pub record: PathBuf,
    /// The session's attachments directory, in its record.
    pub attachments: PathBuf,
    pub prompt: String,
    pub model: Model,
    /// The level the program is given, as [`Harness::effort`] mapped it:
    /// `None` gives it none.
    pub effort: Option<Effort>,
    /// A session starts from these alone, and what the harness sets itself.
    pub environment: Arc<Given>,
    pub gh: GhReach,
    /// The session's waits for the usage limit, and when it times out,
    /// across all its turns.
    pub waits: Waits,
    /// The whole `session-timeout` setting the session was opened with,
    /// where [`waits`](Self::waits) counts only what is left of it.
    pub session_timeout: Duration,
    /// Told what the harness reports of the session as each turn runs, so
    /// that a turn that never returns has still told it.
    pub report: Reporter,
}

/// What the harness reports of a session as it runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Reported {
    /// The model the session runs on.
    Model(String),
    /// A turn began.
    TurnStarted,
    /// A turn's process ended, whatever the outcome, a timeout included. A
    /// cancelled turn reports no end. Its figures are of the session's own
    /// turns alone, never of the turns of a record it went on from.
    TurnEnded(TurnSpend),
}

/// Where the reports of a session go: the harness's as each turn runs, and
/// the session's end.
#[derive(Clone)]
pub struct Reporter {
    report: Arc<dyn Fn(Reported) + Send + Sync>,
    end: Arc<dyn Fn(Duration) + Send + Sync>,
}

impl Reporter {
    /// Takes the harness's reports to `report`, and the session's end
    /// nowhere.
    pub fn new(report: impl Fn(Reported) + Send + Sync + 'static) -> Reporter {
        Reporter {
            report: Arc::new(report),
            end: Arc::new(|_| {}),
        }
    }

    /// Takes the harness's reports to `report`, each turn's figures
    /// [`TurnSpend::priced`], and the session's end nowhere.
    pub fn priced(report: impl Fn(Reported) + Send + Sync + 'static) -> Reporter {
        Reporter::new(move |reported| {
            report(match reported {
                Reported::TurnEnded(spend) => Reported::TurnEnded(spend.priced()),
                other @ (Reported::Model(_) | Reported::TurnStarted) => other,
            });
        })
    }

    /// Takes the session's end, once it is reported, to `end`.
    #[must_use]
    pub fn ending(self, end: impl Fn(Duration) + Send + Sync + 'static) -> Reporter {
        Reporter {
            end: Arc::new(end),
            ..self
        }
    }

    pub fn report(&self, reported: Reported) {
        (self.report)(reported);
    }

    /// The session ended, the session timeout having counted `time`
    /// ([`crate::usage_limit::Deadline::counted`]). Reported once.
    pub fn ended(&self, time: Duration) {
        (self.end)(time);
    }
}

impl std::fmt::Debug for Reporter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reporter")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub session: String,
    /// The text of the turn's last message, which is its result.
    pub message: String,
    pub log_tail: String,
}

impl Turn {
    #[must_use]
    pub fn redacted(self, redaction: &Redaction) -> Turn {
        Turn {
            session: self.session,
            message: redaction.apply(&self.message),
            log_tail: redaction.apply(&self.log_tail),
        }
    }
}

/// The session a turn goes on in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionRef {
    /// The session of this ID, kept by the harness, whatever directory it
    /// worked in.
    Id(String),
    /// A copy of a session's transcript, as a session's record keeps it: the
    /// turn goes on from it in a new session, and leaves the copy and the
    /// session it was copied from as they are.
    Record(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimit {
    pub resets_at: Timestamp,
}

impl UsageLimit {
    pub const SHORT_WAIT: chrono::TimeDelta = chrono::TimeDelta::minutes(1);

    pub fn wait_until(self, now: Timestamp) -> Timestamp {
        if self.resets_at > now {
            self.resets_at
        } else {
            now + UsageLimit::SHORT_WAIT
        }
    }
}

/// The turn a session takes next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NextTurn {
    /// The session starts, sent its spec's prompt.
    Start,
    /// The session goes on in `session`, sent its spec's prompt: a later
    /// stage's.
    Prompt { session: SessionRef },
    /// The session goes on in `session`, sent the follow-up `prompt`.
    Resume { session: SessionRef, prompt: String },
}

/// How a session the harness ended with the error `kind`, saying `result`,
/// ended, as its error says.
pub fn ended_with(kind: &str, result: Option<&str>) -> String {
    let said = result.map(|r| format!(": {r}")).unwrap_or_default();
    format!("the session ended with `{kind}`{said}")
}

/// What a session that ran past its deadline did, as its error says.
pub const TIMED_OUT: &str = "it timed out";

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// Worth one retry.
    #[error("{0}")]
    Infrastructure(String),
    #[error("the agents' usage limit was reached; it resets at {}", .limit.resets_at)]
    UsageLimit {
        limit: UsageLimit,
        /// The refused session, to be resumed. Claude Code keeps the refused
        /// prompt in it:
        /// <https://code.claude.com/docs/en/interactive-mode#wait-for-a-usage-limit-to-reset>.
        session: String,
    },
    /// Ran past its deadline.
    #[error("{TIMED_OUT}")]
    TimedOut { log_tail: String },
    /// The harness ended it with the error `kind`, its result event's
    /// `subtype`, saying `result`.
    #[error("{}", ended_with(kind, result.as_deref()))]
    Errored {
        kind: String,
        result: Option<String>,
        log_tail: String,
    },
    /// The harness exited, or could not be waited for, without a result, as
    /// `why` says.
    #[error("{why}")]
    NoResult { why: String, log_tail: String },
    /// The harness cannot go on from the copy of a session it was given in
    /// a [`SessionRef::Record`], for the reason it gives, and ran no turn
    /// of the new session.
    #[error("{0}")]
    CannotContinue(String),
    /// The harness ran no turn, its program not being on `serve`'s `PATH`.
    #[error("{0}")]
    NotInstalled(NotInstalled),
}

/// A harness whose program is not on `serve`'s `PATH`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("the harness {harness} is not installed: {program} is not on `PATH`")]
pub struct NotInstalled {
    pub harness: HarnessKind,
    pub program: String,
}

impl From<NotInstalled> for SessionError {
    fn from(missing: NotInstalled) -> SessionError {
        SessionError::NotInstalled(missing)
    }
}

/// The program a harness runs, which each spawn looks up anew.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HarnessProgram {
    pub harness: HarnessKind,
    /// Its name, or a path where it holds `/`.
    pub name: String,
}

impl HarnessProgram {
    /// The program, as [`Located::on_path`](crate::child::Located::on_path)
    /// finds it on `serve`'s `PATH` now.
    ///
    /// # Errors
    ///
    /// [`NotInstalled`] when the lookup finds nothing.
    pub fn locate(&self) -> Result<crate::child::Located, NotInstalled> {
        crate::child::Located::on_path(&self.name).map_err(|_| NotInstalled {
            harness: self.harness,
            program: self.name.clone(),
        })
    }
}

impl SessionError {
    #[must_use]
    pub fn redacted(self, redaction: &Redaction) -> SessionError {
        match self {
            SessionError::Infrastructure(reason) => {
                SessionError::Infrastructure(redaction.apply(&reason))
            }
            SessionError::TimedOut { log_tail } => SessionError::TimedOut {
                log_tail: redaction.apply(&log_tail),
            },
            SessionError::Errored {
                kind,
                result,
                log_tail,
            } => SessionError::Errored {
                kind: redaction.apply(&kind),
                result: result.map(|result| redaction.apply(&result)),
                log_tail: redaction.apply(&log_tail),
            },
            SessionError::NoResult { why, log_tail } => SessionError::NoResult {
                why: redaction.apply(&why),
                log_tail: redaction.apply(&log_tail),
            },
            SessionError::CannotContinue(reason) => {
                SessionError::CannotContinue(redaction.apply(&reason))
            }
            error @ (SessionError::UsageLimit { .. } | SessionError::NotInstalled(_)) => error,
        }
    }
}

/// The variables of a harness's program that Linewright's settings answer
/// to.
#[derive(Clone, Copy, Debug, Default)]
pub struct Variables {
    /// Those every session of the harness is given, a name ending in `*`
    /// standing for every name it begins.
    pub pass: &'static [&'static str],
    /// Those the harness reads a credential from.
    pub credentials: &'static [&'static str],
    /// Those it reads request headers from, one `Name: value` per line.
    pub headers: &'static [&'static str],
    /// Its settings that Linewright sets for a session itself.
    pub settings: &'static [&'static str],
}

impl Variables {
    /// Whether `pass` names the variable `name`.
    pub fn passes(&self, name: &str) -> bool {
        self.pass
            .iter()
            .any(|pattern| crate::variable_names::matches(pattern, name))
    }
}

/// A harness's program.
#[derive(Clone, Copy, Debug)]
pub struct Program {
    /// Its name, as it is on the path.
    pub name: &'static str,
    pub variables: Variables,
    /// A fresh translator of its native stream into transcript records.
    pub translator: crate::transcript::NewTranslator,
}

/// What a harness runs its sessions with.
pub struct HarnessSettings {
    /// The harness's program.
    pub program: HarnessProgram,
    /// The `bash` sessions run their commands with.
    pub bash: PathBuf,
    /// The GitHub token sessions are given.
    pub github_token: String,
    /// Applied to all a session says before Linewright keeps or answers it.
    pub redaction: Redaction,
    /// The `lw` that runs each turn's program inside the wrapper that ends
    /// what it leaves running ([`crate::child::contained`]).
    pub container: PathBuf,
    /// What tells each turn when it started.
    pub clock: Arc<dyn Clock>,
}

/// Runs sessions' turns. A turn returns only once all it started has ended.
#[async_trait]
pub trait Harness: Send + Sync {
    /// The whole environment a session starts from, given `given`, its
    /// scratch directory, its effort and how its `gh` reaches GitHub:
    /// `given`, then what Linewright sets over it. A variable set twice
    /// takes its later value. The effort is `None` where Linewright sets
    /// none for the session.
    fn environment(
        &self,
        given: &Given,
        scratch: &Path,
        effort: Option<Effort>,
        gh: &GhReach,
    ) -> Vec<(OsString, OsString)>;
    /// The effort its program is given for `model` when the session's
    /// resolved effort is `resolved`: the nearest level the model supports,
    /// the lower of two as near ([`Effort::nearest`]), or `None` when the
    /// model has no effort setting.
    fn effort(&self, model: &ModelName, resolved: Effort) -> Option<Effort>;
    /// A translator of its program's native stream into transcript records,
    /// fresh for each turn.
    fn translator(&self) -> Box<dyn crate::transcript::Translator>;
    /// The first turn of the session `spec.session`, sent `spec.prompt`.
    async fn start(&self, spec: &SessionSpec) -> Result<Turn, SessionError>;
    /// A turn of the session `from`, sent `prompt`, from `spec`'s directory,
    /// whatever the session's earlier turns had.
    ///
    /// # Errors
    ///
    /// [`SessionError::CannotContinue`] when `from` is a copy of a session
    /// that the harness cannot go on from.
    async fn resume(
        &self,
        spec: &SessionSpec,
        from: &SessionRef,
        prompt: &str,
    ) -> Result<Turn, SessionError>;
}

/// What a turn's agent said and its program wrote to standard error, kept as
/// the turn runs so that a turn that times out still has a log tail.
#[derive(Debug, Default)]
pub struct TurnLog {
    said: VecDeque<String>,
    errors: String,
}

impl TurnLog {
    /// How many of the agent's last lines, and of standard error's, a tail
    /// holds.
    const TAIL_LINES: usize = 30;

    /// Keeps the lines of `text`, which the agent said.
    pub fn said(&mut self, text: &str) {
        for line in text.lines() {
            self.said.push_back(line.to_string());
            if self.said.len() > TurnLog::TAIL_LINES {
                self.said.pop_front();
            }
        }
    }

    /// Keeps `errors`, all the program wrote to standard error.
    pub fn wrote_errors(&mut self, errors: String) {
        self.errors = errors;
    }

    /// All the program wrote to standard error.
    pub fn errors(&self) -> &str {
        &self.errors
    }

    /// The last line of standard error that is not blank, if any.
    pub fn last_error_line(&self) -> Option<String> {
        self.errors
            .lines()
            .map(str::trim)
            .rfind(|line| !line.is_empty())
            .map(str::to_string)
    }

    /// The agent's last lines, then standard error's.
    pub fn tail(&self) -> String {
        let errors: Vec<&str> = self.errors.trim().lines().collect();
        self.said
            .iter()
            .map(String::as_str)
            .chain(
                errors[errors.len().saturating_sub(TurnLog::TAIL_LINES)..]
                    .iter()
                    .copied(),
            )
            .collect::<Vec<_>>()
            .join("\n")
    }
}
