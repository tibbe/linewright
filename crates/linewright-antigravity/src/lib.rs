//! Google Antigravity's harness: sessions run through Antigravity CLI's
//! `agy`, unmodified, in headless mode, its prompt and output streamed as
//! JSON lines: <https://antigravity.google/docs/cli/headless>.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::Stdio;
use std::sync::Mutex;

use async_trait::async_trait;
use linewright_core::child::{self, Located};
use linewright_core::cost::{Figures, Spend, Tokens, TurnSpend};
use linewright_core::domain::Timestamp;
use linewright_core::harness::{
    GhReach, Harness, HarnessSettings, Program, Reported, SessionError, SessionRef, SessionSpec,
    Turn, TurnLog, UsageLimit, Variables,
};
use linewright_core::session_env::{GH_CONFIG_DIR, Given, TEMPORARY_DIRECTORY};
use linewright_core::store::TOKEN_VARIABLES;
use linewright_core::transcript::{self, Record, StartedBy, Translator as _};
use linewright_core::work_settings::{Effort, ModelName};

use crate::acp::{Acp, AcpError};
use crate::fork::{Unforkable, fork_point};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

pub mod acp;
mod effort;
pub mod fork;
mod translator;

pub use translator::Translator;

/// Google Antigravity, running sessions with its settings.
pub struct Antigravity(pub HarnessSettings);

/// Antigravity's variables, and those of the Google APIs it reaches, whose
/// variables every session is given.
const PASSED: [&str; 6] = [
    "AGY_*",
    GEMINI_API_KEY,
    "GOOGLE_GEMINI_BASE_URL",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "GOOGLE_CLOUD_*",
    "DBUS_SESSION_BUS_ADDRESS",
];

/// The key of the Gemini API, which Antigravity CLI reads from the
/// environment alone:
/// <https://antigravity.google/docs/install#using-a-gemini-api-key>.
const GEMINI_API_KEY: &str = "GEMINI_API_KEY";

/// Signs Antigravity CLI in with Google Cloud's Application Default
/// Credentials: <https://antigravity.google/docs/install#application-default-credentials-adc>.
const ADC: &str = "AGY_ADC_AUTH";

/// The variables Antigravity CLI reads a credential from, of those in
/// `PASSED`: <https://antigravity.google/docs/install#antigravity-cli>.
const CREDENTIAL_VARIABLES: [&str; 1] = [GEMINI_API_KEY];

/// Stops the CLI's self-updater, which otherwise runs in the background:
/// <https://antigravity.google/docs/cli/troubleshooting#resolve-self-updater-locks-and-failures>.
const NO_AUTO_UPDATE: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

/// Antigravity CLI's settings that Linewright sets for a session itself.
const SETTINGS: [&str; 1] = [NO_AUTO_UPDATE];

/// Antigravity CLI's program.
pub const PROGRAM: Program = Program {
    name: "agy",
    variables: Variables {
        pass: &PASSED,
        credentials: &CREDENTIAL_VARIABLES,
        headers: &[],
        settings: &SETTINGS,
    },
    translator: || Box::new(Translator::default()),
};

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
        (NO_AUTO_UPDATE, OsStr::new("true")),
        (TOKEN_VARIABLES[0], OsStr::new(github_token)),
        (TOKEN_VARIABLES[1], OsStr::new(github_token)),
    ];
    if let Some(config) = gh_config {
        set.push((GH_CONFIG_DIR, config.as_os_str()));
    }
    set
}

/// How a session signs in, the first that its environment makes available:
/// <https://antigravity.google/docs/install#antigravity-cli>.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authentication {
    /// Google Cloud's Application Default Credentials, `AGY_ADC_AUTH` being
    /// set.
    ApplicationDefault,
    /// The Gemini API provider, with the key in `GEMINI_API_KEY`.
    GeminiApiKey,
    /// The login the host keeps in its keyring.
    HostLogin,
}

