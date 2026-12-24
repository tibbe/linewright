use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use linewright_core::child;
use linewright_core::clock::Clock;
use linewright_core::cost::{Figures, Spend, Tokens, TurnSpend, Usd};
use linewright_core::domain::Timestamp;
use linewright_core::harness::{
    GhReach, Harness, HarnessSettings, Program, Reported, SessionError, SessionRef, SessionSpec,
    Turn, TurnLog, UsageLimit, Variables,
};
use linewright_core::prompts;
use linewright_core::redaction::Redaction;
use linewright_core::session_env::{GH_CONFIG_DIR, Given, TEMPORARY_DIRECTORY};
use linewright_core::store::TOKEN_VARIABLES;
use linewright_core::transcript::{self, StartedBy};
use linewright_core::usage_limit::{Waiting, Waits};
use linewright_core::work_settings::{Effort, Model, ModelName};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

mod effort;
mod translator;

pub use translator::Translator;

/// Claude Code, running sessions with its settings.
pub struct ClaudeCode(pub HarnessSettings);

/// Without it Claude Code picks the operator's `$SHELL`. It still sources
/// the host's `~/.bashrc`, if there is one, and has no switch to stop that,
/// so a session is not insulated from it. Docs:
/// <https://code.claude.com/docs/en/settings#environment-variables>.
const SHELL: &str = "CLAUDE_CODE_SHELL";
/// Ranked above every other choice of effort, `--effort` and the settings
/// included: <https://code.claude.com/docs/en/model-config#adjust-effort-level>.
const EFFORT: &str = "CLAUDE_CODE_EFFORT_LEVEL";
/// Unlike `DISABLE_AUTOUPDATER`, also blocks `claude update`. Docs:
/// <https://code.claude.com/docs/en/env-vars>.
const NO_UPDATES: &str = "DISABLE_UPDATES";
/// Has every start-up failure end in a `result` naming its
/// `startup_failure_reason`, where most would otherwise be told on standard
/// error alone: <https://code.claude.com/docs/en/env-vars>.
const STARTUP_FAILURE_RESULTS: &str = "CLAUDE_CODE_STARTUP_FAILURE_RESULTS";
/// Has a request the usage limit refuses wait in its turn, until the reset
/// or a recheck finds the limit lifted, where it would otherwise end the
/// turn: <https://code.claude.com/docs/en/env-vars>,
/// <https://code.claude.com/docs/en/errors>.
const RETRY_WATCHDOG: &str = "CLAUDE_CODE_RETRY_WATCHDOG";
/// How often the retry watchdog rechecks whether the usage limit has lifted,
/// for a claude.ai subscription, so that a session carries on soon after a
/// lift:
/// <https://code.claude.com/docs/en/env-vars>.
const USAGE_LIMIT_RECHECK: &str = "CLAUDE_CODE_RETRY_WATCHDOG_USAGE_LIMIT_RECHECK_MS";
/// Every minute, the floor the retry watchdog takes, as a prototype of
/// Claude Code 2.1.323 found (#1765).
const USAGE_LIMIT_RECHECK_MILLIS: &str = "60000";
/// How long a headless turn waits, idle, for background work such as
/// sub-agents and those they wait for, before it stops waiting for them;
/// `0` waits indefinitely, and from Claude Code 2.1.333 also keeps
/// background commands, monitors and wakeups going once the host is gone:
/// <https://code.claude.com/docs/en/env-vars>,
/// <https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md>.
const BACKGROUND_WAIT_CEILING: &str = "CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS";
/// Has Claude Code go on with a session another account or API key started,
/// where from 2.1.341 it stops before resuming it. Older versions ignore it,
/// where they reject `--allow-account-switch`. Told only in the changelog
/// (2.1.339, 2.1.341):
/// <https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md>.
const ACCOUNT_DIALOG: &str = "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG";
/// How long a foreground Bash command runs by default before it times out
/// and moves to the background, in milliseconds:
/// <https://code.claude.com/docs/en/env-vars>. It goes in the settings, as
/// a repository's settings `env` replaces a value from the process
/// environment, as a prototype of Claude Code 2.1.352 found (#2342).
const BASH_DEFAULT_TIMEOUT: &str = "BASH_DEFAULT_TIMEOUT_MS";
/// The most a foreground Bash command may ask to run before it times out,
/// in milliseconds, set as [`BASH_DEFAULT_TIMEOUT`] is:
/// <https://code.claude.com/docs/en/env-vars>.
const BASH_MAX_TIMEOUT: &str = "BASH_MAX_TIMEOUT_MS";
/// Claude Code's namespaces, whose variables every session is given.
const PASSED: [&str; 2] = ["ANTHROPIC_*", "CLAUDE_*"];
/// The variables Claude Code reads a credential from, of those in
/// `PASSED`. Docs:
/// <https://code.claude.com/docs/en/env-vars>.
const CREDENTIAL_VARIABLES: [&str; 8] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_AWS_API_KEY",
    "ANTHROPIC_FOUNDRY_API_KEY",
    "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
];
/// The variables Claude Code reads request headers from, one `Name: value`
/// per line, of those in `PASSED`. Docs: <https://code.claude.com/docs/en/env-vars>.
const HEADER_VARIABLES: [&str; 1] = ["ANTHROPIC_CUSTOM_HEADERS"];

/// A variable Linewright sets for sessions itself.
#[derive(Clone, Copy)]
enum Own {
    TemporaryDirectory,
    Shell,
    NoUpdates,
    Effort,
    GhToken,
    GithubToken,
    StartupFailureResults,
    RetryWatchdog,
    UsageLimitRecheck,
    BackgroundWaitCeiling,
    AccountDialog,
    GhConfigDir,
}

impl Own {
    /// Those `session-env` may not set.
    const NOT_SET_BY_OPERATOR: [Own; 11] = [
        Own::TemporaryDirectory,
        Own::Shell,
        Own::NoUpdates,
        Own::Effort,
        Own::GhToken,
        Own::GithubToken,
        Own::StartupFailureResults,
        Own::RetryWatchdog,
        Own::UsageLimitRecheck,
        Own::BackgroundWaitCeiling,
        Own::AccountDialog,
    ];

    const ALL: [Own; Own::NOT_SET_BY_OPERATOR.len() + 1] = {
        let mut all = [Own::GhConfigDir; Own::NOT_SET_BY_OPERATOR.len() + 1];
        let mut i = 0;
        while i < Own::NOT_SET_BY_OPERATOR.len() {
            all[i] = Own::NOT_SET_BY_OPERATOR[i];
            i += 1;
        }
        all
    };

    const fn name(self) -> &'static str {
        match self {
            Own::TemporaryDirectory => TEMPORARY_DIRECTORY,
            Own::Shell => SHELL,
            Own::NoUpdates => NO_UPDATES,
            Own::Effort => EFFORT,
            Own::GhToken => TOKEN_VARIABLES[0],
            Own::GithubToken => TOKEN_VARIABLES[1],
            Own::StartupFailureResults => STARTUP_FAILURE_RESULTS,
            Own::RetryWatchdog => RETRY_WATCHDOG,
            Own::UsageLimitRecheck => USAGE_LIMIT_RECHECK,
            Own::BackgroundWaitCeiling => BACKGROUND_WAIT_CEILING,
            Own::AccountDialog => ACCOUNT_DIALOG,
            Own::GhConfigDir => GH_CONFIG_DIR,
        }
    }
}

