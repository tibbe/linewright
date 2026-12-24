//! OpenAI Codex's harness: sessions run through `codex app-server`,
//! unmodified, which speaks JSON-RPC over its standard streams, one message
//! to a line: <https://developers.openai.com/codex/app-server>. Each turn
//! runs one `codex app-server`, which starts or resumes the session's thread
//! and runs the turn in it.

use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use linewright_core::child;
use linewright_core::cost::{Figures, TurnSpend};
use linewright_core::harness::{
    GhReach, Harness, HarnessSettings, Program, Reported, SessionError, SessionRef, SessionSpec,
    Turn, Variables,
};
use linewright_core::json_rpc::{self, Connection, Envelope};
use linewright_core::session_env::{GH_CONFIG_DIR, Given, TEMPORARY_DIRECTORY};
use linewright_core::store::TOKEN_VARIABLES;
use linewright_core::transcript::{self, StartedBy};
use linewright_core::work_settings::{Effort, ModelName};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

mod effort;
pub mod protocol;
mod translator;
mod turn;
mod usage;
mod usage_limit;

pub use translator::Translator;

use crate::protocol::{
    ApiKeyLogin, ApiKeyType, ApprovalPolicy, ClientInfo, InitializeParams, RateLimitsRead,
    RateLimitsReadParams, SandboxMode, TextInput, TextType, ThreadForkParams, ThreadOpened,
    ThreadResumeParams, ThreadStartParams, TurnStartParams, TurnStarted, method,
};
use crate::turn::{Completed, Follower, RateLimits, broken_off, classify};

/// OpenAI Codex, running sessions with its settings.
pub struct Codex(pub HarnessSettings);

/// The key Codex signs in with first:
/// <https://developers.openai.com/codex/auth>.
const CODEX_API_KEY: &str = "CODEX_API_KEY";

/// The key Codex signs in with where `CODEX_API_KEY` is not set:
/// <https://developers.openai.com/codex/auth>.
const OPENAI_API_KEY: &str = "OPENAI_API_KEY";

/// Codex's variables, and OpenAI's, whose variables every session is given.
const PASSED: [&str; 3] = ["CODEX_*", "OPENAI_*", "DBUS_SESSION_BUS_ADDRESS"];

/// The variables of `PASSED` that Codex's harness reads a credential from,
/// in the order it takes them.
const CREDENTIAL_VARIABLES: [&str; 2] = [CODEX_API_KEY, OPENAI_API_KEY];

/// Codex's program.
pub const PROGRAM: Program = Program {
    name: "codex",
    variables: Variables {
        pass: &PASSED,
        credentials: &CREDENTIAL_VARIABLES,
        headers: &[],
        settings: &[],
    },
    translator: || Box::new(Translator::default()),
};

/// The settings each turn overrides Codex's with: that it never updates
/// itself: <https://developers.openai.com/codex/config-reference>.
const NO_UPDATE: &str = "check_for_update_on_startup=false";

/// The setting that keeps the credentials of a sign-in in memory alone, so
/// that a key never replaces the host's login:
/// <https://developers.openai.com/codex/config-reference>.
const EPHEMERAL_CREDENTIALS: &str = "cli_auth_credentials_store=\"ephemeral\"";

/// How long the harness waits for `codex app-server` to exit once its
/// standard input has closed, before it ends it, and then for its standard
/// error to close, before it stops reading it.
const EXIT_GRACE: Duration = Duration::from_secs(10);

/// How long the harness waits for Codex to read the account's rate limits
/// once the usage limit has ended a turn, before it does without them.
const RATE_LIMITS_READ_GRACE: Duration = Duration::from_secs(30);

