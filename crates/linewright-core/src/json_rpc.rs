//! JSON-RPC over a peer's byte streams, one message to a line, as a child's
//! standard streams carry it: <https://www.jsonrpc.org/specification>.
//!
//! A [`Connection`] numbers its requests, matches the peer's answers to
//! them, tells a [`Handler`] each notification of the peer's, and writes the
//! handler's answer to each request of the peer's, so that each is answered
//! exactly once.

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

/// How the messages a connection sends are framed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Envelope {
    /// Each message carries `"jsonrpc": "2.0"`, as JSON-RPC 2.0 asks.
    JsonRpc2,
    /// No message carries a `jsonrpc` member.
    Bare,
}

/// What a connection tells of the peer's messages, and how it answers the
/// peer's requests.
pub trait Handler {
    /// What [`Connection::listen`] gives once the handler has finished.
    type Output;

    /// Told each line the peer sends, as sent without its line ending,
    /// before the connection handles it.
    fn line(&mut self, line: &str) {
        let _ = line;
    }

    /// Told each notification of the peer's, in order, with its parameters,
    /// `null` where it has none. A message of a method with a null `id` is
    /// a notification, as JSON-RPC 1.0 frames one.
    fn notification(&mut self, method: &str, params: Value);

    /// The answer to the peer's request: its result, or its refusal. The
    /// connection writes it to the peer.
    ///
    /// # Errors
    ///
    /// The refusal the peer is answered with.
    fn request(&mut self, method: &str, params: Value) -> Result<Value, Refusal>;

    /// What [`Connection::listen`] returns, once the notifications told so
    /// far finish the listen; `None` while they do not. A listen asks before
    /// it reads each line. By default, `None`: a handler for calls alone
    /// never finishes a listen.
    fn finished(&mut self) -> Option<Self::Output> {
        None
    }
}

/// A refusal of a request: a JSON-RPC error object:
/// <https://www.jsonrpc.org/specification#error_object>.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: i64,
    pub message: String,
}

impl Refusal {
    /// The refusal of a request of `method`, which the receiver does not
    /// handle.
    pub fn method_not_found(method: &str) -> Refusal {
        Refusal {
            code: METHOD_NOT_FOUND,
            message: format!("Method not found: {method}"),
        }
    }
}

/// JSON-RPC's code of a method that does not exist or is not available.
const METHOD_NOT_FOUND: i64 = -32601;

/// Why a call, a notification or a listen failed. `method` names the
/// method of the call or notification it concerns, and is `None` for a
/// listen, which concerns none.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("could not write to the peer or read from it{}: {error}", in_method(*.method))]
    Io {
        method: Option<&'static str>,
        error: std::io::Error,
    },
    #[error("the peer ended{}", in_method(*.method))]
    Ended { method: Option<&'static str> },
    #[error("the peer sent a malformed message{}: {why}", in_method(*.method))]
    Malformed {
        method: Option<&'static str>,
        why: String,
    },
    #[error("the peer refused {method}: {code} {message}")]
    Refused {
        method: &'static str,
        code: i64,
        message: String,
    },
}

fn in_method(method: Option<&str>) -> String {
    method.map_or_else(String::new, |method| format!(" in {method}"))
}

/// A JSON-RPC connection to a peer.
pub struct Connection {
    from_peer: Box<dyn AsyncBufRead + Unpin + Send>,
    to_peer: Box<dyn AsyncWrite + Unpin + Send>,
    envelope: Envelope,
    next_id: u64,
}

impl Connection {
    /// The connection to the peer that writes `from_peer` and reads
    /// `to_peer`, framing what it sends as `envelope` says. Dropping it
    /// closes `to_peer`.
    pub fn new(
        from_peer: impl AsyncRead + Unpin + Send + 'static,
        to_peer: impl AsyncWrite + Unpin + Send + 'static,
        envelope: Envelope,
    ) -> Connection {
        Connection {
            from_peer: Box::new(BufReader::new(from_peer)),
            to_peer: Box::new(to_peer),
            envelope,
            next_id: 0,
        }
    }

    /// Sends a request of `method` and gives its answer's result, telling
    /// `handler` each line, notification and request of the peer's before
    /// the answer. Answers to other requests, and lines of JSON that hold no
    /// message, are passed over.
    ///
    /// # Errors
    ///
    /// [`Error::Refused`] when the peer answers with an error,
    /// [`Error::Malformed`] when it sends a line that is not JSON, or an
    /// answer that is neither a `T` result nor an error object,
    /// [`Error::Ended`] when it ends before it answers, and [`Error::Io`]
    /// when the streams fail.
    pub async fn call<T: DeserializeOwned, H: Handler>(
        &mut self,
        method: &'static str,
        params: Value,
        handler: &mut H,
    ) -> Result<T, Error> {
        let id = json!(self.next_id);
        self.next_id += 1;
        self.send(
            message([
                ("id", id.clone()),
                ("method", json!(method)),
                ("params", params),
            ]),
            Some(method),
        )
        .await?;
        loop {
            let Some(answer) = self.read(Some(method), handler).await? else {
                continue;
            };
            if answer.id != id {
                continue;
            }
            let malformed = |why| Error::Malformed {
                method: Some(method),
                why,
            };
            return match answer.outcome {
                Outcome::Result(result) => {
                    serde_json::from_value(result).map_err(|e| malformed(e.to_string()))
                }
                Outcome::Refused(Refusal { code, message }) => Err(Error::Refused {
                    method,
                    code,
                    message,
                }),
                Outcome::Malformed(why) => Err(malformed(why)),
            };
        }
    }