impl Authentication {
    /// The way `environment` makes available, a later value of a variable
    /// winning over an earlier one as in a spawned command's.
    fn of(environment: &[(OsString, OsString)]) -> Authentication {
        let set = |name: &str| {
            environment
                .iter()
                .rfind(|(variable, _)| variable == name)
                .is_some_and(|(_, value)| !value.is_empty())
        };
        if set(ADC) {
            Authentication::ApplicationDefault
        } else if set(GEMINI_API_KEY) {
            Authentication::GeminiApiKey
        } else {
            Authentication::HostLogin
        }
    }

    /// The `modelProvider` setting that has the CLI sign in so: `gemini`
    /// alone selects the Gemini API key, and the empty default the account's
    /// login or, with `AGY_ADC_AUTH`, the Application Default Credentials:
    /// <https://antigravity.google/docs/cli/reference#configuration-keys-settingsjson>.
    fn model_provider(self) -> &'static str {
        match self {
            Authentication::GeminiApiKey => "gemini",
            Authentication::ApplicationDefault | Authentication::HostLogin => "",
        }
    }
}

/// The settings a turn overrides the CLI's with, for that turn alone: how it
/// signs in, and that it never waits for a person to review an artifact,
/// such as a plan, as no person takes part:
/// <https://antigravity.google/docs/cli/reference#configuration-keys-settingsjson>.
fn settings(authentication: Authentication) -> String {
    json!({
        "modelProvider": authentication.model_provider(),
        "artifactReviewPolicy": "always-proceed",
    })
    .to_string()
}

/// The session a turn is of.
#[derive(Clone, Copy)]
enum Session<'a> {
    /// A new conversation, started by the session's brief.
    Start,
    /// The conversation of the ID, which the CLI keeps.
    Resume(&'a str),
}

impl<'a> Session<'a> {
    fn started_by(self) -> StartedBy {
        match self {
            Session::Start => StartedBy::Brief,
            Session::Resume(_) => StartedBy::FollowUp,
        }
    }

    /// The CLI resumes a conversation by its ID:
    /// <https://antigravity.google/docs/cli/headless#continue-a-conversation>.
    fn args(self) -> Vec<&'a str> {
        match self {
            Session::Start => vec![],
            Session::Resume(id) => vec!["--conversation", id],
        }
    }
}

/// A turn of a session whose conversation is known, as the session's record
/// keeps it in [`TURN_LINES`]: a copy of a session forks from these. It
/// reads from a line holding other fields too, such as a prompt and a
/// response.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct TurnLine {
    conversation_id: String,
}

impl TurnLine {
    /// The line, ended, that the record keeps.
    fn line(&self) -> String {
        let line = serde_json::to_string(self).expect("a turn's line serializes");
        format!("{line}\n")
    }
}

