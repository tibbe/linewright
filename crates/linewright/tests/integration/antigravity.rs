//! Sessions on Google Antigravity, through the fake `agy`: what each turn is
//! given, what it answers, the transcript it keeps, what it spent, the usage
//! limit and how it signs in.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use linewright::fake_agy::scenario::{
    CONVERSATION, ConversationTurn, Conversations, Scenario, Step,
};
use linewright_antigravity::Antigravity;
use linewright_antigravity::Authentication;
use linewright_antigravity::acp::Acp;
use linewright_claude::ClaudeCode;
use linewright_core::clock::Clock as _;
use linewright_core::cost::{Figures, Spend, Tokens, TurnSpend, Usd};
use linewright_core::harness::{
    GhReach, Harness, HarnessKind, HarnessSettings, Harnesses, Purpose, Reported, Reporter,
    SessionError, SessionRef, SessionSpec,
};
use linewright_core::redaction::Redaction;
use linewright_core::runs::RunId;
use linewright_core::session_env::{Given, PassEnv, SessionEnv, SetEnv};
use linewright_core::testing::{FakeClock, LoggedTurn, REPO, model};
use linewright_core::transcript::{self, Transcript, Verbosity, Written};
use linewright_core::usage_limit::UsageLimitWaits;
use linewright_core::work_settings::{Effort, RepoSettings};
use linewright_shell::task::Task;
use linewright_shell::testing::scores::*;
use linewright_shell::testing::trial_runs;
use linewright_shell::testing::{config, edit_work, triage_output};
use linewright_shell::trial::scorer::{self, ScorerRecord};
use serde_json::{Value, json};

use crate::programs::{fake_agy_running, fake_claude};

/// What a harness runs `program` with, telling the time by `clock`, with
/// Linewright's token `linewright-token` and nothing to redact.
fn harness_settings(program: &Path, clock: Arc<FakeClock>) -> HarnessSettings {
    HarnessSettings {
        program: linewright_core::harness::HarnessProgram {
            harness: linewright_core::harness::HarnessKind::Antigravity,
            name: program.to_str().unwrap().into(),
        },
        bash: "/bin/bash".into(),
        github_token: "linewright-token".into(),
        redaction: Redaction::default(),
        container: env!("CARGO_BIN_EXE_lw").into(),
        clock,
    }
}

/// Antigravity as `program`, telling the time by `clock`.
fn antigravity(program: &Path, clock: Arc<FakeClock>) -> Antigravity {
    Antigravity(harness_settings(program, clock))
}

/// Antigravity as the fake `agy` in `dir`, carrying out `scenario`.
fn running(dir: &Path, scenario: &Scenario) -> Antigravity {
    antigravity(&fake_agy_running(dir, scenario), Arc::new(FakeClock::new()))
}

/// Antigravity as the fake `agy` in `dir`, logging each turn to `dir` and
/// then carrying out `turn`.
fn turning(dir: &Path, turn: Vec<Step>) -> Antigravity {
    let mut steps = vec![Step::Log { dir: dir.into() }, Step::Init];
    steps.extend(turn);
    running(
        dir,
        &Scenario {
            turn: steps,
            ..Scenario::default()
        },
    )
}

/// An answer of `result`.
fn answering(result: Value) -> Step {
    Step::Answer {
        result,
        usage: linewright::fake_agy::scenario::answered_usage(),
    }
}

