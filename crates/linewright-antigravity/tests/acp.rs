//! Linewright's client of `agy acp`, against exchanges recorded from
//! Antigravity CLI 1.6.3 in `tests/acp/`, its host's paths given as `/work`.
//! `without-fork.jsonl` answers with the Agent Client Protocol's documented
//! `initialize` example: <https://agentclientprotocol.com/protocol/v1/initialization>.
//! In `load-failed-turn.jsonl`, the model's API refused the second turn.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use linewright_antigravity::Authentication;
use linewright_antigravity::acp::{Acp, AcpError, ForkPoint, MessageId, ReplayedTurn};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::task::JoinHandle;

/// The conversation the recordings load and fork: three turns, the second
/// with a tool call between its two messages.
const CONVERSATION: &str = "d20bd095-dc30-4e48-9789-e171d8406380";

const CWD: &str = "/work";

/// A client opened against `agy acp`'s side of `recording`, which checks
/// each request against the recorded one, and the task that plays that
/// side, which panics on a request other than the recorded one.
async fn open(recording: &str) -> (Result<Acp, AcpError>, JoinHandle<()>) {
    let recording = recording.to_string();
    let (client, agent) = tokio::io::duplex(1 << 20);
    let (from_client, mut to_client) = tokio::io::split(agent);
    let agy = tokio::spawn(async move {
        let mut from_client = BufReader::new(from_client).lines();
        for line in recording.lines() {
            if let Some(request) = line.strip_prefix("-> ") {
                let sent = from_client
                    .next_line()
                    .await
                    .unwrap()
                    .expect("the client sent the recorded request");
                let sent: Value = serde_json::from_str(&sent).unwrap();
                let recorded: Value = serde_json::from_str(request).unwrap();
                assert_eq!(sent, recorded);
            } else if let Some(answer) = line.strip_prefix("<- ") {
                to_client.write_all(answer.as_bytes()).await.unwrap();
                to_client.write_all(b"\n").await.unwrap();
            }
        }
    });
    let (from_agent, to_agent) = tokio::io::split(client);
    let acp = Acp::over(from_agent, to_agent, Authentication::GeminiApiKey).await;
    (acp, agy)
}

/// The first `lines` of `recording`.
fn first(recording: &str, lines: usize) -> String {
    recording.lines().take(lines).collect::<Vec<_>>().join("\n")
}

fn turn(ids: &[&str]) -> ReplayedTurn {
    ReplayedTurn {
        messages: ids.iter().map(|id| MessageId((*id).to_string())).collect(),
    }
}