/// What Linewright sets for a session, over any variable of the same name
/// the session's `environment` gives it. `gh_config` is the configuration
/// of `gh` a gate serves, if any.
fn set_for_session<'a>(
    scratch: &'a Path,
    github_token: &'a str,
    gh_config: Option<&'a Path>,
) -> Vec<(&'static str, &'a OsStr)> {
    let mut set = vec![
        (TEMPORARY_DIRECTORY, scratch.as_os_str()),
        (TOKEN_VARIABLES[0], OsStr::new(github_token)),
        (TOKEN_VARIABLES[1], OsStr::new(github_token)),
    ];
    if let Some(config) = gh_config {
        set.push((GH_CONFIG_DIR, config.as_os_str()));
    }
    set
}

/// The API key `environment` signs a session in with: the value of the
/// first of [`CREDENTIAL_VARIABLES`] it sets and leaves not empty, a later
/// value of a variable winning over an earlier one as in a spawned
/// command's. `None` signs it in with the host's login.
fn api_key(environment: &[(OsString, OsString)]) -> Option<String> {
    CREDENTIAL_VARIABLES.iter().find_map(|name| {
        environment
            .iter()
            .rfind(|(variable, _)| variable == name)
            .map(|(_, value)| value.to_string_lossy().into_owned())
            .filter(|value| !value.is_empty())
    })
}

/// The session a turn is of.
#[derive(Clone, Copy)]
enum Session<'a> {
    /// A new thread, started by the session's brief.
    Start,
    /// The thread of the ID, which Codex keeps.
    Resume(&'a str),
    /// A fork of the thread of `last`, the last of the turns a copy of a
    /// session's record holds, `copied`, through that turn.
    Fork {
        last: &'a TurnLine,
        copied: &'a [TurnLine],
    },
}

impl Session<'_> {
    fn started_by(self) -> StartedBy {
        match self {
            Session::Start => StartedBy::Brief,
            Session::Resume(_) | Session::Fork { .. } => StartedBy::FollowUp,
        }
    }
}

/// A turn of a session, as the session's record keeps it in
/// [`TURN_LINES`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct TurnLine {
    thread_id: String,
    turn_id: String,
}

impl TurnLine {
    /// The line, ended, that the record keeps.
    fn line(&self) -> String {
        let line = serde_json::to_string(self).expect("a turn's line serializes");
        format!("{line}\n")
    }
}