/// Why a copy of a session could not be forked.
#[derive(Debug, thiserror::Error)]
enum ForkError {
    #[error(transparent)]
    Acp(#[from] AcpError),
    #[error(transparent)]
    Unforkable(#[from] Unforkable),
}

/// The file, in a session's record, of its turns, one [`TurnLine`] to a
/// line.
const TURN_LINES: &str = "transcript.jsonl";

/// The turns the record copy `from` keeps.
fn turn_lines(from: &str) -> Vec<TurnLine> {
    from.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// How a `result` says a turn ended:
/// <https://antigravity.google/docs/cli/headless#handle-exit-codes-and-errors>.
#[derive(Debug, Deserialize)]
struct ResultEvent {
    #[serde(default, deserialize_with = "non_empty")]
    conversation_id: Option<String>,
    status: Status,
    #[serde(default)]
    response: String,
    #[serde(default, deserialize_with = "non_empty")]
    error: Option<String>,
    #[serde(default)]
    num_turns: Option<u64>,
    #[serde(default)]
    usage: Option<Usage>,
}

/// A text that is absent where it is empty.
fn non_empty<'de, D: serde::Deserializer<'de>>(text: D) -> Result<Option<String>, D::Error> {
    let text: Option<String> = Option::deserialize(text)?;
    Ok(text.filter(|text| !text.is_empty()))
}

/// The terminal status of a run:
/// <https://antigravity.google/docs/cli/headless#handle-exit-codes-and-errors>.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
enum Status {
    #[serde(rename = "SUCCESS")]
    Success,
    /// Any other, such as `ERROR` or `WAITING`.
    #[serde(untagged)]
    Other(String),
}

/// A step's or a `result`'s token counts, each 0 where it is left out:
/// <https://antigravity.google/docs/cli/headless#json>.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default)]
#[expect(
    clippy::struct_field_names,
    reason = "the names Antigravity gives them"
)]
struct Usage {
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
}

impl Usage {
    /// Its tokens. `input_tokens` leaves out the cache's and
    /// `output_tokens` holds the thinking's, as the documentation's example
    /// turns add up: <https://antigravity.google/docs/cli/headless#read-the-results>.
    /// Antigravity reports no tokens written to a cache.
    fn tokens(self) -> Tokens {
        Tokens {
            input: self.input_tokens,
            output: self.output_tokens,
            cache_write: 0,
            cache_read: self.cache_read_tokens,
        }
    }
}

/// The exit status of a turn that ended on a failure of the agent or of the
/// model's API, which the CLI tells in an `AGY_ERROR` line on standard
/// error: <https://antigravity.google/docs/changelog>.
const AGENT_FAILED: i32 = 3;

/// What starts the line on standard error that tells why a turn failed, a
/// JSON object whose `short_error` is the error:
/// <https://antigravity.google/docs/changelog>,
/// <https://github.com/google-antigravity/antigravity-cli/issues/1018>.
const AGY_ERROR: &str = "AGY_ERROR:";

/// The error the last `AGY_ERROR` line of `errors`, standard error, tells.
fn agy_error(errors: &str) -> Option<String> {
    errors.lines().rev().find_map(|line| {
        let told: Value = serde_json::from_str(line.trim().strip_prefix(AGY_ERROR)?).ok()?;
        told["short_error"].as_str().map(str::to_string)
    })
}

/// The marks of an `error` that the usage limit refused the turn's request:
/// the API's quota error, and Antigravity's own words for a plan's limit.
/// The CLI retries per-minute rate limits within the turn, and ends it on a
/// quota it cannot wait out
/// (<https://antigravity.google/docs/changelog>,
/// <https://github.com/google-antigravity/antigravity-cli/issues/1018>).
const USAGE_LIMIT_MARKS: [&str; 3] = ["RESOURCE_EXHAUSTED", "usage limit reached", "quota reached"];

/// What precedes the time until a quota resets in its error, as in
/// `Resets in 2h39m52s.`:
/// <https://github.com/google-antigravity/antigravity-cli/issues/1018>.
const RESETS_IN: &str = "Resets in ";

/// Whether `error` says the usage limit refused the turn.
fn is_usage_limit(error: &str) -> bool {
    let error = error.to_lowercase();
    USAGE_LIMIT_MARKS
        .iter()
        .any(|mark| error.contains(&mark.to_lowercase()))
}

/// How long `error` says the usage limit has until it resets, if it says:
/// the amounts and units after [`RESETS_IN`], such as `2h39m52s` or
/// `3d 4h`, up to the first that is neither.
fn resets_in(error: &str) -> Option<chrono::TimeDelta> {
    let (_, mut rest) = error.split_once(RESETS_IN)?;
    let mut total = None;
    loop {
        rest = rest.trim_start();
        let digits = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let Ok(amount) = rest[..digits].parse::<f64>() else {
            break;
        };
        rest = rest[digits..].trim_start();
        let letters = rest
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(rest.len());
        let seconds = match &rest[..letters] {
            "d" | "day" | "days" => 86_400.0,
            "h" | "hour" | "hours" => 3_600.0,
            "m" | "min" | "mins" | "minute" | "minutes" => 60.0,
            "s" | "sec" | "secs" | "second" | "seconds" => 1.0,
            _ => break,
        };
        rest = &rest[letters..];
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a quota resets within days, many times fewer milliseconds than an i64 counts"
        )]
        let millis = (amount * seconds * 1000.0).round() as i64;
        total = Some(total.unwrap_or_default() + chrono::TimeDelta::milliseconds(millis));
    }
    total
}

