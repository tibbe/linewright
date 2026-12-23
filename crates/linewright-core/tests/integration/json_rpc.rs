//! The JSON-RPC connection, against a peer that plays a script over
//! in-memory streams.

use std::convert::Infallible;

use linewright_core::json_rpc::{Connection, Envelope, Error, Handler, Refusal};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::task::JoinHandle;

/// A step of the peer's side.
enum Step {
    /// The peer reads a line, which must be this message.
    Reads(Value),
    /// The peer writes this line.
    Writes(&'static str),
}

use Step::{Reads, Writes};

/// A connection to a peer that plays `script` and then ends, and the task
/// that plays it, which panics on a message other than the scripted one.
fn connect(envelope: Envelope, script: Vec<Step>) -> (Connection, JoinHandle<()>) {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    let (from_us, mut to_us) = tokio::io::split(theirs);
    let peer = tokio::spawn(async move {
        let mut from_us = BufReader::new(from_us).lines();
        for step in script {
            match step {
                Reads(expected) => {
                    let line = from_us
                        .next_line()
                        .await
                        .unwrap()
                        .expect("the connection sent the scripted message");
                    let sent: Value = serde_json::from_str(&line).unwrap();
                    assert_eq!(sent, expected);
                }
                Writes(line) => {
                    to_us.write_all(line.as_bytes()).await.unwrap();
                    to_us.write_all(b"\n").await.unwrap();
                }
            }
        }
    });
    let (from_peer, to_peer) = tokio::io::split(ours);
    (Connection::new(from_peer, to_peer, envelope), peer)
}

/// A handler that keeps what it is told, refuses each request with
/// method-not-found, and finishes a listen at a notification of `done`
/// with its parameters.
#[derive(Default)]
struct Recorder {
    lines: Vec<String>,
    notifications: Vec<(String, Value)>,
    requests: Vec<(String, Value)>,
    done: Option<Value>,
}

impl Handler for Recorder {
    type Output = Value;

    fn line(&mut self, line: &str) {
        self.lines.push(line.to_string());
    }

    fn notification(&mut self, method: &str, params: Value) {
        if method == "done" {
            self.done = Some(params.clone());
        }
        self.notifications.push((method.to_string(), params));
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, Refusal> {
        self.requests.push((method.to_string(), params));
        Err(Refusal::method_not_found(method))
    }

    fn finished(&mut self) -> Option<Value> {
        self.done.take()
    }
}

/// A handler that approves each request.
struct Approver;

impl Handler for Approver {
    type Output = Infallible;

    fn notification(&mut self, _: &str, _: Value) {}