/// The turns of Codex sessions that the record `from` holds, in order,
/// skipping each line that is not a [`TurnLine`].
fn turn_lines(from: &str) -> Vec<TurnLine> {
    from.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// The file, in a session's record, of its turns, one [`TurnLine`] to a
/// line.
const TURN_LINES: &str = "transcript.jsonl";

/// Appends `text` to the file `path`, making it where it is missing.
async fn append(path: &Path, text: &str) {
    let file = tokio::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .await;
    if let Ok(mut file) = file {
        let _ = file.write_all(text.as_bytes()).await;
        let _ = file.flush().await;
    }
}

/// How a turn's conversation ended: the thread and the end of its turn, or
/// what broke it off.
type Conversed = Result<(String, Completed), Broken>;

/// What broke a turn's conversation off.
enum Broken {
    /// The connection to `codex app-server` failed.
    Connection(json_rpc::Error),
    /// Codex refused to fork the copy of a session, or forked it other than
    /// as asked, for the reason given, and no turn ran.
    CannotContinue(String),
}

impl From<json_rpc::Error> for Broken {
    fn from(error: json_rpc::Error) -> Broken {
        Broken::Connection(error)
    }
}

impl Codex {
    /// A turn of `session`, sent `prompt`, with all it keeps and answers
    /// redacted. Its start and its end, with what its requests spent, are
    /// reported as they come; a turn whose `codex` is not found reports
    /// neither.
    async fn turn(
        &self,
        spec: &SessionSpec,
        session: Session<'_>,
        prompt: &str,
    ) -> Result<Turn, SessionError> {
        let (command, key) = self.command(spec)?;
        spec.report.report(Reported::TurnStarted);
        let (turn, spend) = self
            .unredacted_turn(spec, command, key, session, prompt)
            .await;
        spec.report.report(Reported::TurnEnded(spend));
        turn.map(|turn| turn.redacted(&self.0.redaction))
            .map_err(|error| error.redacted(&self.0.redaction))
    }

    /// The turn, and what its requests spent: nothing where `codex` did
    /// not start.
    async fn unredacted_turn(
        &self,
        spec: &SessionSpec,
        mut command: child::ContainedCommand,
        key: Option<String>,
        session: Session<'_>,
        prompt: &str,
    ) -> (Result<Turn, SessionError>, TurnSpend) {
        command.args(["app-server", "-c", NO_UPDATE]);
        if key.is_some() {
            command.args(["-c", EPHEMERAL_CREDENTIALS]);
        }
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn().await {
            Ok(child) => child,
            Err(e) => {
                let starting = format!("starting {}: {e}", self.0.program.name);
                let nothing = TurnSpend::OfTurn(Figures::default());
                return (Err(SessionError::Infrastructure(starting)), nothing);
            }
        };
        let stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let errors = Arc::new(Mutex::new(String::new()));
        let mut read_errors = tokio::spawn({
            let errors = errors.clone();
            async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let mut errors = errors.lock().expect("the errors' lock is not poisoned");
                    errors.push_str(&line);
                    errors.push('\n');
                }
            }
        });
        let output = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(spec.record.join(transcript::OUTPUT))
            .ok();
        let mut follower = Follower::new(&self.0.redaction, self.0.clock.as_ref(), output);
        follower.write(&transcript::turn_marker(
            self.0.clock.now(),
            session.started_by(),
        ));
        let mut connection = Connection::new(stdout, stdin, Envelope::Bare);
        let conversed = tokio::select! {
            biased;
            conversed = self.converse(&mut connection, &mut follower, spec, key, session, prompt) => {
                Some(conversed)
            }
            () = spec.waits.deadline().reached() => None,
        };
        drop(connection);
        let exited = match conversed {
            Some(_) => tokio::select! {
                status = child.wait() => Some(status),
                () = self.0.clock.sleep(EXIT_GRACE) => None,
            },
            None => None,
        };
        child.end().await;
        tokio::select! {
            _ = &mut read_errors => {}
            () = self.0.clock.sleep(EXIT_GRACE) => read_errors.abort(),
        }
        let errors = std::mem::take(&mut *errors.lock().expect("the errors' lock is not poisoned"));
        follower.log.wrote_errors(self.0.redaction.apply(&errors));
        let _ = tokio::fs::write(spec.record.join("stderr.log"), follower.log.errors()).await;
        let spend = follower.spend();
        let Some(conversed) = conversed else {
            let timed_out = SessionError::TimedOut {
                log_tail: follower.log.tail(),
            };
            return (Err(timed_out), spend);
        };
        follower.end_output();
        let turn = match conversed {
            Ok((thread, completed)) => {
                classify(thread, completed, follower.log.tail(), &chrono::Local)
            }
            Err(Broken::CannotContinue(why)) => Err(SessionError::CannotContinue(why)),
            Err(Broken::Connection(error)) => {
                Err(broken_off(&error, exited.as_ref(), follower.log.tail()))
            }
        };
        (turn, spend)
    }

    /// Signs in with `key`, if any, opens the thread of `session`, starts a
    /// turn in it sent `prompt`, keeping a line of it in the session's
    /// record after those of any copy it forked, and follows it until it
    /// completes.
    async fn converse(
        &self,
        connection: &mut Connection,
        follower: &mut Follower<'_>,
        spec: &SessionSpec,
        key: Option<String>,
        session: Session<'_>,
        prompt: &str,
    ) -> Conversed {
        let client_info = ClientInfo {
            name: "linewright".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        };
        connection
            .call::<Value, _>(
                method::INITIALIZE,
                json!(InitializeParams { client_info }),
                follower,
            )
            .await?;
        connection.notify(method::INITIALIZED, json!({})).await?;
        if let Some(api_key) = key {
            let login = ApiKeyLogin {
                r#type: ApiKeyType::ApiKey,
                api_key,
            };
            connection
                .call::<Value, _>(method::LOGIN, json!(login), follower)
                .await?;
        }
        let cwd = spec.dir.to_string_lossy().into_owned();
        let model = spec.model.name().as_str().to_string();
        let opened: ThreadOpened = match session {
            Session::Start => {
                let params = ThreadStartParams {
                    cwd,
                    model,
                    approval_policy: ApprovalPolicy::Never,
                    sandbox: SandboxMode::DangerFullAccess,
                };
                connection
                    .call(method::THREAD_START, json!(params), follower)
                    .await?
            }
            Session::Resume(thread_id) => {
                let params = ThreadResumeParams {
                    thread_id: thread_id.to_string(),
                    cwd,
                    model,
                    approval_policy: ApprovalPolicy::Never,
                    sandbox: SandboxMode::DangerFullAccess,
                };
                connection
                    .call(method::THREAD_RESUME, json!(params), follower)
                    .await?
            }
            Session::Fork { last, copied } => {
                let opened = self.fork(connection, follower, last, cwd, model).await?;
                let copied: String = copied.iter().map(TurnLine::line).collect();
                append(&spec.record.join(TURN_LINES), &copied).await;
                opened
            }
        };
        let thread = opened.thread.id;
        follower.opened(&thread, &opened.model, matches!(session, Session::Start));
        spec.report.report(Reported::Model(opened.model));
        let params = TurnStartParams {
            thread_id: thread.clone(),
            input: vec![TextInput {
                r#type: TextType::Text,
                text: prompt.to_string(),
            }],
            effort: spec.effort.map(|effort| effort.name().to_string()),
        };
        let started: TurnStarted = connection
            .call(method::TURN_START, json!(params), follower)
            .await?;
        let line = TurnLine {
            thread_id: thread.clone(),
            turn_id: started.turn.id.clone(),
        };
        append(&spec.record.join(TURN_LINES), &line.line()).await;
        follower.turn = Some(started.turn.id);
        let mut completed = connection.listen(follower).await?;
        if completed.needs_rate_limits()
            && let Some(read) = self.rate_limits(connection, follower, &thread).await
        {
            completed.rate_limits = read;
        }
        Ok((thread, completed))
    }

    /// The thread Codex forks from the thread of `last`, through its turn.
    ///
    /// # Errors
    ///
    /// [`Broken::CannotContinue`] where Codex refuses the fork, or where
    /// its answer shows that the fork kept turns after that one, and
    /// [`Broken::Connection`] where the connection fails otherwise.
    async fn fork(
        &self,
        connection: &mut Connection,
        follower: &mut Follower<'_>,
        last: &TurnLine,
        cwd: String,
        model: String,
    ) -> Result<ThreadOpened, Broken> {
        let params = ThreadForkParams {
            thread_id: last.thread_id.clone(),
            last_turn_id: last.turn_id.clone(),
            cwd,
            model,
            approval_policy: ApprovalPolicy::Never,
            sandbox: SandboxMode::DangerFullAccess,
        };
        let opened: ThreadOpened = connection
            .call(method::THREAD_FORK, json!(params), follower)
            .await
            .map_err(|error| match error {
                json_rpc::Error::Refused {
                    method,
                    code,
                    message,
                } => Broken::CannotContinue(format!(
                    "{} refused {method}: {code} {message}",
                    self.0.program.name
                )),
                other @ (json_rpc::Error::Io { .. }
                | json_rpc::Error::Ended { .. }
                | json_rpc::Error::Malformed { .. }) => Broken::Connection(other),
            })?;
        if let Some(kept) = opened.thread.turns.last()
            && kept.id != last.turn_id
        {
            return Err(Broken::CannotContinue(format!(
                "{} forked the thread {} through the turn {}, not through the turn {}",
                self.0.program.name, last.thread_id, kept.id, last.turn_id
            )));
        }
        Ok(opened)
    }

    /// The account's rate limits for the thread `thread`, as Codex reads
    /// them; `None` where it cannot, as where it is signed in with an API
    /// key, or does not within [`RATE_LIMITS_READ_GRACE`].
    async fn rate_limits(
        &self,
        connection: &mut Connection,
        follower: &mut Follower<'_>,
        thread: &str,
    ) -> Option<RateLimits> {
        let params = RateLimitsReadParams {
            thread_id: thread.to_string(),
        };
        tokio::select! {
            read = connection.call::<RateLimitsRead, _>(method::RATE_LIMITS_READ, json!(params), follower) => {
                read.ok().map(RateLimits::read)
            }
            () = self.0.clock.sleep(RATE_LIMITS_READ_GRACE) => None,
        }
    }

    /// `codex`'s command in the session's directory and environment, and
    /// the API key that environment signs it in with, if any.
    ///
    /// # Errors
    ///
    /// [`SessionError::NotInstalled`] when `codex` is not on `serve`'s
    /// `PATH`.
    fn command(
        &self,
        spec: &SessionSpec,
    ) -> Result<(child::ContainedCommand, Option<String>), SessionError> {
        let program = self
            .0
            .program
            .locate()
            .map_err(SessionError::NotInstalled)?;
        let environment = self.environment(&spec.environment, &spec.scratch, spec.effort, &spec.gh);
        let key = api_key(&environment);
        let mut command = child::contained(&self.0.container, &program);
        command
            .current_dir(&spec.dir)
            .env_clear()
            .envs(environment.iter().map(|(name, value)| (name, value)));
        Ok((command, key))
    }
}

