//! A stand-in for Google Antigravity's `agy`: it carries out the
//! [`Scenario`] in `<path>.json`, where `<path>` is the path it was invoked
//! by, streaming as `agy --output-format stream-json` does:
//! <https://antigravity.google/docs/cli/headless>.

pub mod scenario;

use std::ffi::OsString;
use std::io::Write as _;
use std::time::Duration;

use anyhow::Context as _;
use scenario::{CONVERSATION, STAGE_VARIABLE, Scenario, Step};
use serde_json::{Value, json};

use crate::fake_claude::{Invoked, beside, commit, log, say};

/// How long the fake hanging sleeps.
const HANGS_FOR: Duration = Duration::from_secs(300);

/// The `step_index` of the step an answer streams, past any a scenario
/// streams itself.
const ANSWER_STEP: u64 = 9999;

pub fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os();
    let invoked = args.next().context("no argv[0]")?;
    let args: Vec<OsString> = args.collect();
    if args.first().is_some_and(|arg| arg == "--version") {
        say("fake agy")?;
        return Ok(());
    }
    let mut scenario: Scenario = beside(&invoked)?;
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input)?;
    let prompt = prompt_of(&input);
    let turn = Invoked {
        args: &args,
        prompt: &prompt,
    };
    let resumed = turn
        .after("--conversation")
        .and(scenario.resumed)
        .unwrap_or(scenario.turn);
    let steps = std::env::var(STAGE_VARIABLE)
        .ok()
        .and_then(|stage| scenario.stages.remove(&stage))
        .unwrap_or(resumed);
    for step in steps {
        if let Some(status) = carry_out(step, &turn)? {
            std::process::exit(status);
        }
    }
    Ok(())
}

/// The text of the `user` events of `input`, the fake's standard input in
/// `--input-format stream-json`, one after another:
/// <https://antigravity.google/docs/cli/headless#stream-prompts-from-stdin>.
fn prompt_of(input: &str) -> String {
    input
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["event"] == "user")
        .map(|event| match &event["message"]["content"] {
            Value::String(text) => text.clone(),
            Value::Array(blocks) => blocks
                .iter()
                .filter_map(|block| block["text"].as_str())
                .collect(),
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => String::new(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The conversation of the turn `invoked`.
fn conversation(invoked: &Invoked) -> String {
    invoked
        .after("--conversation")
        .and_then(|id| id.to_str())
        .unwrap_or(CONVERSATION)
        .to_string()
}

/// Carries out `step`, the fake having been given `invoked`, returning the
/// status to exit with if the step ends the fake.
#[expect(
    clippy::disallowed_methods,
    reason = "a fake program, which keeps the real time of what it stands for"
)]
fn carry_out(step: Step, invoked: &Invoked) -> anyhow::Result<Option<i32>> {
    let conversation = conversation(invoked);
    match step {
        Step::Log { dir } => log(&dir, invoked)?,
        Step::Init => {
            let mut init = json!({
                "cwd": std::env::current_dir()?,
                "tools": ["run_command", "view_file", "write_to_file", "invoke_subagent"],
                "permission_mode": "always-proceed",
            });
            if let Some(model) = invoked.after("--model").and_then(|model| model.to_str()) {
                init["model"] = model.into();
            }
            say(
                &json!({"event": "init", "conversation_id": conversation, "init": init})
                    .to_string(),
            )?;
        }
        Step::Stream(events) => {
            for event in events {
                say(&event.to_string())?;
            }
        }
        Step::Stderr(text) => {
            let mut stderr = std::io::stderr();
            stderr.write_all(text.as_bytes())?;
            stderr.flush()?;
        }
        Step::Answer { result, usage } => {
            let text = result.to_string();
            say(&json!({
                "event": "step_update",
                "step_update": {
                    "conversation_id": conversation,
                    "step_index": ANSWER_STEP,
                    "state": "DONE",
                    "step_type": "agent_response",
                    "text_delta": text,
                    "usage": usage,
                },
            })
            .to_string())?;
            say(&json!({
                "event": "result",
                "result": {
                    "conversation_id": conversation,
                    "status": "SUCCESS",
                    "response": text,
                    "duration_seconds": 1.0,
                    "num_turns": 1,
                    "usage": usage,
                },
            })
            .to_string())?;
        }
        Step::UsageLimit { resets_in } => {
            let resets = resets_in
                .map(|after| format!(" Resets in {after}."))
                .unwrap_or_default();
            let error = format!(
                "API error (attempt 1): RESOURCE_EXHAUSTED (code 429): Individual quota reached. \
                 Please upgrade your subscription to increase your limits.{resets}"
            );
            say(&json!({
                "event": "step_update",
                "step_update": {
                    "conversation_id": conversation,
                    "step_index": ANSWER_STEP,
                    "state": "DONE",
                    "step_type": "error_message",
                },
            })
            .to_string())?;
            say(&json!({
                "event": "result",
                "result": {
                    "conversation_id": conversation,
                    "status": "ERROR",
                    "response": "",
                    "error": error,
                    "duration_seconds": 1.0,
                    "num_turns": 1,
                    "usage": {"total_tokens": 0},
                },
            })
            .to_string())?;
            let agy_error = json!({
                "short_error": error,
                "status": "RESOURCE_EXHAUSTED",
                "error_code": 429,
                "code_kind": "http",
                "retryable": true,
            });
            eprintln!("AGY_ERROR: {agy_error}");
            return Ok(Some(3));
        }
        Step::Commit {
            path,
            contents,
            message,
        } => commit(&path, &contents, &message)?,
        Step::WaitFor(gate) => crate::testing::wait_at_turnstile(&gate)
            .with_context(|| format!("waiting at the turnstile {}", gate.display()))?,
        Step::Sleep(millis) => std::thread::sleep(Duration::from_millis(millis)),
        Step::Hang => std::thread::sleep(HANGS_FOR),
        Step::Exit(status) => return Ok(Some(status)),
    }
    Ok(None)
}