/// Claude Code's settings that Linewright sets for a session itself.
const SETTINGS: [&str; 10] = [
    SHELL,
    NO_UPDATES,
    EFFORT,
    STARTUP_FAILURE_RESULTS,
    RETRY_WATCHDOG,
    USAGE_LIMIT_RECHECK,
    BACKGROUND_WAIT_CEILING,
    ACCOUNT_DIALOG,
    BASH_DEFAULT_TIMEOUT,
    BASH_MAX_TIMEOUT,
];

/// Claude Code's program.
pub const PROGRAM: Program = Program {
    name: "claude",
    variables: Variables {
        pass: &PASSED,
        credentials: &CREDENTIAL_VARIABLES,
        headers: &HEADER_VARIABLES,
        settings: &SETTINGS,
    },
    translator: || Box::new(Translator::default()),
};

/// What Linewright sets for a session, over any variable of the same name
/// the session's `environment` gives it: of `Own::ALL`, those it has a
/// value for. `gh_config` is the configuration of `gh` a gate serves, if
/// any.
fn set_for_session<'a>(
    scratch: &'a Path,
    bash: &'a Path,
    github_token: &'a str,
    effort: Option<Effort>,
    gh_config: Option<&'a Path>,
) -> Vec<(&'static str, &'a OsStr)> {
    Own::ALL
        .into_iter()
        .filter_map(|own| {
            let value = match own {
                Own::TemporaryDirectory => Some(scratch.as_os_str()),
                Own::Shell => Some(bash.as_os_str()),
                Own::NoUpdates
                | Own::StartupFailureResults
                | Own::RetryWatchdog
                | Own::AccountDialog => Some(OsStr::new("1")),
                Own::UsageLimitRecheck => Some(OsStr::new(USAGE_LIMIT_RECHECK_MILLIS)),
                Own::BackgroundWaitCeiling => Some(OsStr::new("0")),
                Own::Effort => effort.map(|effort| OsStr::new(effort.name())),
                Own::GhToken | Own::GithubToken => Some(OsStr::new(github_token)),
                Own::GhConfigDir => gh_config.map(Path::as_os_str),
            };
            Some((own.name(), value?))
        })
        .collect()
}

/// <https://code.claude.com/docs/en/headless>
#[derive(Deserialize)]
struct ResultEvent {
    #[serde(default)]
    subtype: String,
    #[serde(default)]
    is_error: bool,
    #[serde(default)]
    result: Option<String>,
    #[serde(default)]
    terminal_reason: Option<String>,
    #[serde(default)]
    api_error_status: Option<serde_json::Value>,
    #[serde(default, rename = "modelUsage")]
    model_usage: Option<serde_json::Value>,
    /// What each model used since the turn's `result` before this one, or
    /// since the turn's process started, as Claude Code 2.1.311 was recorded
    /// to give it (`crates/linewright/tests/integration/fixtures/cost/`):
    /// of the turn's own requests alone, whatever session it resumed or
    /// forked.
    #[serde(default)]
    model_usage_since_last_result: Option<serde_json::Value>,
    #[serde(default)]
    num_turns: Option<u64>,
    #[serde(default)]
    startup_failure_reason: Option<String>,
    #[serde(default)]
    errors: serde_json::Value,
}

/// What a turn's last `result` says of how it ended.
#[derive(Debug, PartialEq)]
enum Said {
    Finished,
    /// Any `startup_failure_reason`, known or not:
    /// <https://code.claude.com/docs/en/env-vars>.
    FailedToStart {
        reason: String,
        said: Option<String>,
    },
    ApiFailed {
        said: String,
    },
    /// The session to go on from was not found, as its error says, and no
    /// turn ran.
    NoConversation {
        said: String,
    },
    /// Any other result, `kind` being its `subtype`.
    Errored {
        kind: String,
        said: Option<String>,
    },
}

impl From<ResultEvent> for Said {
    fn from(event: ResultEvent) -> Said {
        if let Some(reason) = event.startup_failure_reason {
            let first_error = event.errors[0]
                .as_str()
                .and_then(|error| error.lines().next())
                .map(str::to_string);
            return Said::FailedToStart {
                reason,
                said: event.result.filter(|said| !said.is_empty()).or(first_error),
            };
        }
        if event.num_turns == Some(0)
            && let Some(said) = event.errors[0]
                .as_str()
                .filter(|error| error.starts_with(NO_CONVERSATION))
        {
            return Said::NoConversation {
                said: said.to_string(),
            };
        }
        let api_failed = event.terminal_reason.as_deref() == Some("api_error")
            || event
                .api_error_status
                .as_ref()
                .is_some_and(|status| !status.is_null());
        match event {
            ResultEvent {
                is_error: false,
                result: Some(_),
                ..
            } => Said::Finished,
            event if api_failed => Said::ApiFailed {
                said: event.result.unwrap_or(event.subtype),
            },
            event => Said::Errored {
                kind: event.subtype,
                said: event.result,
            },
        }
    }
}

/// How Claude Code's `result` error begins when it cannot find the session
/// it was to resume or fork, as Claude Code 2.1.332 was recorded to say for
/// a transcript that is missing, empty or holds no conversation
/// (`crates/linewright/tests/integration/fixtures/fork_refused/`).
const NO_CONVERSATION: &str = "No conversation found";

/// Whether the harness's transcript of a session holds the last message of
/// the turn it streamed: the two share the message's `uuid`,
/// <https://code.claude.com/docs/en/agent-sdk/file-checkpointing>.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kept {
    Holds,
    Lacks,
    /// There is no transcript of the session to hold it.
    Absent,
    /// The turn streamed no message of the session's own with a `uuid`.
    NothingToCheck,
}

/// Whether `transcript`, if there is one, holds `last_message`.
fn kept(transcript: Option<&str>, last_message: Option<&str>) -> Kept {
    let Some(last_message) = last_message else {
        return Kept::NothingToCheck;
    };
    let Some(transcript) = transcript else {
        return Kept::Absent;
    };
    let holds = transcript.lines().any(|line| {
        line.contains(last_message)
            && serde_json::from_str::<serde_json::Value>(line)
                .is_ok_and(|entry| entry["uuid"] == last_message)
    });
    if holds { Kept::Holds } else { Kept::Lacks }
}

/// How a turn's process ended, before its deadline.
struct TurnEnd {
    /// What its last `result`, if any, said.
    said: Option<Said>,
    /// The text of the last top-level assistant message it streamed.
    message: String,
    refusal: Option<UsageLimit>,
    status: std::io::Result<std::process::ExitStatus>,
    transcript: Kept,
    /// The last line the harness wrote to standard error, if any.
    stderr_last_line: Option<String>,
}

