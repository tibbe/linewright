//! The fake's `agy acp`: it answers `initialize`, `authenticate`,
//! `session/load` and `session/fork` over its standard streams, one JSON-RPC
//! message to a line, as `agy` 1.6.3 was seen to:
//! <https://agentclientprotocol.com/protocol/v1/transports#stdio>.

use std::io::BufRead as _;

use serde_json::{Value, json};

use super::Kept;
use super::scenario::{Conversations, Scenario};
use crate::fake_claude::say;

/// The code `agy` 1.6.3 was seen to answer with for a session it does not
/// know, the Agent Client Protocol's for a resource not found:
/// <https://agentclientprotocol.com/protocol/v1/schema#errorcode>.
const SESSION_NOT_FOUND: i64 = -32002;

/// JSON-RPC's code for invalid parameters, which `agy` gives for a fork at
/// a message it does not know:
/// <https://www.jsonrpc.org/specification#error_object>.
const INVALID_PARAMS: i64 = -32602;

/// JSON-RPC's code for a method the agent does not have:
/// <https://www.jsonrpc.org/specification#error_object>.
const METHOD_NOT_FOUND: i64 = -32601;

/// Answers each request on standard input until it ends.
pub(super) fn serve(scenario: &Scenario, kept: &Kept) -> anyhow::Result<()> {
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        let id = request["id"].clone();
        let params = &request["params"];
        let answer = match request["method"].as_str().unwrap_or_default() {
            "initialize" => Ok(initialized(&scenario.version)),
            "authenticate" => Ok(json!({})),
            "session/load" => load(&kept.read()?, params),
            "session/fork" => {
                let mut conversations = kept.read()?;
                let forked = fork(&mut conversations, params);
                kept.write(&conversations)?;
                forked
            }
            method => Err((METHOD_NOT_FOUND, format!("Method not found: {method}"))),
        };
        let answer = match answer {
            Ok(result) => json!({"jsonrpc": "2.0", "result": result, "id": id}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "error": {"code": code, "message": message}, "id": id})
            }
        };
        say(&answer.to_string())?;
    }
    Ok(())
}

/// The answer to `initialize` of `agy` at `version`.
fn initialized(version: &str) -> Value {
    json!({
        "protocolVersion": 1,
        "agentCapabilities": {
            "loadSession": true,
            "sessionCapabilities": {"load": {}, "fork": {}},
        },
        "agentInfo": {"name": "agy", "version": version},
        "authMethods": [
            {"id": "oauth-personal"},
            {"id": "gemini-api-key"},
            {"id": "agent-platform"},
        ],
    })
}

type Answer = Result<Value, (i64, String)>;

fn not_found(session: &str) -> (i64, String) {
    (SESSION_NOT_FOUND, format!("Session not found: {session}"))
}

/// Replays the conversation `params` name, a `session/update` to a message,
/// then answers.
fn load(conversations: &Conversations, params: &Value) -> Answer {
    let session = params["sessionId"].as_str().unwrap_or_default();
    let turns = conversations
        .0
        .get(session)
        .ok_or_else(|| not_found(session))?;
    let update = |update: Value| {
        let _ = say(&json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": session, "update": update},
        })
        .to_string());
    };
    for turn in turns {
        update(json!({
            "sessionUpdate": "user_message_chunk",
            "content": {"type": "text", "text": turn.prompt},
        }));
        for message in &turn.messages {
            update(json!({
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": "…"},
                "messageId": message,
            }));
        }
    }
    Ok(json!({"sessionId": session}))
}

/// Forks the conversation `params` name into a new one of `conversations`,
/// after the turn of the message its `_meta` names, if it names one.
fn fork(conversations: &mut Conversations, params: &Value) -> Answer {
    let session = params["sessionId"].as_str().unwrap_or_default();
    let turns = conversations
        .0
        .get(session)
        .ok_or_else(|| not_found(session))?;
    let forked = match params["_meta"]["jetbrains"]["air"]["fork"]["messageId"].as_str() {
        None => turns.clone(),
        Some(message) => {
            let through = turns
                .iter()
                .position(|turn| turn.messages.iter().any(|held| held == message))
                .ok_or_else(|| {
                    let step = message.strip_prefix("step-").unwrap_or(message);
                    (
                        INVALID_PARAMS,
                        format!(
                            "Failed to fork session {session}: invalid_argument: conversation \
                             {session} has no step {step} to fork at"
                        ),
                    )
                })?;
            turns[..=through].to_vec()
        }
    };
    let fork = format!("f0f0f0f0-0000-4000-8000-{:012}", conversations.0.len());
    conversations.0.insert(fork.clone(), forked);
    Ok(json!({"sessionId": fork}))
}
