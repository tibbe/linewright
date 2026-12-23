//! A worker's session in a run on Claude Code continues the worker's
//! earlier session on the item, as the fake `claude` forks it.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use chrono::TimeDelta;
use linewright_claude::ClaudeCode;
use linewright_core::cost::{Figures, Spend, Tokens, Usd};
use linewright_core::domain::ReviewState;
use linewright_core::harness::{Harness, HarnessSettings, Harnesses, Programs};
use linewright_core::redaction::Redaction;
use linewright_core::runs::{Outcome, RunId};
use linewright_core::session_env::{OperatorEnv, PassEnv, SetEnv};
use linewright_core::testing::*;
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;
use linewright_shell::testing::*;
use serde_json::{Value, json};

use crate::programs::*;

/// The worker `implement`, whose stage of the same name opens a pull
/// request for an issue labeled `ready-for-agent` and answers each review
/// of a pull request.
const PIPELINE: &str = "\
workers:
  implement: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: implement
  - event: pull_request_review_submitted
    then: implement
stages:
  implement:
    worker: implement
    prompt: prompts/implement.md
    result: results/implement.schema.json
    can:
      create_pull_request: {}
    next:
      done: {}
";

const SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "done" }
  },
  "required": ["outcome"]
}
"#;

/// An `init` event recorded from Claude Code 2.1.311.
fn recorded_init() -> Value {
    serde_json::from_str(include_str!("fixtures/cost/init.json")).unwrap()
}

/// A top-level assistant event of Claude Code 2.1.287's recorded turn,
/// saying `text`, without its `uuid`, so that there is no transcript to
/// check it against.
fn assistant_saying(text: &str) -> Value {
    let mut event = include_str!("../../../linewright-claude/tests/fixtures/turn-1.jsonl")
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| {
            event["type"] == "assistant"
                && event["parent_tool_use_id"].is_null()
                && event["message"]["content"][0]["type"] == "text"
        })
        .unwrap();
    event.as_object_mut().unwrap().remove("uuid");
    event["message"]["content"][0]["text"] = json!(text);
    event
}

/// The `result` event recorded with [`recorded_init`], of a session that
/// ran on Opus with subagents on Haiku.
fn recorded_result() -> Value {
    serde_json::from_str(include_str!("fixtures/cost/result.json")).unwrap()
}

/// What [`recorded_result`] says each model used since the last result.
fn recorded_figures() -> Figures {
    Figures(BTreeMap::from([
        (
            "claude-haiku-5-5".to_string(),
            Spend {
                tokens: Some(Tokens {
                    input: 447_386,
                    output: 30_754,
                    cache_write: 0,
                    cache_read: 0,
                }),
                usd: Usd::new(0.150_115_600_000_000_02),
            },
        ),
        (
            "claude-opus-5-5".to_string(),
            Spend {
                tokens: Some(Tokens {
                    input: 258,
                    output: 81_950,
                    cache_write: 315_443,
                    cache_read: 8_174_300,
                }),
                usd: Usd::new(5.229_354_000_000_001),
            },
        ),
    ]))
}

/// The steps of a turn that keeps `kept` in its session's transcript, as
/// the fake under `config` keeps it, and answers `result`, its `result`
/// event [`recorded_result`] as `change` changes it.
fn answering(
    config: &Path,
    kept: &str,
    result: &Value,
    change: impl FnOnce(&mut Value),
) -> Vec<Step> {
    let text = result.to_string();
    let mut ended = recorded_result();
    ended["result"] = json!(text);
    change(&mut ended);
    vec![
        Step::Keep {
            projects: config.join("projects/repo"),
            entry: json!({"type": kept}),
        },
        Step::Stream(vec![recorded_init(), assistant_saying(&text), ended]),
    ]
}

