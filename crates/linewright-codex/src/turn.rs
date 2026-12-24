//! What a turn's conversation with `codex app-server` decides: the answer
//! to each request of the server's, what the turn's notifications tell, and
//! the outcome of the turn they end.

use std::collections::{BTreeMap, HashMap};
use std::io::Write as _;

use linewright_core::cost::TurnSpend;
use linewright_core::domain::Timestamp;
use linewright_core::harness::{SessionError, Turn, TurnLog, UsageLimit};
use linewright_core::json_rpc::{self, Handler, Refusal};
use linewright_core::redaction::Redaction;
use linewright_core::transcript::{self, Translator as _};
use serde_json::{Value, json};

use crate::Translator;
use crate::protocol::{
    CommandApproval, CommandDecision, Elicitation, ElicitationAction, FileChangeApproval,
    FileChangeDecision, GrantScope, Item, ItemCompleted, PermissionsGrant, PermissionsRequest,
    RateLimitSnapshot, RateLimitsRead, RateLimitsUpdated, Review, ReviewDecision, ThreadStarted,
    TokenUsage, TokenUsageUpdated, TurnCompleted, TurnError, TurnStatus, USAGE_LIMIT_EXCEEDED,
    method,
};
use crate::usage::Usage;

/// The code of the refusal of a request for a person's input, JSON-RPC's
/// first code for an error of the server's own:
/// <https://www.jsonrpc.org/specification#error_object>.
const NO_PERSON: i64 = -32000;

/// The answer to the server's request of `method` with `params`, so that a
/// turn never waits for a person: an approval is granted for the session,
/// a question for the user and an MCP server's elicitation declined, and
/// any other request refused as one the harness does not handle.
///
/// # Errors
///
/// The refusal of a question for the user, and of a request of a method the
/// harness does not handle.
pub(crate) fn answer(method: &str, params: Value) -> Result<Value, Refusal> {
    let answer = match method {
        method::COMMAND_APPROVAL => json!(CommandApproval {
            decision: CommandDecision::AcceptForSession,
        }),
        method::FILE_CHANGE_APPROVAL => json!(FileChangeApproval {
            decision: FileChangeDecision::AcceptForSession,
        }),
        method::PERMISSIONS_APPROVAL => {
            let asked = serde_json::from_value::<PermissionsRequest>(params)
                .map_or(Value::Null, |asked| asked.permissions);
            json!(PermissionsGrant {
                permissions: if asked.is_null() { json!({}) } else { asked },
                scope: GrantScope::Session,
            })
        }
        method::EXEC_COMMAND_APPROVAL | method::APPLY_PATCH_APPROVAL => json!(Review {
            decision: ReviewDecision::ApprovedForSession,
        }),
        method::ELICITATION => json!(Elicitation {
            action: ElicitationAction::Decline,
        }),
        method::USER_INPUT => {
            return Err(Refusal {
                code: NO_PERSON,
                message: "no person takes part in this session to answer".into(),
            });
        }
        other => return Err(Refusal::method_not_found(other)),
    };
    Ok(answer)
}

/// How the session's own turn ended, as `turn/completed` told it, when the
/// harness read that it had, the text of the last message of the session's
/// own thread it completed, and the account's rate limits, as far as Codex
/// told them.
pub(crate) struct Completed {
    pub turn: crate::protocol::Turn,
    pub at: Timestamp,
    pub message: Option<String>,
    pub rate_limits: RateLimits,
}

impl Completed {
    /// The error of the turn, where the usage limit ended it.
    fn usage_limit_error(&self) -> Option<&TurnError> {
        let error = self.turn.error.as_ref()?;
        (self.turn.status == TurnStatus::Failed && error.info() == Some(USAGE_LIMIT_EXCEEDED))
            .then_some(error)
    }

    /// Whether the usage limit ended the turn while the rate limits Codex
    /// told say not when it resets, so that Codex is to read them.
    pub fn needs_rate_limits(&self) -> bool {
        self.usage_limit_error().is_some() && self.rate_limits.resets_at().is_none()
    }