/// The turn of `session` that ended as `end` says, or its error: a turn
/// that was to fork a copy of a session that Claude Code could not find
/// cannot continue it.
fn classify(end: TurnEnd, session: Session<'_>, log_tail: String) -> Result<Turn, SessionError> {
    let forked = matches!(session, Session::Fork { .. });
    let session = session.id().to_string();
    let with_stderr = |what: String| match &end.stderr_last_line {
        Some(line) => format!("{what}: {line}"),
        None => what,
    };
    let exited_cleanly = end
        .status
        .as_ref()
        .is_ok_and(std::process::ExitStatus::success);
    match end.said {
        Some(Said::Finished)
            if exited_cleanly && matches!(end.transcript, Kept::Holds | Kept::NothingToCheck) =>
        {
            Ok(Turn {
                session,
                message: end.message,
                log_tail,
            })
        }
        Some(Said::Finished) if !exited_cleanly => Err(SessionError::Infrastructure(with_stderr(
            match end.status {
                Ok(status) => format!("the harness exited ({status}) after its result"),
                Err(e) => format!("the harness could not be waited for after its result ({e})"),
            },
        ))),
        Some(Said::Finished) if end.transcript == Kept::Absent => {
            Err(SessionError::Infrastructure(with_stderr(
                "the harness kept no transcript of the session".into(),
            )))
        }
        Some(Said::Finished) => Err(SessionError::Infrastructure(with_stderr(
            "the harness did not keep all of the session's transcript".into(),
        ))),
        _ if let Some(limit) = end.refusal => Err(SessionError::UsageLimit { limit, session }),
        Some(Said::NoConversation { said }) if forked => Err(SessionError::CannotContinue(said)),
        Some(Said::NoConversation { said }) => Err(SessionError::Errored {
            kind: ZEROED_FIGURES.into(),
            result: Some(said),
            log_tail,
        }),
        Some(Said::FailedToStart { reason, said }) => {
            let what = format!("the harness could not start ({reason})");
            Err(SessionError::Infrastructure(match said {
                Some(said) => format!("{what}: {said}"),
                None => with_stderr(what),
            }))
        }
        Some(Said::ApiFailed { said }) => Err(SessionError::Infrastructure(format!(
            "the harness's API failed ({said})"
        ))),
        Some(Said::Errored { kind, said }) => Err(SessionError::Errored {
            kind,
            result: said,
            log_tail,
        }),
        None => Err(SessionError::NoResult {
            why: match end.status {
                Ok(status) => format!("the harness exited ({status}) without a result"),
                Err(e) => format!("the harness could not be waited for: {e}"),
            },
            log_tail,
        }),
    }
}

/// The first version of Claude Code whose `result` gives the session's
/// figures so far, the turns it resumed included, rather than its own
/// process's: <https://code.claude.com/docs/en/agent-sdk/cost-tracking>,
/// <https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md>.
const SESSION_FIGURES_FROM: Version = Version(2, 1, 277);

/// A `result` whose figures may be zeroed:
/// <https://code.claude.com/docs/en/agent-sdk/cost-tracking>.
const ZEROED_FIGURES: &str = "error_during_execution";

/// A model's `costBasis` when Claude Code could not price it:
/// <https://code.claude.com/docs/en/agent-sdk/cost-tracking>.
const UNPRICED: &str = "unknown";

/// A version of Claude Code, as its `init` event names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Version(u64, u64, u64);

impl std::str::FromStr for Version {
    type Err = ();

    fn from_str(named: &str) -> Result<Version, ()> {
        let mut parts = named.split('.').map(|part| part.parse().map_err(|_| ()));
        let version = Version(
            parts.next().ok_or(())??,
            parts.next().ok_or(())??,
            parts.next().ok_or(())??,
        );
        match parts.next() {
            None => Ok(version),
            Some(_) => Err(()),
        }
    }
}

/// What the harness of `version` says of a turn's spend in its last
/// `result`, `own` being the sum of what each of its `result`s gives of the
/// turn's own requests, where each gives it. A turn that forked a copied
/// record without giving its own has none: the session's figures so far
/// count the copied turns where the record kept their cost:
/// <https://code.claude.com/docs/en/agent-sdk/cost-tracking>.
fn turn_spend(
    version: Option<Version>,
    result: Option<&ResultEvent>,
    (own, forked): (Option<&Figures>, bool),
) -> TurnSpend {
    let Some(result) = result.filter(|result| result.subtype != ZEROED_FIGURES) else {
        return TurnSpend::None;
    };
    if let Some(own) = own {
        return TurnSpend::OfTurn(own.clone());
    }
    if forked {
        return TurnSpend::None;
    }
    let Some(usage) = result
        .model_usage
        .as_ref()
        .and_then(serde_json::Value::as_object)
    else {
        return TurnSpend::None;
    };
    let Some(version) = version else {
        return TurnSpend::None;
    };
    let figures = figures_of(usage);
    if version >= SESSION_FIGURES_FROM {
        TurnSpend::OfSessionSoFar(figures)
    } else {
        TurnSpend::OfTurn(figures)
    }
}

/// What each model used, as a `result`'s usage by model gives it.
fn figures_of(usage: &serde_json::Map<String, serde_json::Value>) -> Figures {
    Figures(
        usage
            .iter()
            .map(|(model, used)| (model.clone(), model_spend(used)))
            .collect(),
    )
}

/// What a turn's own requests used, as its `result`s give it so far: `None`
/// once one gives no usage since the one before it.
struct OwnUsage(Option<Figures>);

impl OwnUsage {
    fn new() -> OwnUsage {
        OwnUsage(Some(Figures::default()))
    }

    fn add(&mut self, result: Option<&ResultEvent>) {
        let since_last = result
            .and_then(|result| result.model_usage_since_last_result.as_ref())
            .and_then(serde_json::Value::as_object)
            .map(figures_of);
        self.0 = self
            .0
            .take()
            .zip(since_last)
            .map(|(own, since_last)| own.plus(&since_last));
    }
}

/// What a model used, as a `result`'s `modelUsage` gives it.
fn model_spend(used: &serde_json::Value) -> Spend {
    let count = |kind: &str| used[kind].as_u64();
    let tokens = (|| {
        Some(Tokens {
            input: count("inputTokens")?,
            output: count("outputTokens")?,
            cache_write: count("cacheCreationInputTokens")?,
            cache_read: count("cacheReadInputTokens")?,
        })
    })();
    let usd = if used["costBasis"] == UNPRICED {
        None
    } else {
        used["costUSD"].as_f64().and_then(Usd::new)
    };
    Spend { tokens, usd }
}