    /// Sends a notification of `method`.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the stream to the peer fails.
    pub async fn notify(&mut self, method: &'static str, params: Value) -> Result<(), Error> {
        self.send(
            message([("method", json!(method)), ("params", params)]),
            Some(method),
        )
        .await
    }

    /// Reads the peer's messages, telling `handler` each line, notification
    /// and request, until [`Handler::finished`] gives its output. Answers to
    /// requests are passed over.
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] when the peer sends a line that is not JSON,
    /// [`Error::Ended`] when it ends before the handler finishes,
    /// and [`Error::Io`] when the streams fail.
    pub async fn listen<H: Handler>(&mut self, handler: &mut H) -> Result<H::Output, Error> {
        loop {
            if let Some(output) = handler.finished() {
                return Ok(output);
            }
            self.read(None, handler).await?;
        }
    }

    /// Reads a line of the peer's, handling a notification or request in it,
    /// and gives the answer it holds, if any. Errors name `method`.
    async fn read<H: Handler>(
        &mut self,
        method: Option<&'static str>,
        handler: &mut H,
    ) -> Result<Option<Answer>, Error> {
        let mut line = String::new();
        let read = self
            .from_peer
            .read_line(&mut line)
            .await
            .map_err(|error| Error::Io { method, error })?;
        if read == 0 {
            return Err(Error::Ended { method });
        }
        let line = line.trim_end_matches(['\n', '\r']);
        handler.line(line);
        if line.trim().is_empty() {
            return Ok(None);
        }
        let incoming = serde_json::from_str(line)
            .map(parse)
            .map_err(|e| Error::Malformed {
                method,
                why: e.to_string(),
            })?;
        match incoming {
            Incoming::Answer(answer) => return Ok(Some(answer)),
            Incoming::Notification {
                method: notified,
                params,
            } => handler.notification(&notified, params),
            Incoming::Request {
                id,
                method: requested,
                params,
            } => {
                let answer = match handler.request(&requested, params) {
                    Ok(result) => message([("id", id), ("result", result)]),
                    Err(Refusal { code, message: why }) => {
                        message([("id", id), ("error", json!({"code": code, "message": why}))])
                    }
                };
                self.send(answer, method).await?;
            }
            Incoming::Other => {}
        }
        Ok(None)
    }

    /// Writes `message`, framed as the envelope says, on a line of its own.
    async fn send(
        &mut self,
        mut message: Map<String, Value>,
        method: Option<&'static str>,
    ) -> Result<(), Error> {
        if self.envelope == Envelope::JsonRpc2 {
            message.insert("jsonrpc".into(), json!("2.0"));
        }
        let mut line = Value::Object(message).to_string();
        line.push('\n');
        let io = |error| Error::Io { method, error };
        self.to_peer.write_all(line.as_bytes()).await.map_err(io)?;
        self.to_peer.flush().await.map_err(io)
    }
}

fn message<const N: usize>(members: [(&str, Value); N]) -> Map<String, Value> {
    members
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
}

/// A message from the peer:
/// <https://www.jsonrpc.org/specification#request_object>.
enum Incoming {
    Answer(Answer),
    Notification {
        method: String,
        params: Value,
    },
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// JSON that is not a message, such as a log line.
    Other,
}

/// The peer's answer to the request of `id`:
/// <https://www.jsonrpc.org/specification#response_object>.
struct Answer {
    id: Value,
    outcome: Outcome,
}

enum Outcome {
    Result(Value),
    Refused(Refusal),
    /// Neither a result nor an error object, and why.
    Malformed(String),
}

/// The message `value` holds. An answer may carry a null `error` beside
/// its result, as JSON-RPC 1.0 frames one:
/// <https://www.jsonrpc.org/specification_v1#a1.2>.
fn parse(value: Value) -> Incoming {
    let Value::Object(mut members) = value else {
        return Incoming::Other;
    };
    let params = members.remove("params").unwrap_or(Value::Null);
    let id = members.remove("id").filter(|id| !id.is_null());
    match (id, members.remove("method")) {
        (Some(id), Some(Value::String(method))) => Incoming::Request { id, method, params },
        (None, Some(Value::String(method))) => Incoming::Notification { method, params },
        (Some(id), None) => {
            let error = members.remove("error").filter(|error| !error.is_null());
            let outcome = match (members.remove("result"), error) {
                (Some(result), None) => Outcome::Result(result),
                (None, Some(error)) => refusal(error),
                (Some(_), Some(_)) => {
                    Outcome::Malformed("it holds both a result and an error".into())
                }
                (None, None) => Outcome::Malformed("it holds neither a result nor an error".into()),
            };
            Incoming::Answer(Answer { id, outcome })
        }
        _ => Incoming::Other,
    }
}

fn refusal(error: Value) -> Outcome {
    #[derive(serde::Deserialize)]
    struct Object {
        code: i64,
        message: String,
    }
    match serde_json::from_value(error) {
        Ok(Object { code, message }) => Outcome::Refused(Refusal { code, message }),
        Err(e) => Outcome::Malformed(format!("its error object is malformed: {e}")),
    }
}