    /// The outcome of the turn of the thread `thread`, where the usage limit
    /// ended it: the usage limit, which resets once each window of the rate
    /// limits that reached its limit does, or else when the turn's message
    /// says it does, read in the time zone `zone`; or, where neither says
    /// when, the infrastructure's failure.
    fn usage_limited<Tz: chrono::TimeZone>(&self, thread: &str, zone: &Tz) -> Option<SessionError> {
        let said = &self.usage_limit_error()?.message;
        let resets_at = self
            .rate_limits
            .resets_at()
            .or_else(|| crate::usage_limit::resets_at(said, self.at, zone));
        Some(match resets_at {
            Some(resets_at) => SessionError::UsageLimit {
                limit: UsageLimit { resets_at },
                session: thread.to_string(),
            },
            None => SessionError::Infrastructure(format!(
                "the harness ended the turn for the usage limit without saying when it resets \
                 ({said})"
            )),
        })
    }
}

/// The account's rate limits, by the limit each is of.
#[derive(Clone, Debug, Default)]
pub(crate) struct RateLimits(BTreeMap<Option<String>, RateLimitSnapshot>);

impl RateLimits {
    /// The rate limits `read` tells.
    pub fn read(read: RateLimitsRead) -> RateLimits {
        let mut limits = RateLimits::default();
        limits.update(&read.rate_limits);
        for (id, mut snapshot) in read.rate_limits_by_limit_id.into_iter().flatten() {
            snapshot.limit_id = Some(id);
            limits.update(&snapshot);
        }
        limits
    }

    /// Updates them as `snapshot` says.
    fn update(&mut self, snapshot: &RateLimitSnapshot) {
        self.0
            .entry(snapshot.limit_id.clone())
            .or_default()
            .update(snapshot);
    }

    /// When the usage limit lifts, as far as they tell: once each limit that
    /// has reached it resets.
    fn resets_at(&self) -> Option<Timestamp> {
        self.0
            .values()
            .filter_map(RateLimitSnapshot::resets_at)
            .max()
    }
}

/// What a turn's conversation tells, as the connection reads it: it keeps
/// each line's records in the session's output, and follows the session's
/// own thread and turn.
pub(crate) struct Follower<'a> {
    pub redaction: &'a Redaction,
    pub clock: &'a dyn linewright_core::clock::Clock,
    /// Where the turn's records go, if it could be opened.
    pub output: Option<std::fs::File>,
    pub translator: Translator,
    pub log: TurnLog,
    /// The session's own thread, once it is open.
    thread: Option<String>,
    /// The session's turn, once it has started.
    pub turn: Option<String>,
    /// The model the session's own thread runs on, once it is open.
    model: Option<String>,
    /// The model each other thread runs on, as its start told it.
    models: HashMap<String, String>,
    /// What the turn's requests used, in the session's own thread and its
    /// sub-agents'.
    usage: Usage,
    /// The text of the last message of the session's own thread in each of
    /// its turns.
    messages: HashMap<String, String>,
    /// Each turn of the session's own thread that has completed.
    completed: HashMap<String, crate::protocol::Turn>,
    /// The account's rate limits, as the updates of them told them.
    rate_limits: RateLimits,
}