    fn request(&mut self, _: &str, _: Value) -> Result<Value, Refusal> {
        Ok(json!({"decision": "accept"}))
    }
}

#[test_log::test(tokio::test)]
async fn call_gives_the_result_of_the_answer_with_its_id() {
    let (mut connection, peer) = connect(
        Envelope::JsonRpc2,
        vec![
            Reads(json!({"jsonrpc": "2.0", "id": 0, "method": "first", "params": {"a": 1}})),
            Writes(r#"{"jsonrpc":"2.0","id":0,"result":"one"}"#),
            Reads(json!({"jsonrpc": "2.0", "id": 1, "method": "second", "params": null})),
            Writes(r#"{"jsonrpc":"2.0","id":7,"result":"stray"}"#),
            Writes(r#"{"jsonrpc":"2.0","id":1,"result":"two"}"#),
        ],
    );
    let mut handler = Recorder::default();

    let first: String = connection
        .call("first", json!({"a": 1}), &mut handler)
        .await
        .unwrap();
    let second: String = connection
        .call("second", Value::Null, &mut handler)
        .await
        .unwrap();

    assert_eq!((first.as_str(), second.as_str()), ("one", "two"));
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_bare_connection_sends_no_jsonrpc_member_and_reads_answers_without_one() {
    let (mut connection, peer) = connect(
        Envelope::Bare,
        vec![
            Reads(json!({"id": 0, "method": "initialize", "params": {}})),
            Writes(r#"{"id":0,"result":{"ok":true}}"#),
            Reads(json!({"method": "initialized", "params": {}})),
        ],
    );

    let answer: Value = connection
        .call("initialize", json!({}), &mut Recorder::default())
        .await
        .unwrap();
    connection.notify("initialized", json!({})).await.unwrap();

    assert_eq!(answer, json!({"ok": true}));
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_jsonrpc2_notification_carries_the_jsonrpc_member() {
    let (mut connection, peer) = connect(
        Envelope::JsonRpc2,
        vec![Reads(
            json!({"jsonrpc": "2.0", "method": "cancel", "params": {"id": 3}}),
        )],
    );

    connection.notify("cancel", json!({"id": 3})).await.unwrap();

    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn the_handler_is_told_each_line_and_each_notification_before_the_answer() {
    let (mut connection, peer) = connect(
        Envelope::JsonRpc2,
        vec![
            Reads(json!({"jsonrpc": "2.0", "id": 0, "method": "load", "params": {}})),
            Writes(r#"{"jsonrpc":"2.0","method":"update","params":{"n":1}}"#),
            Writes(r#"{"jsonrpc":"2.0","method":"update","params":{"n":2}}"#),
            Writes(r#"{"jsonrpc":"2.0","id":0,"result":null}"#),
        ],
    );
    let mut handler = Recorder::default();

    let (): () = connection
        .call("load", json!({}), &mut handler)
        .await
        .unwrap();

    assert_eq!(
        handler.notifications,
        [
            ("update".to_string(), json!({"n": 1})),
            ("update".to_string(), json!({"n": 2}))
        ]
    );
    assert_eq!(
        handler.lines,
        [
            r#"{"jsonrpc":"2.0","method":"update","params":{"n":1}}"#,
            r#"{"jsonrpc":"2.0","method":"update","params":{"n":2}}"#,
            r#"{"jsonrpc":"2.0","id":0,"result":null}"#
        ]
    );
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn listen_tells_notifications_between_calls_until_the_handler_finishes() {
    let (mut connection, peer) = connect(
        Envelope::Bare,
        vec![
            Reads(json!({"id": 0, "method": "turn/start", "params": {}})),
            Writes(r#"{"id":0,"result":{"turn":"t1"}}"#),
            Writes(r#"{"method":"item","params":{"text":"hello"}}"#),
            Writes(r#"{"method":"done","params":{"status":"completed"}}"#),
            Writes(r#"{"method":"item","params":{"text":"later"}}"#),
        ],
    );
    let mut handler = Recorder::default();

    let _: Value = connection
        .call("turn/start", json!({}), &mut handler)
        .await
        .unwrap();
    let finished = connection.listen(&mut handler).await.unwrap();

    assert_eq!(finished, json!({"status": "completed"}));
    assert_eq!(
        handler.notifications,
        [
            ("item".to_string(), json!({"text": "hello"})),
            ("done".to_string(), json!({"status": "completed"}))
        ]
    );
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn listen_returns_at_once_when_a_notification_during_a_call_finished_the_handler() {
    let (mut connection, peer) = connect(
        Envelope::Bare,
        vec![
            Reads(json!({"id": 0, "method": "turn/start", "params": {}})),
            Writes(r#"{"method":"done","params":"early"}"#),
            Writes(r#"{"id":0,"result":null}"#),
        ],
    );
    let mut handler = Recorder::default();

    let (): () = connection
        .call("turn/start", json!({}), &mut handler)
        .await
        .unwrap();
    let finished = connection.listen(&mut handler).await.unwrap();

    assert_eq!(finished, json!("early"));
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_request_from_the_peer_during_a_call_is_answered_once_with_the_handlers_result() {
    let (mut connection, peer) = connect(
        Envelope::Bare,
        vec![
            Reads(json!({"id": 0, "method": "turn/start", "params": {}})),
            Writes(r#"{"id":"approve-1","method":"approval","params":{"command":"ls"}}"#),
            Reads(json!({"id": "approve-1", "result": {"decision": "accept"}})),
            Writes(r#"{"id":0,"result":null}"#),
            Reads(json!({"method": "after", "params": null})),
        ],
    );

    let (): () = connection
        .call("turn/start", json!({}), &mut Approver)
        .await
        .unwrap();
    connection.notify("after", Value::Null).await.unwrap();

    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_request_from_the_peer_during_a_listen_is_answered_once_with_the_handlers_refusal() {
    let (mut connection, peer) = connect(
        Envelope::JsonRpc2,
        vec![
            Writes(r#"{"jsonrpc":"2.0","id":5,"method":"fs/read","params":{"path":"/x"}}"#),
            Reads(json!({
                "jsonrpc": "2.0",
                "id": 5,
                "error": {"code": -32601, "message": "Method not found: fs/read"}
            })),
            Writes(r#"{"jsonrpc":"2.0","method":"done","params":null}"#),
        ],
    );
    let mut handler = Recorder::default();

    connection.listen(&mut handler).await.unwrap();

    assert_eq!(
        handler.requests,
        [("fs/read".to_string(), json!({"path": "/x"}))]
    );
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn an_error_answer_is_a_refusal_of_the_method() {
    let (mut connection, peer) = connect(
        Envelope::JsonRpc2,
        vec![
            Reads(json!({"jsonrpc": "2.0", "id": 0, "method": "session/load", "params": {}})),
            Writes(
                r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32002,"message":"Session not found"}}"#,
            ),
        ],
    );

    let error = connection
        .call::<Value, _>("session/load", json!({}), &mut Recorder::default())
        .await
        .unwrap_err();

    assert!(
        matches!(
            &error,
            Error::Refused { method: "session/load", code: -32002, message }
                if message == "Session not found"
        ),
        "{error:?}"
    );
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_peer_that_ends_before_the_answer_ends_the_call() {
    let (mut connection, peer) = connect(
        Envelope::JsonRpc2,
        vec![Reads(
            json!({"jsonrpc": "2.0", "id": 0, "method": "authenticate", "params": {}}),
        )],
    );

    let error = connection
        .call::<Value, _>("authenticate", json!({}), &mut Recorder::default())
        .await
        .unwrap_err();

    assert!(
        matches!(
            error,
            Error::Ended {
                method: Some("authenticate")
            }
        ),
        "{error:?}"
    );
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_peer_that_ends_before_the_handler_finishes_ends_the_listen() {
    let (mut connection, peer) = connect(
        Envelope::Bare,
        vec![Writes(r#"{"method":"item","params":{}}"#)],
    );

    let error = connection
        .listen(&mut Recorder::default())
        .await
        .unwrap_err();

    assert!(matches!(error, Error::Ended { method: None }), "{error:?}");
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_line_that_is_not_a_message_is_malformed() {
    let (mut connection, peer) = connect(
        Envelope::JsonRpc2,
        vec![
            Reads(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}})),
            Writes("not json"),
        ],
    );
    let mut handler = Recorder::default();

    let error = connection
        .call::<Value, _>("initialize", json!({}), &mut handler)
        .await
        .unwrap_err();

    assert!(
        matches!(
            error,
            Error::Malformed {
                method: Some("initialize"),
                ..
            }
        ),
        "{error:?}"
    );
    assert_eq!(handler.lines, ["not json"]);
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_result_of_the_wrong_shape_is_malformed() {
    let (mut connection, peer) = connect(
        Envelope::Bare,
        vec![
            Reads(json!({"id": 0, "method": "count", "params": null})),
            Writes(r#"{"id":0,"result":"many"}"#),
        ],
    );

    let error = connection
        .call::<u64, _>("count", Value::Null, &mut Recorder::default())
        .await
        .unwrap_err();

    assert!(
        matches!(
            error,
            Error::Malformed {
                method: Some("count"),
                ..
            }
        ),
        "{error:?}"
    );
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_notification_without_params_or_with_a_null_id_is_told_with_null_params() {
    let (mut connection, peer) = connect(
        Envelope::Bare,
        vec![
            Writes(r#"{"method":"ping"}"#),
            Writes(r#"{"id":null,"method":"done"}"#),
        ],
    );
    let mut handler = Recorder::default();

    let finished = connection.listen(&mut handler).await.unwrap();

    assert_eq!(finished, Value::Null);
    assert_eq!(
        handler.notifications,
        [
            ("ping".to_string(), Value::Null),
            ("done".to_string(), Value::Null)
        ]
    );
    assert_eq!(handler.requests, []);
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn blank_lines_json_that_is_no_message_and_other_answers_are_passed_over() {
    let (mut connection, peer) = connect(
        Envelope::JsonRpc2,
        vec![
            Reads(json!({"jsonrpc": "2.0", "id": 0, "method": "load", "params": {}})),
            Writes(""),
            Writes(r#"{"level":"info","msg":"loading"}"#),
            Writes("[1, 2]"),
            Writes(r#"{"jsonrpc":"2.0","id":9,"error":{"code":"bad"}}"#),
            Writes(r#"{"jsonrpc":"2.0","id":8}"#),
            Writes("{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":\"loaded\"}\r"),
        ],
    );
    let mut handler = Recorder::default();

    let loaded: String = connection
        .call("load", json!({}), &mut handler)
        .await
        .unwrap();

    assert_eq!(loaded, "loaded");
    assert_eq!(handler.lines.len(), 6);
    assert_eq!(
        handler.lines[5],
        r#"{"jsonrpc":"2.0","id":0,"result":"loaded"}"#
    );
    assert_eq!(handler.notifications, []);
    peer.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn an_answer_with_a_null_error_beside_its_result_gives_the_result() {
    let (mut connection, peer) = connect(
        Envelope::Bare,
        vec![
            Reads(json!({"id": 0, "method": "echo", "params": "hi"})),
            Writes(r#"{"id":0,"result":"hi","error":null}"#),
        ],
    );

    let echoed: String = connection
        .call("echo", json!("hi"), &mut Recorder::default())
        .await
        .unwrap();

    assert_eq!(echoed, "hi");
    peer.await.unwrap();
}

#[rstest::rstest]
#[case::neither(r#"{"id":0}"#)]
#[case::both(r#"{"id":0,"result":1,"error":{"code":1,"message":"no"}}"#)]
#[case::malformed_error(r#"{"id":0,"error":{"message":"no"}}"#)]
#[test_log::test(tokio::test)]
async fn an_answer_that_is_neither_a_result_nor_an_error_object_is_malformed(
    #[case] answer: &'static str,
) {
    let (mut connection, peer) = connect(
        Envelope::Bare,
        vec![
            Reads(json!({"id": 0, "method": "count", "params": null})),
            Writes(answer),
        ],
    );

    let error = connection
        .call::<Value, _>("count", Value::Null, &mut Recorder::default())
        .await
        .unwrap_err();

    assert!(
        matches!(
            error,
            Error::Malformed {
                method: Some("count"),
                ..
            }
        ),
        "{error:?}"
    );
    peer.await.unwrap();
}
