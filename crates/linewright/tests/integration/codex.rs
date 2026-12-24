//! Sessions on OpenAI Codex, through the fake `codex app-server`: what each
//! turn sends and is given, how it signs in, what it answers the server's
//! requests with, how its end is told and that nothing it started outlives
//! it.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use linewright::fake_codex::scenario::{
    KeptThread, KeptTurn, SUB_AGENT_THREAD, Scenario, Step, THREADS_SUFFIX, Threads, Usage,
    received, thread_id, turn_id,
};
use linewright_codex::Codex;
use linewright_core::cost::{Figures, Spend, Tokens, TurnSpend};
use linewright_core::harness::{
    GhReach, Harness, HarnessKind, HarnessProgram, HarnessSettings, NotInstalled, Purpose,
    Reported, Reporter, SessionError, SessionRef, SessionSpec,
};
use linewright_core::redaction::Redaction;
use linewright_core::session_env::{Given, PassEnv, SessionEnv, SetEnv};
use linewright_core::testing::{Bell, FakeClock, LoggedTurn, model};
use linewright_core::transcript::{self, Record};
use linewright_core::usage_limit::UsageLimitWaits;
use linewright_core::work_settings::Effort;
use serde_json::{Value, json};

use crate::programs::fake_codex_running;

/// Codex as `program`, with Linewright's token `linewright-token` and
/// nothing to redact.
fn codex(program: &Path) -> Codex {
    codex_on(program, Arc::new(FakeClock::new()))
}

/// Codex as `program`, as [`codex`] is, telling the time on `clock`.
pub(crate) fn codex_on(program: &Path, clock: Arc<FakeClock>) -> Codex {
    Codex(HarnessSettings {
        program: HarnessProgram {
            harness: HarnessKind::Codex,
            name: program.to_str().unwrap().into(),
        },
        bash: "/bin/bash".into(),
        github_token: "linewright-token".into(),
        redaction: Redaction::default(),
        container: env!("CARGO_BIN_EXE_lw").into(),
        clock,
    })
}

/// The fake `codex` in `dir`, carrying out `scenario`.
fn running(dir: &Path, scenario: &Scenario) -> Codex {
    codex(&fake_codex_running(dir, scenario))
}

/// The fake `codex` in `dir`, logging each turn to `dir` and then carrying
/// out `turn`.
fn turning(dir: &Path, turn: Vec<Step>) -> Codex {
    let mut steps = vec![Step::Log { dir: dir.into() }];
    steps.extend(turn);
    running(
        dir,
        &Scenario {
            turn: steps,
            ..Scenario::default()
        },
    )
}

fn said(text: &str) -> Step {
    Step::AgentMessage {
        text: text.into(),
        thread: None,
    }
}

/// An answer of `result`, which completes the turn.
pub(crate) fn answering(result: &Value) -> Vec<Step> {
    vec![said(&result.to_string()), Step::Complete]
}

/// A session in `dir` on `codex/gpt-5.5`, at the effort `high`, given
/// nothing of Linewright's environment, that times out on `clock` after an
/// hour.
fn session_on(dir: &Path, clock: Arc<FakeClock>) -> SessionSpec {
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
        model: model("codex/gpt-5.5"),
        effort: Some(Effort::High),
        environment: Arc::new(Given::default()),
        gh: GhReach::Direct,
        waits: UsageLimitWaits::default().session(
            clock,
            Duration::from_hours(1),
            HarnessKind::Codex,
        ),
        report: Reporter::new(|_| {}),
    }
}

fn session(dir: &Path) -> SessionSpec {
    session_on(dir, Arc::new(FakeClock::new()))
}

/// What the harness reports of `session`, as it reports it.
fn reports_of(session: &mut SessionSpec) -> Arc<Mutex<Vec<Reported>>> {
    let reports = Arc::new(Mutex::new(vec![]));
    let kept = reports.clone();
    session.report = Reporter::new(move |reported| kept.lock().unwrap().push(reported));
    reports
}

/// The arguments of each turn the fake in `dir` logged.
fn turn_args(dir: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(dir.join("args.log"))
        .unwrap()
        .split_terminator("\n\n")
        .map(|turn| turn.lines().map(str::to_string).collect())
        .collect()
}

/// Each turn the fake in `dir` logged.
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

/// The params of each request of `method` the fake in `dir` read.
pub(crate) fn requests(dir: &Path, method: &str) -> Vec<Value> {
    received(&dir.join("codex"))
        .into_iter()
        .filter(|message| message["method"] == method && message.get("id").is_some())
        .map(|message| message["params"].clone())
        .collect()
}