impl<'a> Follower<'a> {
    pub fn new(
        redaction: &'a Redaction,
        clock: &'a dyn linewright_core::clock::Clock,
        output: Option<std::fs::File>,
    ) -> Follower<'a> {
        Follower {
            redaction,
            clock,
            output,
            translator: Translator::default(),
            log: TurnLog::default(),
            thread: None,
            turn: None,
            model: None,
            models: HashMap::new(),
            usage: Usage::default(),
            messages: HashMap::new(),
            completed: HashMap::new(),
            rate_limits: RateLimits::default(),
        }
    }

    /// Writes `line`, ended, to the output.
    pub fn write(&mut self, line: &str) {
        if let Some(output) = self.output.as_mut() {
            let _ = output.write_all(format!("{line}\n").as_bytes());
        }
    }

    /// Writes the line that ends the turn's records.
    pub fn end_output(&mut self) {
        let marker = transcript::turn_ended_marker(self.clock.now());
        self.write(&marker);
        if let Some(output) = self.output.as_mut() {
            let _ = output.flush();
        }
    }

    fn own(&self, thread: &str) -> bool {
        self.thread.as_deref() == Some(thread)
    }

    /// Whether `updated` tells of the session's turn: of the session's own
    /// thread in that turn, or of another thread, a sub-agent's, once the
    /// turn has started. Any other tells what came before the turn.
    fn of_turn(&self, updated: &TokenUsageUpdated) -> bool {
        match self.turn.as_deref() {
            None => false,
            Some(turn) => !self.own(&updated.thread_id) || updated.turn_id == turn,
        }
    }

    /// Takes the session's own thread, `thread`, as opened on `model`; a
    /// thread it started has used nothing before its turn.
    pub fn opened(&mut self, thread: &str, model: &str, started: bool) {
        self.thread = Some(thread.to_string());
        self.model = Some(model.to_string());
        if started {
            self.usage.before_turn(thread, TokenUsage::default());
        }
    }

    /// What the turn's requests spent, by the model of each thread: a
    /// sub-agent's thread whose model was not told runs on the session's.
    pub fn spend(&self) -> TurnSpend {
        let session = self.model.clone().unwrap_or_default();
        self.usage.spend(|thread| {
            if self.own(thread) {
                return session.clone();
            }
            self.models
                .get(thread)
                .cloned()
                .unwrap_or_else(|| session.clone())
        })
    }
}

impl Handler for Follower<'_> {
    type Output = Completed;

    fn line(&mut self, line: &str) {
        let line = self.redaction.apply(line);
        let records: Vec<String> = self
            .translator
            .line(&line)
            .iter()
            .map(transcript::Record::line)
            .collect();
        for record in records {
            self.write(&record);
        }
    }

    fn notification(&mut self, method: &str, params: Value) {
        match method {
            method::ITEM_COMPLETED => {
                let Ok(completed) = serde_json::from_value::<ItemCompleted>(params) else {
                    return;
                };
                if let Item::AgentMessage(said) = Item::of(&completed.item)
                    && self.own(&completed.thread_id)
                {
                    self.log.said(&said.text);
                    self.messages.insert(completed.turn_id, said.text);
                }
            }
            method::THREAD_STARTED => {
                let Ok(started) = serde_json::from_value::<ThreadStarted>(params) else {
                    return;
                };
                if let Some(model) = started.thread.model {
                    self.models.insert(started.thread.id, model);
                }
            }
            method::TOKEN_USAGE_UPDATED => {
                let Ok(updated) = serde_json::from_value::<TokenUsageUpdated>(params) else {
                    return;
                };
                if self.of_turn(&updated) {
                    self.usage.told(&updated.thread_id, updated.token_usage);
                } else {
                    self.usage
                        .before_turn(&updated.thread_id, updated.token_usage.total);
                }
            }
            method::TURN_COMPLETED => {
                let Ok(completed) = serde_json::from_value::<TurnCompleted>(params) else {
                    return;
                };
                if self.own(&completed.thread_id) {
                    self.completed
                        .insert(completed.turn.id.clone(), completed.turn);
                }
            }
            method::RATE_LIMITS_UPDATED => {
                let Ok(updated) = serde_json::from_value::<RateLimitsUpdated>(params) else {
                    return;
                };
                self.rate_limits.update(&updated.rate_limits);
            }
            _ => {}
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
        answer(method, params)
    }

    fn finished(&mut self) -> Option<Completed> {
        let turn = self.completed.remove(self.turn.as_deref()?)?;
        let message = self.messages.remove(&turn.id);
        Some(Completed {
            turn,
            at: self.clock.now(),
            message,
            rate_limits: self.rate_limits.clone(),
        })
    }
}