/// Claude Code streams it as it refuses the session, and as the limit nears.
#[derive(Deserialize)]
struct RateLimitEvent {
    rate_limit_info: RateLimitInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RateLimitInfo {
    status: RateLimitStatus,
    #[serde(default, with = "chrono::serde::ts_seconds_option")]
    resets_at: Option<Timestamp>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RateLimitStatus {
    Rejected,
    /// Allowed, or allowed with a warning.
    #[serde(other)]
    Other,
}

/// What an event of a turn's stream is to a wait for the usage limit in the
/// turn. Claude Code's retry watchdog streams a refusal, then a
/// `system/api_retry` of the request every 30 s until the limit lifts, as
/// a prototype of Claude Code 2.1.323 found (#1765):
/// <https://code.claude.com/docs/en/errors>.
#[derive(Debug, PartialEq)]
enum WaitEvent {
    /// A `rate_limit_event` saying that the usage limit refused a request,
    /// and when it resets, if it says.
    Refused(Option<Timestamp>),
    /// A `system/api_retry` of a request the usage limit refused.
    Retried,
    /// The `assistant` message by which the harness ends the turn for the
    /// usage limit instead of waiting.
    EndsTheTurn,
    /// Any other event of a type the stream is known to carry: the turn
    /// goes on.
    Other,
    /// An event of a type the stream is not known to carry, which says
    /// nothing of the wait.
    Unknown,
}

/// The `type`s of the events Claude Code's stream-json is known to carry:
/// <https://code.claude.com/docs/en/agent-sdk/typescript>.
const KNOWN_EVENT_TYPES: [&str; 7] = [
    "assistant",
    "user",
    "result",
    "system",
    "rate_limit_event",
    "stream_event",
    "tool_progress",
];

impl WaitEvent {
    fn of(event: &serde_json::Value) -> WaitEvent {
        match event["type"].as_str() {
            Some("rate_limit_event") => match RateLimitEvent::deserialize(event) {
                Ok(RateLimitEvent {
                    rate_limit_info:
                        RateLimitInfo {
                            status: RateLimitStatus::Rejected,
                            resets_at,
                        },
                }) => WaitEvent::Refused(resets_at),
                _ => WaitEvent::Other,
            },
            Some("system") if event["subtype"] == "api_retry" && event["error"] == RATE_LIMIT => {
                WaitEvent::Retried
            }
            Some("assistant") if event["error"] == RATE_LIMIT => WaitEvent::EndsTheTurn,
            Some(kind) if KNOWN_EVENT_TYPES.contains(&kind) => WaitEvent::Other,
            _ => WaitEvent::Unknown,
        }
    }
}

/// The `type` of the stream-json event that only keeps a quiet stream open,
/// from Claude Code 2.1.333:
/// <https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md>.
const KEEP_ALIVE: &str = "keep_alive";

/// The `error` of an `api_retry` or an `assistant` message that the usage
/// limit refused.
const RATE_LIMIT: &str = "rate_limit";

/// A turn's wait for the usage limit, as its stream tells it.
#[derive(Default)]
enum InTurnWait {
    #[default]
    NotWaiting,
    /// Begun on a refusal `at`. Until the harness retries, it may yet end the
    /// turn instead, and the transcript says nothing of the wait.
    Refused { stated: Stated, at: Timestamp },
    /// The harness retries, waiting in its turn.
    Retrying(Stated),
}

/// A wait under way, and the reset time it stated last, if any.
struct Stated {
    waiting: Waiting,
    until: Option<Timestamp>,
}

impl Stated {
    /// States the reset time `stated`, if the harness stated one, giving the
    /// line for the session's transcript.
    fn restate(&mut self, stated: Option<Timestamp>, clock: &dyn Clock) -> Option<String> {
        let stated = stated?;
        self.until = Some(stated);
        Some(self.waiting.restate(clock.now(), stated))
    }
}

/// What an event did to a turn's wait.
#[derive(Default)]
struct Followed {
    /// The line for the session's transcript, to come before the event's.
    transcript_line: Option<String>,
    /// Whether the turn went on past a refusal: the limit lifted, or did
    /// not hold the turn.
    went_on: bool,
}

impl InTurnWait {
    /// Follows the wait through `event`: begins it on `waits` at a refusal,
    /// restates it, or ends it, reading the time from `clock` only where it
    /// is needed.
    fn follow(&mut self, event: &WaitEvent, waits: &Waits, clock: &dyn Clock) -> Followed {
        let (wait, followed) = match (std::mem::take(self), event) {
            (wait, WaitEvent::Unknown) => (wait, Followed::default()),
            (InTurnWait::NotWaiting, WaitEvent::Refused(until)) => {
                let at = clock.now();
                let (waiting, _) = waits.begin(at, *until);
                let stated = Stated {
                    waiting,
                    until: *until,
                };
                (InTurnWait::Refused { stated, at }, Followed::default())
            }
            (InTurnWait::NotWaiting, _) => (InTurnWait::NotWaiting, Followed::default()),
            (InTurnWait::Refused { mut stated, at }, WaitEvent::Refused(until)) => {
                stated.restate(*until, clock);
                (InTurnWait::Refused { stated, at }, Followed::default())
            }
            (InTurnWait::Refused { stated, at }, WaitEvent::Retried) => {
                let followed = Followed {
                    transcript_line: Some(transcript::usage_limit_waiting(at, stated.until)),
                    went_on: false,
                };
                (InTurnWait::Retrying(stated), followed)
            }
            (InTurnWait::Refused { .. }, WaitEvent::EndsTheTurn) => {
                (InTurnWait::NotWaiting, Followed::default())
            }
            (InTurnWait::Refused { .. }, WaitEvent::Other) => {
                let followed = Followed {
                    transcript_line: None,
                    went_on: true,
                };
                (InTurnWait::NotWaiting, followed)
            }
            (InTurnWait::Retrying(mut stated), WaitEvent::Refused(until)) => {
                let followed = Followed {
                    transcript_line: stated.restate(*until, clock),
                    went_on: false,
                };
                (InTurnWait::Retrying(stated), followed)
            }
            (wait @ InTurnWait::Retrying(_), WaitEvent::Retried) => (wait, Followed::default()),
            (InTurnWait::Retrying(stated), event) => {
                let followed = Followed {
                    transcript_line: Some(stated.waiting.end(clock.now())),
                    went_on: *event != WaitEvent::EndsTheTurn,
                };
                (InTurnWait::NotWaiting, followed)
            }
        };
        *self = wait;
        followed
    }

    /// Ends the wait at the stream's end, giving the line for the session's
    /// transcript, if any.
    fn end(self, clock: &dyn Clock) -> Option<String> {
        match self {
            InTurnWait::Retrying(stated) => Some(stated.waiting.end(clock.now())),
            InTurnWait::NotWaiting | InTurnWait::Refused { .. } => None,
        }
    }
}

/// The settings outrank the repository's, so it cannot turn auto-memory back
/// on. claude.ai connectors and the `CLAUDE.md` files above the clone load
/// whatever the setting sources, so the settings turn those off too:
/// <https://code.claude.com/docs/en/agent-sdk/claude-code-features#what-settingsources-does-not-control>,
/// <https://code.claude.com/docs/en/memory>.
///
/// A tool is left out only by denying it by its bare name:
/// <https://code.claude.com/docs/en/permissions>. A `Skill(name)` deny rule
/// leaves the skill listed, so skills are turned off in `skillOverrides`:
/// <https://code.claude.com/docs/en/skills>.
///
/// The session's model and effort go in the settings too, so that the
/// repository's cannot choose another:
/// <https://code.claude.com/docs/en/model-config>. `effortLevel` does not
/// take `max`, which `--effort` and the variable set alone.
///
/// `clone` is the clone's real path, as Claude Code matches `CLAUDE.md`
/// files by their absolute paths:
/// <https://code.claude.com/docs/en/memory#exclude-specific-claude-md-files>.
///
/// The Bash timeouts are both `session_timeout`, whatever Claude Code's own.
fn isolation_args(
    clone: &Path,
    model: &Model,
    effort: Option<Effort>,
    session_timeout: Duration,
) -> [String; 4] {
    let mut excludes = Vec::new();
    for dir in clone.ancestors().skip(1) {
        let pattern = escape_glob(dir.to_string_lossy().trim_end_matches('/'));
        excludes.push(format!("{pattern}/*.md"));
        let clone_is_under_its_claude_dir = clone.starts_with(dir.join(".claude"));
        if !clone_is_under_its_claude_dir {
            excludes.push(format!("{pattern}/.claude/**"));
        }
    }
    let mut settings = serde_json::json!({
        "autoMemoryEnabled": false,
        "disableClaudeAiConnectors": true,
        "claudeMdExcludes": excludes,
        "disableBundledSkills": true,
        "disableWorkflows": true,
        "disableRemoteControl": true,
        "disableArtifact": true,
        "skillOverrides": BTreeMap::from(UNUSED_SKILLS.map(|skill| (skill, "off"))),
        "permissions": { "deny": UNUSED_TOOLS },
        "model": model.name().as_str(),
        "env": BTreeMap::from([BASH_DEFAULT_TIMEOUT, BASH_MAX_TIMEOUT]
            .map(|name| (name, session_timeout.as_millis().to_string()))),
    });
    if let Some(effort) = effort.filter(|effort| *effort != Effort::Max) {
        settings["effortLevel"] = effort.name().into();
    }
    [
        "--setting-sources".into(),
        "project,local".into(),
        "--settings".into(),
        settings.to_string(),
    ]
}

/// Bundled skills that `disableBundledSkills` keeps.
const UNUSED_SKILLS: [&str; 3] = ["design", "doctor", "plugin-authoring"];

const UNUSED_TOOLS: [&str; 17] = [
    "AskUserQuestion",
    "CronCreate",
    "CronDelete",
    "CronList",
    "DesignSync",
    "EnterPlanMode",
    "EnterWorktree",
    "ExitPlanMode",
    "ExitWorktree",
    "ListAgents",
    "NotebookEdit",
    "PushNotification",
    "RemoteTrigger",
    "ReportFindings",
    "ScheduleWakeup",
    "SendMessage",
    "ShareOnboardingGuide",
];

/// `path` as a `claudeMdExcludes` glob that matches it alone:
/// <https://code.claude.com/docs/en/memory#exclude-specific-claude-md-files>.
/// Claude Code's globs treat parentheses as special too, so
/// `globset::escape` won't do.
fn escape_glob(path: &str) -> String {
    path.chars()
        .map(|c| match c {
            '?' | '*' | '[' | ']' | '{' | '}' | '(' | ')' => format!("[{c}]"),
            c => c.to_string(),
        })
        .collect()
}

/// The session a turn is of.
#[derive(Clone, Copy)]
enum Session<'a> {
    /// A new session of the ID.
    Start(&'a str),
    /// The session of the ID, which the harness keeps.
    Resume(&'a str),
    /// A new session of the ID `into`, going on from the transcript `from`.
    Fork { from: &'a Path, into: &'a str },
}

impl<'a> Session<'a> {
    fn id(self) -> &'a str {
        match self {
            Session::Start(id) | Session::Resume(id) | Session::Fork { into: id, .. } => id,
        }
    }

    fn started_by(self) -> StartedBy {
        match self {
            Session::Start(_) => StartedBy::Brief,
            Session::Resume(_) | Session::Fork { .. } => StartedBy::FollowUp,
        }
    }

    /// Claude Code resumes a session by its ID from any directory, and by
    /// its transcript's path; a new session of a fixed ID from a resumed one
    /// needs `--fork-session`: <https://code.claude.com/docs/en/cli-reference>.
    fn args(self) -> Vec<&'a OsStr> {
        match self {
            Session::Start(id) => vec!["--session-id".as_ref(), id.as_ref()],
            Session::Resume(id) => vec!["--resume".as_ref(), id.as_ref()],
            Session::Fork { from, into } => vec![
                "--resume".as_ref(),
                from.as_os_str(),
                "--fork-session".as_ref(),
                "--session-id".as_ref(),
                into.as_ref(),
            ],
        }
    }
}

impl ClaudeCode {
    /// A turn of `session`, with all it keeps and answers redacted. The
    /// output it keeps is redacted line by line, and the turn or error it
    /// answers once more: a result is text of its own, such as JSON, that
    /// can hold a secret escaped once more than its line does. Its start,
    /// once its process has started, and its end, with its spend, are
    /// reported as they come.
    async fn turn(
        &self,
        spec: &SessionSpec,
        session: Session<'_>,
        prompt: &str,
    ) -> Result<Turn, SessionError> {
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
        let clone = std::fs::canonicalize(&spec.dir).unwrap_or_else(|_| spec.dir.clone());
        let environment = self.environment(&spec.environment, &spec.scratch, spec.effort, &spec.gh);
        let program = match self.0.program.locate() {
            Ok(program) => program,
            Err(missing) => return (Err(missing.into()), TurnSpend::OfTurn(Figures::default())),
        };
        let mut command = child::contained(&self.0.container, &program);
        command
            .args([
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                "bypassPermissions",
                // On every launch: the system prompt a resumed session has
                // recorded loses the text once the session is compacted, as
                // a prototype of Claude Code 2.1.352 found (#2342). Docs:
                // <https://code.claude.com/docs/en/cli-reference>.
                "--append-system-prompt",
                prompts::CLAUDE,
            ])
            .args(isolation_args(
                &clone,
                &spec.model,
                spec.effort,
                spec.session_timeout,
            ))
            .args(session.args())
            .current_dir(&spec.dir)
            .env_clear()
            .envs(environment.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .args(["--model", spec.model.name().as_str()])
            .args(
                spec.effort
                    .iter()
                    .flat_map(|effort| ["--effort", effort.name()]),
            );
        let copied = CopiedOnDrop {
            session: session.id(),
            config: configuration_dir(&environment, &spec.dir),
            to: spec.record.join("transcript.jsonl"),
            redaction: &self.0.redaction,
            copied: false,
        };
        let mut child = match command.spawn().await {
            Ok(child) => child,
            Err(e) => {
                let error =
                    SessionError::Infrastructure(format!("starting {}: {e}", self.0.program.name));
                return (Err(error), TurnSpend::OfTurn(Figures::default()));
            }
        };
        spec.report.report(Reported::TurnStarted);
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let mut stderr = child.stderr.take().expect("stderr is piped");
        let log = Mutex::new(TurnLog::default());
        let spend = Mutex::new(TurnSpend::None);
        let feed = async {
            let _ = stdin.write_all(prompt.as_bytes()).await;
            drop(stdin);
        };
        let output_path = spec.record.join(transcript::OUTPUT);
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
            let mut result = None;
            let mut own = OwnUsage::new();
            let forked = matches!(session, Session::Fork { .. });
            let mut refusal = None;
            let mut version = None;
            let mut last_message = LastMessage::default();
            let mut wait = InTurnWait::NotWaiting;
            let mut translator = self.translator();
            while let Ok(Some(line)) = lines.next_line().await {
                let line = self.0.redaction.apply(&line);
                let event = serde_json::from_str::<serde_json::Value>(&line).ok();
                if event
                    .as_ref()
                    .is_some_and(|event| event["type"] == KEEP_ALIVE)
                {
                    continue;
                }
                let followed = event.as_ref().map_or_else(Followed::default, |event| {
                    let wait_event = WaitEvent::of(event);
                    if let WaitEvent::Refused(Some(resets_at)) = wait_event {
                        refusal = Some(UsageLimit { resets_at });
                    }
                    wait.follow(&wait_event, &spec.waits, &*self.0.clock)
                });
                if followed.went_on {
                    refusal = None;
                }
                if let Some(file) = output.as_mut() {
                    let written: String = followed
                        .transcript_line
                        .into_iter()
                        .chain(translator.line(&line).iter().map(transcript::Record::line))
                        .map(|written| format!("{written}\n"))
                        .collect();
                    let _ = file.write_all(written.as_bytes()).await;
                }
                let Some(event) = event else {
                    continue;
                };
                match event["type"].as_str() {
                    // <https://code.claude.com/docs/en/agent-sdk/typescript#sdksystemmessage>
                    Some("system") if event["subtype"] == "init" => {
                        if let Some(model) = event["model"].as_str() {
                            spec.report.report(Reported::Model(model.to_string()));
                        }
                        version = event["claude_code_version"]
                            .as_str()
                            .and_then(|named| named.parse::<Version>().ok());
                    }
                    Some("result") => {
                        result = serde_json::from_value::<ResultEvent>(event).ok();
                        own.add(result.as_ref());
                        *spend.lock().expect("the spend's lock is not poisoned") =
                            turn_spend(version, result.as_ref(), (own.0.as_ref(), forked));
                    }
                    Some("assistant") => {
                        if event["parent_tool_use_id"].is_null() {
                            last_message.follow(&event);
                        }
                        let mut log = log.lock().expect("the log's lock is not poisoned");
                        for text in assistant_text(&event) {
                            log.said(&text);
                        }
                    }
                    _ => {}
                }
            }
            let waited = wait.end(&*self.0.clock);
            if let Some(file) = output.as_mut() {
                if let Some(waited) = waited {
                    let _ = file.write_all(format!("{waited}\n").as_bytes()).await;
                }
                let marker = transcript::turn_ended_marker(self.0.clock.now());
                let _ = file.write_all(format!("{marker}\n").as_bytes()).await;
            }
            (result, refusal, last_message)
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
            ran = async {
                let ((result, refusal, last_message), (), ()) =
                    tokio::join!(read_stdout, read_stderr, feed);
                (result, refusal, last_message, child.wait().await)
            } => Ok(ran),
            () = spec.waits.deadline().reached() => Err(()),
        };
        let last_uuid = match &outcome {
            Ok((_, _, last_message, _)) => last_message.uuid.as_deref(),
            Err(()) => None,
        };
        let transcript = copied.copy(last_uuid);
        let log = log.into_inner().expect("the log's lock is not poisoned");
        let _ = tokio::fs::write(spec.record.join("stderr.log"), log.errors()).await;
        let spend = spend
            .into_inner()
            .expect("the spend's lock is not poisoned");
        let Ok((result, refusal, last_message, status)) = outcome else {
            child.end().await;
            let timed_out = SessionError::TimedOut {
                log_tail: log.tail(),
            };
            return (Err(timed_out), spend);
        };
        let end = TurnEnd {
            said: result.map(Said::from),
            message: last_message.text,
            refusal,
            status,
            transcript,
            stderr_last_line: log.last_error_line(),
        };
        let turn = classify(end, session, log.tail());
        let spend = match &turn {
            Err(SessionError::CannotContinue(_)) => TurnSpend::OfTurn(Figures::default()),
            _ => spend,
        };
        (turn, spend)
    }
}

/// The last top-level assistant message a turn streamed, as its events
/// come: Claude Code streams a message's content blocks in events of their
/// own, each with the message's `id`:
/// <https://code.claude.com/docs/en/agent-sdk/typescript#sdkassistantmessage>.
#[derive(Default)]
struct LastMessage {
    id: Option<String>,
    /// The `uuid` of the last of its events that has one, which the
    /// session's transcript shares:
    /// <https://code.claude.com/docs/en/agent-sdk/file-checkpointing>.
    uuid: Option<String>,
    /// Its text blocks, joined.
    text: String,
}

impl LastMessage {
    /// Takes in the top-level assistant `event`: a block of this message, or
    /// the first of the next.
    fn follow(&mut self, event: &serde_json::Value) {
        let id = event["message"]["id"].as_str();
        if id.is_none() || id != self.id.as_deref() {
            *self = LastMessage {
                id: id.map(str::to_string),
                ..LastMessage::default()
            };
        }
        if let Some(uuid) = event["uuid"].as_str() {
            self.uuid = Some(uuid.to_string());
        }
        let texts = event["message"]["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str());
        for text in texts {
            self.text.push_str(text);
        }
    }
}

fn assistant_text(event: &serde_json::Value) -> Vec<String> {
    event["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .flat_map(|text| text.lines().map(str::to_string).collect::<Vec<_>>())
        .collect()
}

/// Copies the harness's transcript of `session` in `config` to `to`,
/// redacted, and says whether it holds the turn's `last_message`, as the
/// turn streamed it, redacted too. The transcript is at
/// `<config>/projects/<encoded cwd>/<session>.jsonl`:
/// <https://code.claude.com/docs/en/sessions>.
fn copy_transcript(
    session: &str,
    config: Option<&Path>,
    last_message: Option<&str>,
    to: &Path,
    redaction: &Redaction,
) -> Kept {
    let found = config.and_then(|config| find_transcript(config, session));
    let transcript = found.map(|transcript| redaction.apply(&String::from_utf8_lossy(&transcript)));
    match &transcript {
        Some(transcript) => {
            let _ = std::fs::write(to, transcript);
        }
        None => tracing::warn!(session, "no transcript found for the session"),
    }
    kept(transcript.as_deref(), last_message)
}

/// The harness's transcript of a turn's session, copied to the session's
/// record as [`copy_transcript`] copies it when [`CopiedOnDrop::copy`] is
/// called, or else when it is dropped.
struct CopiedOnDrop<'a> {
    session: &'a str,
    config: Option<PathBuf>,
    to: PathBuf,
    redaction: &'a Redaction,
    copied: bool,
}

impl CopiedOnDrop<'_> {
    /// Copies it now, saying whether it holds `last_message`.
    fn copy(mut self, last_message: Option<&str>) -> Kept {
        self.copy_now(last_message)
    }