/// A session in `dir` on `antigravity/gemini-4-neon`, at the effort
/// `high`, given nothing of Linewright's environment.
fn session(dir: &Path) -> SessionSpec {
    for sub in ["repo", "tmp"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    SessionSpec {
        purpose: Purpose::Scorer,
        session: "5a1e7c3d-0b2f-4e6a-9c8d-7f1e2d3c4b5a".into(),
        dir: dir.join("repo"),
        scratch: dir.join("tmp"),
        record: dir.to_path_buf(),
        attachments: dir.join("attachments"),
        prompt: "Triage #1.".into(),
        model: model("antigravity/gemini-4-neon"),
        effort: Some(Effort::High),
        environment: Arc::new(Given::default()),
        gh: GhReach::Direct,
        waits: UsageLimitWaits::default().session(
            Arc::new(FakeClock::new()),
            Duration::from_secs(30),
            HarnessKind::Antigravity,
        ),
        report: Reporter::new(|_| {}),
    }
}

/// What the harness reports of `session`, as it reports it, its figures
/// priced as Linewright prices them.
fn reports_of(session: &mut SessionSpec) -> Arc<Mutex<Vec<Reported>>> {
    let reports = Arc::new(Mutex::new(vec![]));
    let kept = reports.clone();
    session.report = Reporter::priced(move |reported| kept.lock().unwrap().push(reported));
    reports
}

/// The arguments of each turn the fake in `dir` took.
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

/// The settings the turn of `args` overrides the CLI's with.
fn settings(args: &[String]) -> Value {
    serde_json::from_str(flag_value(args, "--settings").unwrap()).unwrap()
}

/// Each turn the fake in `dir` took.
fn turns(dir: &Path) -> Vec<LoggedTurn> {
    std::fs::read_to_string(dir.join("turns.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The `NAME=value` lines of the environment the fake in `dir` last ran
/// with.
fn environment(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("env.log")).unwrap()
}

/// The names of the environment the fake in `dir` last ran with.
fn variable_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = environment(dir)
        .lines()
        .filter_map(|line| Some(line.split_once('=')?.0.to_string()))
        .collect();
    names.sort();
    names
}

#[test_log::test(tokio::test)]
async fn a_session_finishes_with_its_last_message_in_the_conversation_its_harness_named() {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(
        dir.path(),
        vec![
            Step::Stream(vec![json!({
                "event": "step_update",
                "step_update": {
                    "conversation_id": CONVERSATION, "step_index": 2, "state": "DONE",
                    "step_type": "agent_response", "text_delta": "Reading the issue.\n",
                },
            })]),
            answering(json!({"outcome": "triaged"})),
        ],
    );
    let mut session = session(dir.path());
    let reports = reports_of(&mut session);

    let turn = harness.start(&session).await.unwrap();

    assert_eq!(turn.message, r#"{"outcome":"triaged"}"#);
    assert_eq!(turn.session, CONVERSATION);
    let [args] = turn_args(dir.path()).try_into().unwrap();
    for (flag, value) in [
        ("--output-format", "stream-json"),
        ("--input-format", "stream-json"),
        ("--model", "gemini-4-neon"),
        ("--effort", "high"),
    ] {
        assert_eq!(flag_value(&args, flag), Some(value), "{args:?}");
    }
    assert!(
        args.contains(&"--dangerously-skip-permissions".into()),
        "{args:?}"
    );
    assert!(!args.contains(&"--conversation".into()), "{args:?}");
    assert_eq!(settings(&args)["artifactReviewPolicy"], "always-proceed");
    assert_eq!(turns(dir.path())[0].prompt, "Triage #1.");
    assert!(
        reports
            .lock()
            .unwrap()
            .contains(&Reported::Model("gemini-4-neon".into()))
    );
}

#[test_log::test(tokio::test)]
async fn a_later_stage_goes_on_in_the_conversation_of_the_earlier() {
    let dir = tempfile::tempdir().unwrap();
    let log = |then: Step| {
        vec![
            Step::Log {
                dir: dir.path().into(),
            },
            Step::Init,
            then,
        ]
    };
    let harness = running(
        dir.path(),
        &Scenario {
            turn: log(answering(json!({"outcome": "triaged"}))),
            resumed: Some(log(answering(json!({"outcome": "implemented"})))),
            ..Scenario::default()
        },
    );
    let session = session(dir.path());
    let first = harness.start(&session).await.unwrap();

    let later = harness
        .resume(
            &session,
            &SessionRef::Id(first.session.clone()),
            "Implement #1.",
        )
        .await
        .unwrap();

    assert_eq!(later.message, r#"{"outcome":"implemented"}"#);
    assert_eq!(later.session, CONVERSATION);
    let args = turn_args(dir.path());
    assert_eq!(flag_value(&args[0], "--conversation"), None);
    assert_eq!(flag_value(&args[1], "--conversation"), Some(CONVERSATION));
    assert_eq!(turns(dir.path())[1].prompt, "Implement #1.");
}

/// Antigravity as the fake `agy` in `dir`, at `version`, whose turns are
/// logged to `dir`, answering `{"outcome": "triaged"}` to a new
/// conversation and `{"outcome": "done"}` in one it goes on in.
fn conversing(dir: &Path, version: &str) -> Antigravity {
    let log = |then: Step| vec![Step::Log { dir: dir.into() }, Step::Init, then];
    running(
        dir,
        &Scenario {
            turn: log(answering(json!({"outcome": "triaged"}))),
            resumed: Some(log(answering(json!({"outcome": "done"})))),
            version: version.into(),
            ..Scenario::default()
        },
    )
}

/// The prompts of the conversation `id` that the fake in `dir` keeps.
fn prompts_of(dir: &Path, id: &str) -> Vec<String> {
    Conversations::of(&dir.join("agy")).0[id]
        .iter()
        .map(|turn| turn.prompt.clone())
        .collect()
}

/// The lines of the record in `dir`.
fn record_lines(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("transcript.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The line a record keeps of a turn of the conversation `id`.
fn line_of(id: &str) -> Value {
    json!({"conversation_id": id})
}

/// A session in `dir` of `harness` that took two turns, sent `Triage #1.`
/// and then `Review #1.`, whose record's first `lines` lines are copied to
/// `copy.jsonl` in `dir`.
async fn two_turns_copied(harness: &Antigravity, dir: &Path, lines: usize) -> std::path::PathBuf {
    let earlier = session(&dir.join("earlier"));
    let first = harness.start(&earlier).await.unwrap();
    harness
        .resume(&earlier, &SessionRef::Id(first.session), "Review #1.")
        .await
        .unwrap();
    let record = std::fs::read_to_string(earlier.record.join("transcript.jsonl")).unwrap();
    let kept: String = record.split_inclusive('\n').take(lines).collect();
    let copy = dir.join("copy.jsonl");
    std::fs::write(&copy, kept).unwrap();
    copy
}

#[test_log::test(tokio::test)]
async fn a_copy_of_a_session_goes_on_in_a_fork_of_its_conversation_holding_every_turn() {
    let dir = tempfile::tempdir().unwrap();
    let harness = conversing(dir.path(), "1.6.3");
    let copy = two_turns_copied(&harness, dir.path(), 2).await;
    let session = session(&dir.path().join("trial"));

    let turn = harness
        .resume(&session, &SessionRef::Record(copy), "Implement #1.")
        .await
        .unwrap();

    assert_eq!(turn.message, r#"{"outcome":"done"}"#);
    assert_ne!(turn.session, CONVERSATION);
    let args = turn_args(dir.path());
    assert_eq!(
        flag_value(args.last().unwrap(), "--conversation"),
        Some(turn.session.as_str())
    );
    assert_eq!(turns(dir.path()).last().unwrap().prompt, "Implement #1.");
    assert_eq!(
        prompts_of(dir.path(), &turn.session),
        ["Triage #1.", "Review #1.", "Implement #1."]
    );
    assert_eq!(
        prompts_of(dir.path(), CONVERSATION),
        ["Triage #1.", "Review #1."]
    );
    assert_eq!(
        record_lines(&session.record),
        [
            line_of(CONVERSATION),
            line_of(CONVERSATION),
            line_of(&turn.session)
        ]
    );
}

#[test_log::test(tokio::test)]
async fn a_copy_of_a_session_with_agy_missing_is_not_forked_saying_antigravity_is_not_installed() {
    let dir = tempfile::tempdir().unwrap();
    let harness = conversing(dir.path(), "1.6.3");
    let copy = two_turns_copied(&harness, dir.path(), 2).await;
    let program = dir.path().join("agy");
    std::fs::remove_file(&program).unwrap();

    let error = harness
        .resume(
            &session(&dir.path().join("trial")),
            &SessionRef::Record(copy),
            "Implement #1.",
        )
        .await
        .unwrap_err();

    let SessionError::NotInstalled(missing) = error else {
        panic!("expected the harness not installed, got {error:?}");
    };
    assert_eq!(
        missing.to_string(),
        format!(
            "the harness antigravity is not installed: {} is not on `PATH`",
            program.display()
        )
    );
}

#[test_log::test(tokio::test)]
async fn a_copy_of_a_record_truncated_to_an_earlier_turn_forks_after_that_turn() {
    let dir = tempfile::tempdir().unwrap();
    let harness = conversing(dir.path(), "1.6.0");
    let copy = two_turns_copied(&harness, dir.path(), 1).await;
    let session = session(&dir.path().join("trial"));

    let turn = harness
        .resume(&session, &SessionRef::Record(copy), "Implement #1.")
        .await
        .unwrap();

    assert_eq!(
        prompts_of(dir.path(), &turn.session),
        ["Triage #1.", "Implement #1."]
    );
    assert_eq!(
        prompts_of(dir.path(), CONVERSATION),
        ["Triage #1.", "Review #1."]
    );
    assert_eq!(
        record_lines(&session.record),
        [line_of(CONVERSATION), line_of(&turn.session)]
    );
}

#[test_log::test(tokio::test)]
async fn a_copy_written_by_an_earlier_build_forks_its_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let harness = conversing(dir.path(), "1.6.3");
    harness
        .start(&session(&dir.path().join("earlier")))
        .await
        .unwrap();
    let copy = dir.path().join("copy.jsonl");
    let line = json!({
        "conversation_id": CONVERSATION,
        "prompt": "Triage #1.",
        "response": r#"{"outcome":"triaged"}"#,
    });
    std::fs::write(&copy, format!("{line}\n")).unwrap();

    let turn = harness
        .resume(
            &session(&dir.path().join("trial")),
            &SessionRef::Record(copy),
            "Implement #1.",
        )
        .await
        .unwrap();

    assert_eq!(
        prompts_of(dir.path(), &turn.session),
        ["Triage #1.", "Implement #1."]
    );
}

#[test_log::test(tokio::test)]
async fn a_copy_of_a_conversation_agy_does_not_know_cannot_be_continued_with_agys_error() {
    let dir = tempfile::tempdir().unwrap();
    let harness = conversing(dir.path(), "1.6.3");
    harness
        .start(&session(&dir.path().join("earlier")))
        .await
        .unwrap();
    let unknown = "00000000-0000-0000-0000-000000000000";
    let copy = dir.path().join("copy.jsonl");
    std::fs::write(&copy, format!("{}\n", line_of(unknown))).unwrap();

    let error = harness
        .resume(
            &session(&dir.path().join("trial")),
            &SessionRef::Record(copy),
            "Implement #1.",
        )
        .await
        .unwrap_err();

    let SessionError::CannotContinue(reason) = error else {
        panic!("expected CannotContinue, got {error:?}");
    };
    assert_eq!(
        reason,
        format!("agy refused session/load: -32002 Session not found: {unknown}")
    );
    assert_eq!(turn_args(dir.path()).len(), 1);
}

/// A step of the conversation `conversation`.
fn step(conversation: &str, index: u64, state: &str, rest: &Value) -> Value {
    let mut update = json!({
        "conversation_id": conversation, "step_index": index, "state": state,
    });
    for (key, value) in rest.as_object().unwrap() {
        update[key] = value.clone();
    }
    json!({"event": "step_update", "step_update": update})
}

/// A call of `tool` with `parameters` that returned `output`, as one step
/// of the session's conversation.
fn tool_step(index: u64, tool: &str, parameters: &Value, output: &str) -> Value {
    step(
        CONVERSATION,
        index,
        "DONE",
        &json!({
            "step_type": "tool", "tool_name": tool,
            "tool_info": {"name": tool, "parameters": parameters, "output": output},
        }),
    )
}

#[test_log::test(tokio::test)]
async fn a_transcript_shows_each_call_by_its_tool_kind_and_a_sub_agents_work_under_its_call() {
    let dir = tempfile::tempdir().unwrap();
    let sub_agent = json!({"subagents": [{
        "type_name": "reviewer", "role": "Review the change", "conversation_id": "sub-1",
        "log_uri": "file:///log", "workspace_uris": [],
    }]});
    let harness = turning(
        dir.path(),
        vec![
            Step::Stream(vec![
                step(
                    CONVERSATION,
                    1,
                    "ACTIVE",
                    &json!({"step_type": "tool", "tool_name": "run_command",
                        "tool_info": {"name": "run_command",
                            "parameters": {"CommandLine": "cargo test"}}}),
                ),
                tool_step(
                    1,
                    "run_command",
                    &json!({"CommandLine": "cargo test"}),
                    "ok\nok\n",
                ),
                tool_step(
                    2,
                    "run_command",
                    &json!({"CommandLine": "false"}),
                    "Command exited with code 1\n",
                ),
                tool_step(
                    3,
                    "view_file",
                    &json!({"AbsolutePath": "README.md"}),
                    "a\nb\nc\n",
                ),
                tool_step(
                    4,
                    "write_to_file",
                    &json!({"TargetFile": "notes.md", "CodeContent": "one\ntwo\n"}),
                    "",
                ),
                step(
                    CONVERSATION,
                    5,
                    "ACTIVE",
                    &json!({"step_type": "tool", "tool_name": "invoke_subagent",
                        "subagent_info": sub_agent}),
                ),
                step(
                    "sub-1",
                    0,
                    "DONE",
                    &json!({"step_type": "tool", "tool_name": "view_file",
                        "tool_info": {"name": "view_file",
                            "parameters": {"AbsolutePath": "src/lib.rs"}, "output": "x\n"}}),
                ),
                step(
                    "sub-1",
                    1,
                    "DONE",
                    &json!({"step_type": "agent_response", "text_delta": "Looks right."}),
                ),
                step(
                    CONVERSATION,
                    5,
                    "DONE",
                    &json!({"step_type": "tool", "tool_name": "invoke_subagent",
                        "duration_seconds": 12.4, "subagent_info": sub_agent}),
                ),
            ]),
            answering(json!({"outcome": "triaged"})),
        ],
    );

    harness.start(&session(dir.path())).await.unwrap();

    let record = transcript::SessionRecord::read(dir.path()).unwrap();
    let transcript = Transcript {
        run: RunId::new(1).unwrap(),
        in_flight: None,
        sessions: vec![transcript::parse(&record, Written::Whole)],
    };
    let shown = transcript::render(&transcript, Verbosity::Compact, false);
    for line in [
        "  run_command(cargo test) → exit 0, 2 lines\n",
        "  run_command(false) → exit 1\n",
        "  view_file(README.md) → 3 lines\n",
        "  write_to_file(notes.md) → wrote 2 lines\n",
        "  invoke_subagent(Review the change) → done, 1 tool use, 12s\n",
        "    view_file(src/lib.rs) → 1 line\n",
        "    Looks right.\n",
    ] {
        assert!(shown.contains(line), "{line:?} in:\n{shown}");
    }
}

#[test_log::test(tokio::test)]
async fn a_turn_with_agy_missing_runs_and_reports_nothing_saying_antigravity_is_not_installed() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agy");
    let harness = antigravity(&program, Arc::new(FakeClock::new()));
    let mut session = session(dir.path());
    let reports = reports_of(&mut session);

    let error = harness.start(&session).await.unwrap_err();

    let SessionError::NotInstalled(missing) = error else {
        panic!("expected the harness not installed, got {error:?}");
    };
    assert_eq!(
        missing.to_string(),
        format!(
            "the harness antigravity is not installed: {} is not on `PATH`",
            program.display()
        )
    );
    assert!(reports.lock().unwrap().is_empty(), "no turn started");
}

#[test_log::test(tokio::test)]
async fn a_turns_tokens_are_priced_by_linewrights_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let usage = json!({
        "input_tokens": 1_000_000, "output_tokens": 100_000, "thinking_tokens": 50_000,
        "cache_read_tokens": 2_000_000, "total_tokens": 1_100_000,
    });
    let harness = turning(
        dir.path(),
        vec![Step::Answer {
            result: json!({"outcome": "triaged"}),
            usage,
        }],
    );
    let mut session = session(dir.path());
    let reports = reports_of(&mut session);

    harness.start(&session).await.unwrap();

    let spend = reports
        .lock()
        .unwrap()
        .iter()
        .find_map(|reported| match reported {
            Reported::TurnEnded(spend) => Some(spend.clone()),
            Reported::Model(_) | Reported::TurnStarted => None,
        });
    assert_eq!(
        spend,
        Some(TurnSpend::OfTurn(Figures(
            [(
                "gemini-4-neon".to_string(),
                Spend {
                    tokens: Some(Tokens {
                        input: 1_000_000,
                        output: 100_000,
                        cache_write: 0,
                        cache_read: 2_000_000,
                    }),
                    usd: Usd::new(3.0 + 1.5 + 0.30),
                },
            )]
            .into()
        )))
    );
}

#[test_log::test(tokio::test)]
async fn a_turn_ended_for_the_usage_limit_without_a_reset_fails_on_its_infrastructure() {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(dir.path(), vec![Step::UsageLimit { resets_in: None }]);

    let error = harness.start(&session(dir.path())).await.unwrap_err();

    assert!(
        matches!(&error, SessionError::Infrastructure(why) if why.contains("usage limit")),
        "{error:?}"
    );
}

/// Scores, as the benchmark runner does, a trial of a triage task kept
/// under `under`, the scorer's model being `scorer_model`, its sessions on
/// Antigravity run by the fake `agy` carrying out `scenario`, and on Claude
/// Code by a fake `claude` that answers nothing: the score kept and the
/// usage limits held, one value after another.
async fn scored_on_antigravity(
    under: &Path,
    scorer_model: &str,
    scenario: &Scenario,
) -> (Value, Vec<linewright_core::usage_limit::UsageLimitsHeld>) {
    let (task, out) = triage_output(under, "done").await;
    let task = Task::open(&task).await.unwrap();
    let scoreable = scorer::ScoreableTrial::open(&out, &task).await.unwrap();
    let record = ScorerRecord::make(&scoreable, task.start()).unwrap();
    let mut config = config(&under.join("work").join(REPO)).await;
    edit_work(&mut config, |work| {
        work.file.model = Some(model(scorer_model));
        work.file.effort = Some(Effort::High);
    });
    let winding_up = config.winding_up.clone();
    let clock = Arc::new(FakeClock::new());
    let (runner_under, held) = trial_runs::under_reporting(clock.clone());
    let programs = under.join("programs");
    std::fs::create_dir_all(&programs).unwrap();
    let agy = fake_agy_running(&programs, scenario);
    let claudes = under.join("claude");
    std::fs::create_dir_all(&claudes).unwrap();
    let claude = fake_claude(&claudes, "Nothing.");
    let harnesses = Harnesses::new(|kind| -> Arc<dyn Harness> {
        match kind {
            HarnessKind::Antigravity => Arc::new(antigravity(&agy, clock.clone())),
            HarnessKind::Claude => Arc::new(ClaudeCode(harness_settings(&claude, clock.clone()))),
            HarnessKind::Codex => Arc::new(linewright_codex::Codex(harness_settings(
                &claude,
                clock.clone(),
            ))),
        }
    });

    let repo = RepoSettings::default();
    let (scored, ()) = tokio::join!(
        scorer::run(
            &task,
            &scoreable,
            record,
            harnesses,
            config,
            &repo,
            &runner_under,
        ),
        async {
            if scenario.resumed.is_some() {
                held.until(|values| values.last().is_some_and(|limits| !limits.is_empty()))
                    .await;
                clock.advance(chrono::TimeDelta::seconds(90));
            }
        }
    );
    winding_up.wait().await;
    let score = scored.unwrap_or_else(|e| panic!("scoring: {e:?}"));
    scorer::keep(&scoreable, score).unwrap();
    (score_in(&out), held.values())
}

/// A scorer's answer, as the fake `agy` gives it.
fn scored() -> Step {
    answering(serde_json::from_str(&scored_as("pass", &[]).message).unwrap())
}

#[test_log::test(tokio::test)]
async fn a_usage_limit_on_antigravity_holds_only_what_runs_on_antigravity_until_it_resets() {
    let under = tempfile::tempdir().unwrap();
    let programs = under.path().join("programs");
    let log = vec![Step::Log {
        dir: programs.clone(),
    }];
    let scenario = Scenario {
        turn: [
            log.clone(),
            vec![
                Step::Init,
                Step::UsageLimit {
                    resets_in: Some("1m".into()),
                },
            ],
        ]
        .concat(),
        resumed: Some([log, vec![Step::Init, scored()]].concat()),
        ..Scenario::default()
    };

    let (score, held) =
        scored_on_antigravity(under.path(), "antigravity/gemini-4-neon", &scenario).await;

    assert_eq!(score["correctness"]["verdict"], "pass");
    let [during, after] = held.as_slice() else {
        panic!("a hold, then none: {held:?}");
    };
    assert_eq!(
        during.keys().collect::<Vec<_>>(),
        [&HarnessKind::Antigravity]
    );
    let resets_at = during[&HarnessKind::Antigravity].resets_at.unwrap();
    assert!(resets_at > FakeClock::new().now(), "{resets_at}");
    assert!(after.is_empty(), "{after:?}");
    let resumed = &turns(&programs)[1].prompt;
    assert_eq!(*resumed, linewright_core::prompts::usage_limit_reset());
}

#[test_log::test(tokio::test)]
async fn a_model_without_effort_is_given_none_and_its_session_records_none() {
    let under = tempfile::tempdir().unwrap();
    let programs = under.path().join("programs");
    let scenario = Scenario {
        turn: vec![
            Step::Log {
                dir: programs.clone(),
            },
            Step::Init,
            scored(),
        ],
        ..Scenario::default()
    };

    let (score, _) = scored_on_antigravity(
        under.path(),
        "antigravity/gemini-pro-orchestrator",
        &scenario,
    )
    .await;

    assert_eq!(
        score["session"]["model"],
        "antigravity/gemini-pro-orchestrator"
    );
    assert_eq!(score["session"].get("effort"), None, "{score}");
    let [args] = turn_args(&programs).try_into().unwrap();
    assert_eq!(flag_value(&args, "--effort"), None, "{args:?}");
}

#[test_log::test]
fn an_antigravity_models_effort_is_its_nearest_level_or_none() {
    let harness = antigravity(Path::new("agy"), Arc::new(FakeClock::new()));
    let effort = |name: &str, resolved| harness.effort(model(name).name(), resolved);

    assert_eq!(
        effort("antigravity/gemini-4-carbon", Effort::Max),
        Some(Effort::High)
    );
    assert_eq!(
        effort("antigravity/gemini-4-neon", Effort::Max),
        Some(Effort::Xhigh)
    );
    assert_eq!(
        effort("antigravity/gemini-3.8-flash-high", Effort::Low),
        Some(Effort::Medium)
    );
    assert_eq!(
        effort("antigravity/gemini-pro-orchestrator", Effort::High),
        None
    );
    assert_eq!(
        effort("antigravity/gemini-pro-orchestrator-neon", Effort::Low),
        None
    );
    assert_eq!(
        effort("antigravity/a-model-yet-unknown", Effort::Max),
        Some(Effort::Max)
    );
}

/// Linewright's environment, holding the variables of both harnesses.
fn linewrights() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let path = std::env::var("PATH").unwrap();
    [
        ("PATH", path.as_str()),
        ("HOME", "/home/linewright"),
        ("AGY_ADC_AUTH", "true"),
        ("GEMINI_API_KEY", "gemini-s3cret"),
        ("GOOGLE_GEMINI_BASE_URL", "https://gemini.example.com"),
        ("GOOGLE_APPLICATION_CREDENTIALS", "/etc/adc.json"),
        ("GOOGLE_CLOUD_QUOTA_PROJECT", "widgets"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
        ("ANTHROPIC_API_KEY", "sk-ant"),
        ("CLAUDE_CONFIG_DIR", "/home/linewright/.claude"),
        ("GOOGLE_API_KEY", "not-antigravitys"),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect()
}

/// The names of `linewrights()` that a session of the harness whose program
/// is `program` is given.
fn given_names(program: &linewright_core::harness::Program) -> Vec<String> {
    let given = SessionEnv::new(PassEnv::default(), SetEnv::default())
        .split(linewrights(), &[], &program.variables)
        .given;
    let mut names: Vec<String> = given
        .iter()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test_log::test(tokio::test)]
async fn an_antigravity_session_is_given_its_own_harnesss_variables_and_none_of_claude_codes() {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(dir.path(), vec![answering(json!({}))]);
    let mut session = session(dir.path());
    session.environment = Arc::new(
        SessionEnv::new(PassEnv::default(), SetEnv::default())
            .split(
                linewrights(),
                &[],
                &linewright_antigravity::PROGRAM.variables,
            )
            .given,
    );

    harness.start(&session).await.unwrap();

    assert_eq!(
        variable_names(dir.path()),
        [
            "AGY_ADC_AUTH",
            "AGY_CLI_DISABLE_AUTO_UPDATE",
            "DBUS_SESSION_BUS_ADDRESS",
            "GEMINI_API_KEY",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "GOOGLE_CLOUD_QUOTA_PROJECT",
            "GOOGLE_GEMINI_BASE_URL",
            "HOME",
            "LINEWRIGHT_CONTAIN_MARK",
            "PATH",
            "TMPDIR",
        ]
    );
    assert!(
        environment(dir.path()).contains("AGY_CLI_DISABLE_AUTO_UPDATE=true\n"),
        "{}",
        environment(dir.path())
    );
}

#[test_log::test]
fn a_claude_code_session_is_given_none_of_antigravitys_variables() {
    assert_eq!(
        given_names(&linewright_claude::PROGRAM),
        ["ANTHROPIC_API_KEY", "CLAUDE_CONFIG_DIR", "HOME", "PATH"]
    );
}

/// The `modelProvider` a session given `variables` was started with, and
/// whether its environment held each of them.
async fn signed_in_with(variables: &[(&str, &str)]) -> (Value, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(dir.path(), vec![answering(json!({}))]);
    let mut session = session(dir.path());
    session.environment = Arc::new(
        SessionEnv::new(PassEnv::default(), SetEnv::default())
            .split(
                variables
                    .iter()
                    .map(|(name, value)| ((*name).into(), (*value).into())),
                &[],
                &linewright_antigravity::PROGRAM.variables,
            )
            .given,
    );

    harness.start(&session).await.unwrap();

    let [args] = turn_args(dir.path()).try_into().unwrap();
    let held = variables
        .iter()
        .filter(|(name, value)| environment(dir.path()).contains(&format!("{name}={value}\n")))
        .map(|(name, _)| (*name).to_string())
        .collect();
    (settings(&args)["modelProvider"].clone(), held)
}

#[test_log::test(tokio::test)]
async fn a_session_with_application_default_credentials_signs_in_with_them_over_a_gemini_key() {
    let (provider, held) = signed_in_with(&[
        ("AGY_ADC_AUTH", "true"),
        ("GEMINI_API_KEY", "gemini-s3cret"),
    ])
    .await;

    assert_eq!(provider, "");
    assert_eq!(held, ["AGY_ADC_AUTH", "GEMINI_API_KEY"]);
}

#[test_log::test(tokio::test)]
async fn a_session_with_a_gemini_key_and_no_application_default_credentials_uses_the_gemini_api() {
    let (provider, held) = signed_in_with(&[("GEMINI_API_KEY", "gemini-s3cret")]).await;

    assert_eq!(provider, "gemini");
    assert_eq!(held, ["GEMINI_API_KEY"]);
}

#[test_log::test(tokio::test)]
async fn a_session_with_neither_signs_in_with_the_hosts_login() {
    let (provider, held) =
        signed_in_with(&[("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus")]).await;

    assert_eq!(provider, "");
    assert_eq!(held, ["DBUS_SESSION_BUS_ADDRESS"]);
}

/// The documentation's example of a turn's stream-json, as `agy` streamed
/// it: <https://antigravity.google/docs/cli/headless#streaming-json>.
const DOCUMENTED_TURN: &str = r#"{"event":"init","conversation_id":"c3b66b04-872b-4fbe-a3a4-058a026ef20a","init":{"cwd":"/home/user/project","tools":["ask_permission","run_command","write_to_file","..."],"permission_mode":"request-review"}}
{"event":"step_update","step_update":{"conversation_id":"c3b66b04-872b-4fbe-a3a4-058a026ef20a","step_index":0,"state":"DONE","step_type":"user_input"}}
{"event":"step_update","step_update":{"conversation_id":"c3b66b04-872b-4fbe-a3a4-058a026ef20a","step_index":3,"state":"DONE","step_type":"agent_response","text_delta":"Git rebase destructively rewrites a branch's commit history by systematically detaching its unique commits and sequentially reapplying them onto a new base commit.\n","duration_seconds":6.28,"usage":{"input_tokens":10302,"output_tokens":582,"thinking_tokens":551,"cache_read_tokens":8113,"total_tokens":10884}}}
{"event":"step_update","step_update":{"conversation_id":"c3b66b04-872b-4fbe-a3a4-058a026ef20a","step_index":4,"state":"DONE","step_type":"checkpoint","duration_seconds":0.53,"usage":{"input_tokens":116,"output_tokens":7,"thinking_tokens":0,"cache_read_tokens":0,"total_tokens":123}}}
{"event":"result","result":{"conversation_id":"c3b66b04-872b-4fbe-a3a4-058a026ef20a","status":"SUCCESS","response":"Git rebase destructively rewrites a branch's commit history by systematically detaching its unique commits and sequentially reapplying them onto a new base commit.\n","duration_seconds":6.88,"num_turns":1,"usage":{"input_tokens":10418,"output_tokens":589,"thinking_tokens":551,"cache_read_tokens":8113,"total_tokens":11007}}}"#;

/// The documentation's example of a tool step, from a run of
/// `echo hello_headless_demo`:
/// <https://antigravity.google/docs/cli/headless#tool-calls-in-the-stream>.
const DOCUMENTED_TOOL_STEP: &str = r#"{"event":"step_update","step_update":{"conversation_id":"c3b66b04-872b-4fbe-a3a4-058a026ef20a","step_index":2,"state":"DONE","step_type":"tool","tool_name":"run_command","duration_seconds":0.07,"tool_info":{"name":"run_command","parameters":{"CommandLine":"echo hello_headless_demo"},"output":"hello_headless_demo\r\n"}}}"#;

fn documented(lines: &str) -> Vec<Value> {
    lines
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test_log::test(tokio::test)]
async fn the_documented_stream_answers_its_last_message_shows_its_call_and_spends_its_steps_tokens()
{
    let dir = tempfile::tempdir().unwrap();
    let mut events = documented(DOCUMENTED_TURN);
    events.insert(2, documented(DOCUMENTED_TOOL_STEP).remove(0));
    let harness = running(
        dir.path(),
        &Scenario {
            turn: vec![Step::Stream(events)],
            ..Scenario::default()
        },
    );
    let mut session = session(dir.path());
    let reports = reports_of(&mut session);

    let turn = harness.start(&session).await.unwrap();

    assert_eq!(turn.session, "c3b66b04-872b-4fbe-a3a4-058a026ef20a");
    assert!(
        turn.message.starts_with("Git rebase destructively"),
        "{}",
        turn.message
    );
    let spend = reports
        .lock()
        .unwrap()
        .iter()
        .find_map(|reported| match reported {
            Reported::TurnEnded(TurnSpend::OfTurn(figures)) => Some(figures.clone()),
            Reported::TurnEnded(_) | Reported::Model(_) | Reported::TurnStarted => None,
        });
    let tokens = spend.unwrap().0["gemini-4-neon"].tokens;
    assert_eq!(
        tokens,
        Some(Tokens {
            input: 10_418,
            output: 589,
            cache_write: 0,
            cache_read: 8_113,
        })
    );
    let record = transcript::SessionRecord::read(dir.path()).unwrap();
    let transcript = Transcript {
        run: RunId::new(1).unwrap(),
        in_flight: None,
        sessions: vec![transcript::parse(&record, Written::Whole)],
    };
    let shown = transcript::render(&transcript, Verbosity::Compact, false);
    assert!(
        shown.contains("  run_command(echo hello_headless_demo) → exit 0, 1 line\n"),
        "{shown}"
    );
}

/// A `result` of the session's conversation with `status`, saying `error`.
fn result(status: &str, error: Option<&str>) -> Value {
    json!({"event": "result", "result": {
        "conversation_id": CONVERSATION, "status": status, "response": "",
        "error": error, "duration_seconds": 1.0, "num_turns": 1,
    }})
}

/// The error with which a turn of `dir`'s fake, streaming `events` and
/// writing `errors` on standard error before exiting with `status`, ends.
async fn ended_with(dir: &Path, events: Vec<Value>, errors: &str, status: i32) -> SessionError {
    let harness = turning(
        dir,
        vec![
            Step::Stream(events),
            Step::Stderr(errors.into()),
            Step::Exit(status),
        ],
    );
    harness.start(&session(dir)).await.unwrap_err()
}

/// The quota error Antigravity CLI 1.2.2 gave
/// (<https://github.com/google-antigravity/antigravity-cli/issues/1018>),
/// with the reset `resets`.
fn quota(resets: &str) -> String {
    format!(
        "API error (attempt 3): RESOURCE_EXHAUSTED (code 429): Individual quota reached. Please \
         upgrade your subscription to increase your limits. Resets in {resets}"
    )
}

/// Asserts that `error` is the usage limit of the session's conversation,
/// which resets `after` the harness's clock started, give or take the
/// seconds its fake clock moves on each reading.
fn assert_resets(error: &SessionError, after: chrono::TimeDelta) {
    let SessionError::UsageLimit { limit, session } = error else {
        panic!("expected the usage limit, got {error:?}");
    };
    let earliest = FakeClock::new().now() + after;
    assert!(
        limit.resets_at >= earliest && limit.resets_at < earliest + chrono::TimeDelta::minutes(1),
        "{} after {earliest}",
        limit.resets_at
    );
    assert_eq!(session, CONVERSATION);
}

#[test_log::test(tokio::test)]
async fn a_turn_ended_for_the_usage_limit_waits_for_the_reset_its_error_states() {
    let dir = tempfile::tempdir().unwrap();

    let error = ended_with(
        dir.path(),
        vec![result(
            "ERROR",
            Some(&quota("2h39m52s. Please try again later.")),
        )],
        "",
        3,
    )
    .await;

    assert_resets(&error, chrono::TimeDelta::seconds(2 * 3600 + 39 * 60 + 52));
}

#[test_log::test(tokio::test)]
async fn a_quota_told_only_on_standard_error_is_the_usage_limit() {
    let dir = tempfile::tempdir().unwrap();
    let agy_error = json!({
        "short_error": quota("3d 4h."), "status": "RESOURCE_EXHAUSTED",
        "error_code": 429, "code_kind": "http", "retryable": true,
    });

    let error = ended_with(
        dir.path(),
        vec![json!({"event": "init", "conversation_id": CONVERSATION, "init": {}})],
        &format!("AGY_ERROR: {agy_error}\n"),
        3,
    )
    .await;

    assert_resets(&error, chrono::TimeDelta::hours(3 * 24 + 4));
}

#[test_log::test(tokio::test)]
async fn a_turn_the_agent_or_its_api_failed_fails_on_its_infrastructure() {
    let dir = tempfile::tempdir().unwrap();

    let error = ended_with(
        dir.path(),
        vec![result("ERROR", Some("UNAVAILABLE (code 503): overloaded"))],
        "",
        3,
    )
    .await;

    assert!(
        matches!(&error, SessionError::Infrastructure(why) if why.contains("UNAVAILABLE")),
        "{error:?}"
    );
}

#[test_log::test(tokio::test)]
async fn a_harness_that_exits_with_an_error_after_a_successful_result_fails_on_its_infrastructure()
{
    let dir = tempfile::tempdir().unwrap();

    let error = ended_with(dir.path(), vec![result("SUCCESS", None)], "lost it\n", 1).await;

    assert!(
        matches!(&error, SessionError::Infrastructure(why) if why.contains("after its result: lost it")),
        "{error:?}"
    );
}

#[test_log::test(tokio::test)]
async fn any_other_end_is_the_sessions_error_naming_its_status() {
    let dir = tempfile::tempdir().unwrap();

    let error = ended_with(dir.path(), vec![result("WAITING", None)], "", 0).await;

    let SessionError::Errored { kind, result, .. } = error else {
        panic!("expected the session's error, got {error:?}");
    };
    assert_eq!((kind.as_str(), result), ("WAITING", None));
}

#[test_log::test(tokio::test)]
async fn a_harness_that_exits_without_a_result_ends_with_none() {
    let dir = tempfile::tempdir().unwrap();

    let error = ended_with(dir.path(), vec![], "crashed\n", 1).await;

    assert!(matches!(error, SessionError::NoResult { .. }), "{error:?}");
}

#[test_log::test(tokio::test)]
async fn a_turn_that_streamed_no_message_answers_its_results_response() {
    let dir = tempfile::tempdir().unwrap();
    let mut answered = result("SUCCESS", None);
    answered["result"]["response"] = json!("From the result.");
    let harness = turning(dir.path(), vec![Step::Stream(vec![answered])]);

    let turn = harness.start(&session(dir.path())).await.unwrap();

    assert_eq!(turn.message, "From the result.");
}

#[rstest::rstest]
#[case::holding_no_antigravity_turn(Some("{\"type\":\"user\",\"uuid\":\"m-1\"}\n"), "no turn")]
#[case::that_cannot_be_read(None, "reading the copy")]
#[test_log::test(tokio::test)]
async fn a_copy_that_cannot_be_continued_runs_no_turn(
    #[case] copied: Option<&str>,
    #[case] why: &str,
) {
    let dir = tempfile::tempdir().unwrap();
    let copy = dir.path().join("copy.jsonl");
    if let Some(copied) = copied {
        std::fs::write(&copy, copied).unwrap();
    }
    let harness = turning(dir.path(), vec![answering(json!({}))]);

    let error = harness
        .resume(
            &session(dir.path()),
            &SessionRef::Record(copy),
            "Implement #1.",
        )
        .await
        .unwrap_err();

    assert!(
        matches!(&error, SessionError::CannotContinue(reason) if reason.contains(why)),
        "{error:?}"
    );
    assert!(!dir.path().join("args.log").exists());
}

#[test_log::test(tokio::test)]
async fn a_record_keeps_a_line_for_each_turn_whose_conversation_is_known_whatever_ended_it() {
    let dir = tempfile::tempdir().unwrap();
    let harness = running(
        dir.path(),
        &Scenario {
            turn: vec![
                Step::Init,
                Step::UsageLimit {
                    resets_in: Some("1m".into()),
                },
            ],
            resumed: Some(vec![Step::Init, Step::Exit(1)]),
            ..Scenario::default()
        },
    );
    let session = session(dir.path());
    harness.start(&session).await.unwrap_err();
    harness
        .resume(&session, &SessionRef::Id(CONVERSATION.into()), "Carry on.")
        .await
        .unwrap_err();

    assert_eq!(
        record_lines(dir.path()),
        [line_of(CONVERSATION), line_of(CONVERSATION)]
    );
}

/// The conversation `agy` 1.6.3 loads and forks in the recordings of
/// `crates/linewright-antigravity/tests/acp/`: three turns, the second with
/// two messages.
const RECORDED: &str = "d20bd095-dc30-4e48-9789-e171d8406380";

/// The fake `agy` in `dir`, keeping the recordings' conversation as `agy`
/// replays it.
fn keeping_the_recorded_conversation(dir: &Path) -> std::path::PathBuf {
    let program = fake_agy_running(dir, &Scenario::default());
    let turn = |prompt: &str, messages: &[&str]| ConversationTurn {
        prompt: prompt.into(),
        messages: messages.iter().map(ToString::to_string).collect(),
    };
    let kept = Conversations(
        [(
            RECORDED.to_string(),
            vec![
                turn("Say first.", &["step-1"]),
                turn("List the directory.", &["step-4", "step-6"]),
                turn("Say third.", &["step-9"]),
            ],
        )]
        .into(),
    );
    kept.write(&dir.join("agy.conversations.json")).unwrap();
    program
}

/// The answers of `agy acp`, the fake at `program`, to the requests of the
/// recording `name`, by their IDs, and the recorded answers.
fn answered(program: &Path, name: &str) -> (Vec<Value>, Vec<Value>) {
    let recording = std::fs::read_to_string(format!(
        "{}/../linewright-antigravity/tests/acp/{name}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let mut requests = String::new();
    let mut recorded = vec![];
    for line in recording.lines() {
        if let Some(request) = line.strip_prefix("-> ") {
            requests.push_str(request);
            requests.push('\n');
        } else if let Some(answer) = line.strip_prefix("<- ") {
            let answer: Value = serde_json::from_str(answer).unwrap();
            if answer.get("id").is_some() {
                recorded.push(answer);
            }
        }
    }
    let mut agy = std::process::Command::new(program)
        .arg("acp")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut agy.stdin.take().unwrap(), requests.as_bytes()).unwrap();
    let output = agy.wait_with_output().unwrap();
    let answers = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|answer| answer.get("id").is_some())
        .collect();
    (answers, recorded)
}

#[rstest::rstest]
#[case::load_of_an_unknown_conversation("load-unknown-session")]
#[case::fork_of_an_unknown_conversation("fork-unknown-session")]
#[case::fork_after_an_unknown_message("fork-unknown-message")]
#[test_log::test]
fn the_fake_agy_acp_refuses_as_agy_does(#[case] recording: &str) {
    let dir = tempfile::tempdir().unwrap();
    let program = keeping_the_recorded_conversation(dir.path());

    let (answers, recorded) = answered(&program, recording);

    let errors =
        |of: &[Value]| -> Vec<Value> { of.iter().map(|answer| answer["error"].clone()).collect() };
    assert_eq!(errors(&answers), errors(&recorded));
}

#[test_log::test(tokio::test)]
async fn the_fake_agy_acp_replays_a_conversation_in_turns_as_agy_does() {
    let dir = tempfile::tempdir().unwrap();
    let program = keeping_the_recorded_conversation(dir.path());
    let mut command = linewright_core::child::contained(
        Path::new(env!("CARGO_BIN_EXE_lw")),
        &linewright_core::child::Located::on_path(program.to_str().unwrap()).unwrap(),
    );
    command.current_dir(dir.path());
    let mut acp = Acp::open(command, Authentication::GeminiApiKey)
        .await
        .unwrap();

    let turns = acp.turns(RECORDED, dir.path()).await.unwrap();
    acp.close().await;

    let messages: Vec<Vec<&str>> = turns
        .iter()
        .map(|turn| turn.messages.iter().map(|id| id.0.as_str()).collect())
        .collect();
    assert_eq!(
        messages,
        [vec!["step-1"], vec!["step-4", "step-6"], vec!["step-9"]]
    );
}