/// The outcome of the turn of the thread `thread` that ended as `completed`
/// says, Codex stating its times in the time zone `zone`.
pub(crate) fn classify<Tz: chrono::TimeZone>(
    thread: String,
    completed: Completed,
    log_tail: String,
    zone: &Tz,
) -> Result<Turn, SessionError> {
    if let Some(limited) = completed.usage_limited(&thread, zone) {
        return Err(limited);
    }
    let Completed { turn, message, .. } = completed;
    if turn.status == TurnStatus::Completed {
        return match message.filter(|message| !message.trim().is_empty()) {
            Some(message) => Ok(Turn {
                session: thread,
                message,
                log_tail,
            }),
            None => Err(SessionError::NoResult {
                why: "the harness completed the turn without a message".into(),
                log_tail,
            }),
        };
    }
    let info = turn
        .error
        .as_ref()
        .and_then(|error| error.info())
        .map(str::to_string);
    let transient = turn.error.as_ref().is_some_and(TurnError::is_transient);
    let said = turn.error.map(|error| error.message);
    if turn.status == TurnStatus::Failed
        && transient
        && let Some(info) = info.as_deref()
    {
        return Err(SessionError::Infrastructure(match said {
            Some(said) => format!("the harness's service failed ({info}): {said}"),
            None => format!("the harness's service failed ({info})"),
        }));
    }
    let status = match turn.status {
        TurnStatus::Interrupted => "interrupted",
        TurnStatus::InProgress => "inProgress",
        TurnStatus::Completed | TurnStatus::Failed | TurnStatus::Unknown => "failed",
    };
    Err(SessionError::Errored {
        kind: info.unwrap_or_else(|| status.to_string()),
        result: said,
        log_tail,
    })
}

/// The outcome of a turn whose conversation failed with `error` before the
/// turn completed, the harness having exited as `exited` says, if it did: a
/// stream broken by the harness's exit is the exit's, not the
/// infrastructure's.
pub(crate) fn broken_off(
    error: &json_rpc::Error,
    exited: Option<&std::io::Result<std::process::ExitStatus>>,
    log_tail: String,
) -> SessionError {
    match error {
        json_rpc::Error::Io { .. } if !matches!(exited, Some(Ok(_))) => {
            SessionError::Infrastructure(error.to_string())
        }
        json_rpc::Error::Ended { .. } | json_rpc::Error::Io { .. } => SessionError::NoResult {
            why: match exited {
                Some(Ok(status)) => {
                    format!("the harness exited ({status}) before the turn completed")
                }
                Some(Err(e)) => format!("the harness could not be waited for: {e}"),
                None => "the harness closed its output before the turn completed".into(),
            },
            log_tail,
        },
        json_rpc::Error::Refused {
            method,
            code,
            message,
        } => SessionError::Errored {
            kind: "refused".into(),
            result: Some(format!("{method}: {message} ({code})")),
            log_tail,
        },
        json_rpc::Error::Malformed { .. } => SessionError::Infrastructure(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::ExitStatusExt;

    use super::*;

    #[test_log::test]
    fn a_stream_broken_by_codex_exiting_is_no_result_naming_its_exit() {
        let error = json_rpc::Error::Io {
            method: Some("turn/start"),
            error: std::io::ErrorKind::BrokenPipe.into(),
        };
        let exited = Ok(std::process::ExitStatus::from_raw(3 << 8));

        let ended = broken_off(&error, Some(&exited), "tail".into());

        let SessionError::NoResult { why, log_tail } = ended else {
            panic!("expected no result, got {ended:?}");
        };
        assert_eq!(
            why,
            "the harness exited (exit status: 3) before the turn completed"
        );
        assert_eq!(log_tail, "tail");
    }

    #[test_log::test]
    fn a_stream_broken_while_codex_runs_fails_on_its_infrastructure() {
        let error = json_rpc::Error::Io {
            method: Some("turn/start"),
            error: std::io::ErrorKind::BrokenPipe.into(),
        };

        let ended = broken_off(&error, None, "tail".into());

        assert!(
            matches!(ended, SessionError::Infrastructure(_)),
            "{ended:?}"
        );
    }
}