/// What a world runs on: Claude Code as the fake `claude` in `programs`,
/// whose first turn of a session opens a pull request and whose turn that
/// forks a session answers a review, each keeping its transcript under
/// `config`.
fn claude_code(programs: &Path, config: &Path, clock: Arc<FakeClock>) -> Harnesses {
    let mut opening = vec![
        Step::Log {
            dir: programs.into(),
        },
        Step::Commit {
            path: "src/report.txt".into(),
            contents: "streamed\n".into(),
            message: "Stream the report".into(),
        },
    ];
    opening.extend(answering(
        config,
        "opened",
        &json!({
            "outcome": "done",
            "outputs": [
                { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
            ]
        }),
        |_| {},
    ));
    let mut answering_the_review = vec![Step::Log {
        dir: programs.into(),
    }];
    answering_the_review.extend(answering(
        config,
        "answered",
        &json!({ "outcome": "done" }),
        |result| {
            let opus = &mut result["modelUsage"]["claude-opus-5-5"];
            opus["inputTokens"] = json!(516);
            opus["costUSD"] = json!(10.46);
        },
    ));
    let program = fake_claude_running(
        programs,
        &Scenario {
            turn: opening,
            forked: Some(answering_the_review),
            ..Scenario::default()
        },
    );
    let claude: Arc<dyn Harness> = Arc::new(ClaudeCode(HarnessSettings {
        program: linewright_core::harness::HarnessProgram {
            harness: linewright_core::harness::HarnessKind::Claude,
            name: program.to_str().unwrap().into(),
        },
        bash: "/bin/bash".into(),
        github_token: "linewright-token".into(),
        redaction: Redaction::default(),
        container: env!("CARGO_BIN_EXE_lw").into(),
        clock,
    }));
    Harnesses::new(|_| claude.clone())
}

fn turn_args(dir: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(dir.join("args.log"))
        .unwrap()
        .split_terminator("\n\n")
        .map(|turn| turn.lines().map(str::to_string).collect())
        .collect()
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|arg| arg == flag)?;
    args.get(at + 1).map(String::as_str)
}

#[test_log::test(tokio::test)]
async fn a_review_of_a_pull_request_continues_the_session_that_opened_it_leaving_that_one_as_it_was()
 {
    let dir = tempfile::tempdir().unwrap();
    let (programs, config) = (dir.path().join("programs"), dir.path().join("config"));
    std::fs::create_dir_all(&programs).unwrap();
    let mut world = World::on_harnesses(
        |clock, _| claude_code(&programs, &config, clock),
        |factory| {
            factory.operator_env = OperatorEnv::new(
                PassEnv::default(),
                SetEnv::new(
                    [(
                        "CLAUDE_CONFIG_DIR".to_owned(),
                        config.to_str().unwrap().to_owned(),
                    )],
                    &Programs::new(|_| linewright_claude::PROGRAM),
                )
                .unwrap(),
            );
        },
    )
    .await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", PIPELINE),
                (".linewright/prompts/implement.md", "Build {{item}}.\n"),
                (".linewright/results/implement.schema.json", SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.store.open_issue(
        "alice",
        "Stream the report",
        "It fails.",
        &["ready-for-agent"],
    );
    world.poll().await;
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    let runs = Runs::new(
        Database::upgrade(&world.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );
    let run = |n| RunId::new(n).unwrap();
    let opened = runs.get(run(1)).await.unwrap().unwrap();
    let first = &opened.sessions[0];
    let record = first.dir.join("transcript.jsonl");
    let kept = std::fs::read_to_string(&record).unwrap();

    world
        .store
        .review_as("bob", pull, ReviewState::Commented, "Why stream it?", &[])
        .await
        .unwrap();
    world.poll().await;

    let answered = runs.get(run(2)).await.unwrap().unwrap();
    assert_eq!(
        answered.outcome(),
        Outcome::Done,
        "{:?}",
        answered.state.reason()
    );
    let args = &turn_args(&programs)[1];
    assert_eq!(flag_value(args, "--resume"), record.to_str());
    assert!(args.iter().any(|arg| arg == "--fork-session"), "{args:?}");
    assert_eq!(
        std::fs::read_to_string(&record).unwrap(),
        kept,
        "the first session's record stays as it ended"
    );
    assert_eq!(
        runs.get(run(1)).await.unwrap().unwrap().sessions,
        opened.sessions
    );
    let [second] = &answered.sessions[..] else {
        panic!("one session: {:?}", answered.sessions);
    };
    assert_eq!(
        second.cost.spend,
        Some(recorded_figures()),
        "the second session's cost is of its own turn alone"
    );
    assert_eq!(
        std::fs::read_to_string(second.dir.join("transcript.jsonl")).unwrap(),
        format!("{kept}{{\"type\":\"answered\"}}\n"),
        "the fork went on from the first session's transcript"
    );
    let output =
        std::fs::read_to_string(second.dir.join(linewright_core::transcript::OUTPUT)).unwrap();
    assert!(
        !output.contains("create_pull_request"),
        "the second session's transcript holds only its own turn: {output}"
    );
}