    fn copy_now(&mut self, last_message: Option<&str>) -> Kept {
        self.copied = true;
        copy_transcript(
            self.session,
            self.config.as_deref(),
            last_message,
            &self.to,
            self.redaction,
        )
    }
}

impl Drop for CopiedOnDrop<'_> {
    fn drop(&mut self) {
        if !self.copied {
            self.copy_now(None);
        }
    }
}

/// The harness's configuration directory for a turn run in `dir` with
/// `environment`: its `CLAUDE_CONFIG_DIR`, or else `.claude` in its home,
/// a later value of a variable winning over an earlier one as in a spawned
/// command's: <https://code.claude.com/docs/en/env-vars>. Without `HOME`,
/// the home is the account's, as Node's `os.homedir()` finds it:
/// <https://nodejs.org/api/os.html#oshomedir>.
fn configuration_dir(environment: &[(OsString, OsString)], dir: &Path) -> Option<PathBuf> {
    let value = |name: &str| {
        environment
            .iter()
            .rfind(|(variable, _)| variable == name)
            .map(|(_, value)| PathBuf::from(value))
            .filter(|value| !value.as_os_str().is_empty())
    };
    match value("CLAUDE_CONFIG_DIR") {
        Some(config) => Some(dir.join(config)),
        None => value("HOME")
            .or_else(dirs::home_dir)
            .map(|home| home.join(".claude")),
    }
}