/// How a turn's process ended, before its deadline.
struct TurnEnd {
    /// Its `result`, if it streamed one.
    result: Option<ResultEvent>,
    /// The conversation its `init` named.
    conversation: Option<String>,
    /// The text of the last message of the session's own it streamed.
    message: Option<String>,
    status: std::io::Result<std::process::ExitStatus>,
    /// What the harness wrote to standard error.
    errors: String,
}

/// The turn that ended as `end` says, at `now`, or its error.
fn classify(end: TurnEnd, now: Timestamp, log_tail: String) -> Result<Turn, SessionError> {
    let last_error_line = end
        .errors
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty());
    let with_stderr = |what: String| match last_error_line {
        Some(line) => format!("{what}: {line}"),
        None => what,
    };
    let agent_failed = matches!(end.status, Ok(status) if status.code() == Some(AGENT_FAILED));
    let exited_cleanly = end
        .status
        .as_ref()
        .is_ok_and(std::process::ExitStatus::success);
    let result = match end.result {
        Some(result) => result,
        None => match agy_error(&end.errors).filter(|_| agent_failed) {
            Some(error) => ResultEvent {
                conversation_id: None,
                status: Status::Other("ERROR".into()),
                response: String::new(),
                error: Some(error),
                num_turns: None,
                usage: None,
            },
            None => {
                return Err(SessionError::NoResult {
                    why: match end.status {
                        Ok(status) => format!("the harness exited ({status}) without a result"),
                        Err(e) => format!("the harness could not be waited for: {e}"),
                    },
                    log_tail,
                });
            }
        },
    };
    let session = end.conversation.or(result.conversation_id);
    let kind = match result.status {
        Status::Success if !exited_cleanly => {
            return Err(SessionError::Infrastructure(with_stderr(
                match end.status {
                    Ok(status) => format!("the harness exited ({status}) after its result"),
                    Err(e) => format!("the harness could not be waited for after its result ({e})"),
                },
            )));
        }
        Status::Success => {
            let Some(session) = session else {
                return Err(SessionError::Infrastructure(
                    "the harness named no conversation for the session".into(),
                ));
            };
            return Ok(Turn {
                session,
                message: end.message.unwrap_or(result.response),
                log_tail,
            });
        }
        Status::Other(kind) => kind,
    };
    let error = result.error;
    if let Some(error) = error.as_deref().filter(|error| is_usage_limit(error)) {
        return match (resets_in(error), session) {
            (Some(after), Some(session)) => Err(SessionError::UsageLimit {
                limit: UsageLimit {
                    resets_at: now + after,
                },
                session,
            }),
            (Some(_), None) => Err(SessionError::Infrastructure(format!(
                "the harness ended the turn for the usage limit naming no conversation ({error})"
            ))),
            (None, _) => Err(SessionError::Infrastructure(format!(
                "the harness ended the turn for the usage limit without saying when it resets \
                 ({error})"
            ))),
        };
    }
    if agent_failed {
        return Err(SessionError::Infrastructure(format!(
            "the harness's agent or API failed ({})",
            error.as_deref().unwrap_or(&kind)
        )));
    }
    Err(SessionError::Errored {
        kind,
        result: error,
        log_tail,
    })
}

/// What a turn used, as its steps' `usage` tell it, each step's last, the
/// model being `model`; or else, on a conversation's first turn, its
/// `result`'s, which counts the whole conversation's:
/// <https://antigravity.google/docs/cli/headless#streaming-json>.
fn turn_spend(
    model: &str,
    steps: &BTreeMap<String, Usage>,
    result: Option<&ResultEvent>,
) -> TurnSpend {
    let tokens = if steps.is_empty() {
        match result {
            Some(ResultEvent {
                num_turns: Some(1),
                usage: Some(usage),
                ..
            }) => usage.tokens(),
            _ => return TurnSpend::None,
        }
    } else {
        steps.values().fold(Usage::default().tokens(), |all, step| {
            let step = step.tokens();
            Tokens {
                input: all.input.saturating_add(step.input),
                output: all.output.saturating_add(step.output),
                cache_write: 0,
                cache_read: all.cache_read.saturating_add(step.cache_read),
            }
        })
    };
    TurnSpend::OfTurn(Figures(BTreeMap::from([(
        model.to_string(),
        Spend {
            tokens: Some(tokens),
            usd: None,
        },
    )])))
}