#[test_log::test(tokio::test)]
async fn open_signs_in_and_gives_agys_version() {
    let (acp, agy) = open(&first(include_str!("acp/load.jsonl"), 4)).await;
    let acp = acp.unwrap();

    assert_eq!(acp.version(), Some("1.6.3"));
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn open_of_an_agent_that_ends_before_it_answers_names_the_request() {
    let (acp, agy) = open(&first(include_str!("acp/load.jsonl"), 3)).await;

    let error = acp.err().expect("the agent ended");
    assert_eq!(
        error.to_string(),
        "agy acp ended before it answered authenticate"
    );
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn open_refuses_an_agent_that_cannot_fork() {
    let (acp, agy) = open(include_str!("acp/without-fork.jsonl")).await;

    let error = acp.err().expect("the agent cannot fork");
    assert_eq!(
        error.to_string(),
        "agy acp does not advertise sessionCapabilities.fork"
    );
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn turns_groups_a_replay_at_each_user_message() {
    let (acp, agy) = open(include_str!("acp/load.jsonl")).await;
    let mut acp = acp.unwrap();

    let turns = acp.turns(CONVERSATION, Path::new(CWD)).await.unwrap();

    assert_eq!(
        turns,
        [
            turn(&["step-1"]),
            turn(&["step-4", "step-6"]),
            turn(&["step-9"])
        ]
    );
    agy.await.unwrap();
}

/// A request from `agy`, the Agent Client Protocol's documented
/// `fs/read_text_file` example, which the client does not offer:
/// <https://agentclientprotocol.com/protocol/v1/file-system#reading-files>.
const READ_FILE: &str = r#"<- {"jsonrpc":"2.0","id":3,"method":"fs/read_text_file","params":{"sessionId":"sess_abc123def456","path":"/home/user/project/src/main.py","line":10,"limit":50}}"#;

#[test_log::test(tokio::test)]
async fn a_request_from_agy_is_refused_as_a_method_not_found() {
    let load = include_str!("acp/load.jsonl");
    let lines: Vec<&str> = load.lines().collect();
    let refusal = r#"-> {"jsonrpc": "2.0", "id": 3, "error": {"code": -32601, "message": "Method not found: fs/read_text_file"}}"#;
    let recording = [&lines[..6], &[READ_FILE, refusal], &lines[6..]]
        .concat()
        .join("\n");
    let (acp, agy) = open(&recording).await;
    let mut acp = acp.unwrap();

    let turns = acp.turns(CONVERSATION, Path::new(CWD)).await.unwrap();

    assert_eq!(
        turns,
        [
            turn(&["step-1"]),
            turn(&["step-4", "step-6"]),
            turn(&["step-9"])
        ]
    );
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn turns_counts_a_failed_turn() {
    let (acp, agy) = open(include_str!("acp/load-failed-turn.jsonl")).await;
    let mut acp = acp.unwrap();

    let turns = acp
        .turns("6ebf5099-d87d-4e89-8e4c-caa9723b89a2", Path::new(CWD))
        .await
        .unwrap();

    assert_eq!(
        turns,
        [turn(&["step-1"]), turn(&["step-4"]), turn(&["step-7"])]
    );
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn turns_in_a_directory_that_is_not_utf8_is_an_error() {
    let (acp, agy) = open(&first(include_str!("acp/load.jsonl"), 4)).await;
    let mut acp = acp.unwrap();

    let error = acp
        .turns(CONVERSATION, Path::new(OsStr::from_bytes(b"/w\xffrk")))
        .await
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "the working directory /w\u{fffd}rk is not UTF-8"
    );
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn turns_of_an_unknown_conversation_is_agys_error() {
    let (acp, agy) = open(include_str!("acp/load-unknown-session.jsonl")).await;
    let mut acp = acp.unwrap();

    let error = acp
        .turns("00000000-0000-0000-0000-000000000000", Path::new(CWD))
        .await
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "agy refused session/load: -32002 Session not found: \
         00000000-0000-0000-0000-000000000000"
    );
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn fork_at_the_latest_point_gives_the_forks_session() {
    let (acp, agy) = open(include_str!("acp/fork-latest.jsonl")).await;
    let mut acp = acp.unwrap();

    let fork = acp
        .fork(CONVERSATION, Path::new(CWD), ForkPoint::Latest)
        .await
        .unwrap();

    assert_eq!(fork, "c187d260-fcfb-4382-aac8-37c378c9f17a");
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn fork_after_a_turn_gives_the_forks_session() {
    let (acp, agy) = open(include_str!("acp/fork-after-turn.jsonl")).await;
    let mut acp = acp.unwrap();

    let fork = acp
        .fork(
            CONVERSATION,
            Path::new(CWD),
            ForkPoint::AfterTurnWith(MessageId("step-4".into())),
        )
        .await
        .unwrap();

    assert_eq!(fork, "ef5ae058-7a4b-4b44-a632-667bcc3e46cd");
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn fork_after_a_replayed_turn_gives_the_forks_session() {
    let (acp, agy) = open(include_str!("acp/load-then-fork.jsonl")).await;
    let mut acp = acp.unwrap();

    let turns = acp.turns(CONVERSATION, Path::new(CWD)).await.unwrap();
    let fork = acp
        .fork(
            CONVERSATION,
            Path::new(CWD),
            ForkPoint::AfterTurnWith(turns[0].messages[0].clone()),
        )
        .await
        .unwrap();

    assert_eq!(fork, "051322f8-c6a4-4254-8f69-ac10acfbb466");
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn fork_after_an_unknown_message_is_agys_error() {
    let (acp, agy) = open(include_str!("acp/fork-unknown-message.jsonl")).await;
    let mut acp = acp.unwrap();

    let error = acp
        .fork(
            CONVERSATION,
            Path::new(CWD),
            ForkPoint::AfterTurnWith(MessageId("step-99".into())),
        )
        .await
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "agy refused session/fork: -32602 Failed to fork session \
         d20bd095-dc30-4e48-9789-e171d8406380: invalid_argument: conversation \
         d20bd095-dc30-4e48-9789-e171d8406380 has no step 99 to fork at"
    );
    agy.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn fork_of_an_unknown_conversation_is_agys_error() {
    let (acp, agy) = open(include_str!("acp/fork-unknown-session.jsonl")).await;
    let mut acp = acp.unwrap();

    let error = acp
        .fork(
            "00000000-0000-0000-0000-000000000000",
            Path::new(CWD),
            ForkPoint::Latest,
        )
        .await
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "agy refused session/fork: -32002 Session not found: \
         00000000-0000-0000-0000-000000000000"
    );
    agy.await.unwrap();
}