#[async_trait]
impl Harness for Codex {
    fn environment(
        &self,
        given: &Given,
        scratch: &Path,
        _effort: Option<Effort>,
        gh: &GhReach,
    ) -> Vec<(OsString, OsString)> {
        let set = set_for_session(scratch, &self.0.github_token, gh.config_dir());
        given
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .chain(
                set.into_iter()
                    .map(|(name, value)| (name.into(), value.to_os_string())),
            )
            .collect()
    }

    /// A model not known to take only some levels is given `resolved` as
    /// it is, for Codex to refuse if its model lacks it.
    fn effort(&self, model: &ModelName, resolved: Effort) -> Option<Effort> {
        match effort::levels(model.as_str()) {
            Some(levels) => resolved.nearest(levels),
            None => Some(resolved),
        }
    }

    fn translator(&self) -> Box<dyn transcript::Translator> {
        (PROGRAM.translator)()
    }

    async fn start(&self, spec: &SessionSpec) -> Result<Turn, SessionError> {
        self.turn(spec, Session::Start, &spec.prompt).await
    }

    /// A copy of a session goes on in a fork of the thread of the last
    /// turn it holds, through that turn, so that a copy truncated to an
    /// earlier turn forks there.
    ///
    /// # Errors
    ///
    /// [`SessionError::CannotContinue`] for a copy that cannot be read,
    /// that holds no turn of a Codex session, or that Codex does not fork
    /// through its last turn.
    async fn resume(
        &self,
        spec: &SessionSpec,
        from: &SessionRef,
        prompt: &str,
    ) -> Result<Turn, SessionError> {
        let copy = match from {
            SessionRef::Id(thread) => {
                return self.turn(spec, Session::Resume(thread), prompt).await;
            }
            SessionRef::Record(copy) => copy,
        };
        let earlier = tokio::fs::read_to_string(copy).await.map_err(|e| {
            SessionError::CannotContinue(format!(
                "reading the copy of the session {}: {e}",
                copy.display()
            ))
        })?;
        let copied = turn_lines(&earlier);
        let Some(last) = copied.last() else {
            return Err(SessionError::CannotContinue(format!(
                "the copy of the session {} holds no turn of a Codex session",
                copy.display()
            )));
        };
        self.turn(
            spec,
            Session::Fork {
                last,
                copied: &copied,
            },
            prompt,
        )
        .await
    }
}