/// `record` stamped `now`, where the agent's stream gave it no time.
fn stamped(mut record: Record, now: Timestamp) -> Record {
    let at = match &mut record {
        Record::Began { at, .. }
        | Record::Message { at, .. }
        | Record::Context { at, .. }
        | Record::Thinking { at, .. }
        | Record::Thought { at, .. }
        | Record::Call { at, .. }
        | Record::Returned { at, .. }
        | Record::BackgroundEnded { at, .. }
        | Record::Event { at, .. }
        | Record::Other { at, .. } => at,
        Record::SessionStarted { .. }
        | Record::Turn { .. }
        | Record::TurnEnded { .. }
        | Record::CloneStarted { .. }
        | Record::CloneEnded { .. }
        | Record::MaintenanceStarted { .. }
        | Record::MaintenanceEnded { .. }
        | Record::Waiting { .. }
        | Record::Waited { .. }
        | Record::SessionEnded { .. } => return record,
    };
    at.get_or_insert(now);
    record
}

/// What the stream of a turn has told so far.
#[derive(Default)]
struct Streamed {
    result: Option<ResultEvent>,
    conversation: Option<String>,
    /// The model the session runs on, as the CLI reports it.
    model: Option<String>,
    /// The text of the last message of the session's own conversation.
    message: Option<String>,
    /// Each step's last `usage`, by its step.
    usage: BTreeMap<String, Usage>,
    /// The text of each `agent_response` step of the session's own
    /// conversation so far, by its step.
    responses: BTreeMap<String, String>,
}

impl Streamed {
    /// The conversation the turn is of, as its `init` or else its `result`
    /// names it, once one has.
    fn conversation(&self) -> Option<String> {
        self.conversation.clone().or_else(|| {
            self.result
                .as_ref()
                .and_then(|result| result.conversation_id.clone())
        })
    }

    /// Takes in `event`, telling `report` the model the session runs on,
    /// and giving the message it ended, if any.
    fn follow(&mut self, event: &Value, report: &dyn Fn(Reported)) -> Option<String> {
        match event["event"].as_str() {
            Some("init") => {
                if self.conversation.is_none() {
                    self.conversation = event["conversation_id"].as_str().map(str::to_string);
                }
                if let Some(model) = event["init"]["model"].as_str() {
                    self.model = Some(model.to_string());
                    report(Reported::Model(model.to_string()));
                }
            }
            Some("step_update") => {
                let update = &event["step_update"];
                let step = translator::step_id(update);
                if let Ok(usage) = Usage::deserialize(&update["usage"]) {
                    self.usage.insert(step.clone(), usage);
                }
                let own = self.conversation.is_none()
                    || update["conversation_id"].as_str() == self.conversation.as_deref();
                if own && update["step_type"] == "agent_response" {
                    let text = self.responses.entry(step).or_default();
                    text.push_str(update["text_delta"].as_str().unwrap_or_default());
                    if translator::ended(update) && !text.trim().is_empty() {
                        self.message = Some(text.clone());
                        return self.message.clone();
                    }
                }
            }
            Some("result") => {
                self.result = ResultEvent::deserialize(&event["result"]).ok();
            }
            _ => {}
        }
        None
    }
}

impl Antigravity {
    /// A turn of `session`, sent `prompt`, with all it keeps and answers
    /// redacted, keeping a line among the session's turns once its
    /// conversation is known. Its start and its end, with its spend, are
    /// reported as they come.
    async fn turn(
        &self,
        spec: &SessionSpec,
        session: Session<'_>,
        prompt: &str,
    ) -> Result<Turn, SessionError> {
        spec.report.report(Reported::TurnStarted);
        let (turn, spend) = self.unredacted_turn(spec, session, prompt).await;
        spec.report.report(Reported::TurnEnded(spend));
        turn.map(|turn| turn.redacted(&self.0.redaction))
            .map_err(|error| error.redacted(&self.0.redaction))
    }