fn find_transcript(config: &Path, session: &str) -> Option<Vec<u8>> {
    std::fs::read_dir(config.join("projects"))
        .ok()?
        .filter_map(Result::ok)
        .find_map(|project| std::fs::read(project.path().join(format!("{session}.jsonl"))).ok())
}

#[async_trait]
impl Harness for ClaudeCode {
    /// Without an effort, the session is given no `EFFORT` either, so that
    /// none it was given chooses one.
    fn environment(
        &self,
        given: &Given,
        scratch: &Path,
        effort: Option<Effort>,
        gh: &GhReach,
    ) -> Vec<(OsString, OsString)> {
        let set = set_for_session(
            scratch,
            &self.0.bash,
            &self.0.github_token,
            effort,
            gh.config_dir(),
        );
        given
            .iter()
            .filter(|(name, _)| effort.is_some() || *name != EFFORT)
            .map(|(name, value)| (name.clone(), value.clone()))
            .chain(
                set.into_iter()
                    .map(|(name, value)| (name.into(), value.to_os_string())),
            )
            .collect()
    }

    /// A name that is no model ID of Claude's, such as an alias, is given
    /// `resolved` as it is: Claude Code runs a level its model lacks as the
    /// highest one below it, and none on a model without effort:
    /// <https://code.claude.com/docs/en/model-config#choose-an-effort-level>.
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
        self.turn(spec, Session::Start(&spec.session), &spec.prompt)
            .await
    }

    async fn resume(
        &self,
        spec: &SessionSpec,
        from: &SessionRef,
        prompt: &str,
    ) -> Result<Turn, SessionError> {
        let session = match from {
            SessionRef::Id(id) => Session::Resume(id),
            SessionRef::Record(transcript) => {
                let copy = std::path::absolute(transcript).unwrap_or_else(|_| transcript.clone());
                let session = Session::Fork {
                    from: &copy,
                    into: &spec.session,
                };
                return self.turn(spec, session, prompt).await;
            }
        };
        self.turn(spec, session, prompt).await
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;

    use linewright_core::session_env::always_passed;

    use super::*;

    #[test_log::test]
    fn every_session_is_given_every_variable_claude_code_reads_a_credential_from() {
        for name in CREDENTIAL_VARIABLES {
            assert!(always_passed(name, &PROGRAM.variables), "{name}");
        }
    }

    #[test_log::test]
    fn every_session_is_given_every_variable_claude_code_reads_request_headers_from() {
        for name in HEADER_VARIABLES {
            assert!(always_passed(name, &PROGRAM.variables), "{name}");
        }
    }

    fn exited(code: i32) -> std::process::ExitStatus {
        std::process::ExitStatus::from_raw(code << 8)
    }

    fn finished() -> Said {
        Said::Finished
    }

    /// A turn that ended as `said`, its last message `Done.`, exiting 0 with
    /// nothing to check in its transcript and nothing on standard error.
    fn ended(said: Option<Said>) -> TurnEnd {
        TurnEnd {
            said,
            message: "Done.".into(),
            refusal: None,
            status: Ok(exited(0)),
            transcript: Kept::NothingToCheck,
            stderr_last_line: None,
        }
    }

    fn classified(end: TurnEnd) -> Result<Turn, SessionError> {
        classify(end, Session::Start("session-1"), "the tail".into())
    }

    fn infrastructure(end: TurnEnd) -> String {
        match classified(end) {
            Err(SessionError::Infrastructure(reason)) => reason,
            other => panic!("expected an infrastructure failure, got {other:?}"),
        }
    }

    #[test_log::test]
    fn a_result_with_text_and_a_clean_exit_finishes_the_turn() {
        for transcript in [Kept::Holds, Kept::NothingToCheck] {
            let turn = classified(TurnEnd {
                transcript,
                ..ended(Some(finished()))
            })
            .unwrap();

            assert_eq!(turn.session, "session-1");
            assert_eq!(turn.message, "Done.");
            assert_eq!(turn.log_tail, "the tail");
        }
    }

    #[test_log::test]
    fn a_result_with_text_and_a_clean_exit_finishes_the_turn_whatever_standard_error_said() {
        let turn = classified(TurnEnd {
            stderr_last_line: Some("API overloaded (529); retrying in 8s (attempt 1/10)".into()),
            ..ended(Some(finished()))
        })
        .unwrap();

        assert_eq!(turn.message, "Done.");
    }

    #[test_log::test]
    fn an_exit_with_an_error_after_a_result_outranks_a_transcript_lacking_its_message() {
        let reason = infrastructure(TurnEnd {
            status: Ok(exited(2)),
            transcript: Kept::Lacks,
            ..ended(Some(finished()))
        });

        assert_eq!(
            reason,
            "the harness exited (exit status: 2) after its result"
        );
    }

    #[test_log::test]
    fn a_harness_that_cannot_be_waited_for_after_its_result_is_an_infrastructure_failure() {
        let reason = infrastructure(TurnEnd {
            status: Err(std::io::Error::other("no child")),
            ..ended(Some(finished()))
        });

        assert_eq!(
            reason,
            "the harness could not be waited for after its result (no child)"
        );
    }

    #[test_log::test]
    fn a_start_up_failure_says_what_its_result_says_over_standard_error() {
        let reason = infrastructure(TurnEnd {
            status: Ok(exited(1)),
            stderr_last_line: Some("an error".into()),
            ..ended(Some(Said::FailedToStart {
                reason: "some_reason_yet_unknown".into(),
                said: Some("Settings are not valid JSON".into()),
            }))
        });

        assert_eq!(
            reason,
            "the harness could not start (some_reason_yet_unknown): Settings are not valid JSON"
        );
    }

    #[test_log::test]
    fn a_start_up_failure_saying_nothing_names_its_reason_alone() {
        let reason = infrastructure(TurnEnd {
            status: Ok(exited(1)),
            ..ended(Some(Said::FailedToStart {
                reason: "config_file_invalid".into(),
                said: None,
            }))
        });

        assert_eq!(reason, "the harness could not start (config_file_invalid)");
    }

    #[test_log::test]
    fn a_refusal_without_a_finished_result_is_the_usage_limit() {
        let limit = UsageLimit {
            resets_at: "2026-11-23T08:00:00Z".parse().unwrap(),
        };

        let error = classified(TurnEnd {
            refusal: Some(limit),
            status: Ok(exited(1)),
            ..ended(Some(Said::ApiFailed {
                said: "limit reached".into(),
            }))
        })
        .unwrap_err();

        let SessionError::UsageLimit {
            limit: refused,
            session,
        } = error
        else {
            panic!("expected the usage limit, got {error:?}");
        };
        assert_eq!(refused, limit);
        assert_eq!(session, "session-1");
    }

    #[test_log::test]
    fn an_error_result_and_its_exit_with_an_error_are_the_turns_error() {
        let error = classified(TurnEnd {
            status: Ok(exited(1)),
            stderr_last_line: Some("an error".into()),
            ..ended(Some(Said::Errored {
                kind: "error_max_turns".into(),
                said: None,
            }))
        })
        .unwrap_err();

        let SessionError::Errored { kind, result, .. } = error else {
            panic!("expected the turn's error, got {error:?}");
        };
        assert_eq!(kind, "error_max_turns");
        assert_eq!(result, None);
    }

    #[test_log::test]
    fn a_result_and_a_clean_exit_with_no_transcript_is_an_infrastructure_failure() {
        let reason = infrastructure(TurnEnd {
            transcript: Kept::Absent,
            ..ended(Some(finished()))
        });

        assert_eq!(reason, "the harness kept no transcript of the session");
    }

    /// The warning on standard error with which Claude Code 2.1.340 and later
    /// end a turn whose transcript they could not save: its words as 2.1.352
    /// has them, under a directory of ours.
    const TRANSCRIPT_NOT_SAVED: &str = "Warning: Claude Code couldn't save this session's \
        transcript under /home/linewright/.claude/projects/-repo";

    #[test_log::test]
    fn a_turn_whose_transcript_could_not_be_saved_says_what_the_harness_warned() {
        let reason = infrastructure(TurnEnd {
            transcript: Kept::Absent,
            stderr_last_line: Some(TRANSCRIPT_NOT_SAVED.into()),
            ..ended(Some(finished()))
        });

        assert_eq!(
            reason,
            format!("the harness kept no transcript of the session: {TRANSCRIPT_NOT_SAVED}")
        );
    }

    #[test_log::test]
    fn an_error_result_with_text_is_the_turns_error_saying_it() {
        let said = "Skill `brief` could not build its prompt: `!git log` exited 1";
        let event = serde_json::json!({
            "type": "result", "subtype": "success", "is_error": true, "result": said,
        });

        let error = classified(TurnEnd {
            status: Ok(exited(1)),
            ..ended(Some(Said::from(ResultEvent::deserialize(&event).unwrap())))
        })
        .unwrap_err();

        let SessionError::Errored { kind, result, .. } = error else {
            panic!("expected the turn's error, got {error:?}");
        };
        assert_eq!(kind, "success");
        assert_eq!(result.as_deref(), Some(said));
    }

    #[test_log::test]
    fn a_failure_of_the_harnesss_api_is_an_infrastructure_failure() {
        let reason = infrastructure(TurnEnd {
            status: Ok(exited(1)),
            ..ended(Some(Said::ApiFailed {
                said: "API Error: 529 Overloaded".into(),
            }))
        });

        assert_eq!(
            reason,
            "the harness's API failed (API Error: 529 Overloaded)"
        );
    }

    #[test_log::test]
    fn an_exit_without_a_result_is_no_result() {
        let error = classified(TurnEnd {
            status: Ok(exited(1)),
            stderr_last_line: Some("an error".into()),
            ..ended(None)
        })
        .unwrap_err();

        let SessionError::NoResult { why, log_tail } = error else {
            panic!("expected no result, got {error:?}");
        };
        assert_eq!(why, "the harness exited (exit status: 1) without a result");
        assert_eq!(log_tail, "the tail");
    }

    /// Replies of the agent's that read like the usage limit, as Claude Code
    /// 2.1.332's changelog names them:
    /// <https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md>.
    const REPLIES_LIKE_THE_USAGE_LIMIT: [&str; 2] = [
        "You've hit your usage limit on retries for this test, so I stopped.",
        "You've used the last fixture the issue named.",
    ];

    #[test_log::test]
    fn a_reply_that_reads_like_the_usage_limit_is_no_wait_for_it() {
        for reply in REPLIES_LIKE_THE_USAGE_LIMIT {
            let event = serde_json::json!({
                "type": "assistant",
                "message": {"content": [{"type": "text", "text": reply}]},
            });

            assert_eq!(WaitEvent::of(&event), WaitEvent::Other, "{reply}");
        }
    }

    #[test_log::test]
    fn an_event_of_a_type_the_stream_is_not_known_to_carry_leaves_a_wait_as_it_was() {
        let waits = linewright_core::usage_limit::UsageLimitWaits::default();
        let clock = std::sync::Arc::new(linewright_core::testing::FakeClock::new());
        let session = waits.session(
            clock.clone(),
            std::time::Duration::from_hours(1),
            linewright_core::harness::HarnessKind::Claude,
        );
        let mut wait = InTurnWait::NotWaiting;
        let refused = serde_json::json!({
            "type": "rate_limit_event",
            "rate_limit_info": {"status": "rejected", "resetsAt": 1_791_877_800},
        });
        let retried = serde_json::json!({
            "type": "system", "subtype": "api_retry", "error": "rate_limit",
        });
        let unknown = serde_json::json!({"type": "a_type_yet_unknown"});

        let mut went_on = Vec::new();
        for event in [&refused, &unknown, &retried, &unknown] {
            let followed = wait.follow(&WaitEvent::of(event), &session, &*clock);
            went_on.push(followed.went_on);
        }

        assert_eq!(went_on, [false; 4]);
        assert!(matches!(wait, InTurnWait::Retrying(_)));
    }

    #[test_log::test]
    fn a_result_that_reads_like_the_usage_limit_finishes_the_turn() {
        for reply in REPLIES_LIKE_THE_USAGE_LIMIT {
            let event = serde_json::json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "result": reply,
            });

            let said = Said::from(ResultEvent::deserialize(&event).unwrap());

            assert_eq!(said, Said::Finished, "{reply}");
        }
    }

    const TRANSCRIPT: &str = "\
{\"type\":\"user\",\"uuid\":\"m-1\",\"parentUuid\":null}
{\"type\":\"assistant\",\"uuid\":\"m-2\",\"parentUuid\":\"m-1\"}
";

    #[test_log::test]
    fn a_transcript_holds_a_message_it_has_an_entry_for() {
        assert_eq!(kept(Some(TRANSCRIPT), Some("m-2")), Kept::Holds);
    }

    #[test_log::test]
    fn a_transcript_naming_a_message_only_as_another_entrys_parent_lacks_it() {
        let transcript = TRANSCRIPT.lines().next().unwrap();

        assert_eq!(kept(Some(transcript), Some("m-2")), Kept::Lacks);
        assert_eq!(
            kept(
                Some("{\"type\":\"user\",\"uuid\":\"m-3\",\"parentUuid\":\"m-2\"}"),
                Some("m-2")
            ),
            Kept::Lacks
        );
    }

    #[test_log::test]
    fn no_transcript_holds_a_message() {
        assert_eq!(kept(None, Some("m-2")), Kept::Absent);
    }

    #[test_log::test]
    fn a_turn_that_streamed_no_message_has_nothing_to_check() {
        assert_eq!(kept(Some(TRANSCRIPT), None), Kept::NothingToCheck);
        assert_eq!(kept(None, None), Kept::NothingToCheck);
    }

    fn environment(variables: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        variables
            .iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect()
    }

    #[test_log::test]
    fn the_harness_is_configured_in_the_last_claude_config_dir_of_the_turn_over_its_home() {
        let environment = environment(&[
            ("HOME", "/home/linewright"),
            ("CLAUDE_CONFIG_DIR", "/etc/claude"),
            ("CLAUDE_CONFIG_DIR", "/srv/claude"),
        ]);

        assert_eq!(
            configuration_dir(&environment, Path::new("/clone")),
            Some(PathBuf::from("/srv/claude"))
        );
    }

    #[test_log::test]
    fn a_relative_claude_config_dir_is_in_the_directory_the_turn_runs_in() {
        let environment = environment(&[("CLAUDE_CONFIG_DIR", ".claude-config")]);

        assert_eq!(
            configuration_dir(&environment, Path::new("/clone")),
            Some(PathBuf::from("/clone/.claude-config"))
        );
    }

    #[test_log::test]
    fn a_claude_config_dir_starting_with_a_tilde_is_a_directory_named_tilde_where_the_turn_runs() {
        let environment =
            environment(&[("CLAUDE_CONFIG_DIR", "~/x"), ("HOME", "/home/linewright")]);

        assert_eq!(
            configuration_dir(&environment, Path::new("/clone")),
            Some(PathBuf::from("/clone/~/x"))
        );
    }

    #[test_log::test]
    fn without_a_claude_config_dir_the_harness_is_configured_in_its_home() {
        let environment = environment(&[("CLAUDE_CONFIG_DIR", ""), ("HOME", "/home/linewright")]);

        assert_eq!(
            configuration_dir(&environment, Path::new("/clone")),
            Some(PathBuf::from("/home/linewright/.claude"))
        );
    }
}
