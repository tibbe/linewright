//! A client of `agy acp`, Antigravity CLI's agent over the Agent Client
//! Protocol, for the requests that copy a conversation: JSON-RPC over the
//! agent's standard streams, one message to a line:
//! <https://agentclientprotocol.com/protocol/v1/transports#stdio>.

use std::path::Path;
use std::process::Stdio;

use linewright_core::child::{Contained, ContainedCommand};
use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::Authentication;

/// A message of a conversation, as `agy acp` names it in a replay, such as
/// `step-4`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct MessageId(pub String);

/// A turn of a replayed conversation, begun by a message of the user's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayedTurn {
    /// The agent's messages in the turn, in order.
    pub messages: Vec<MessageId>,
}

/// Where a fork of a conversation ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForkPoint {
    /// After the conversation's last turn.
    Latest,
    /// After the turn holding the message.
    AfterTurnWith(MessageId),
}

/// Why a request of `agy acp` failed.
#[derive(Debug, thiserror::Error)]
pub enum AcpError {
    #[error("agy acp could not be started: {0}")]
    Start(std::io::Error),
    /// The agent does not advertise the capability, named as `initialize`
    /// names it.
    #[error("agy acp does not advertise {0}")]
    Lacks(&'static str),
    /// The agent answered the request with a JSON-RPC error.
    #[error("agy refused {method}: {code} {message}")]
    Refused {
        method: &'static str,
        code: i64,
        message: String,
    },
    #[error("agy acp ended before it answered {method}")]
    Ended { method: &'static str },
    #[error("could not send {method} to agy acp or read its answer: {error}")]
    Io {
        method: &'static str,
        error: std::io::Error,
    },
    #[error("agy acp answered {method} with {why}")]
    Malformed { method: &'static str, why: String },
    #[error("the working directory {} is not UTF-8", .0.display())]
    NotUtf8(std::path::PathBuf),
}

/// A running `agy acp`, signed in, that can load and fork conversations.
pub struct Acp {
    connection: Connection,
    version: Option<String>,
    process: Option<Contained>,
}

impl Acp {
    /// Starts `command`, `agy`'s command with its environment and working
    /// directory, as `agy acp`, and opens it as [`Acp::over`] does.
    ///
    /// # Errors
    ///
    /// [`AcpError::Start`] when it cannot be started, and those of
    /// [`Acp::over`].
    pub async fn open(
        mut command: ContainedCommand,
        sign_in: Authentication,
    ) -> Result<Acp, AcpError> {
        command
            .arg("acp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut process = command.spawn().await.map_err(AcpError::Start)?;
        let (Some(to_agent), Some(from_agent)) = (process.stdin.take(), process.stdout.take())
        else {
            return Err(AcpError::Start(std::io::Error::other(
                "its standard streams were not piped",
            )));
        };
        Acp::opened(
            Connection::new(from_agent, to_agent),
            sign_in,
            Some(process),
        )
        .await
    }

    /// Opens the agent that reads `to_agent` and writes `from_agent`: sends
    /// `initialize`, then signs in as `sign_in` says.
    ///
    /// # Errors
    ///
    /// [`AcpError::Lacks`] when the agent does not advertise `loadSession`
    /// and `sessionCapabilities.fork`, and any error of a request.
    pub async fn over(
        from_agent: impl AsyncRead + Unpin + Send + 'static,
        to_agent: impl AsyncWrite + Unpin + Send + 'static,
        sign_in: Authentication,
    ) -> Result<Acp, AcpError> {
        Acp::opened(Connection::new(from_agent, to_agent), sign_in, None).await
    }

    async fn opened(
        mut connection: Connection,
        sign_in: Authentication,
        process: Option<Contained>,
    ) -> Result<Acp, AcpError> {
        let initialized: Initialized = connection
            .call(
                "initialize",
                json!({"protocolVersion": PROTOCOL_VERSION, "clientCapabilities": {}}),
            )
            .await?;
        let capabilities = initialized.agent_capabilities;
        if !capabilities.load_session {
            return Err(AcpError::Lacks("loadSession"));
        }
        if capabilities.session_capabilities.fork.is_none() {
            return Err(AcpError::Lacks("sessionCapabilities.fork"));
        }
        let _: IgnoredAny = connection
            .call("authenticate", json!({"methodId": auth_method(sign_in)}))
            .await?;
        Ok(Acp {
            connection,
            version: initialized.agent_info.and_then(|info| info.version),
            process,
        })
    }

    /// Closes the agent's standard input and returns once the `agy acp` that
    /// [`Acp::open`] started, and everything it started, have ended.
    pub async fn close(self) {
        let Acp {
            connection,
            process,
            ..
        } = self;
        drop(connection);
        if let Some(process) = process {
            process.end().await;
        }
    }

    /// The version of `agy` the agent names itself, if it does.
    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    /// The turns of `conversation`, as `agy acp` replays it loaded in
    /// `cwd`.
    ///
    /// # Errors
    ///
    /// Any error of the request, such as `agy`'s refusal of a conversation
    /// it does not know.
    pub async fn turns(
        &mut self,
        conversation: &str,
        cwd: &Path,
    ) -> Result<Vec<ReplayedTurn>, AcpError> {
        let mut updates = Vec::new();
        let _: IgnoredAny = self
            .connection
            .request(
                "session/load",
                session_params(conversation, cwd)?,
                |update| {
                    updates.push(update);
                },
            )
            .await?;
        Ok(grouped(updates))
    }

    /// Forks `conversation`, loaded in `cwd`, at `point`, and gives the
    /// fork's conversation. `conversation` stays as it was.
    ///
    /// # Errors
    ///
    /// Any error of the request, such as `agy`'s refusal of a message it
    /// does not know.
    pub async fn fork(
        &mut self,
        conversation: &str,
        cwd: &Path,
        point: ForkPoint,
    ) -> Result<String, AcpError> {
        let mut params = session_params(conversation, cwd)?;
        if let ForkPoint::AfterTurnWith(MessageId(id)) = point {
            params["_meta"] = fork_meta(&id);
        }
        let forked: Forked = self.connection.call("session/fork", params).await?;
        Ok(forked.session_id)
    }
}

/// The turns of a replay that gave `updates`: one begun by each chunk of a
/// user's message, as `agy acp` replays a message of the user's in one
/// chunk, holding the IDs of the agent's messages after it.
fn grouped(updates: Vec<Update>) -> Vec<ReplayedTurn> {
    let mut turns: Vec<ReplayedTurn> = Vec::new();
    for update in updates {
        match update {
            Update::UserMessageChunk => turns.push(ReplayedTurn {
                messages: Vec::new(),
            }),
            Update::AgentMessageChunk {
                message_id: Some(id),
            } => {
                if let Some(turn) = turns.last_mut()
                    && turn.messages.last() != Some(&id)
                {
                    turn.messages.push(id);
                }
            }
            Update::AgentMessageChunk { message_id: None } | Update::Other => {}
        }
    }
    turns
}

/// JSON-RPC requests to the agent over its streams.
struct Connection {
    from_agent: Box<dyn AsyncBufRead + Unpin + Send>,
    to_agent: Box<dyn AsyncWrite + Unpin + Send>,
    next_id: u64,
}

impl Connection {
    fn new(
        from_agent: impl AsyncRead + Unpin + Send + 'static,
        to_agent: impl AsyncWrite + Unpin + Send + 'static,
    ) -> Connection {
        Connection {
            from_agent: Box::new(BufReader::new(from_agent)),
            to_agent: Box::new(to_agent),
            next_id: 0,
        }
    }

    /// Sends the request and gives its result, passing over the session
    /// updates the agent sends before it.
    async fn call<T: DeserializeOwned>(
        &mut self,
        method: &'static str,
        params: Value,
    ) -> Result<T, AcpError> {
        self.request(method, params, |_| {}).await
    }

    /// Sends the request and gives its result, telling `on_update` each
    /// session update the agent sends before it.
    async fn request<T: DeserializeOwned>(
        &mut self,
        method: &'static str,
        params: Value,
        mut on_update: impl FnMut(Update),
    ) -> Result<T, AcpError> {
        let id = self.next_id;
        self.next_id += 1;
        let mut request =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        request.push('\n');
        let io = |error| AcpError::Io { method, error };
        self.to_agent
            .write_all(request.as_bytes())
            .await
            .map_err(io)?;
        self.to_agent.flush().await.map_err(io)?;
        loop {
            let mut line = String::new();
            if self.from_agent.read_line(&mut line).await.map_err(io)? == 0 {
                return Err(AcpError::Ended { method });
            }
            let malformed = |e: serde_json::Error| AcpError::Malformed {
                method,
                why: e.to_string(),
            };
            match serde_json::from_str(&line).map_err(malformed)? {
                Incoming::Answer {
                    id: answered,
                    outcome,
                } if answered == id => {
                    return match outcome {
                        Outcome::Result(result) => {
                            serde_json::from_value(result).map_err(malformed)
                        }
                        Outcome::Error { code, message } => Err(AcpError::Refused {
                            method,
                            code,
                            message,
                        }),
                    };
                }
                Incoming::Update {
                    params: UpdateParams { update },
                } => on_update(update),
                Incoming::Answer { .. } | Incoming::Other(_) => {}
            }
        }
    }
}

/// The protocol's version the client speaks:
/// <https://agentclientprotocol.com/protocol/v1/initialization#protocol-version>.
const PROTOCOL_VERSION: u64 = 1;

/// The `authenticate` method of `agy acp` that signs in as `sign_in` does,
/// of those its `initialize` answer lists in `authMethods`.
fn auth_method(sign_in: Authentication) -> &'static str {
    match sign_in {
        Authentication::GeminiApiKey => "gemini-api-key",
        Authentication::ApplicationDefault => "agent-platform",
        Authentication::HostLogin => "oauth-personal",
    }
}

/// The parameters that name `conversation` loaded in `cwd`, with no MCP
/// servers: <https://agentclientprotocol.com/protocol/v1/session-setup#loading-sessions>.
fn session_params(conversation: &str, cwd: &Path) -> Result<Value, AcpError> {
    let cwd = cwd
        .to_str()
        .ok_or_else(|| AcpError::NotUtf8(cwd.to_path_buf()))?;
    Ok(json!({"sessionId": conversation, "cwd": cwd, "mcpServers": []}))
}

/// The `_meta` of a `session/fork` that forks after the turn holding the
/// message `id`, as the fork point `_meta.jetbrains.air.fork` says, which
/// `agy acp` honours: <https://antigravity.google/docs/changelog>.
fn fork_meta(id: &str) -> Value {
    json!({"jetbrains": {"air": {"fork": {"version": 1, "messageId": id}}}})
}

/// A message from the agent.
#[derive(Deserialize)]
#[serde(untagged)]
enum Incoming {
    Answer {
        id: u64,
        #[serde(flatten)]
        outcome: Outcome,
    },
    Update {
        params: UpdateParams,
    },
    /// Any other, such as a request of the agent's.
    Other(IgnoredAny),
}

/// How the agent answered a request:
/// <https://www.jsonrpc.org/specification#response_object>.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Result(Value),
    Error { code: i64, message: String },
}

/// The parameters of a `session/update`:
/// <https://agentclientprotocol.com/protocol/v1/prompt-turn#3-agent-reports-output>.
#[derive(Deserialize)]
struct UpdateParams {
    update: Update,
}

/// A session update, of those a replay is grouped by.
#[derive(Deserialize)]
#[serde(tag = "sessionUpdate", rename_all = "snake_case")]
enum Update {
    UserMessageChunk,
    AgentMessageChunk {
        #[serde(rename = "messageId")]
        message_id: Option<MessageId>,
    },
    #[serde(other)]
    Other,
}

/// The answer to `initialize`:
/// <https://agentclientprotocol.com/protocol/v1/initialization>.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Initialized {
    #[serde(default)]
    agent_capabilities: AgentCapabilities,
    agent_info: Option<AgentInfo>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentCapabilities {
    #[serde(default)]
    load_session: bool,
    #[serde(default)]
    session_capabilities: SessionCapabilities,
}

#[derive(Default, Deserialize)]
struct SessionCapabilities {
    fork: Option<Value>,
}

#[derive(Deserialize)]
struct AgentInfo {
    version: Option<String>,
}

/// The answer to `session/fork`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Forked {
    session_id: String,
}