    async fn unredacted_turn(
        &self,
        spec: &SessionSpec,
        session: Session<'_>,
        prompt: &str,
    ) -> (Result<Turn, SessionError>, TurnSpend) {
        let (mut command, authentication) = match self.command(spec) {
            Ok(command) => command,
            Err(error) => return (Err(error), TurnSpend::OfTurn(Figures::default())),
        };
        command
            .args([
                "--output-format",
                "stream-json",
                "--input-format",
                "stream-json",
                "--dangerously-skip-permissions",
                "--settings",
            ])
            .arg(settings(authentication))
            .args(["--model", spec.model.name().as_str()])
            .args(
                spec.effort
                    .iter()
                    .flat_map(|effort| ["--effort", effort.name()]),
            )
            .args(session.args())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn().await {
            Ok(child) => child,
            Err(e) => {
                let error =
                    SessionError::Infrastructure(format!("starting {}: {e}", self.0.program));
                return (Err(error), TurnSpend::OfTurn(Figures::default()));
            }
        };
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut stderr = child.stderr.take().expect("stderr is piped");
        let log = Mutex::new(TurnLog::default());
        let streamed = Mutex::new(Streamed::default());
        // <https://antigravity.google/docs/cli/headless#send-a-prompt>
        let feed = async {
            let line = json!({"event": "user", "message": {"content": prompt}});
            let _ = stdin.write_all(format!("{line}\n").as_bytes()).await;
            drop(stdin);
        };
        let output_path = spec.record.join(transcript::OUTPUT);
        let turn_lines_path = spec.record.join(TURN_LINES);
        let report = |reported| spec.report.report(reported);
        let read_stdout = async {
            let mut output = tokio::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&output_path)
                .await
                .ok();
            if let Some(file) = output.as_mut() {
                let marker = transcript::turn_marker(self.0.clock.now(), session.started_by());
                let _ = file.write_all(format!("{marker}\n").as_bytes()).await;
            }
            let mut lines = BufReader::new(stdout).lines();
            let mut translator = Translator::default();
            let mut lined = false;
            while let Ok(Some(line)) = lines.next_line().await {
                let line = self.0.redaction.apply(&line);
                if let Ok(event) = serde_json::from_str::<Value>(&line) {
                    let (said, conversation) = {
                        let mut streamed =
                            streamed.lock().expect("the stream's lock is not poisoned");
                        let said = streamed.follow(&event, &report);
                        (said, streamed.conversation())
                    };
                    if let Some(conversation_id) = conversation.filter(|_| !lined) {
                        lined = true;
                        let kept = TurnLine { conversation_id }.line();
                        append(&turn_lines_path, &kept).await;
                    }
                    if let Some(said) = said {
                        log.lock()
                            .expect("the log's lock is not poisoned")
                            .said(&said);
                    }
                }
                if let Some(file) = output.as_mut() {
                    let now = self.0.clock.now();
                    let written: String = translator
                        .line(&line)
                        .into_iter()
                        .map(|record| format!("{}\n", stamped(record, now).line()))
                        .collect();
                    let _ = file.write_all(written.as_bytes()).await;
                }
            }
            if let Some(file) = output.as_mut() {
                let marker = transcript::turn_ended_marker(self.0.clock.now());
                let _ = file.write_all(format!("{marker}\n").as_bytes()).await;
                let _ = file.flush().await;
            }
        };
        let read_stderr = async {
            let mut errors = String::new();
            let _ = stderr.read_to_string(&mut errors).await;
            log.lock()
                .expect("the log's lock is not poisoned")
                .wrote_errors(self.0.redaction.apply(&errors));
        };
        let outcome = tokio::select! {
            biased;
            status = async {
                tokio::join!(read_stdout, read_stderr, feed);
                child.wait().await
            } => Ok(status),
            () = spec.waits.deadline().reached() => Err(()),
        };
        let log = log.into_inner().expect("the log's lock is not poisoned");
        let _ = tokio::fs::write(spec.record.join("stderr.log"), log.errors()).await;
        let streamed = streamed
            .into_inner()
            .expect("the stream's lock is not poisoned");
        let model = streamed
            .model
            .as_deref()
            .unwrap_or(spec.model.name().as_str());
        let spend = turn_spend(model, &streamed.usage, streamed.result.as_ref());
        let Ok(status) = outcome else {
            child.end().await;
            let timed_out = SessionError::TimedOut {
                log_tail: log.tail(),
            };
            return (Err(timed_out), spend);
        };
        let end = TurnEnd {
            result: streamed.result,
            conversation: streamed.conversation,
            message: streamed.message,
            status,
            errors: log.errors().to_string(),
        };
        (classify(end, self.0.clock.now(), log.tail()), spend)
    }

    /// Forks the conversation of `last`, the last of a copy's `kept` turns,
    /// after the turn the copy ends at, giving the fork's conversation.
    ///
    /// # Errors
    ///
    /// [`SessionError::CannotContinue`] with `agy`'s error, or why the
    /// conversation cannot be forked there, [`SessionError::TimedOut`]
    /// when the session's deadline comes first, and
    /// [`SessionError::Infrastructure`] when `agy` is not on `serve`'s
    /// `PATH`.
    async fn fork(
        &self,
        spec: &SessionSpec,
        last: &TurnLine,
        kept: usize,
    ) -> Result<String, SessionError> {
        let (command, sign_in) = self.command(spec)?;
        let forking = async {
            let mut acp = Acp::open(command, sign_in).await?;
            let forked = async {
                let replayed = acp.turns(&last.conversation_id, &spec.dir).await?;
                let point = fork_point(kept, &replayed, acp.version())?;
                Ok(acp.fork(&last.conversation_id, &spec.dir, point).await?)
            }
            .await;
            acp.close().await;
            forked
        };
        tokio::select! {
            biased;
            forked = forking => forked.map_err(|error: ForkError| {
                SessionError::CannotContinue(self.0.redaction.apply(&error.to_string()))
            }),
            () = spec.waits.deadline().reached() => Err(SessionError::TimedOut {
                log_tail: String::new(),
            }),
        }
    }

    /// `agy`'s command in the session's directory and environment, and how
    /// that environment signs it in.
    ///
    /// # Errors
    ///
    /// [`SessionError::Infrastructure`] when `agy` is not on `serve`'s
    /// `PATH`.
    fn command(
        &self,
        spec: &SessionSpec,
    ) -> Result<(child::ContainedCommand, Authentication), SessionError> {
        let program = Located::on_path(&self.0.program)
            .map_err(|missing| SessionError::from(missing).redacted(&self.0.redaction))?;
        let environment = self.environment(&spec.environment, &spec.scratch, spec.effort, &spec.gh);
        let authentication = Authentication::of(&environment);
        let mut command = child::contained(&self.0.container, &program);
        command
            .current_dir(&spec.dir)
            .env_clear()
            .envs(environment.iter().map(|(name, value)| (name, value)));
        Ok((command, authentication))
    }
}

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

#[async_trait]
impl Harness for Antigravity {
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
    /// it is, for the CLI to refuse if its model lacks it.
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

    async fn resume(
        &self,
        spec: &SessionSpec,
        from: &SessionRef,
        prompt: &str,
    ) -> Result<Turn, SessionError> {
        let copy = match from {
            SessionRef::Id(id) => {
                return self.turn(spec, Session::Resume(id), prompt).await;
            }
            SessionRef::Record(copy) => copy,
        };
        let earlier = tokio::fs::read_to_string(copy).await.map_err(|e| {
            SessionError::CannotContinue(format!(
                "reading the copy of the session {}: {e}",
                copy.display()
            ))
        })?;
        let lines = turn_lines(&earlier);
        let Some(last) = lines.last() else {
            return Err(SessionError::CannotContinue(format!(
                "the copy of the session {} holds no turn of an Antigravity session",
                copy.display()
            )));
        };
        let fork = self.fork(spec, last, lines.len()).await?;
        let copied: String = lines.iter().map(TurnLine::line).collect();
        append(&spec.record.join(TURN_LINES), &copied).await;
        self.turn(spec, Session::Resume(&fork), prompt).await
    }
}