/// The lines of the session's record of its turns.
fn record_lines(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("transcript.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The records of the session's output.
fn records(dir: &Path) -> Vec<Record> {
    std::fs::read_to_string(dir.join(transcript::OUTPUT))
        .unwrap()
        .lines()
        .filter_map(Record::read)
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_first_turn_answers_the_last_message_of_the_thread_it_started() {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(
        dir.path(),
        vec![
            said("Reading the issue."),
            said(r#"{"outcome":"triaged"}"#),
            Step::AgentMessage {
                text: "A sub-agent's last word.".into(),
                thread: Some(SUB_AGENT_THREAD.into()),
            },
            Step::Complete,
        ],
    );
    let mut session = session(dir.path());
    let reports = reports_of(&mut session);

    let turn = harness.start(&session).await.unwrap();

    assert_eq!(turn.message, r#"{"outcome":"triaged"}"#);
    assert_eq!(turn.session, thread_id(1));
    let [args] = turn_args(dir.path()).try_into().unwrap();
    assert_eq!(
        args,
        ["app-server", "-c", "check_for_update_on_startup=false"]
    );
    let [initialized] = requests(dir.path(), "initialize").try_into().unwrap();
    assert_eq!(initialized["clientInfo"]["name"], "linewright");
    let [started] = requests(dir.path(), "thread/start").try_into().unwrap();
    assert_eq!(
        started,
        json!({
            "cwd": dir.path().join("repo"),
            "model": "gpt-5.5",
            "approvalPolicy": "never",
            "sandbox": "danger-full-access",
        })
    );
    let [turn_started] = requests(dir.path(), "turn/start").try_into().unwrap();
    assert_eq!(
        turn_started,
        json!({
            "threadId": thread_id(1),
            "input": [{"type": "text", "text": "Triage #1."}],
            "effort": "high",
        })
    );
    assert_eq!(turns(dir.path())[0].prompt, "Triage #1.");
    assert_eq!(
        turns(dir.path())[0].dir,
        std::fs::canonicalize(dir.path().join("repo")).unwrap()
    );
    assert_eq!(
        record_lines(dir.path()),
        [json!({"thread_id": thread_id(1), "turn_id": turn_id(1)})]
    );
    assert_eq!(
        *reports.lock().unwrap(),
        [
            Reported::TurnStarted,
            Reported::Model("gpt-5.5".into()),
            Reported::TurnEnded(TurnSpend::OfTurn(Figures::default())),
        ]
    );
}

#[test_log::test(tokio::test)]
async fn a_turn_reports_the_model_its_thread_runs_on() {
    let dir = tempfile::tempdir().unwrap();
    let harness = running(
        dir.path(),
        &Scenario {
            turn: answering(&json!({})),
            model: Some("gpt-5.5-2026-11-30".into()),
            ..Scenario::default()
        },
    );
    let mut session = session(dir.path());
    let reports = reports_of(&mut session);

    harness.start(&session).await.unwrap();

    assert!(
        reports
            .lock()
            .unwrap()
            .contains(&Reported::Model("gpt-5.5-2026-11-30".into())),
        "{reports:?}"
    );
}

#[test_log::test(tokio::test)]
async fn a_turn_keeps_its_prompt_and_its_threads_messages_in_the_sessions_output() {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(
        dir.path(),
        vec![
            said("Reading the issue."),
            Step::AgentMessage {
                text: "A sub-agent's word.".into(),
                thread: Some(SUB_AGENT_THREAD.into()),
            },
            said("Done."),
            Step::Complete,
        ],
    );

    harness.start(&session(dir.path())).await.unwrap();

    let kept: Vec<(&str, String)> = records(dir.path())
        .into_iter()
        .filter_map(|record| {
            if let Record::Context { text, .. } = record {
                Some(("told", text))
            } else if let Record::Message { text, .. } = record {
                Some(("said", text))
            } else if let Record::Turn { .. } = record {
                Some(("turn", String::new()))
            } else if let Record::TurnEnded { .. } = record {
                Some(("ended", String::new()))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        kept,
        [
            ("turn", String::new()),
            ("told", "Triage #1.".into()),
            ("said", "Reading the issue.".into()),
            ("said", "Done.".into()),
            ("ended", String::new()),
        ]
    );
}

#[test_log::test(tokio::test)]
async fn a_sub_agents_work_reaches_the_sessions_output_under_the_call_that_spawned_it() {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(
        dir.path(),
        vec![
            Step::SubAgent {
                role: Some("reviewer".into()),
                prompt: "Review the diff.".into(),
                steps: vec![said("Looks right.")],
            },
            said("Done."),
            Step::Complete,
        ],
    );

    let turn = harness.start(&session(dir.path())).await.unwrap();

    let spawn = format!("{}-1", turn_id(1));
    let said_under: Vec<(transcript::Thread, String)> = records(dir.path())
        .into_iter()
        .filter_map(|record| {
            if let Record::Message { thread, text, .. } = record {
                Some((thread, text))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        said_under,
        [
            (
                transcript::Thread::SubAgent { call: spawn },
                "Looks right.".into()
            ),
            (transcript::Thread::Main, "Done.".into()),
        ]
    );
    assert_eq!(turn.message, "Done.");
}

#[test_log::test(tokio::test)]
async fn a_later_turn_resumes_the_thread_of_the_earlier_by_its_id() {
    let dir = tempfile::tempdir().unwrap();
    let log = |then: Vec<Step>| {
        let mut steps = vec![Step::Log {
            dir: dir.path().into(),
        }];
        steps.extend(then);
        steps
    };
    let harness = running(
        dir.path(),
        &Scenario {
            turn: log(answering(&json!({"outcome": "triaged"}))),
            resumed: Some(log(answering(&json!({"outcome": "implemented"})))),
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
    assert_eq!(later.session, thread_id(1));
    assert_eq!(requests(dir.path(), "thread/start").len(), 1);
    let [resumed] = requests(dir.path(), "thread/resume").try_into().unwrap();
    assert_eq!(resumed["threadId"], thread_id(1));
    assert_eq!(resumed["approvalPolicy"], "never");
    assert_eq!(resumed["sandbox"], "danger-full-access");
    assert_eq!(
        Threads::of(&dir.path().join("codex")).0[&thread_id(1)].turns,
        [
            KeptTurn {
                id: turn_id(1),
                prompt: "Triage #1.".into(),
                messages: vec![r#"{"outcome":"triaged"}"#.into()],
            },
            KeptTurn {
                id: turn_id(2),
                prompt: "Implement #1.".into(),
                messages: vec![r#"{"outcome":"implemented"}"#.into()],
            },
        ]
    );
    assert_eq!(
        record_lines(dir.path()),
        [
            json!({"thread_id": thread_id(1), "turn_id": turn_id(1)}),
            json!({"thread_id": thread_id(1), "turn_id": turn_id(2)}),
        ]
    );
}

#[test_log::test(tokio::test)]
async fn a_turn_of_a_thread_codex_does_not_keep_ends_with_codexs_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(dir.path(), answering(&json!({})));

    let error = harness
        .resume(
            &session(dir.path()),
            &SessionRef::Id("019b0000-0000-7000-8000-000000000000".into()),
            "Implement #1.",
        )
        .await
        .unwrap_err();

    assert_eq!(
        error.to_string(),
        "the session ended with `refused`: thread/resume: no rollout found for thread id \
         019b0000-0000-7000-8000-000000000000 (-32600)"
    );
}

/// The fake `codex` in `dir`, answering `triaged` to a thread's first turn,
/// `reviewed` to a turn in a thread it resumed and `implemented` to one in a
/// thread it forked, as `fork_ignores_last_turn_id` says.
fn conversing(dir: &Path, fork_ignores_last_turn_id: bool) -> Codex {
    running(
        dir,
        &Scenario {
            turn: answering(&json!({"outcome": "triaged"})),
            resumed: Some(answering(&json!({"outcome": "reviewed"}))),
            forked: Some(answering(&json!({"outcome": "implemented"}))),
            fork_ignores_last_turn_id,
            ..Scenario::default()
        },
    )
}

/// The line a record keeps of the turn `turn` of the thread `thread`.
pub(crate) fn line_of(thread: &str, turn: &str) -> Value {
    json!({"thread_id": thread, "turn_id": turn})
}

/// A session that took two turns, sent `Triage #1.` and then `Review #1.`,
/// which used 5000 tokens of input and 400 of output, kept by the fake in
/// `dir` as a resumed thread keeps them
/// ([`a_later_turn_resumes_the_thread_of_the_earlier_by_its_id`]), whose
/// record's first `lines` lines are copied to `copy.jsonl` in `dir`.
fn two_turns_copied(dir: &Path, lines: usize) -> std::path::PathBuf {
    let turn = |n, prompt: &str, outcome: &str| KeptTurn {
        id: turn_id(n),
        prompt: prompt.into(),
        messages: vec![json!({ "outcome": outcome }).to_string()],
    };
    let threads = Threads(
        [(
            thread_id(1),
            KeptThread {
                model: "gpt-5.5".into(),
                turns: vec![
                    turn(1, "Triage #1.", "triaged"),
                    turn(2, "Review #1.", "reviewed"),
                ],
                usage: Usage {
                    input: 5000,
                    output: 400,
                    ..Usage::default()
                },
            },
        )]
        .into(),
    );
    let mut kept = dir.join("codex").into_os_string();
    kept.push(THREADS_SUFFIX);
    threads.write(Path::new(&kept)).unwrap();
    let copied: String = (1..=lines)
        .map(|n| format!("{}\n", line_of(&thread_id(1), &turn_id(n))))
        .collect();
    let copy = dir.join("copy.jsonl");
    std::fs::write(&copy, copied).unwrap();
    copy
}

/// The prompts of the turns of the thread `id` that the fake in `dir`
/// keeps.
fn prompts_of(dir: &Path, id: &str) -> Vec<String> {
    Threads::of(&dir.join("codex")).0[id]
        .turns
        .iter()
        .map(|turn| turn.prompt.clone())
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_copy_of_a_session_goes_on_in_a_fork_of_its_thread_holding_every_turn() {
    let dir = tempfile::tempdir().unwrap();
    let harness = conversing(dir.path(), false);
    let copy = two_turns_copied(dir.path(), 2);
    let session = session(&dir.path().join("trial"));

    let turn = harness
        .resume(&session, &SessionRef::Record(copy), "Implement #1.")
        .await
        .unwrap();

    assert_eq!(turn.message, r#"{"outcome":"implemented"}"#);
    assert_eq!(turn.session, thread_id(2));
    let [forked] = requests(dir.path(), "thread/fork").try_into().unwrap();
    assert_eq!(forked["threadId"], thread_id(1));
    assert_eq!(forked["lastTurnId"], turn_id(2));
    assert_eq!(
        prompts_of(dir.path(), &turn.session),
        ["Triage #1.", "Review #1.", "Implement #1."]
    );
    assert_eq!(
        prompts_of(dir.path(), &thread_id(1)),
        ["Triage #1.", "Review #1."],
        "the thread it forked from is left as it was"
    );
    assert_eq!(
        record_lines(&session.record),
        [
            line_of(&thread_id(1), &turn_id(1)),
            line_of(&thread_id(1), &turn_id(2)),
            line_of(&thread_id(2), &turn_id(3)),
        ]
    );
}

#[test_log::test(tokio::test)]
async fn a_copy_of_a_record_truncated_to_an_earlier_turn_forks_after_that_turn() {
    let dir = tempfile::tempdir().unwrap();
    let harness = conversing(dir.path(), false);
    let copy = two_turns_copied(dir.path(), 1);
    let session = session(&dir.path().join("trial"));

    let turn = harness
        .resume(&session, &SessionRef::Record(copy), "Implement #1.")
        .await
        .unwrap();

    let [forked] = requests(dir.path(), "thread/fork").try_into().unwrap();
    assert_eq!(forked["lastTurnId"], turn_id(1));
    assert_eq!(
        prompts_of(dir.path(), &turn.session),
        ["Triage #1.", "Implement #1."]
    );
    assert_eq!(
        prompts_of(dir.path(), &thread_id(1)),
        ["Triage #1.", "Review #1."]
    );
    assert_eq!(
        record_lines(&session.record),
        [
            line_of(&thread_id(1), &turn_id(1)),
            line_of(&thread_id(2), &turn_id(3)),
        ]
    );
}

/// What `harness` ends with going on from a copy in `dir` that holds
/// `copied`, if any, as the session `session`.
async fn continued_from(
    harness: &Codex,
    session: &SessionSpec,
    dir: &Path,
    copied: Option<&str>,
) -> SessionError {
    let copy = dir.join("copy.jsonl");
    if let Some(copied) = copied {
        std::fs::write(&copy, copied).unwrap();
    }
    harness
        .resume(session, &SessionRef::Record(copy), "Implement #1.")
        .await
        .unwrap_err()
}

#[rstest::rstest]
#[case::holding_no_codex_turn(
    Some("{\"conversation_id\":\"c-1\"}\n"),
    "holds no turn of a Codex session"
)]
#[case::that_cannot_be_read(None, "reading the copy")]
#[test_log::test(tokio::test)]
async fn a_copy_without_a_turn_to_fork_after_starts_no_codex(
    #[case] copied: Option<&str>,
    #[case] why: &str,
) {
    let dir = tempfile::tempdir().unwrap();
    let harness = conversing(dir.path(), false);
    let mut session = session(&dir.path().join("trial"));
    let reports = reports_of(&mut session);

    let error = continued_from(&harness, &session, dir.path(), copied).await;

    assert!(
        matches!(&error, SessionError::CannotContinue(reason) if reason.contains(why)),
        "{error:?}"
    );
    assert_eq!(received(&dir.path().join("codex")), Vec::<Value>::new());
    assert!(reports.lock().unwrap().is_empty(), "no turn started");
}

#[test_log::test(tokio::test)]
async fn a_copy_of_a_thread_codex_refuses_to_fork_cannot_be_continued_with_codexs_error() {
    let dir = tempfile::tempdir().unwrap();
    let harness = conversing(dir.path(), false);
    let unknown = "019b0000-0000-7000-8000-000000000000";
    let session = session(&dir.path().join("trial"));

    let error = continued_from(
        &harness,
        &session,
        dir.path(),
        Some(&format!("{}\n", line_of(unknown, &turn_id(1)))),
    )
    .await;

    let SessionError::CannotContinue(reason) = error else {
        panic!("expected CannotContinue, got {error:?}");
    };
    assert_eq!(
        reason,
        format!(
            "{} refused thread/fork: -32600 no rollout found for thread id {unknown}",
            dir.path().join("codex").display()
        )
    );
    assert_eq!(requests(dir.path(), "turn/start"), Vec::<Value>::new());
    assert!(!session.record.join("transcript.jsonl").exists());
}

#[test_log::test(tokio::test)]
async fn a_fork_that_kept_turns_after_the_copys_last_cannot_be_continued() {
    let dir = tempfile::tempdir().unwrap();
    let harness = conversing(dir.path(), true);
    let copy = two_turns_copied(dir.path(), 1);
    let session = session(&dir.path().join("trial"));

    let error = harness
        .resume(&session, &SessionRef::Record(copy), "Implement #1.")
        .await
        .unwrap_err();

    let SessionError::CannotContinue(reason) = error else {
        panic!("expected CannotContinue, got {error:?}");
    };
    assert_eq!(
        reason,
        format!(
            "{} forked the thread {} through the turn {}, not through the turn {}",
            dir.path().join("codex").display(),
            thread_id(1),
            turn_id(2),
            turn_id(1),
        )
    );
    assert_eq!(requests(dir.path(), "turn/start"), Vec::<Value>::new());
    assert!(!session.record.join("transcript.jsonl").exists());
}

#[test_log::test(tokio::test)]
async fn a_turn_with_codex_missing_runs_and_reports_nothing_saying_codex_is_not_installed() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("codex");
    let harness = codex(&program);
    let mut session = session(dir.path());
    let reports = reports_of(&mut session);

    let error = harness.start(&session).await.unwrap_err();

    let SessionError::NotInstalled(missing) = error else {
        panic!("expected the harness not installed, got {error:?}");
    };
    assert_eq!(
        missing.to_string(),
        format!(
            "the harness codex is not installed: {} is not on `PATH`",
            program.display()
        )
    );
    assert!(reports.lock().unwrap().is_empty(), "no turn started");
    let by_its_name = NotInstalled {
        harness: HarnessKind::Codex,
        program: linewright_codex::PROGRAM.name.into(),
    };
    assert_eq!(
        by_its_name.to_string(),
        "the harness codex is not installed: codex is not on `PATH`"
    );
}

/// Linewright's environment, holding the variables of every harness and
/// Linewright's own.
fn linewrights() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    let path = std::env::var("PATH").unwrap();
    [
        ("PATH", path.as_str()),
        ("HOME", "/home/linewright"),
        ("CODEX_HOME", "/home/linewright/.codex"),
        ("CODEX_API_KEY", "codex-s3cret"),
        ("OPENAI_API_KEY", "openai-s3cret"),
        ("OPENAI_BASE_URL", "https://openai.example.com/v1"),
        ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
        ("ANTHROPIC_API_KEY", "sk-ant"),
        ("GEMINI_API_KEY", "gemini-s3cret"),
        ("GH_TOKEN", "linewrights-own-token"),
        ("LINEWRIGHT_WEBHOOK_SECRET", "webhook-s3cret"),
    ]
    .into_iter()
    .map(|(name, value)| (name.into(), value.into()))
    .collect()
}

#[test_log::test(tokio::test)]
async fn a_codex_session_is_given_its_harnesss_variables_and_none_of_linewrights_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(dir.path(), answering(&json!({})));
    let mut session = session(dir.path());
    session.environment = Arc::new(
        SessionEnv::new(PassEnv::default(), SetEnv::default())
            .split(linewrights(), &[], &linewright_codex::PROGRAM.variables)
            .given,
    );

    harness.start(&session).await.unwrap();

    let environment = environment(dir.path());
    let mut names: Vec<&str> = environment
        .lines()
        .filter_map(|line| Some(line.split_once('=')?.0))
        .collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "CODEX_API_KEY",
            "CODEX_HOME",
            "DBUS_SESSION_BUS_ADDRESS",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "HOME",
            "OPENAI_API_KEY",
            "OPENAI_BASE_URL",
            "PATH",
            "TMPDIR",
        ]
    );
    assert!(
        environment.contains("GH_TOKEN=linewright-token\n"),
        "{environment}"
    );
}

/// The API key a session given `variables` signed in with, if any, and the
/// arguments its `codex app-server` was given.
async fn signed_in_with(variables: &[(&str, &str)]) -> (Option<String>, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(dir.path(), answering(&json!({})));
    let mut session = session(dir.path());
    session.environment = Arc::new(
        SessionEnv::new(PassEnv::default(), SetEnv::default())
            .split(
                variables
                    .iter()
                    .map(|(name, value)| ((*name).into(), (*value).into())),
                &[],
                &linewright_codex::PROGRAM.variables,
            )
            .given,
    );

    harness.start(&session).await.unwrap();

    let logins = requests(dir.path(), "account/login/start");
    let key = match logins.as_slice() {
        [] => None,
        [login] => {
            assert_eq!(login["type"], "apiKey");
            Some(login["apiKey"].as_str().unwrap().to_string())
        }
        more => panic!("expected one sign-in at most, got {more:?}"),
    };
    let [args] = turn_args(dir.path()).try_into().unwrap();
    (key, args)
}

const EPHEMERAL: [&str; 2] = ["-c", "cli_auth_credentials_store=\"ephemeral\""];

#[test_log::test(tokio::test)]
async fn a_session_with_a_codex_key_signs_in_with_it_over_an_openai_key() {
    let (key, args) = signed_in_with(&[
        ("OPENAI_API_KEY", "openai-s3cret"),
        ("CODEX_API_KEY", "codex-s3cret"),
    ])
    .await;

    assert_eq!(key.as_deref(), Some("codex-s3cret"));
    assert!(args.ends_with(&EPHEMERAL.map(String::from)), "{args:?}");
}

#[test_log::test(tokio::test)]
async fn a_session_with_only_an_openai_key_signs_in_with_it() {
    let (key, args) =
        signed_in_with(&[("CODEX_API_KEY", ""), ("OPENAI_API_KEY", "openai-s3cret")]).await;

    assert_eq!(key.as_deref(), Some("openai-s3cret"));
    assert!(args.ends_with(&EPHEMERAL.map(String::from)), "{args:?}");
}

#[test_log::test(tokio::test)]
async fn a_session_with_neither_key_signs_in_with_the_hosts_login() {
    let (key, args) =
        signed_in_with(&[("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus")]).await;

    assert_eq!(key, None);
    assert_eq!(
        args,
        ["app-server", "-c", "check_for_update_on_startup=false"]
    );
}

#[test_log::test(tokio::test)]
async fn every_request_of_the_servers_is_answered_so_that_no_person_is_waited_for() {
    let dir = tempfile::tempdir().unwrap();
    let request = |method: &str, params: Value| Step::Request {
        method: method.into(),
        params,
    };
    let about = json!({"threadId": thread_id(1), "turnId": turn_id(1), "itemId": "item-1"});
    let mut turn = vec![
        request("item/commandExecution/requestApproval", about.clone()),
        request("item/fileChange/requestApproval", about.clone()),
        request(
            "item/permissions/requestApproval",
            json!({"threadId": thread_id(1), "turnId": turn_id(1), "itemId": "item-1",
                   "cwd": "/repo", "startedAtMs": 0,
                   "permissions": {"network": {"enabled": true}}}),
        ),
        request(
            "execCommandApproval",
            json!({"conversationId": thread_id(1)}),
        ),
        request(
            "applyPatchApproval",
            json!({"conversationId": thread_id(1)}),
        ),
        request("item/tool/requestUserInput", about.clone()),
        request(
            "mcpServer/elicitation/request",
            json!({"threadId": thread_id(1)}),
        ),
        request("account/chatgptAuthTokens/refresh", json!({})),
        request("item/tool/somethingNew", json!({})),
    ];
    turn.extend(answering(&json!({"outcome": "done"})));
    let harness = turning(dir.path(), turn);

    let done = harness.start(&session(dir.path())).await.unwrap();

    assert_eq!(done.message, r#"{"outcome":"done"}"#);
    let answers: Vec<Value> = received(&dir.path().join("codex"))
        .into_iter()
        .filter(|message| message.get("method").is_none())
        .collect();
    let refused = |code: i64, message: &str| json!({"code": code, "message": message});
    assert_eq!(
        answers,
        [
            json!({"id": 0, "result": {"decision": "acceptForSession"}}),
            json!({"id": 1, "result": {"decision": "acceptForSession"}}),
            json!({"id": 2, "result": {"permissions": {"network": {"enabled": true}}, "scope": "session"}}),
            json!({"id": 3, "result": {"decision": "approved_for_session"}}),
            json!({"id": 4, "result": {"decision": "approved_for_session"}}),
            json!({"id": 5, "error": refused(-32000, "no person takes part in this session to answer")}),
            json!({"id": 6, "result": {"action": "decline"}}),
            json!({"id": 7, "error": refused(-32601, "Method not found: account/chatgptAuthTokens/refresh")}),
            json!({"id": 8, "error": refused(-32601, "Method not found: item/tool/somethingNew")}),
        ]
    );
}

/// The error a turn that carries out `turn` ends with.
async fn ended_with(turn: Vec<Step>) -> SessionError {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(dir.path(), turn);
    harness.start(&session(dir.path())).await.unwrap_err()
}

#[test_log::test(tokio::test)]
async fn a_turn_completed_without_a_message_ends_with_no_result() {
    let error = ended_with(vec![
        Step::AgentMessage {
            text: "Only a sub-agent spoke.".into(),
            thread: Some(SUB_AGENT_THREAD.into()),
        },
        Step::Complete,
    ])
    .await;

    let SessionError::NoResult { why, .. } = error else {
        panic!("expected no result, got {error:?}");
    };
    assert_eq!(why, "the harness completed the turn without a message");
}

#[test_log::test(tokio::test)]
async fn a_turn_failed_on_the_service_or_its_connection_fails_on_its_infrastructure() {
    for (info, name) in [
        (json!("serverOverloaded"), "serverOverloaded"),
        (json!("internalServerError"), "internalServerError"),
        (
            json!({"httpConnectionFailed": {"httpStatusCode": 502}}),
            "httpConnectionFailed",
        ),
        (
            json!({"responseStreamConnectionFailed": {"httpStatusCode": null}}),
            "responseStreamConnectionFailed",
        ),
        (
            json!({"responseStreamDisconnected": {"httpStatusCode": 500}}),
            "responseStreamDisconnected",
        ),
        (
            json!({"responseTooManyFailedAttempts": {"httpStatusCode": 503}}),
            "responseTooManyFailedAttempts",
        ),
        (
            json!({"httpConnectionFailed": {"httpStatusCode": 429}}),
            "httpConnectionFailed",
        ),
        (
            json!({"responseStreamDisconnected": {"httpStatusCode": 408}}),
            "responseStreamDisconnected",
        ),
    ] {
        let error = ended_with(vec![Step::Fail {
            info,
            message: "stream disconnected before completion".into(),
        }])
        .await;

        let SessionError::Infrastructure(why) = error else {
            panic!("expected {name} to fail on the infrastructure, got {error:?}");
        };
        assert_eq!(
            why,
            format!("the harness's service failed ({name}): stream disconnected before completion")
        );
    }
}

#[test_log::test(tokio::test)]
async fn any_other_failed_turn_is_the_sessions_error_naming_its_error_info() {
    for (info, named) in [
        (json!("contextWindowExceeded"), "contextWindowExceeded"),
        (
            json!({"activeTurnNotSteerable": {"turnKind": "review"}}),
            "activeTurnNotSteerable",
        ),
        (json!("aNewKindOfError"), "aNewKindOfError"),
        (
            json!({"httpConnectionFailed": {"httpStatusCode": 401}}),
            "httpConnectionFailed",
        ),
        (
            json!({"responseStreamDisconnected": {"httpStatusCode": 403}}),
            "responseStreamDisconnected",
        ),
    ] {
        let error = ended_with(vec![Step::Fail {
            info: info.clone(),
            message: "it went wrong".into(),
        }])
        .await;

        let SessionError::Errored { kind, result, .. } = error else {
            panic!("expected the session's error for {info}, got {error:?}");
        };
        assert_eq!(kind, named);
        assert_eq!(result.as_deref(), Some("it went wrong"));
    }
}

#[test_log::test(tokio::test)]
async fn an_interrupted_turn_is_the_sessions_error() {
    let error = ended_with(vec![said("Starting."), Step::Interrupt]).await;

    assert_eq!(error.to_string(), "the session ended with `interrupted`");
}

#[test_log::test(tokio::test)]
async fn a_harness_that_exits_before_its_turn_completes_ends_with_no_result() {
    let error = ended_with(vec![said("Starting."), Step::Exit(3)]).await;

    let SessionError::NoResult { why, .. } = error else {
        panic!("expected no result, got {error:?}");
    };
    assert_eq!(
        why,
        "the harness exited (exit status: 3) before the turn completed"
    );
}

/// A request the harness answers only once it has read all the fake sent
/// before it, as it reads in order.
fn answered_once_read() -> Step {
    Step::Request {
        method: "item/tool/somethingNew".into(),
        params: json!({}),
    }
}

/// Runs `session` on `harness` and times it out once the fake has rung the
/// bell `bell`, returning the error it ends with.
async fn timed_out_once_rung(
    harness: Codex,
    session: SessionSpec,
    clock: Arc<FakeClock>,
    mut bell: Bell,
) -> SessionError {
    let turn = tokio::spawn(async move { harness.start(&session).await });
    bell.rung().await;
    clock.advance(chrono::TimeDelta::hours(1));
    match turn.await.unwrap() {
        Ok(_) => panic!("expected the session to time out, but it finished"),
        Err(error) => error,
    }
}

#[test_log::test(tokio::test)]
async fn a_turn_that_runs_past_the_sessions_deadline_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let bell = Bell::new(dir.path().join("bell"));
    let harness = turning(
        dir.path(),
        vec![
            said("Still reading."),
            answered_once_read(),
            Step::Ring(bell.path().into()),
            Step::Hang,
        ],
    );
    let clock = Arc::new(FakeClock::new());

    let error =
        timed_out_once_rung(harness, session_on(dir.path(), clock.clone()), clock, bell).await;

    let SessionError::TimedOut { log_tail } = error else {
        panic!("expected a timeout, got {error:?}");
    };
    assert!(log_tail.contains("Still reading."), "{log_tail}");
}

#[test_log::test(tokio::test)]
async fn a_turn_completed_before_its_deadline_keeps_its_answer_while_codex_is_given_time_to_exit() {
    let dir = tempfile::tempdir().unwrap();
    let mut steps = vec![Step::Log {
        dir: dir.path().into(),
    }];
    steps.extend(answering(&json!({"done": true})));
    steps.push(Step::Sleep(500));
    let clock = Arc::new(FakeClock::new());
    let program = fake_codex_running(
        dir.path(),
        &Scenario {
            turn: steps,
            ..Scenario::default()
        },
    );
    let harness = codex_on(&program, clock.clone());
    let mut session = session_on(dir.path(), clock.clone());
    session.waits = UsageLimitWaits::default().session(
        clock.clone(),
        Duration::from_secs(5),
        HarnessKind::Codex,
    );

    let turn = tokio::spawn(async move { harness.start(&session).await });
    while clock.next_wait().await != Duration::from_secs(10) {}
    clock.advance(chrono::TimeDelta::seconds(5));

    let turn = turn.await.unwrap().unwrap();
    assert_eq!(turn.message, json!({"done": true}).to_string());
}

/// Codex in `dir` that, like a command Codex runs, starts a process in a
/// session of its own and in the background, writing its PID to
/// `dir/left.pid`, then carries out `then`.
fn leaving_a_process(dir: &Path, then: Vec<Step>) -> Codex {
    let mut turn = vec![Step::LeaveInOwnSession {
        pid: dir.join("left.pid"),
    }];
    turn.extend(then);
    turning(dir, turn)
}

fn left_process(dir: &Path) -> rustix::process::Pid {
    let pid = std::fs::read_to_string(dir.join("left.pid")).unwrap();
    rustix::process::Pid::from_raw(pid.trim().parse().unwrap()).unwrap()
}

fn has_ended(pid: rustix::process::Pid) -> bool {
    rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH)
}

/// Without a subreaper, which only Linux has, a process whose parent has
/// exited is beyond reach
/// (<https://man7.org/linux/man-pages/man2/PR_SET_CHILD_SUBREAPER.2const.html>).
#[cfg(target_os = "linux")]
#[test_log::test(tokio::test)]
async fn what_a_session_started_has_ended_once_its_turn_completes() {
    let dir = tempfile::tempdir().unwrap();
    let harness = leaving_a_process(dir.path(), answering(&json!({})));

    harness.start(&session(dir.path())).await.unwrap();

    assert!(has_ended(left_process(dir.path())));
}

#[cfg(target_os = "linux")]
#[test_log::test(tokio::test)]
async fn what_a_session_started_has_ended_once_codex_crashes() {
    let dir = tempfile::tempdir().unwrap();
    let harness = leaving_a_process(dir.path(), vec![Step::Exit(3)]);

    let error = harness.start(&session(dir.path())).await.unwrap_err();

    assert!(matches!(error, SessionError::NoResult { .. }), "{error:?}");
    assert!(has_ended(left_process(dir.path())));
}

#[test_log::test(tokio::test)]
async fn what_a_session_started_has_ended_once_it_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let bell = Bell::new(dir.path().join("bell"));
    let harness = leaving_a_process(dir.path(), vec![Step::Ring(bell.path().into()), Step::Hang]);
    let clock = Arc::new(FakeClock::new());

    let error =
        timed_out_once_rung(harness, session_on(dir.path(), clock.clone()), clock, bell).await;

    assert!(matches!(error, SessionError::TimedOut { .. }), "{error:?}");
    assert!(has_ended(left_process(dir.path())));
}

#[test_log::test(tokio::test)]
async fn what_a_session_started_has_ended_once_its_turn_fails() {
    let dir = tempfile::tempdir().unwrap();
    let harness = leaving_a_process(
        dir.path(),
        vec![Step::Fail {
            info: json!("contextWindowExceeded"),
            message: "too long".into(),
        }],
    );

    let error = harness.start(&session(dir.path())).await.unwrap_err();

    assert!(matches!(error, SessionError::Errored { .. }), "{error:?}");
    assert!(has_ended(left_process(dir.path())));
}

#[test_log::test]
fn a_codex_models_effort_is_its_nearest_level_codex_lists() {
    let harness = codex(Path::new("codex"));
    let effort = |name: &str, resolved| harness.effort(model(name).name(), resolved);

    assert_eq!(effort("codex/gpt-5.5", Effort::Max), Some(Effort::Xhigh));
    assert_eq!(effort("codex/gpt-5.5", Effort::Low), Some(Effort::Low));
    assert_eq!(effort("codex/gpt-6-sol", Effort::Max), Some(Effort::Max));
    assert_eq!(
        effort("codex/a-model-yet-unknown", Effort::Max),
        Some(Effort::Max)
    );
}

#[test_log::test]
fn every_credential_of_codexs_is_a_secret() {
    let programs = linewright_core::harness::Programs::new(|_| linewright_codex::PROGRAM);
    for name in linewright_codex::PROGRAM.variables.credentials {
        let secrets = linewright_core::secrets::Secrets::of(
            &linewright_core::variable_names::VariableNames::default(),
            [((*name).into(), "harness-s3cr3t".into())],
            &programs,
        )
        .unwrap();

        assert_eq!(
            secrets.redaction().apply("key: harness-s3cr3t"),
            "key: [redacted]",
            "{name}"
        );
    }
    assert_eq!(
        linewright_codex::PROGRAM.variables.credentials,
        ["CODEX_API_KEY", "OPENAI_API_KEY"]
    );
}

/// A model request that used `input` tokens of input, `cached` of them
/// read from the cache and `written` written to it, and `output` tokens of
/// output, `reasoning` of them reasoning, in `thread`, or the turn's.
fn requested(thread: Option<&str>, [input, cached, written, output, reasoning]: [u64; 5]) -> Step {
    Step::TokenUsage {
        usage: Usage {
            input,
            cached_input: cached,
            cache_write_input: written,
            output,
            reasoning_output: reasoning,
        },
        thread: thread.map(str::to_string),
    }
}

/// Linewright's tokens of `input` uncached input, `output`, `cache_write`
/// and `cache_read`, with no dollar figure, as Codex gives none.
fn spent(input: u64, output: u64, cache_write: u64, cache_read: u64) -> Spend {
    Spend {
        tokens: Some(Tokens {
            input,
            output,
            cache_write,
            cache_read,
        }),
        usd: None,
    }
}

/// What each turn reported it spent once it ended, of what `reports` holds.
fn spends(reports: &Mutex<Vec<Reported>>) -> Vec<TurnSpend> {
    reports
        .lock()
        .unwrap()
        .iter()
        .filter_map(|reported| match reported {
            Reported::TurnEnded(spend) => Some(spend.clone()),
            Reported::Model(_) | Reported::TurnStarted => None,
        })
        .collect()
}

/// Codex's notice that `thread`'s requests have used `total`, the last of
/// them `last`, told in the turn `turn`, each as `[input, cached input,
/// cache-write input, output]`.
fn usage_told(thread: &str, turn: &str, last: [u64; 4], total: [u64; 4]) -> Step {
    let breakdown = |[input, cached, written, output]: [u64; 4]| {
        json!({
            "inputTokens": input,
            "cachedInputTokens": cached,
            "cacheWriteInputTokens": written,
            "outputTokens": output,
            "reasoningOutputTokens": 0,
            "totalTokens": input + output,
        })
    };
    Step::Stream(vec![json!({
        "method": "thread/tokenUsage/updated",
        "params": {
            "threadId": thread,
            "turnId": turn,
            "tokenUsage": {"last": breakdown(last), "total": breakdown(total)},
        },
    })])
}

#[test_log::test(tokio::test)]
async fn a_turn_counts_each_of_its_model_requests_once_in_linewrights_categories() {
    let dir = tempfile::tempdir().unwrap();
    let last_told_again = usage_told(
        &thread_id(1),
        &turn_id(1),
        [3000, 2500, 0, 400],
        [4000, 3100, 100, 600],
    );
    let harness = turning(
        dir.path(),
        vec![
            requested(None, [1000, 600, 100, 200, 50]),
            requested(None, [3000, 2500, 0, 400, 100]),
            last_told_again,
            said("{}"),
            Step::Complete,
        ],
    );
    let mut session = session(dir.path());
    let reports = reports_of(&mut session);

    harness.start(&session).await.unwrap();

    assert_eq!(
        spends(&reports),
        [TurnSpend::OfTurn(Figures(
            [("gpt-5.5".into(), spent(800, 600, 100, 3100))].into()
        ))]
    );
}

#[test_log::test(tokio::test)]
async fn a_turn_counts_its_sub_agents_requests_by_the_model_each_runs_on() {
    const UNTOLD_SUB_AGENT: &str = "019b6f00-0000-7000-a000-000000000002";
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(
        dir.path(),
        vec![
            requested(None, [1000, 0, 0, 100, 0]),
            Step::Stream(vec![json!({
                "method": "thread/started",
                "params": {"thread": {"id": SUB_AGENT_THREAD, "model": "gpt-5.6-luna"}},
            })]),
            requested(Some(SUB_AGENT_THREAD), [500, 200, 0, 50, 10]),
            requested(Some(SUB_AGENT_THREAD), [700, 400, 0, 70, 0]),
            requested(Some(UNTOLD_SUB_AGENT), [300, 0, 0, 30, 0]),
            said("{}"),
            Step::Complete,
        ],
    );
    let mut session = session(dir.path());
    let reports = reports_of(&mut session);

    harness.start(&session).await.unwrap();

    assert_eq!(
        spends(&reports),
        [TurnSpend::OfTurn(Figures(
            [
                ("gpt-5.5".into(), spent(1300, 130, 0, 0)),
                ("gpt-5.6-luna".into(), spent(600, 120, 0, 600)),
            ]
            .into()
        ))]
    );
}

#[test_log::test(tokio::test)]
async fn a_resumed_threads_turn_counts_its_own_requests_and_none_of_its_earlier_turns() {
    let dir = tempfile::tempdir().unwrap();
    let earlier_told_in_the_later = usage_told(
        &thread_id(1),
        &turn_id(2),
        [1000, 0, 0, 100],
        [1000, 0, 0, 100],
    );
    let harness = running(
        dir.path(),
        &Scenario {
            turn: vec![
                requested(None, [1000, 0, 0, 100, 0]),
                said("{}"),
                Step::Complete,
            ],
            resumed: Some(vec![
                earlier_told_in_the_later,
                requested(None, [3000, 1000, 0, 300, 0]),
                said("{}"),
                Step::Complete,
            ]),
            ..Scenario::default()
        },
    );
    let mut session = session(dir.path());
    let reports = reports_of(&mut session);
    let first = harness.start(&session).await.unwrap();

    harness
        .resume(&session, &SessionRef::Id(first.session), "Implement #1.")
        .await
        .unwrap();

    assert_eq!(
        spends(&reports),
        [
            TurnSpend::OfTurn(Figures([("gpt-5.5".into(), spent(1000, 100, 0, 0))].into())),
            TurnSpend::OfTurn(Figures(
                [("gpt-5.5".into(), spent(2000, 300, 0, 1000))].into()
            )),
        ]
    );
}

/// The message Codex 0.180.0 ends a turn for the usage limit with, saying
/// `try_again`, such as `later`:
/// <https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/protocol/src/error.rs>.
fn usage_limit_message(try_again: &str) -> String {
    format!("You’ve hit your usage limit. Try again {try_again}.")
}

/// The step that ends a turn for the usage limit, its message saying
/// `try_again`.
fn usage_limit(try_again: &str) -> Step {
    Step::Fail {
        info: json!("usageLimitExceeded"),
        message: usage_limit_message(try_again),
    }
}

/// A `RateLimitSnapshot` of a primary window used `primary` percent and a
/// secondary used `secondary` percent, resetting at the times given, in
/// Unix seconds.
fn snapshot(primary: (i64, i64), secondary: (i64, i64)) -> Value {
    let window = |(used, resets_at): (i64, i64)| json!({"usedPercent": used, "windowDurationMins": 300, "resetsAt": resets_at});
    json!({
        "limitId": "codex", "limitName": null,
        "primary": window(primary), "secondary": window(secondary),
        "credits": null, "planType": "plus", "rateLimitReachedType": "rate_limit_reached",
    })
}

/// The time of the fake clock `seconds` from its start, in Unix seconds.
fn unix_seconds_in(seconds: i64) -> i64 {
    use linewright_core::clock::Clock as _;
    FakeClock::new().now().timestamp() + seconds
}

/// The usage limit a turn that carries out `scenario` ends with, and the
/// params of each `account/rateLimits/read` it sent.
async fn limited_by(scenario: Scenario) -> (linewright_core::harness::UsageLimit, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let harness = running(dir.path(), &scenario);

    let error = harness.start(&session(dir.path())).await.unwrap_err();

    let SessionError::UsageLimit { limit, session } = error else {
        panic!("expected the usage limit, got {error:?}");
    };
    assert_eq!(session, thread_id(1));
    (limit, requests(dir.path(), "account/rateLimits/read"))
}

#[test_log::test(tokio::test)]
async fn a_usage_limit_resets_when_the_window_at_its_limit_in_the_latest_update_does() {
    let (limit, read) = limited_by(Scenario {
        turn: vec![
            said("Starting."),
            Step::RateLimits(snapshot(
                (100, unix_seconds_in(60)),
                (20, unix_seconds_in(7200)),
            )),
            Step::RateLimits(snapshot(
                (40, unix_seconds_in(600)),
                (100, unix_seconds_in(3600)),
            )),
            usage_limit("later"),
        ],
        rate_limits: Some(snapshot(
            (100, unix_seconds_in(60)),
            (0, unix_seconds_in(60)),
        )),
        ..Scenario::default()
    })
    .await;

    assert_eq!(limit.resets_at.timestamp(), unix_seconds_in(3600));
    assert_eq!(read, Vec::<Value>::new());
}

#[test_log::test(tokio::test)]
async fn a_usage_limit_without_an_update_in_its_turn_resets_when_codex_reads_it_does() {
    let (limit, read) = limited_by(Scenario {
        turn: vec![said("Starting."), usage_limit("later")],
        rate_limits: Some(snapshot(
            (100, unix_seconds_in(1800)),
            (35, unix_seconds_in(86_400)),
        )),
        ..Scenario::default()
    })
    .await;

    assert_eq!(limit.resets_at.timestamp(), unix_seconds_in(1800));
    assert_eq!(read, [json!({"threadId": thread_id(1)})]);
}

/// How Codex 0.180.0 says when the usage limit resets, at `resets_at`, in
/// the time zone it runs in, the clock reading `now`:
/// <https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/protocol/src/error.rs>.
fn try_again_at(
    resets_at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    use chrono::Datelike as _;
    let local = resets_at.with_timezone(&chrono::Local);
    if local.date_naive() == now.with_timezone(&chrono::Local).date_naive() {
        return format!("at {}", local.format("%-I:%M %p"));
    }
    let suffix = match local.day() {
        11..=13 => "th",
        day if day % 10 == 1 => "st",
        day if day % 10 == 2 => "nd",
        day if day % 10 == 3 => "rd",
        _ => "th",
    };
    format!(
        "at {}",
        local.format(&format!("%b %-d{suffix}, %Y %-I:%M %p"))
    )
}

#[test_log::test(tokio::test)]
async fn a_usage_limit_codex_reads_of_a_limit_beside_its_default_resets_when_that_does() {
    let mut other = snapshot((100, unix_seconds_in(5400)), (60, unix_seconds_in(86_400)));
    other["limitId"] = json!("codex_other");
    let (limit, _) = limited_by(Scenario {
        turn: vec![usage_limit("later")],
        rate_limits: Some(snapshot(
            (50, unix_seconds_in(1800)),
            (35, unix_seconds_in(86_400)),
        )),
        rate_limits_by_limit_id: Some(json!({"codex_other": other})),
        ..Scenario::default()
    })
    .await;

    assert_eq!(limit.resets_at.timestamp(), unix_seconds_in(5400));
}

#[test_log::test(tokio::test)]
async fn a_usage_limit_codex_tells_no_window_of_resets_a_minute_after_the_time_its_message_states()
{
    use chrono::{Datelike as _, TimeZone as _, Timelike as _};
    use linewright_core::clock::Clock as _;
    let now = FakeClock::new().now();
    let later_today = (now + chrono::TimeDelta::minutes(90))
        .with_second(0)
        .unwrap()
        .with_nanosecond(0)
        .unwrap();
    let next_month = now.with_timezone(&chrono::Local).date_naive() + chrono::Months::new(1);
    let on_day = |day| {
        chrono::Local
            .with_ymd_and_hms(next_month.year(), next_month.month(), day, 15, 30, 0)
            .unwrap()
            .with_timezone(&chrono::Utc)
    };
    let mut resets = vec![later_today];
    resets.extend([1, 2, 3, 11, 12, 13, 21, 22, 23, 28].map(on_day));
    for resets_at in resets {
        let stated = try_again_at(resets_at, now);

        let (limit, _) = limited_by(Scenario {
            turn: vec![usage_limit(&stated)],
            ..Scenario::default()
        })
        .await;

        assert_eq!(
            limit.resets_at,
            resets_at + chrono::TimeDelta::minutes(1),
            "{stated}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn a_usage_limit_resets_by_the_windows_each_update_left_as_they_were() {
    let (limit, _) = limited_by(Scenario {
        turn: vec![
            Step::RateLimits(snapshot(
                (100, unix_seconds_in(3600)),
                (20, unix_seconds_in(7200)),
            )),
            Step::RateLimits(json!({
                "limitId": "codex",
                "secondary": {"usedPercent": 25, "resetsAt": unix_seconds_in(7200)},
            })),
            usage_limit("later"),
        ],
        ..Scenario::default()
    })
    .await;

    assert_eq!(limit.resets_at.timestamp(), unix_seconds_in(3600));
}

#[test_log::test(tokio::test)]
async fn a_usage_limit_resets_once_each_limit_at_it_does_whatever_limit_codex_last_updated() {
    let mut other = snapshot((10, unix_seconds_in(60)), (5, unix_seconds_in(600)));
    other["limitId"] = json!("codex_other");
    let (limit, _) = limited_by(Scenario {
        turn: vec![
            Step::RateLimits(snapshot(
                (100, unix_seconds_in(3600)),
                (20, unix_seconds_in(7200)),
            )),
            Step::RateLimits(other),
            usage_limit("later"),
        ],
        ..Scenario::default()
    })
    .await;

    assert_eq!(limit.resets_at.timestamp(), unix_seconds_in(3600));
}

#[test_log::test(tokio::test)]
async fn a_usage_limit_with_no_reset_to_be_had_fails_on_its_infrastructure() {
    let error = ended_with(vec![
        Step::RateLimits(snapshot(
            (60, unix_seconds_in(60)),
            (20, unix_seconds_in(7200)),
        )),
        usage_limit("later"),
    ])
    .await;

    let SessionError::Infrastructure(why) = error else {
        panic!("expected an infrastructure failure, got {error:?}");
    };
    assert_eq!(
        why,
        format!(
            "the harness ended the turn for the usage limit without saying when it resets ({})",
            usage_limit_message("later")
        )
    );
}

#[test_log::test(tokio::test)]
async fn a_forked_threads_turn_counts_its_own_requests_and_none_of_the_thread_it_forked() {
    let dir = tempfile::tempdir().unwrap();
    let harness = running(
        dir.path(),
        &Scenario {
            forked: Some(vec![
                requested(None, [2000, 500, 0, 200, 0]),
                said("{}"),
                Step::Complete,
            ]),
            ..Scenario::default()
        },
    );
    let copy = two_turns_copied(dir.path(), 2);
    let mut session = session(&dir.path().join("trial"));
    let reports = reports_of(&mut session);

    harness
        .resume(&session, &SessionRef::Record(copy), "Implement #1.")
        .await
        .unwrap();

    assert_eq!(
        spends(&reports),
        [TurnSpend::OfTurn(Figures(
            [("gpt-5.5".into(), spent(1500, 200, 0, 500))].into()
        ))]
    );
}

#[test_log::test(tokio::test)]
async fn a_rate_limit_codex_retries_is_no_usage_limit_and_the_turn_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let harness = turning(
        dir.path(),
        [
            vec![
                said("Starting."),
                Step::Error {
                    info: json!("rateLimitExceeded"),
                    message: "Rate limit reached for requests per minute.".into(),
                    will_retry: true,
                },
            ],
            answering(&json!({"outcome": "triaged"})),
        ]
        .concat(),
    );

    let turn = harness.start(&session(dir.path())).await.unwrap();

    assert_eq!(turn.message, r#"{"outcome":"triaged"}"#);
}

/// Scores, as the benchmark runner does, a trial of a triage task kept
/// under `under`, its scorer on `codex/gpt-5.5`, run by the fake `codex`
/// carrying out `scenario`, and any session on Claude Code by a fake
/// `claude` that answers nothing: the score kept and the usage limits held,
/// one value after another. Once a usage limit is held, the clock moves on
/// past `resets_at`.
async fn scored_on_codex(
    under: &Path,
    scenario: &Scenario,
    resets_at: i64,
) -> (Value, Vec<linewright_core::usage_limit::UsageLimitsHeld>) {
    use linewright_claude::ClaudeCode;
    use linewright_core::clock::Clock as _;
    use linewright_core::harness::Harnesses;
    use linewright_core::work_settings::RepoSettings;
    use linewright_shell::task::Task;
    use linewright_shell::testing::{config, edit_work, triage_output, trial_runs};
    use linewright_shell::trial::scorer::{self, ScorerRecord};

    let (task, out) = triage_output(under, "done").await;
    let task = Task::open(&task).await.unwrap();
    let scoreable = scorer::ScoreableTrial::open(&out, &task).await.unwrap();
    let record = ScorerRecord::make(&scoreable, task.start()).unwrap();
    let mut config = config(&under.join("work").join(linewright_core::testing::REPO)).await;
    edit_work(&mut config, |work| {
        work.file.model = Some(model("codex/gpt-5.5"));
        work.file.effort = Some(Effort::High);
    });
    let winding_up = config.winding_up.clone();
    let clock = Arc::new(FakeClock::new());
    let (runner_under, held) = trial_runs::under_reporting(clock.clone());
    let programs = under.join("programs");
    std::fs::create_dir_all(&programs).unwrap();
    let codex = fake_codex_running(&programs, scenario);
    let claudes = under.join("claude");
    std::fs::create_dir_all(&claudes).unwrap();
    let claude = crate::programs::fake_claude(&claudes, "Nothing.");
    let harnesses = Harnesses::new(|kind| -> Arc<dyn Harness> {
        match kind {
            HarnessKind::Codex => Arc::new(codex_on(&codex, clock.clone())),
            HarnessKind::Claude | HarnessKind::Antigravity => {
                Arc::new(ClaudeCode(codex_on(&claude, clock.clone()).0))
            }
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
            held.until(|values| values.last().is_some_and(|limits| !limits.is_empty()))
                .await;
            let past = resets_at - clock.now().timestamp() + 30;
            clock.advance(chrono::TimeDelta::seconds(past));
        }
    );
    winding_up.wait().await;
    let score = scored.unwrap_or_else(|e| panic!("scoring: {e:?}"));
    scorer::keep(&scoreable, score).unwrap();
    (
        linewright_shell::testing::scores::score_in(&out),
        held.values(),
    )
}

#[test_log::test(tokio::test)]
async fn a_usage_limit_on_codex_holds_only_what_runs_on_codex_and_resumes_its_thread_once_it_resets()
 {
    let under = tempfile::tempdir().unwrap();
    let programs = under.path().join("programs");
    let log = vec![Step::Log {
        dir: programs.clone(),
    }];
    let resets_at = unix_seconds_in(1800);
    let scored = linewright_shell::testing::scores::scored_as("pass", &[]).message;
    let scenario = Scenario {
        turn: [
            log.clone(),
            vec![
                Step::RateLimits(snapshot((100, resets_at), (30, unix_seconds_in(86_400)))),
                usage_limit("later"),
            ],
        ]
        .concat(),
        resumed: Some([log, vec![said(&scored), Step::Complete]].concat()),
        ..Scenario::default()
    };

    let (score, held) = scored_on_codex(under.path(), &scenario, resets_at).await;

    assert_eq!(score["correctness"]["verdict"], "pass");
    let [during, after] = held.as_slice() else {
        panic!("a hold, then none: {held:?}");
    };
    assert_eq!(during.keys().collect::<Vec<_>>(), [&HarnessKind::Codex]);
    assert_eq!(
        during[&HarnessKind::Codex]
            .resets_at
            .map(|at| at.timestamp()),
        Some(resets_at)
    );
    assert!(after.is_empty(), "{after:?}");
    let [_, resumed] = turns(&programs).try_into().unwrap();
    assert_eq!(
        resumed.prompt,
        linewright_core::prompts::usage_limit_reset()
    );
    let [resumed_thread] = requests(&programs, "thread/resume").try_into().unwrap();
    assert_eq!(resumed_thread["threadId"], thread_id(1));
}
