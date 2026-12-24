use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use linewright_claude::ClaudeCode;
use linewright_core::contain::MARK_VARIABLE;
use linewright_core::cost::{Figures, Spend, Tokens, TurnSpend, Usd};
use linewright_core::domain::Timestamp;
use linewright_core::harness::{
    GhReach, Harness, HarnessKind, HarnessSettings, Purpose, Reported, Reporter, SessionError,
    SessionRef, SessionSpec, Turn,
};
use linewright_core::redaction::Redaction;
use linewright_core::session_env::{Given, PassEnv, SessionEnv, SetEnv};
use linewright_core::testing::scenario;
use linewright_core::testing::*;
use linewright_core::transcript::{self, Course, End, EntryAt, Prompt, Wait, WaitPlace, What};
use linewright_core::usage_limit::{UsageLimitHeld, UsageLimitWaits, UsageLimitsHeld};
use linewright_core::work_settings::Effort;
use linewright_shell::testing::{Marks, SECRET};
use linewright_shell::trial::{Gate, Upstream};
use rstest::rstest;
use serde_json::{Value, json};

use crate::programs::*;

/// Claude Code as `program`, with Linewright's token `linewright-token`
/// and nothing to redact.
fn claude_code(program: &Path) -> ClaudeCode {
    ClaudeCode(HarnessSettings {
        program: linewright_core::harness::HarnessProgram {
            harness: linewright_core::harness::HarnessKind::Claude,
            name: program.to_str().unwrap().into(),
        },
        bash: "/bin/bash".into(),
        github_token: "linewright-token".into(),
        redaction: Redaction::default(),
        container: env!("CARGO_BIN_EXE_lw").into(),
        clock: Arc::new(FakeClock::new()),
    })
}

fn harness_done(dir: &Path) -> ClaudeCode {
    harness_streaming(dir, &[saying("Done."), done()])
}

fn harness_streaming(dir: &Path, events: &[Value]) -> ClaudeCode {
    claude_code(&fake_claude_streaming(dir, events))
}

/// Claude Code as the fake `claude`, carrying out `turn` on each turn.
fn harness_running(dir: &Path, turn: Vec<Step>) -> ClaudeCode {
    claude_code(&fake_claude_turning(dir, turn))
}

/// A turn's result, `Done.`.
fn done() -> Value {
    json!({"type": "result", "subtype": "success", "is_error": false, "result": "Done."})
}

/// An assistant message saying `text`.
fn saying(text: &str) -> Value {
    json!({"type": "assistant", "message": {"content": [{"type": "text", "text": text}]}})
}

/// Waits until the session whose record is `record` has streamed `text`.
async fn until_said(record: &Path, text: &str) {
    let output = record.join(linewright_core::transcript::OUTPUT);
    polled_until(|| std::fs::read_to_string(&output).is_ok_and(|output| output.contains(text)))
        .await;
}

/// Waits until `done` holds, looking again every 10 ms. Only for what
/// nothing announces: the session's output as the harness writes it while
/// it reads, and a process's end that is not its parent's to see.
#[expect(
    clippy::disallowed_methods,
    reason = "a file the harness writes as it reads and the end of a process not ours, which no event announces"
)]
async fn polled_until(done: impl Fn() -> bool) {
    while !done() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Runs `session` on `harness` and times it out once it has streamed `said`,
/// returning the error it ends with.
async fn timed_out_once_said(
    harness: ClaudeCode,
    mut session: SessionSpec,
    said: &str,
) -> SessionError {
    let clock = Arc::new(FakeClock::new());
    session.waits = UsageLimitWaits::default().session(
        clock.clone(),
        Duration::from_hours(1),
        HarnessKind::Claude,
    );
    let record = session.record.clone();
    let turn = tokio::spawn(async move { harness.start(&session).await });
    until_said(&record, said).await;
    clock.advance(chrono::TimeDelta::hours(1));
    match turn.await.unwrap() {
        Ok(_) => panic!("expected the session to time out, but it finished"),
        Err(error) => error,
    }
}

fn turn_args(dir: &Path) -> Vec<Vec<String>> {
    scenario::logged_args(dir)
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let at = args.iter().position(|arg| arg == flag)?;
    args.get(at + 1).map(String::as_str)
}

fn settings(args: &[String]) -> Value {
    flag_value(args, "--settings").map_or(Value::Null, |s| serde_json::from_str(s).unwrap())
}

/// The `claudeMdExcludes` the settings in `args` give, as `globset` globs
/// whose `*` does not match `/`.
fn instruction_excludes(args: &[String]) -> globset::GlobSet {
    let mut excludes = globset::GlobSetBuilder::new();
    for pattern in settings(args)["claudeMdExcludes"].as_array().unwrap() {
        let glob = globset::GlobBuilder::new(pattern.as_str().unwrap())
            .literal_separator(true)
            .build()
            .unwrap();
        excludes.add(glob);
    }
    excludes.build().unwrap()
}

/// The ID a session started from [`scorer_session`] has.
const SESSION: &str = "5a1e7c3d-0b2f-4e6a-9c8d-7f1e2d3c4b5a";

fn scorer_session(dir: &Path) -> SessionSpec {
    for sub in ["repo", "tmp"] {
        std::fs::create_dir(dir.join(sub)).unwrap();
    }
    SessionSpec {
        purpose: Purpose::Scorer,
        session: SESSION.into(),
        dir: dir.join("repo"),
        scratch: dir.join("tmp"),
        record: dir.to_path_buf(),
        attachments: dir.join("attachments"),
        prompt: "Triage #1.".into(),
        model: model("claude/sonnet"),
        effort: Some(Effort::Medium),
        environment: Arc::new(Given::default()),
        gh: GhReach::Direct,
        waits: UsageLimitWaits::default().session(
            Arc::new(FakeClock::new()),
            Duration::from_secs(30),
            HarnessKind::Claude,
        ),
        session_timeout: Duration::from_mins(30),
        report: Reporter::new(|_| {}),
    }
}

/// What the harness reports of `session`, as it reports it.
fn reports_of(session: &mut SessionSpec) -> Arc<Mutex<Vec<Reported>>> {
    let reports = Arc::new(Mutex::new(vec![]));
    let kept = reports.clone();
    session.report = Reporter::new(move |reported| kept.lock().unwrap().push(reported));
    reports
}

/// An `init` event naming the model `claude-sonnet-5-5`, as Claude Code
/// streams it:
/// <https://code.claude.com/docs/en/agent-sdk/typescript#sdksystemmessage>.
fn init() -> Value {
    json!({
        "type": "system",
        "subtype": "init",
        "session_id": "0d5b1b8e-6a0c-4e0e-9f0e-4b3c6f1e2a7d",
        "cwd": "/clone",
        "tools": ["Bash", "Read", "Edit"],
        "mcp_servers": [],
        "model": "claude-sonnet-5-5",
        "permissionMode": "bypassPermissions",
        "apiKeySource": "none",
        "slash_commands": [],
        "output_style": "default",
    })
}

#[test_log::test(tokio::test)]
async fn a_session_that_times_out_has_reported_the_model_it_ran() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_running(
        dir.path(),
        vec![
            Step::Stream(vec![init(), saying("Still reading.")]),
            Step::Hang,
        ],
    );
    let mut session = scorer_session(dir.path());
    let reports = reports_of(&mut session);

    let error = timed_out_once_said(harness, session, "Still reading.").await;

    assert!(matches!(error, SessionError::TimedOut { .. }), "{error:?}");
    assert_eq!(
        *reports.lock().unwrap(),
        [
            Reported::TurnStarted,
            Reported::Model("claude-sonnet-5-5".into()),
            Reported::TurnEnded(TurnSpend::None),
        ]
    );
}

/// An `init` event recorded from Claude Code 2.1.311.
fn recorded_init() -> Value {
    serde_json::from_str(include_str!("fixtures/cost/init.json")).unwrap()
}

/// The `result` event recorded with [`recorded_init`], of a session that
/// ran on Opus with subagents on Haiku.
fn recorded_result() -> Value {
    serde_json::from_str(include_str!("fixtures/cost/result.json")).unwrap()
}

/// What [`recorded_result`] says each model used.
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

/// What a turn on `harness`, of a session recorded in `dir`, reported last
/// of its spend, once it reported its start first.
async fn turn_spend(dir: &Path, harness: ClaudeCode) -> TurnSpend {
    let mut session = scorer_session(dir);
    let reports = reports_of(&mut session);
    let _ = harness.start(&session).await;
    let reports = reports.lock().unwrap();
    assert_eq!(
        reports.first(),
        Some(&Reported::TurnStarted),
        "the turn reported {reports:?}"
    );
    match reports.last() {
        Some(Reported::TurnEnded(spend)) => spend.clone(),
        last => panic!("expected the turn's end last, got {last:?}"),
    }
}

/// The recorded `result` without the usage since the last result, as
/// releases of Claude Code before it gave one.
fn recorded_result_without_own_usage() -> Value {
    let mut result = recorded_result();
    result
        .as_object_mut()
        .unwrap()
        .remove("model_usage_since_last_result");
    result
}

#[test_log::test(tokio::test)]
async fn a_turn_reports_its_own_figures_from_the_usage_since_the_last_result() {
    let dir = tempfile::tempdir().unwrap();
    let mut result = recorded_result();
    result["modelUsage"]["claude-opus-5-5"]["costUSD"] = 9.5.into();
    result["modelUsage"]["claude-opus-5-5"]["inputTokens"] = 9_258.into();
    let harness = harness_streaming(dir.path(), &[recorded_init(), result]);

    let spend = turn_spend(dir.path(), harness).await;

    assert_eq!(spend, TurnSpend::OfTurn(recorded_figures()));
}

#[test_log::test(tokio::test)]
async fn a_turn_on_claude_code_before_2_1_277_reports_its_own_figures() {
    let dir = tempfile::tempdir().unwrap();
    let mut init = recorded_init();
    init["claude_code_version"] = "2.1.276".into();
    let harness = harness_streaming(dir.path(), &[init, recorded_result_without_own_usage()]);

    let spend = turn_spend(dir.path(), harness).await;

    assert_eq!(spend, TurnSpend::OfTurn(recorded_figures()));
}

#[test_log::test(tokio::test)]
async fn a_turn_without_its_own_usage_on_claude_code_from_2_1_277_reports_the_sessions_so_far() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_streaming(
        dir.path(),
        &[recorded_init(), recorded_result_without_own_usage()],
    );

    let spend = turn_spend(dir.path(), harness).await;

    assert_eq!(spend, TurnSpend::OfSessionSoFar(recorded_figures()));
}

/// The recorded `init` alone.
fn without_a_result() -> Vec<Value> {
    vec![recorded_init()]
}

/// The recorded `init`, and the recorded `result` as `change` changes it.
fn with_result_changed(change: impl FnOnce(&mut Value)) -> Vec<Value> {
    let mut result = recorded_result();
    change(&mut result);
    vec![recorded_init(), result]
}

/// The recorded `init` as `change` changes it, and the recorded `result`
/// without its own usage.
fn with_init_changed(change: impl FnOnce(&mut Value)) -> Vec<Value> {
    let mut init = recorded_init();
    change(&mut init);
    vec![init, recorded_result_without_own_usage()]
}

#[rstest]
#[case::no_result(without_a_result())]
#[case::a_result_of_an_error_during_execution(with_result_changed(|result| {
    result["subtype"] = "error_during_execution".into();
    result["is_error"] = true.into();
}))]
#[case::a_result_without_model_usage(with_result_changed(|result| {
    let result = result.as_object_mut().unwrap();
    result.remove("modelUsage");
    result.remove("model_usage_since_last_result");
}))]
#[case::no_version_or_own_usage(with_init_changed(|init| {
    init.as_object_mut().unwrap().remove("claude_code_version");
}))]
#[case::a_version_that_does_not_read_and_no_own_usage(with_init_changed(|init| {
    init["claude_code_version"] = "2.x".into();
}))]
#[test_log::test(tokio::test)]
async fn a_turn_reports_no_figures_on(#[case] events: Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_streaming(dir.path(), &events);

    let spend = turn_spend(dir.path(), harness).await;

    assert_eq!(spend, TurnSpend::None);
}

#[test_log::test(tokio::test)]
async fn a_turn_that_times_out_after_its_result_reports_the_figures_the_result_gave() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_running(
        dir.path(),
        vec![
            Step::Stream(vec![
                recorded_init(),
                recorded_result(),
                saying("Still running."),
            ]),
            Step::Hang,
        ],
    );
    let mut session = scorer_session(dir.path());
    let reports = reports_of(&mut session);

    let error = timed_out_once_said(harness, session, "Still running.").await;

    assert!(matches!(error, SessionError::TimedOut { .. }), "{error:?}");
    assert_eq!(
        reports.lock().unwrap().last(),
        Some(&Reported::TurnEnded(TurnSpend::OfTurn(recorded_figures())))
    );
}

#[test_log::test(tokio::test)]
async fn a_turn_whose_process_never_starts_reports_no_start_and_used_no_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = harness_streaming(dir.path(), &[recorded_init(), recorded_result()]);
    harness.0.container = dir.path().join("missing");
    let mut session = scorer_session(dir.path());
    let reports = reports_of(&mut session);

    let _ = harness.start(&session).await;

    assert_eq!(
        *reports.lock().unwrap(),
        [Reported::TurnEnded(TurnSpend::OfTurn(Figures::default()))]
    );
}

#[test_log::test(tokio::test)]
async fn a_model_the_harness_cannot_price_has_no_cost_and_one_missing_a_kind_no_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let mut result = recorded_result();
    let used = &mut result["model_usage_since_last_result"];
    used["claude-haiku-5-5"]["costBasis"] = "unknown".into();
    used["claude-opus-5-5"]
        .as_object_mut()
        .unwrap()
        .remove("cacheReadInputTokens");
    let harness = harness_streaming(dir.path(), &[recorded_init(), result]);

    let spend = turn_spend(dir.path(), harness).await;

    let mut figures = recorded_figures();
    figures.0.get_mut("claude-haiku-5-5").unwrap().usd = None;
    figures.0.get_mut("claude-opus-5-5").unwrap().tokens = None;
    assert_eq!(spend, TurnSpend::OfTurn(figures));
}

/// The names of the variables the session's harness was started with.
fn session_variables(dir: &Path) -> Vec<String> {
    let env = std::fs::read_to_string(dir.join("env.log")).unwrap();
    let mut names: Vec<String> = env
        .lines()
        .filter_map(|line| Some(line.split_once('=')?.0.to_string()))
        .collect();
    names.sort();
    names
}

#[test_log::test(tokio::test)]
async fn a_session_is_given_only_the_variables_the_table_and_session_pass_env_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = std::env::var("PATH").unwrap();
    let linewrights = [
        ("PATH", path.as_str()),
        ("HOME", "/home/linewright"),
        ("LC_ALL", "C.UTF-8"),
        ("LC_TIME", "C"),
        ("https_proxy", "http://proxy:4750"),
        ("ANTHROPIC_API_KEY", "sk-ant"),
        ("ANTHROPIC_MODEL", "opus"),
        ("CLAUDE_CONFIG_DIR", "/home/linewright/.claude"),
        ("CARGO_HOME", "/usr/local/cargo"),
        ("CARGO_TARGET_DIR", "/tmp/target"),
        ("RUSTUP_HOME", "/usr/local/rustup"),
        ("SCCACHE_DIR", "/var/cache/sccache"),
        ("LINEWRIGHT_WEBHOOK_SECRET", SECRET),
        ("LINEWRIGHT_SESSION_GITHUB_TOKEN", "session-token"),
        ("LINEWRIGHT_GOOGLE_CLIENT_SECRET", "google-s3cret"),
        ("LINEWRIGHT_GITHUB_CLIENT_SECRET", "github-s3cret"),
        ("MY_SECRET", "hunter2"),
        ("TMPDIR", "/tmp"),
        ("GH_TOKEN", "linewright-token"),
    ];
    let session_env = SessionEnv::new(
        PassEnv::new(["CARGO_*", "RUSTUP_HOME", "LINE*"].map(String::from)).unwrap(),
        SetEnv::default(),
    );
    let harness = harness_done(dir.path());
    let mut session = scorer_session(dir.path());
    session.environment = Arc::new(
        session_env
            .split(
                linewrights.map(|(name, value)| (name.into(), value.into())),
                &[],
                &linewright_claude::PROGRAM.variables,
            )
            .given,
    );

    harness.start(&session).await.unwrap();

    assert_eq!(
        session_variables(dir.path()),
        [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_MODEL",
            "CARGO_HOME",
            "CARGO_TARGET_DIR",
            "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG",
            "CLAUDE_CODE_EFFORT_LEVEL",
            "CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS",
            "CLAUDE_CODE_RETRY_WATCHDOG",
            "CLAUDE_CODE_RETRY_WATCHDOG_USAGE_LIMIT_RECHECK_MS",
            "CLAUDE_CODE_SHELL",
            "CLAUDE_CODE_STARTUP_FAILURE_RESULTS",
            "CLAUDE_CONFIG_DIR",
            "DISABLE_UPDATES",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "HOME",
            "LC_ALL",
            "LC_TIME",
            "LINEWRIGHT_CONTAIN_MARK",
            "PATH",
            "RUSTUP_HOME",
            "TMPDIR",
            "https_proxy",
        ]
    );
    let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    assert!(!env.contains(SECRET), "{env}");
    assert!(
        env.contains(&format!("TMPDIR={}\n", dir.path().join("tmp").display())),
        "{env}"
    );
    assert!(env.contains("DISABLE_UPDATES=1\n"), "{env}");
}

#[test_log::test(tokio::test)]
async fn a_session_passed_every_variable_is_given_linewrights_own_values_over_the_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let path = std::env::var("PATH").unwrap();
    let hosts = [
        ("PATH", path.as_str()),
        ("LINEWRIGHT_SETUP_COMMAND", "hosts-setup"),
        (MARK_VARIABLE, "hosts-mark"),
        ("LINEWRIGHT_CONTAIN_CONTROL", "hosts-control"),
        ("GH_TOKEN", "hosts-token"),
        ("GITHUB_TOKEN", "hosts-token"),
    ];
    let session_env = SessionEnv::new(PassEnv::new(["*".to_string()]).unwrap(), SetEnv::default());
    let harness = harness_done(dir.path());
    let mut session = scorer_session(dir.path());
    session.environment = Arc::new(
        session_env
            .split(
                hosts.map(|(name, value)| (name.into(), value.into())),
                &[],
                &linewright_claude::PROGRAM.variables,
            )
            .given,
    );

    harness.start(&session).await.unwrap();

    let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    assert!(!env.contains("hosts-"), "{env}");
    assert!(
        session_variable(&env, MARK_VARIABLE).is_some_and(|mark| !mark.is_empty()),
        "{env}"
    );
    assert_eq!(session_variable(&env, "GH_TOKEN"), Some("linewright-token"));
    assert_eq!(
        session_variable(&env, "GITHUB_TOKEN"),
        Some("linewright-token")
    );
}

#[test_log::test(tokio::test)]
async fn a_session_is_given_the_values_session_env_sets_over_passed_ones_and_below_linewrights() {
    let dir = tempfile::tempdir().unwrap();
    let path = std::env::var("PATH").unwrap();
    let linewrights = [
        ("PATH", path.as_str()),
        ("CARGO_HOME", "/usr/local/cargo"),
        ("TMPDIR", "/tmp"),
    ];
    let session_env = SessionEnv::new(
        PassEnv::new(["CARGO_HOME", "TMPDIR"].map(String::from)).unwrap(),
        SetEnv::new(
            [
                ("CARGO_HOME", "/opt/cargo"),
                ("RUST_LOG", "$RUST_LOG"),
                ("EMPTY", ""),
            ]
            .map(|(name, value)| (name.to_string(), value.to_string())),
            &claude_code_programs(),
        )
        .unwrap(),
    );
    let harness = harness_done(dir.path());
    let mut session = scorer_session(dir.path());
    session.environment = Arc::new(
        session_env
            .split(
                linewrights.map(|(name, value)| (name.into(), value.into())),
                &[],
                &linewright_claude::PROGRAM.variables,
            )
            .given,
    );

    harness.start(&session).await.unwrap();

    let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    assert_eq!(session_variable(&env, "CARGO_HOME"), Some("/opt/cargo"));
    assert_eq!(session_variable(&env, "RUST_LOG"), Some("$RUST_LOG"));
    assert_eq!(session_variable(&env, "EMPTY"), Some(""));
    let scratch = dir.path().join("tmp");
    assert_eq!(
        session_variable(&env, "TMPDIR"),
        Some(scratch.to_str().unwrap())
    );
}

/// The variables `session-env` setting `GH_CONFIG_DIR` to `/etc/gh` gives.
fn given_etc_gh() -> Arc<Given> {
    let session_env = SessionEnv::new(
        PassEnv::default(),
        SetEnv::new(
            [("GH_CONFIG_DIR".to_string(), "/etc/gh".to_string())],
            &claude_code_programs(),
        )
        .unwrap(),
    );
    Arc::new(
        session_env
            .split([], &[], &linewright_claude::PROGRAM.variables)
            .given,
    )
}

#[test_log::test(tokio::test)]
async fn a_trials_session_is_given_its_gates_gh_configuration_over_session_envs() {
    let dir = tempfile::tempdir().unwrap();
    let gate = Gate::start(&"acme/widgets".parse().unwrap(), Upstream::GitHub).unwrap();
    let harness = harness_done(dir.path());
    let mut session = scorer_session(dir.path());
    session.environment = given_etc_gh();
    session.gh = gate.gh();

    harness.start(&session).await.unwrap();

    let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    assert_eq!(
        session_variable(&env, "GH_CONFIG_DIR"),
        Some(gate.config().path().to_str().unwrap())
    );
}

#[test_log::test(tokio::test)]
async fn a_session_outside_a_trial_is_given_the_gh_configuration_session_env_sets() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_done(dir.path());
    let mut session = scorer_session(dir.path());
    session.environment = given_etc_gh();

    harness.start(&session).await.unwrap();

    let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    assert_eq!(session_variable(&env, "GH_CONFIG_DIR"), Some("/etc/gh"));
}

#[test_log::test(tokio::test)]
async fn a_sessions_turns_are_spawned_with_the_environment_the_harness_exposes() {
    let dir = tempfile::tempdir().unwrap();
    let path = std::env::var("PATH").unwrap();
    let session_env = SessionEnv::new(
        PassEnv::new(["CARGO_HOME", "TMPDIR"].map(String::from)).unwrap(),
        SetEnv::default(),
    );
    let harness = harness_done(dir.path());
    let mut session = scorer_session(dir.path());
    session.effort = Some(Effort::High);
    session.environment = Arc::new(
        session_env
            .split(
                [
                    ("PATH", path.as_str()),
                    ("CARGO_HOME", "/usr/local/cargo"),
                    ("TMPDIR", "/tmp"),
                ]
                .map(|(name, value)| (name.into(), value.into())),
                &[],
                &linewright_claude::PROGRAM.variables,
            )
            .given,
    );

    let environment = harness.environment(
        &session.environment,
        &session.scratch,
        session.effort,
        &session.gh,
    );
    harness.start(&session).await.unwrap();

    let scratch = session.scratch.to_str().unwrap();
    let exposed: Vec<(&str, &str)> = environment
        .iter()
        .map(|(name, value)| (name.to_str().unwrap(), value.to_str().unwrap()))
        .collect();
    assert_eq!(
        exposed,
        [
            ("PATH", path.as_str()),
            ("CARGO_HOME", "/usr/local/cargo"),
            ("TMPDIR", "/tmp"),
            ("TMPDIR", scratch),
            ("CLAUDE_CODE_SHELL", "/bin/bash"),
            ("DISABLE_UPDATES", "1"),
            ("CLAUDE_CODE_EFFORT_LEVEL", "high"),
            ("GH_TOKEN", "linewright-token"),
            ("GITHUB_TOKEN", "linewright-token"),
            ("CLAUDE_CODE_STARTUP_FAILURE_RESULTS", "1"),
            ("CLAUDE_CODE_RETRY_WATCHDOG", "1"),
            ("CLAUDE_CODE_RETRY_WATCHDOG_USAGE_LIMIT_RECHECK_MS", "60000"),
            ("CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS", "0"),
            ("CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG", "1"),
        ]
    );
    let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    let mut spawned: Vec<&str> = env
        .lines()
        .filter(|line| {
            !["PWD=", "OLDPWD=", "SHLVL=", "_="]
                .iter()
                .any(|own| line.starts_with(own))
        })
        .collect();
    spawned.sort_unstable();
    let mark = session_variable(&env, MARK_VARIABLE).unwrap_or_default();
    assert!(!mark.is_empty(), "{env}");
    let mut expected = vec![
        format!("{MARK_VARIABLE}={mark}"),
        format!("PATH={path}"),
        "CARGO_HOME=/usr/local/cargo".to_string(),
        format!("TMPDIR={scratch}"),
        "CLAUDE_CODE_SHELL=/bin/bash".to_string(),
        "DISABLE_UPDATES=1".to_string(),
        "CLAUDE_CODE_EFFORT_LEVEL=high".to_string(),
        "GH_TOKEN=linewright-token".to_string(),
        "GITHUB_TOKEN=linewright-token".to_string(),
        "CLAUDE_CODE_STARTUP_FAILURE_RESULTS=1".to_string(),
        "CLAUDE_CODE_RETRY_WATCHDOG=1".to_string(),
        "CLAUDE_CODE_RETRY_WATCHDOG_USAGE_LIMIT_RECHECK_MS=60000".to_string(),
        "CLAUDE_CODE_PRINT_BG_WAIT_CEILING_MS=0".to_string(),
        "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG=1".to_string(),
    ];
    expected.sort_unstable();
    assert_eq!(spawned, expected);
}

#[test_log::test(tokio::test)]
async fn every_turn_is_marked_with_a_value_of_its_own_never_the_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_done(dir.path());
    let mut spec = scorer_session(dir.path());
    spec.environment = Arc::new(
        SessionEnv::new(
            PassEnv::new(["LINEWRIGHT*".to_string()]).unwrap(),
            SetEnv::default(),
        )
        .split(
            [(MARK_VARIABLE.into(), "passed".into())],
            &[],
            &linewright_claude::PROGRAM.variables,
        )
        .given,
    );
    let logged_mark = || {
        let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
        session_variable(&env, MARK_VARIABLE).map(str::to_string)
    };

    let turn = harness.start(&spec).await.unwrap();
    let first = logged_mark();
    harness
        .resume(
            &spec,
            &SessionRef::Id(turn.session.clone()),
            "Answer again.",
        )
        .await
        .unwrap();
    let second = logged_mark();

    for mark in [&first, &second] {
        assert!(
            mark.as_deref()
                .is_some_and(|mark| !mark.is_empty() && mark != "passed"),
            "{mark:?}"
        );
    }
    assert_ne!(first, second);
}

#[test_log::test(tokio::test)]
async fn every_turn_of_a_session_has_its_scratch_directory_as_its_temporary_directory() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_done(dir.path());
    let spec = scorer_session(dir.path());

    let turn = harness.start(&spec).await.unwrap();
    harness
        .resume(
            &spec,
            &SessionRef::Id(turn.session.clone()),
            "Answer again.",
        )
        .await
        .unwrap();

    let scratch = dir.path().join("tmp");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("tmpdir.log")).unwrap(),
        format!("TMPDIR={0}\nTMPDIR={0}\n", scratch.display())
    );
}

#[test_log::test(tokio::test)]
async fn no_turn_of_a_session_is_given_a_plugin_of_linewrights() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_done(dir.path());
    let spec = scorer_session(dir.path());

    let turn = harness.start(&spec).await.unwrap();
    harness
        .resume(
            &spec,
            &SessionRef::Id(turn.session.clone()),
            "Answer again.",
        )
        .await
        .unwrap();

    assert_eq!(
        turn_args(dir.path())
            .iter()
            .map(|args| flag_value(args, "--plugin-dir"))
            .collect::<Vec<_>>(),
        [None, None]
    );
}

#[test_log::test(tokio::test)]
async fn every_turn_reads_only_the_repositorys_configuration_and_keeps_no_memory() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_done(dir.path());
    let spec = scorer_session(dir.path());

    let turn = harness.start(&spec).await.unwrap();
    harness
        .resume(
            &spec,
            &SessionRef::Id(turn.session.clone()),
            "Your answer did not parse.",
        )
        .await
        .unwrap();

    let configuration: Vec<(Option<String>, Value, Value)> = turn_args(dir.path())
        .iter()
        .map(|args| {
            let passed = settings(args);
            (
                flag_value(args, "--setting-sources").map(str::to_string),
                passed["autoMemoryEnabled"].clone(),
                passed["disableClaudeAiConnectors"].clone(),
            )
        })
        .collect();
    let isolated = (Some("project,local".to_string()), json!(false), json!(true));
    assert_eq!(configuration, vec![isolated.clone(), isolated]);
}

/// A session whose environment chooses a model and effort of its own.
fn session_choosing_in_its_environment(dir: &Path) -> SessionSpec {
    let mut session = scorer_session(dir);
    session.environment = Arc::new(
        SessionEnv::default()
            .split(
                [
                    ("ANTHROPIC_MODEL", "haiku"),
                    ("CLAUDE_CODE_EFFORT_LEVEL", "low"),
                ]
                .map(|(name, value)| (name.into(), value.into())),
                &[],
                &linewright_claude::PROGRAM.variables,
            )
            .given,
    );
    session
}

fn session_variable<'a>(env: &'a str, name: &str) -> Option<&'a str> {
    env.lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
}

#[test_log::test(tokio::test)]
async fn a_sessions_model_and_effort_win_over_its_environment_and_the_harnesss_settings() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = session_choosing_in_its_environment(dir.path());
    session.model = model("claude/opus");
    session.effort = Some(Effort::High);
    let harness = harness_done(dir.path());

    let turn = harness.start(&session).await.unwrap();
    harness
        .resume(
            &session,
            &SessionRef::Id(turn.session.clone()),
            "Answer again.",
        )
        .await
        .unwrap();

    for args in turn_args(dir.path()) {
        assert_eq!(flag_value(&args, "--model"), Some("opus"));
        assert_eq!(flag_value(&args, "--effort"), Some("high"));
        let passed = settings(&args);
        assert_eq!(
            (&passed["model"], &passed["effortLevel"]),
            (&json!("opus"), &json!("high"))
        );
    }
    let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    assert_eq!(
        session_variable(&env, "CLAUDE_CODE_EFFORT_LEVEL"),
        Some("high")
    );
}

#[test_log::test(tokio::test)]
async fn every_turn_appends_the_harness_prompt_and_sets_bash_timeouts_to_the_session_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let session = scorer_session(dir.path());
    let harness = harness_done(dir.path());

    let turn = harness.start(&session).await.unwrap();
    harness
        .resume(&session, &SessionRef::Id(turn.session), "Answer again.")
        .await
        .unwrap();

    let turns = turn_args(dir.path());
    assert_eq!(turns.len(), 2);
    for args in turns {
        assert_eq!(
            flag_value(&args, "--append-system-prompt"),
            Some(linewright_core::prompts::CLAUDE)
        );
        assert_eq!(
            settings(&args)["env"],
            json!({"BASH_DEFAULT_TIMEOUT_MS": "1800000", "BASH_MAX_TIMEOUT_MS": "1800000"})
        );
    }
}

#[test_log::test(tokio::test)]
async fn a_session_without_effort_is_given_none_even_where_its_environment_chooses_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = session_choosing_in_its_environment(dir.path());
    session.effort = None;

    harness_done(dir.path()).start(&session).await.unwrap();

    let args = &turn_args(dir.path())[0];
    assert!(!args.contains(&"--effort".to_string()), "{args:?}");
    assert_eq!(settings(args)["effortLevel"], Value::Null);
    let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    assert_eq!(session_variable(&env, "CLAUDE_CODE_EFFORT_LEVEL"), None);
}

/// The levels of Claude's models, and the models without effort, as
/// <https://code.claude.com/docs/en/model-config#choose-an-effort-level>
/// lists them, by the IDs that page gives.
#[rstest]
#[case::fable("claude-fable-5-2", Effort::Xhigh, Some(Effort::Xhigh))]
#[case::opus_5_5("claude-opus-5-5", Effort::Xhigh, Some(Effort::Xhigh))]
#[case::sonnet_5("claude-sonnet-5", Effort::Max, Some(Effort::Max))]
#[case::haiku_5_5("claude-haiku-5-5", Effort::Low, Some(Effort::Low))]
#[case::opus_4_6_has_no_xhigh("claude-opus-4-6", Effort::Xhigh, Some(Effort::High))]
#[case::sonnet_4_6_has_no_xhigh("claude-sonnet-4-6", Effort::Xhigh, Some(Effort::High))]
#[case::sonnet_4_6_has_max("claude-sonnet-4-6", Effort::Max, Some(Effort::Max))]
#[case::sonnet_4_5_has_none("claude-sonnet-4-5-20250929", Effort::High, None)]
#[case::opus_4_1_has_none("claude-opus-4-1", Effort::High, None)]
#[case::haiku_4_5_has_none("claude-haiku-4-5", Effort::Medium, None)]
#[case::an_alias_is_given_any_level("haiku", Effort::Xhigh, Some(Effort::Xhigh))]
#[case::a_claude_3_has_none("claude-3-7-sonnet-20250219", Effort::High, None)]
#[case::another_name_putting_the_version_first_is_given_any_level(
    "claude-4-7-opus",
    Effort::Xhigh,
    Some(Effort::Xhigh)
)]
#[case::a_1m_context_keeps_its_models_levels(
    "claude-sonnet-4-6[1m]",
    Effort::Xhigh,
    Some(Effort::High)
)]
#[case::a_providers_id_keeps_its_models_levels(
    "anthropic.claude-opus-4-6-v1",
    Effort::Xhigh,
    Some(Effort::High)
)]
#[test_log::test]
fn a_claude_models_effort_is_its_nearest_level_or_none(
    #[case] name: &str,
    #[case] resolved: Effort,
    #[case] given: Option<Effort>,
) {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_done(dir.path());

    assert_eq!(
        harness.effort(model(&format!("claude/{name}")).name(), resolved),
        given
    );
}

#[test_log::test]
fn a_claude_model_with_every_level_is_given_each_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_done(dir.path());

    for name in [
        "claude-opus-5-5",
        "opus",
        "sonnet",
        "claude-fable-5-2",
        "default",
    ] {
        for effort in Effort::ALL {
            assert_eq!(
                harness.effort(model(&format!("claude/{name}")).name(), effort),
                Some(effort),
                "{name}"
            );
        }
    }
}

#[test_log::test(tokio::test)]
async fn an_effort_of_max_is_set_but_not_in_the_settings_which_do_not_take_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = scorer_session(dir.path());
    session.effort = Some(Effort::Max);

    harness_done(dir.path()).start(&session).await.unwrap();

    let args = &turn_args(dir.path())[0];
    assert_eq!(flag_value(args, "--effort"), Some("max"));
    assert_eq!(settings(args)["effortLevel"], Value::Null);
    let env = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    assert_eq!(
        session_variable(&env, "CLAUDE_CODE_EFFORT_LEVEL"),
        Some("max")
    );
}

#[test_log::test(tokio::test)]
async fn every_turn_leaves_out_what_no_brief_uses() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_done(dir.path());

    harness.start(&scorer_session(dir.path())).await.unwrap();

    let passed = settings(&turn_args(dir.path())[0]);
    assert_eq!(
        [
            "disableBundledSkills",
            "disableWorkflows",
            "disableRemoteControl",
            "disableArtifact"
        ]
        .map(|key| passed[key].clone()),
        [json!(true), json!(true), json!(true), json!(true)]
    );
    let denied = passed["permissions"]["deny"].as_array().unwrap();
    assert_eq!(
        [
            "AskUserQuestion",
            "EnterPlanMode",
            "CronCreate",
            "SendMessage"
        ]
        .map(|tool| denied.contains(&json!(tool))),
        [true, true, true, true]
    );
    assert_eq!(
        [
            "Task",
            "Agent",
            "Skill",
            "Bash",
            "Read",
            "Edit",
            "Write",
            "WebFetch",
            "WebSearch"
        ]
        .map(|tool| denied.contains(&json!(tool))),
        [false; 9]
    );
}

#[test_log::test(tokio::test)]
async fn every_turn_leaves_out_the_skills_the_harness_ships() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_done(dir.path());

    harness.start(&scorer_session(dir.path())).await.unwrap();

    let overrides = &settings(&turn_args(dir.path())[0])["skillOverrides"];
    let kept_by_turning_off_bundled_skills =
        json!({ "design": "off", "doctor": "off", "plugin-authoring": "off" });
    assert_eq!(overrides, &kept_by_turning_off_bundled_skills);
    assert_eq!(
        [
            "linewright:triage",
            "linewright:software-design",
            "linewright:prototype",
            "linewright:to-tickets",
            "linewright:implement",
            "linewright:code-review",
            "linewright:pr",
            "linewright:tdd",
            "prior-art"
        ]
        .map(|skill| overrides.get(skill).is_some()),
        [false; 9]
    );
}

#[test_log::test(tokio::test)]
async fn agent_instructions_above_the_clone_do_not_reach_a_session() {
    let dir = tempfile::Builder::new()
        .prefix("work [a]{b}*?")
        .tempdir()
        .unwrap();
    let harness = harness_done(dir.path());

    harness.start(&scorer_session(dir.path())).await.unwrap();

    let excludes = instruction_excludes(&turn_args(dir.path())[0]);
    let parent = dir.path().canonicalize().unwrap();
    let clone = parent.join("repo");
    assert_eq!(
        [
            parent.join("CLAUDE.md"),
            parent.join("CLAUDE.local.md"),
            parent.join(".claude/CLAUDE.md"),
            parent.join(".claude/rules/style.md"),
            "/CLAUDE.md".into(),
            clone.join("CLAUDE.md"),
            clone.join("AGENTS.md"),
            clone.join("CLAUDE.local.md"),
            clone.join(".claude/rules/style.md"),
            clone.join("src/CLAUDE.md"),
        ]
        .map(|path| excludes.is_match(path)),
        [
            true, true, true, true, true, false, false, false, false, false
        ]
    );
}

#[test_log::test(tokio::test)]
async fn a_clone_under_a_claude_directory_keeps_its_own_agent_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join(".claude/work");
    std::fs::create_dir_all(&work).unwrap();
    let harness = harness_done(dir.path());

    harness.start(&scorer_session(&work)).await.unwrap();

    let excludes = instruction_excludes(&turn_args(dir.path())[0]);
    let parent = dir.path().canonicalize().unwrap();
    let clone = work.canonicalize().unwrap().join("repo");
    assert_eq!(
        [
            parent.join("CLAUDE.md"),
            parent.join(".claude/CLAUDE.md"),
            clone.join("CLAUDE.md"),
            clone.join("AGENTS.md"),
            clone.join(".claude/rules/style.md"),
        ]
        .map(|path| excludes.is_match(path)),
        [true, true, false, false, false]
    );
}

fn refused_for_the_usage_limit(rate_limit_info: &Value) -> Vec<Value> {
    let session = "9f4fb233-b170-4a09-8ce1-34e0a9c68e36";
    vec![
        json!({"type": "system", "subtype": "init", "session_id": session}),
        json!({"type": "rate_limit_event", "rate_limit_info": rate_limit_info, "session_id": session}),
        json!({
            "type": "assistant",
            "message": {
                "model": "<synthetic>",
                "role": "assistant",
                "content": [{"type": "text", "text": "You've hit your session limit \u{b7} resets 7:50am (UTC)"}],
            },
            "error": "rate_limit",
            "session_id": session,
        }),
        json!({
            "type": "result",
            "subtype": "success",
            "is_error": true,
            "terminal_reason": "api_error",
            "api_error_status": 429,
            "result": "You've hit your session limit \u{b7} resets 7:50am (UTC)",
            "session_id": session,
        }),
    ]
}

fn rejected() -> Value {
    json!({
        "status": "rejected",
        "resetsAt": 1_791_877_800,
        "rateLimitType": "five_hour",
        "overageStatus": "rejected",
        "overageDisabledReason": "out_of_credits",
        "isUsingOverage": false,
    })
}

#[test_log::test(tokio::test)]
async fn a_session_refused_for_the_usage_limit_ends_saying_when_it_resets() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_streaming(dir.path(), &refused_for_the_usage_limit(&rejected()));

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    let SessionError::UsageLimit { limit, session } = error else {
        panic!("expected the usage limit, got {error:?}");
    };
    assert_eq!(limit.resets_at.to_rfc3339(), "2026-10-13T07:50:00+00:00");
    let started = flag_value(&turn_args(dir.path())[0], "--session-id").map(str::to_string);
    assert_eq!(Some(session), started);
    assert_eq!(transcript_of(dir.path()).waits, []);
}

#[test_log::test(tokio::test)]
async fn a_resumed_turn_refused_for_the_usage_limit_names_the_resumed_session() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_streaming(dir.path(), &refused_for_the_usage_limit(&rejected()));

    let error = harness
        .resume(
            &scorer_session(dir.path()),
            &SessionRef::Id("c0ffee".into()),
            "Go on.",
        )
        .await
        .unwrap_err();

    let SessionError::UsageLimit { session, .. } = error else {
        panic!("expected the usage limit, got {error:?}");
    };
    assert_eq!(session, "c0ffee");
}

#[test_log::test(tokio::test)]
async fn a_refusal_that_does_not_say_when_the_limit_resets_is_an_infrastructure_failure() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_streaming(
        dir.path(),
        &refused_for_the_usage_limit(&json!({"status": "rejected"})),
    );

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    let SessionError::Infrastructure(reason) = error else {
        panic!("expected an infrastructure failure, got {error:?}");
    };
    assert_eq!(
        reason,
        "the harness's API failed (You've hit your session limit \u{b7} resets 7:50am (UTC))"
    );
}

/// Why `error` failed on its infrastructure, when it did.
fn infrastructure_failure(error: SessionError) -> String {
    let SessionError::Infrastructure(reason) = error else {
        panic!("expected an infrastructure failure, got {error:?}");
    };
    reason
}

/// The `result` Claude Code 2.1.323 streams with
/// `CLAUDE_CODE_STARTUP_FAILURE_RESULTS=1`, on a `~/.claude.json` that is
/// not valid JSON.
fn recorded_startup_failure() -> Value {
    serde_json::from_str(include_str!("fixtures/startup_failure/result.json")).unwrap()
}

#[test_log::test(tokio::test)]
async fn a_missing_program_runs_no_turn_saying_it_is_not_installed_and_once_installed_runs_the_next()
 {
    let dir = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let program = bin.path().join("claude");
    let harness = claude_code(&program);
    let session = scorer_session(dir.path());

    let missing = harness.start(&session).await.unwrap_err();

    let SessionError::NotInstalled(missing) = missing else {
        panic!("expected the harness not installed, got {missing:?}");
    };
    assert_eq!(
        missing.to_string(),
        format!(
            "the harness claude is not installed: {} is not on `PATH`",
            program.display()
        )
    );
    fake_claude_streaming(bin.path(), &[saying("Done."), done()]);
    let turn = harness.start(&session).await.unwrap();
    assert_eq!(turn.message, "Done.");
}

#[test_log::test(tokio::test)]
async fn the_wrapper_runs_the_program_found_and_not_one_of_the_name_on_the_given_path() {
    let (found, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fake_claude(found.path(), "Found.");
    fake_claude(other.path(), "Other.");
    let program = linewright_core::child::Located::on_search_path(
        "claude",
        &std::env::join_paths([found.path()]).unwrap(),
    )
    .unwrap();
    let mut command =
        linewright_core::child::contained(Path::new(env!("CARGO_BIN_EXE_lw")), &program);
    command
        .args(["-p", "--output-format", "stream-json"])
        .current_dir(found.path())
        .env_clear()
        .env("PATH", other.path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    let mut child = command.spawn().await.unwrap();
    child.wait().await.unwrap();

    assert!(found.path().join("args.log").exists());
    assert!(!other.path().join("args.log").exists());
}

/// A process outside the wrapper's tree can hold the program's streams only
/// by opening them anew, which `/proc/PID/fd`
/// (<https://man7.org/linux/man-pages/man5/proc_pid_fd.5.html>) offers on
/// Linux alone.
#[cfg(target_os = "linux")]
#[test_log::test(tokio::test)]
async fn the_wrapper_s_output_ends_with_every_byte_while_a_process_beyond_its_reach_holds_the_program_s()
 {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _};

    let dir = tempfile::tempdir().unwrap();
    let held = Turnstile::new(dir.path().join("held"));
    let lines: Vec<String> = (0..2000).map(|n| format!("line {n}")).collect();
    let turn = [
        Step::WriteProcessId(dir.path().join("program.pid")),
        Step::Say("ready".into()),
        Step::WaitFor(held.path().into()),
    ]
    .into_iter()
    .chain(lines.iter().cloned().map(Step::Say))
    .chain([Step::Stderr("last words\n".into()), Step::Exit(0)])
    .collect();
    let program = linewright_core::child::Located::on_search_path(
        fake_claude_turning(dir.path(), turn).to_str().unwrap(),
        std::ffi::OsStr::new(""),
    )
    .unwrap();
    let mut command =
        linewright_core::child::contained(Path::new(env!("CARGO_BIN_EXE_lw")), &program);
    command
        .args(["-p"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = command.spawn().await.unwrap();
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().unwrap());
    let mut stderr = child.stderr.take().unwrap();
    let mut ready = String::new();
    stdout.read_line(&mut ready).await.unwrap();
    let pid = std::fs::read_to_string(dir.path().join("program.pid")).unwrap();
    let open = |fd| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(format!("/proc/{}/fd/{fd}", pid.trim()))
            .unwrap()
    };
    let _holders = (open(1), open(2));

    held.turn();
    let (mut out, mut err) = (String::new(), String::new());
    let (read_out, read_err) = tokio::join!(
        stdout.read_to_string(&mut out),
        stderr.read_to_string(&mut err)
    );
    read_out.unwrap();
    read_err.unwrap();

    assert_eq!(ready, "ready\n");
    assert_eq!(
        out,
        lines
            .iter()
            .map(|line| format!("{line}\n"))
            .collect::<String>()
    );
    assert_eq!(err, "last words\n");
    assert!(child.wait().await.unwrap().success());
}

#[test_log::test(tokio::test)]
async fn the_wrapper_keeps_the_order_of_its_program_s_output_and_error_when_its_own_are_one_pipe() {
    let dir = tempfile::tempdir().unwrap();
    let turn = (0..200)
        .flat_map(|n| {
            [
                Step::Say(format!("out {n}")),
                Step::Stderr(format!("err {n}\n")),
            ]
        })
        .collect();
    let program = linewright_core::child::Located::on_search_path(
        fake_claude_turning(dir.path(), turn).to_str().unwrap(),
        std::ffi::OsStr::new(""),
    )
    .unwrap();
    let (mut reader, writer) = std::io::pipe().unwrap();
    let mut command =
        linewright_core::child::contained(Path::new(env!("CARGO_BIN_EXE_lw")), &program);
    command
        .args(["-p"])
        .stdin(std::process::Stdio::null())
        .stdout(writer.try_clone().unwrap())
        .stderr(writer);

    let mut child = command.spawn().await.unwrap();
    child.wait().await.unwrap();
    let mut written = String::new();
    std::io::Read::read_to_string(&mut reader, &mut written).unwrap();

    let expected: String = (0..200).map(|n| format!("out {n}\nerr {n}\n")).collect();
    assert_eq!(written, expected);
}

#[test_log::test(tokio::test)]
async fn a_harness_that_fails_to_start_is_an_infrastructure_failure_naming_why() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_running(
        dir.path(),
        vec![
            Step::Stderr("Fix the JSON in /home/linewright/.claude.json\n".into()),
            Step::Stream(vec![recorded_startup_failure()]),
            Step::Exit(1),
        ],
    );

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    let reason = infrastructure_failure(error);
    assert_eq!(
        reason,
        "the harness could not start (config_file_invalid): \
         Configuration error in /home/linewright/.claude.json: JSON Parse error: Expected '}'"
    );
}

#[test_log::test(tokio::test)]
async fn a_harness_that_exits_with_an_error_after_its_result_is_an_infrastructure_failure() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_running(
        dir.path(),
        vec![
            Step::Stream(vec![saying("Done."), done()]),
            Step::Stderr("Error: could not write ~/.claude.json (EDQUOT)\n".into()),
            Step::Exit(1),
        ],
    );

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    let reason = infrastructure_failure(error);
    assert_eq!(
        reason,
        "the harness exited (exit status: 1) after its result: \
         Error: could not write ~/.claude.json (EDQUOT)"
    );
}

/// The `api_retry` frames Claude Code 2.1.326 streams as it retries a
/// request the API refused as overloaded (529).
fn retried_overloaded() -> Vec<Value> {
    include_str!("fixtures/overloaded_retries/api_retry.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_turn_that_retries_an_overloaded_api_and_then_finishes_finishes_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let mut events = retried_overloaded();
    events.extend([saying("Done."), done()]);
    let harness = harness_streaming(dir.path(), &events);

    let turn = harness.start(&scorer_session(dir.path())).await.unwrap();

    assert_eq!(turn.message, "Done.");
}

/// An assistant message, `uuid`, saying `text`, as Claude Code 2.1.287
/// streamed one and keeps it in its transcript.
fn message(uuid: &str, text: &str) -> Value {
    let recorded = CLAUDE_CODES_TURN_2
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| {
            event["type"] == "assistant" && event["message"]["content"][0]["type"] == "text"
        });
    let mut message = recorded.unwrap();
    message["uuid"] = json!(uuid);
    message["message"]["id"] = json!(format!("msg_{uuid}"));
    message["message"]["content"][0]["text"] = json!(text);
    message
}

/// A session whose harness has its configuration in `config`, as
/// `session-env` sets it.
fn session_configured_in(dir: &Path, config: &Path) -> SessionSpec {
    let mut session = scorer_session(dir);
    let set = SetEnv::new(
        [(
            "CLAUDE_CONFIG_DIR".to_string(),
            config.to_str().unwrap().to_string(),
        )],
        &claude_code_programs(),
    )
    .unwrap();
    session.environment = Arc::new(
        SessionEnv::new(PassEnv::new([]).unwrap(), set)
            .split([], &[], &linewright_claude::PROGRAM.variables)
            .given,
    );
    session
}

/// A harness that keeps `kept` in the transcript under `config`, then
/// streams `streamed` and `Done.`, saying `errors` on standard error.
fn harness_keeping(
    dir: &Path,
    config: &Path,
    kept: &[Value],
    streamed: &[Value],
    errors: &str,
) -> ClaudeCode {
    let mut turn: Vec<Step> = kept
        .iter()
        .map(|entry| Step::Keep {
            projects: config.join("projects/-repo"),
            entry: entry.clone(),
        })
        .collect();
    turn.push(Step::Stderr(errors.into()));
    let mut events = streamed.to_vec();
    events.push(done());
    turn.push(Step::Stream(events));
    harness_running(dir, turn)
}

#[test_log::test(tokio::test)]
async fn a_turn_whose_transcript_holds_its_last_message_finishes_and_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let kept = [message("m-1", "Reading."), message("m-2", "Done.")];
    let harness = harness_keeping(dir.path(), &config, &kept, &kept, "");

    let turn = harness
        .start(&session_configured_in(dir.path(), &config))
        .await
        .unwrap();

    assert_eq!(turn.message, "Done.");
    let transcript = std::fs::read_to_string(dir.path().join("transcript.jsonl")).unwrap();
    assert_eq!(
        transcript,
        format!("{}\n{}\n", kept[0], kept[1]),
        "the transcript kept under the session's CLAUDE_CONFIG_DIR"
    );
}

#[test_log::test(tokio::test)]
async fn a_turn_whose_transcript_lacks_its_last_message_is_an_infrastructure_failure() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let harness = harness_keeping(
        dir.path(),
        &config,
        &[message("m-1", "Reading.")],
        &[message("m-1", "Reading."), message("m-2", "Done.")],
        "Error: could not save all of this session's transcript (ENOSPC)\n",
    );

    let error = harness
        .start(&session_configured_in(dir.path(), &config))
        .await
        .unwrap_err();

    let reason = infrastructure_failure(error);
    assert_eq!(
        reason,
        "the harness did not keep all of the session's transcript: \
         Error: could not save all of this session's transcript (ENOSPC)"
    );
}

#[test_log::test(tokio::test)]
async fn a_subagents_messages_are_not_looked_for_in_the_sessions_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let mut subagents = message("s-1", "Found it.");
    subagents["parent_tool_use_id"] = json!("toolu_1");
    let harness = harness_keeping(
        dir.path(),
        &config,
        &[message("m-1", "Done.")],
        &[message("m-1", "Done."), subagents],
        "",
    );

    let turn = harness
        .start(&session_configured_in(dir.path(), &config))
        .await
        .unwrap();

    assert_eq!(turn.message, "Done.");
}

#[test_log::test(tokio::test)]
async fn a_session_that_runs_past_its_deadline_times_out_with_what_it_said() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_running(
        dir.path(),
        vec![Step::Stream(vec![saying("Still reading.")]), Step::Hang],
    );
    let session = scorer_session(dir.path());

    let error = timed_out_once_said(harness, session, "Still reading.").await;

    let SessionError::TimedOut { log_tail } = error else {
        panic!("expected a timeout, got {error:?}");
    };
    assert_eq!(log_tail, "Still reading.");
}

#[test_log::test(tokio::test)]
async fn a_session_that_finishes_while_warned_of_the_usage_limit_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_streaming(
        dir.path(),
        &[
            json!({
                "type": "rate_limit_event",
                "rate_limit_info": {"status": "allowed_warning", "resetsAt": 1_791_877_800},
            }),
            saying("Done."),
            done(),
        ],
    );

    let turn = harness.start(&scorer_session(dir.path())).await.unwrap();

    assert_eq!(turn.message, "Done.");
}

#[test_log::test(tokio::test)]
async fn each_turns_output_is_kept_marked_as_the_prompt_or_a_follow_up_started_it() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_streaming(
        dir.path(),
        &[
            json!({"type": "system", "subtype": "init", "cwd": "/clone"}),
            json!({
                "type": "assistant",
                "timestamp": "2026-10-13T10:09:11.268Z",
                "message": {"content": [{"type": "text", "text": "Done."}]},
            }),
            done(),
        ],
    );
    let spec = scorer_session(dir.path());

    let turn = harness.start(&spec).await.unwrap();
    harness
        .resume(
            &spec,
            &SessionRef::Id(turn.session.clone()),
            "Answer again.",
        )
        .await
        .unwrap();

    let record = linewright_core::transcript::SessionRecord::read(dir.path()).unwrap();
    let session =
        linewright_core::transcript::parse(&record, linewright_core::transcript::Written::Whole);
    let turns: Vec<(&Prompt, Vec<&What>)> = session
        .turns
        .iter()
        .map(|kept| {
            let messages = kept
                .entries
                .iter()
                .map(|entry| &entry.what)
                .filter(|what| matches!(what, What::Message(_)))
                .collect();
            (&kept.prompt, messages)
        })
        .collect();
    let done = What::Message("Done.".into());
    assert_eq!(
        turns,
        [
            (
                &Prompt::Stage {
                    stage: None,
                    text: None
                },
                vec![&done]
            ),
            (&Prompt::FollowUp(None), vec![&done])
        ]
    );
}

#[test_log::test(tokio::test)]
async fn each_turn_starts_when_the_harnesss_clock_says() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FakeClock::new());
    let harness = ClaudeCode(HarnessSettings {
        clock: clock.clone(),
        ..harness_streaming(dir.path(), &[done()]).0
    });
    let spec = scorer_session(dir.path());

    let turn = harness.start(&spec).await.unwrap();
    clock.advance(chrono::TimeDelta::minutes(5));
    harness
        .resume(
            &spec,
            &SessionRef::Id(turn.session.clone()),
            "Answer again.",
        )
        .await
        .unwrap();

    let record = linewright_core::transcript::SessionRecord::read(dir.path()).unwrap();
    let started: Vec<_> =
        linewright_core::transcript::parse(&record, linewright_core::transcript::Written::Whole)
            .turns
            .iter()
            .map(|kept| kept.started_at)
            .collect();
    assert_eq!(
        started,
        [at("2026-10-01T12:00:01Z"), at("2026-10-01T12:05:03Z")]
    );
}

#[test_log::test(tokio::test)]
async fn each_turn_ends_when_the_harnesss_clock_says_the_agents_output_ended() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(FakeClock::new());
    let harness = ClaudeCode(HarnessSettings {
        clock: clock.clone(),
        ..harness_streaming(dir.path(), &[saying("Not done.")]).0
    });
    let spec = scorer_session(dir.path());

    let turn = harness.start(&spec).await;

    assert!(turn.is_err(), "a turn with no result fails");
    let record = linewright_core::transcript::SessionRecord::read(dir.path()).unwrap();
    let ends: Vec<_> =
        linewright_core::transcript::parse(&record, linewright_core::transcript::Written::Whole)
            .turns
            .iter()
            .map(|kept| kept.end)
            .collect();
    assert_eq!(ends, [Course::Ended(at("2026-10-01T12:00:02Z"))]);
}

const CREDENTIAL: &str = "ghp_s3cr3t";

/// A session that prints `CREDENTIAL` in all it says, as one that ran `env`
/// would, and ends with `last`.
fn harness_printing_a_secret(dir: &Path, last: &[Value]) -> ClaudeCode {
    let said = saying(&format!("GH_TOKEN={CREDENTIAL}"));
    let harness = harness_running(
        dir,
        vec![
            Step::Stderr(format!("GH_TOKEN={CREDENTIAL}\n")),
            Step::Stream([said].into_iter().chain(last.iter().cloned()).collect()),
        ],
    );
    ClaudeCode(HarnessSettings {
        redaction: redaction_of(&[("GH_TOKEN", CREDENTIAL)]),
        ..harness.0
    })
}

#[test_log::test(tokio::test)]
async fn a_secret_a_session_prints_is_kept_and_answered_redacted() {
    let dir = tempfile::tempdir().unwrap();
    let said = format!("It is {CREDENTIAL}.");
    let harness = harness_printing_a_secret(
        dir.path(),
        &[assistant_saying("msg_2", &said), finished_saying(&said)],
    );

    let turn = harness.start(&scorer_session(dir.path())).await.unwrap();

    assert_eq!(turn.message, "It is [redacted].");
    for file in [linewright_core::transcript::OUTPUT, "stderr.log"] {
        let kept = std::fs::read_to_string(dir.path().join(file)).unwrap();
        assert!(
            !kept.contains(CREDENTIAL) && kept.contains("GH_TOKEN=[redacted]"),
            "{file}: {kept}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn a_failed_sessions_reason_has_its_secrets_redacted() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_printing_a_secret(
        dir.path(),
        &[json!({
            "type": "result", "subtype": "error_max_turns", "is_error": true,
            "result": format!("stuck on {CREDENTIAL}"),
        })],
    );

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    let SessionError::Errored { kind, result, .. } = error else {
        panic!("expected an error, got {error:?}");
    };
    assert_eq!(
        (kind.as_str(), result.as_deref()),
        ("error_max_turns", Some("stuck on [redacted]"))
    );
}

#[test_log::test(tokio::test)]
async fn a_secret_that_holds_another_is_redacted_whole() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = harness_printing_a_secret(dir.path(), &[]);
    harness.0.redaction = redaction_of(&[("GH_TOKEN", CREDENTIAL), ("GH_PREFIX_TOKEN", "ghp_s3")]);

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    let SessionError::NoResult { log_tail, .. } = error else {
        panic!("expected no result, got {error:?}");
    };
    assert_eq!(log_tail, "GH_TOKEN=[redacted]\nGH_TOKEN=[redacted]");
}

/// The SIGINT a terminal sends `serve`'s process group on Ctrl-C, which
/// drains, does not also end the sessions in flight.
#[test_log::test(tokio::test)]
async fn a_session_runs_in_a_process_group_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let group = dir.path().join("pgid.log");
    let harness = harness_running(
        dir.path(),
        vec![
            Step::WriteProcessGroup(group.clone()),
            Step::Stream(vec![saying("Done."), done()]),
        ],
    );

    harness.start(&scorer_session(dir.path())).await.unwrap();

    assert_in_a_process_group_of_its_own(&std::fs::read_to_string(&group).unwrap());
}

/// A Claude Code that, like the shell commands Claude Code runs, starts a
/// process in a session of its own and in the background, writes its PID to
/// `dir/left.pid`, says `Started.` and then carries out `then`.
fn harness_leaving_a_process(dir: &Path, then: Vec<Step>) -> ClaudeCode {
    let turn = [
        Step::LeaveInOwnSession {
            pid: dir.join("left.pid"),
        },
        Step::Stream(vec![saying("Started.")]),
    ];
    harness_running(dir, turn.into_iter().chain(then).collect())
}

fn left_process(dir: &Path) -> rustix::process::Pid {
    let pid = std::fs::read_to_string(dir.join("left.pid")).unwrap();
    rustix::process::Pid::from_raw(pid.trim().parse().unwrap()).unwrap()
}

fn has_ended(pid: rustix::process::Pid) -> bool {
    rustix::process::test_kill_process(pid) == Err(rustix::io::Errno::SRCH)
}

#[test_log::test(tokio::test)]
async fn what_a_session_started_has_ended_once_it_ends_with_a_result() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_leaving_a_process(
        dir.path(),
        vec![Step::Stream(vec![saying("Done."), done()])],
    );

    harness.start(&scorer_session(dir.path())).await.unwrap();

    assert!(has_ended(left_process(dir.path())));
}

#[test_log::test(tokio::test)]
async fn what_a_session_started_has_ended_once_it_crashes() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_leaving_a_process(dir.path(), vec![Step::Exit(3)]);

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    assert!(matches!(error, SessionError::NoResult { .. }), "{error:?}");
    assert!(has_ended(left_process(dir.path())));
}

#[test_log::test(tokio::test)]
async fn what_a_session_started_has_ended_once_it_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_leaving_a_process(dir.path(), vec![Step::Hang]);
    let session = scorer_session(dir.path());

    let error = timed_out_once_said(harness, session, "Started.").await;

    assert!(matches!(error, SessionError::TimedOut { .. }), "{error:?}");
    assert!(has_ended(left_process(dir.path())));
}

/// As when its run is cancelled.
#[test_log::test(tokio::test)]
async fn what_a_session_started_ends_once_its_turn_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_leaving_a_process(dir.path(), vec![Step::Hang]);
    let session = scorer_session(dir.path());

    let turn = tokio::spawn(async move { harness.start(&session).await });
    until_said(dir.path(), "Started.").await;
    turn.abort();
    let left = left_process(dir.path());

    polled_until(|| has_ended(left)).await;
}

/// Claude Code's background commands share its standard output, and a turn
/// reads that output to its end.
#[test_log::test(tokio::test)]
async fn a_process_a_session_left_holding_its_output_does_not_hold_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_running(
        dir.path(),
        vec![
            Step::LeaveHoldingOutput,
            Step::Stream(vec![saying("Done."), done()]),
        ],
    );

    let turn = harness.start(&scorer_session(dir.path())).await.unwrap();

    assert_eq!(turn.message, "Done.");
}

/// A reset time a minute past where the harness's clock starts, as the
/// harness states it, to the second.
fn a_minute_after_the_start() -> Timestamp {
    at(STARTED) + chrono::TimeDelta::minutes(1)
}

/// A wait for the usage limit, the reset time `resets_at` if stated, that
/// Claude Code's retry watchdog ends as the limit lifts, once `lifts` lets
/// it through, retrying every tenth of a second.
fn waiting_for_the_usage_limit(resets_at: Option<Timestamp>, lifts: &Turnstile) -> Step {
    Step::WaitForUsageLimit {
        resets_at,
        lifts: lifts.path().into(),
        retry_every_millis: 100,
    }
}

/// A turnstile in `dir` that has let one wait through already, for a limit
/// that lifts as soon as the session waits for it.
fn lifted_at_once(dir: &Path) -> Turnstile {
    let lifted = Turnstile::new(dir.join("lifted"));
    lifted.turn();
    lifted
}

/// Starts `harness`'s turn of the session in `dir`, its waits being those of
/// the hold returned.
fn started_held(
    harness: ClaudeCode,
    dir: &Path,
) -> (
    tokio::sync::watch::Receiver<UsageLimitsHeld>,
    tokio::task::JoinHandle<Result<Turn, SessionError>>,
) {
    let waits = UsageLimitWaits::default();
    let held = waits.held();
    let mut session = scorer_session(dir);
    session.waits = waits.session(
        Arc::new(FakeClock::new()),
        Duration::from_hours(1),
        HarnessKind::Claude,
    );
    let turn = tokio::spawn(async move { harness.start(&session).await });
    (held, turn)
}

/// The hold of Claude Code's usage limit, as `held` gives it now.
fn claude_held(held: &tokio::sync::watch::Receiver<UsageLimitsHeld>) -> Option<UsageLimitHeld> {
    held.borrow().get(&HarnessKind::Claude).copied()
}

/// The one wait of `session`, which has ended.
fn the_ended_wait(session: &transcript::Session) -> &Wait {
    let [wait] = &session.waits[..] else {
        panic!("expected one wait, got {:?}", session.waits);
    };
    assert!(matches!(wait.end, End::At(_)), "{wait:?}");
    wait
}

/// A thought of the agent's, as a whole message.
fn thinking(text: &str) -> Value {
    json!({
        "type": "assistant",
        "message": {"content": [{"type": "thinking", "thinking": text, "signature": "s"}]},
    })
}

/// The session in the record `dir`, as its transcript gives it.
fn transcript_of(dir: &Path) -> transcript::Session {
    let record = transcript::SessionRecord::read(dir).unwrap();
    transcript::parse(&record, transcript::Written::Whole)
}

#[test_log::test(tokio::test)]
async fn a_session_that_reaches_the_usage_limit_waits_in_its_turn_and_carries_on() {
    let dir = tempfile::tempdir().unwrap();
    let resets_at = a_minute_after_the_start();
    let lifted = lifted_at_once(dir.path());
    let harness = harness_running(
        dir.path(),
        vec![
            Step::Log {
                dir: dir.path().into(),
            },
            Step::Stream(vec![json!({"type": "system", "subtype": "init"})]),
            waiting_for_the_usage_limit(Some(resets_at), &lifted),
            Step::Stream(vec![saying("Carried on."), saying("Done."), done()]),
        ],
    );

    let turn = harness.start(&scorer_session(dir.path())).await.unwrap();

    assert_eq!(turn.message, "Done.");
    assert_eq!(turn_args(dir.path()).len(), 1);
    let session = transcript_of(dir.path());
    assert_eq!(session.turns.len(), 1);
    assert_eq!(the_ended_wait(&session).until, Some(resets_at));
}

#[test_log::test(tokio::test)]
async fn a_session_waiting_in_its_turn_holds_runs_while_it_waits_only() {
    let dir = tempfile::tempdir().unwrap();
    let refuse = Turnstile::new(dir.path().join("refuse"));
    let lift = Turnstile::new(dir.path().join("lift"));
    let finish = Turnstile::new(dir.path().join("finish"));
    let resets_at = a_minute_after_the_start();
    let harness = harness_running(
        dir.path(),
        vec![
            Step::Stream(vec![saying("Reading.")]),
            Step::WaitFor(refuse.path().into()),
            waiting_for_the_usage_limit(Some(resets_at), &lift),
            Step::Stream(vec![saying("Carried on.")]),
            Step::WaitFor(finish.path().into()),
            Step::Stream(vec![saying("Done."), done()]),
        ],
    );
    let (mut held, turn) = started_held(harness, dir.path());

    until_said(dir.path(), "Reading.").await;
    let before = claude_held(&held);
    refuse.turn();
    held.wait_for(|limits| !limits.is_empty()).await.unwrap();
    let during = claude_held(&held);
    lift.turn();
    until_said(dir.path(), "Carried on.").await;
    let after = claude_held(&held);
    finish.turn();

    assert_eq!(turn.await.unwrap().unwrap().message, "Done.");
    assert_eq!(before, None);
    assert_eq!(
        during,
        Some(UsageLimitHeld {
            resets_at: Some(resets_at)
        })
    );
    assert_eq!(after, None);
}

#[test_log::test(tokio::test)]
async fn a_wait_in_its_turn_does_not_count_toward_the_session_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let lift = Turnstile::new(dir.path().join("lift"));
    let harness = harness_running(
        dir.path(),
        vec![
            waiting_for_the_usage_limit(Some(a_minute_after_the_start()), &lift),
            Step::Stream(vec![saying("Done."), done()]),
        ],
    );
    let clock = Arc::new(FakeClock::new());
    let registry = UsageLimitWaits::default();
    let mut held = registry.held();
    let mut session = scorer_session(dir.path());
    session.waits = registry.session(clock.clone(), Duration::from_secs(2), HarnessKind::Claude);
    let deadline = session.waits.deadline().clone();
    let turn = tokio::spawn(async move { harness.start(&session).await });

    held.wait_for(|limits| !limits.is_empty()).await.unwrap();
    clock.advance(chrono::TimeDelta::seconds(3));
    lift.turn();

    assert_eq!(turn.await.unwrap().unwrap().message, "Done.");
    assert_eq!(deadline.counted(), Duration::ZERO);
}

#[test_log::test(tokio::test)]
async fn a_wait_in_its_turn_comes_before_the_thought_that_waited() {
    let dir = tempfile::tempdir().unwrap();
    let lifted = lifted_at_once(dir.path());
    let harness = harness_running(
        dir.path(),
        vec![
            Step::Stream(vec![saying("Reading.")]),
            waiting_for_the_usage_limit(Some(a_minute_after_the_start()), &lifted),
            Step::Stream(vec![thinking("Now the tests."), done()]),
        ],
    );

    harness.start(&scorer_session(dir.path())).await.unwrap();

    let session = transcript_of(dir.path());
    let thought = session.turns[0]
        .entries
        .iter()
        .position(|entry| matches!(entry.what, What::Thought(_)))
        .unwrap();
    let places: Vec<&WaitPlace> = session.waits.iter().map(|wait| &wait.place).collect();
    assert_eq!(
        places,
        [&WaitPlace::Before(EntryAt {
            turn: 0,
            path: vec![thought]
        })]
    );
}

#[test_log::test(tokio::test)]
async fn a_wait_in_its_turn_with_no_reset_time_lasts_as_long_as_the_harness_waits() {
    let dir = tempfile::tempdir().unwrap();
    let lift = Turnstile::new(dir.path().join("lift"));
    let harness = harness_running(
        dir.path(),
        vec![
            waiting_for_the_usage_limit(None, &lift),
            Step::Stream(vec![saying("Done."), done()]),
        ],
    );
    let (mut held, turn) = started_held(harness, dir.path());

    held.wait_for(|limits| !limits.is_empty()).await.unwrap();
    let during = claude_held(&held);
    lift.turn();

    assert_eq!(turn.await.unwrap().unwrap().message, "Done.");
    assert_eq!(during, Some(UsageLimitHeld { resets_at: None }));
    assert_eq!(claude_held(&held), None);
    assert_eq!(the_ended_wait(&transcript_of(dir.path())).until, None);
}

/// The limit lifted, so a later failure is not the usage limit.
#[test_log::test(tokio::test)]
async fn a_turn_that_carried_on_from_the_usage_limit_and_then_failed_is_not_refused() {
    let dir = tempfile::tempdir().unwrap();
    let lifted = lifted_at_once(dir.path());
    let harness = harness_running(
        dir.path(),
        vec![
            waiting_for_the_usage_limit(Some(a_minute_after_the_start()), &lifted),
            Step::Stream(vec![
                saying("Carried on."),
                json!({
                    "type": "result",
                    "subtype": "success",
                    "is_error": true,
                    "terminal_reason": "api_error",
                    "api_error_status": 529,
                    "result": "API Error: 529 Overloaded",
                }),
            ]),
        ],
    );

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    assert!(
        matches!(error, SessionError::Infrastructure(_)),
        "{error:?}"
    );
}

/// A `rate_limit_event` saying the usage limit refused the request and
/// resets at `resets_at`.
fn rejected_until(resets_at: Timestamp) -> Value {
    json!({
        "type": "rate_limit_event",
        "rate_limit_info": {"status": "rejected", "resetsAt": resets_at.timestamp()},
    })
}

/// The retry watchdog's retry of a request the usage limit refused.
fn retried() -> Value {
    json!({"type": "system", "subtype": "api_retry", "retry_delay_ms": 30_000, "error": "rate_limit"})
}

#[test_log::test(tokio::test)]
async fn a_wait_in_its_turn_takes_the_reset_time_the_harness_stated_last() {
    let dir = tempfile::tempdir().unwrap();
    let later = at("2026-10-13T12:50:00Z");
    let harness = harness_streaming(
        dir.path(),
        &[
            rejected_until(at("2026-10-13T07:50:00Z")),
            retried(),
            rejected_until(later),
            retried(),
            done(),
        ],
    );

    harness.start(&scorer_session(dir.path())).await.unwrap();

    let waits = transcript_of(dir.path()).waits;
    let untils: Vec<Option<Timestamp>> = waits.iter().map(|wait| wait.until).collect();
    assert_eq!(untils, [Some(later)]);
}

#[test_log::test(tokio::test)]
async fn a_turn_the_harness_ends_after_waiting_in_it_is_refused_for_the_usage_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut events = vec![rejected_until(at("2026-10-13T07:50:00Z")), retried()];
    events.extend(refused_for_the_usage_limit(&rejected()));
    let harness = harness_streaming(dir.path(), &events);

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    let SessionError::UsageLimit { limit, .. } = error else {
        panic!("expected the usage limit, got {error:?}");
    };
    assert_eq!(limit.resets_at, at("2026-10-13T07:50:00Z"));
    assert_eq!(transcript_of(dir.path()).waits.len(), 1);
}

/// The harness went on past the refusal, so a later failure is not the usage
/// limit.
#[test_log::test(tokio::test)]
async fn a_turn_that_went_on_past_a_refusal_and_then_failed_is_not_refused() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_streaming(
        dir.path(),
        &[
            rejected_until(at("2026-10-13T07:50:00Z")),
            saying("Went on."),
            json!({
                "type": "result",
                "subtype": "success",
                "is_error": true,
                "terminal_reason": "api_error",
                "api_error_status": 529,
                "result": "API Error: 529 Overloaded",
            }),
        ],
    );

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    assert!(
        matches!(error, SessionError::Infrastructure(_)),
        "{error:?}"
    );
}

/// A recorded transcript's first turn, as Claude Code 2.1.287 streamed it.
const CLAUDE_CODES_TURN_1: &str =
    include_str!("../../../linewright-claude/tests/fixtures/turn-1.jsonl");

/// Its second turn.
const CLAUDE_CODES_TURN_2: &str =
    include_str!("../../../linewright-claude/tests/fixtures/turn-2.jsonl");

/// The turns the fake `claude` in `dir` logged, in order.
fn logged_turns(dir: &Path) -> Vec<LoggedTurn> {
    std::fs::read_to_string(dir.join("turns.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The first event of [`CLAUDE_CODES_TURN_1`], as Claude Code
/// 2.1.287 streamed it, that `wanted` picks, without its `uuid`, so that
/// there is no transcript to check it against.
fn recorded_event(wanted: impl Fn(&Value) -> bool) -> Value {
    let mut event = CLAUDE_CODES_TURN_1
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| wanted(event))
        .unwrap();
    event.as_object_mut().unwrap().remove("uuid");
    event
}

/// A recorded top-level assistant event of the message `id` saying `text`.
fn assistant_saying(id: &str, text: &str) -> Value {
    let mut event = recorded_event(|event| {
        event["type"] == "assistant"
            && event["parent_tool_use_id"].is_null()
            && event["message"]["content"][0]["type"] == "text"
    });
    event["message"]["id"] = json!(id);
    event["message"]["content"][0]["text"] = json!(text);
    event
}

/// A `result` event of a turn that finished, saying `result`.
fn finished_saying(result: &str) -> Value {
    let mut event = recorded_result();
    event["result"] = json!(result);
    event
}

#[test_log::test(tokio::test)]
async fn a_session_starts_under_its_id_given_no_schema_and_returns_its_last_message() {
    let dir = tempfile::tempdir().unwrap();
    let said = r#"{"summary": "Fixed."}"#;
    let harness = harness_streaming(
        dir.path(),
        &[assistant_saying("msg_1", said), finished_saying(said)],
    );

    let turn = harness.start(&scorer_session(dir.path())).await.unwrap();

    assert_eq!(turn.session, SESSION);
    assert_eq!(turn.message, said);
    let args = &turn_args(dir.path())[0];
    assert_eq!(flag_value(args, "--session-id"), Some(SESSION));
    assert!(!args.iter().any(|arg| arg == "--json-schema"), "{args:?}");
}

#[test_log::test(tokio::test)]
async fn a_turn_that_waited_for_background_work_gives_the_last_message_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut empty = finished_saying("");
    empty["num_turns"] = json!(0);
    let mut thinking = recorded_event(|event| {
        event["type"] == "assistant" && event["message"]["content"][0]["type"] == "thinking"
    });
    thinking["message"]["id"] = json!("msg_2");
    let mut subagents = recorded_event(|event| {
        event["type"] == "assistant" && !event["parent_tool_use_id"].is_null()
    });
    subagents["message"]["content"] = json!([{"type": "text", "text": "Checks pass."}]);
    let harness = harness_streaming(
        dir.path(),
        &[
            assistant_saying("msg_1", "I wait for the checks."),
            finished_saying("I wait for the checks."),
            recorded_event(|event| event["subtype"] == "task_notification"),
            subagents,
            thinking,
            assistant_saying("msg_2", "{\"summary\": "),
            assistant_saying("msg_2", "\"Checked.\"}"),
            empty,
        ],
    );

    let turn = harness.start(&scorer_session(dir.path())).await.unwrap();

    assert_eq!(turn.message, r#"{"summary": "Checked."}"#);
}

/// A Claude Code in `dir` whose turns in the stage `STAGE_VARIABLE` names
/// answer as `stages` gives, keeping their transcripts under `config`.
fn harness_by_stage(dir: &Path, config: &Path, stages: &[(&str, Value)]) -> ClaudeCode {
    let projects = config.join("projects/repo");
    let scenario = Scenario {
        stages: stages
            .iter()
            .map(|(stage, result)| {
                let turn = vec![
                    Step::Log { dir: dir.into() },
                    Step::Keep {
                        projects: projects.clone(),
                        entry: json!({"type": "said"}),
                    },
                    Step::Answer {
                        result: result.clone(),
                    },
                ];
                ((*stage).to_string(), turn)
            })
            .collect(),
        ..Scenario::default()
    };
    claude_code(&fake_claude_running(dir, &scenario))
}

/// The session of the stage `stage`, working in `dir/work`, its
/// transcripts kept under `config`.
fn stage_session(dir: &Path, config: &Path, stage: &str) -> SessionSpec {
    let mut session = scorer_session(dir);
    session.purpose = Purpose::Stage(stage.into());
    let set = SetEnv::new(
        [
            ("CLAUDE_CONFIG_DIR", config.to_str().unwrap()),
            (scenario::STAGE_VARIABLE, stage),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string())),
        &claude_code_programs(),
    )
    .unwrap();
    session.environment = Arc::new(
        SessionEnv::new(PassEnv::new([]).unwrap(), set)
            .split([], &[], &linewright_claude::PROGRAM.variables)
            .given,
    );
    session
}

#[test_log::test(tokio::test)]
async fn a_resumed_turn_from_another_directory_returns_its_last_message() {
    let dir = tempfile::tempdir().unwrap();
    let (first, later) = (dir.path().join("first"), dir.path().join("later"));
    for at in [&first, &later] {
        std::fs::create_dir(at).unwrap();
    }
    let config = dir.path().join("config");
    let harness = harness_by_stage(
        dir.path(),
        &config,
        &[
            ("design", json!({"summary": "Designed."})),
            ("implement", json!({"outcome": "done", "summary": "Built."})),
        ],
    );
    let design = stage_session(&first, &config, "design");
    let mut implement = stage_session(&later, &config, "implement");
    implement.session = "9b2c4d6e-1f3a-4b5c-8d7e-6f5a4b3c2d1e".into();

    let designed = harness.start(&design).await.unwrap();
    let implemented = harness
        .resume(
            &implement,
            &SessionRef::Id(designed.session.clone()),
            "Build it.",
        )
        .await
        .unwrap();

    assert_eq!(implemented.session, SESSION);
    assert_eq!(
        serde_json::from_str::<Value>(&implemented.message).unwrap(),
        json!({"outcome": "done", "summary": "Built."})
    );
    let args = &turn_args(dir.path())[1];
    assert_eq!(flag_value(args, "--resume"), Some(SESSION));
    assert_eq!(flag_value(args, "--session-id"), None);
    let turns = logged_turns(dir.path());
    assert_eq!(
        turns[1].dir,
        std::fs::canonicalize(later.join("repo")).unwrap()
    );
    assert_eq!(turns[1].prompt, "Build it.");
    assert_eq!(
        std::fs::read_to_string(later.join("transcript.jsonl")).unwrap(),
        "{\"type\":\"said\"}\n{\"type\":\"said\"}\n",
        "the session's transcript, both turns, kept with the later turn"
    );
}

#[test_log::test(tokio::test)]
async fn a_turn_goes_on_from_a_copied_record_in_a_session_of_the_specs_own_id() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let copied = dir.path().join("copied.jsonl");
    std::fs::write(&copied, "{\"type\":\"user\"}\n").unwrap();
    let harness = harness_by_stage(
        dir.path(),
        &config,
        &[("review", json!({"summary": "Reviewed."}))],
    );
    let spec = stage_session(dir.path(), &config, "review");

    let turn = harness
        .resume(&spec, &SessionRef::Record(copied.clone()), "Review it.")
        .await
        .unwrap();

    assert_eq!(turn.session, SESSION);
    assert_eq!(
        serde_json::from_str::<Value>(&turn.message).unwrap(),
        json!({"summary": "Reviewed."})
    );
    let args = &turn_args(dir.path())[0];
    assert_eq!(flag_value(args, "--resume"), copied.to_str());
    assert!(args.iter().any(|arg| arg == "--fork-session"), "{args:?}");
    assert_eq!(flag_value(args, "--session-id"), Some(SESSION));
    assert_eq!(
        std::fs::read_to_string(&copied).unwrap(),
        "{\"type\":\"user\"}\n",
        "the copy left as it was"
    );
}

/// The `result` Claude Code 2.1.332 streamed as it refused to fork a
/// transcript that held no conversation.
fn recorded_refused_fork() -> Value {
    serde_json::from_str(include_str!("fixtures/fork_refused/result.json")).unwrap()
}

/// What Claude Code 2.1.332 wrote to standard error with
/// [`recorded_refused_fork`].
const REFUSED_FORK_STDERR: &str =
    "No conversation found with session ID: 0e136eb8-4571-49bd-a297-24faa5f7684e\n";

/// Claude Code as the fake `claude` in `dir`, refusing each turn as
/// Claude Code 2.1.332 refused to fork a copy that held no conversation.
fn harness_refusing_to_fork(dir: &Path) -> ClaudeCode {
    harness_running(
        dir,
        vec![
            Step::Stream(vec![recorded_refused_fork()]),
            Step::Stderr(REFUSED_FORK_STDERR.into()),
            Step::Exit(1),
        ],
    )
}

#[test_log::test(tokio::test)]
async fn a_copy_that_claude_code_finds_no_conversation_in_cannot_be_continued_and_spends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let copied = dir.path().join("copied.jsonl");
    std::fs::write(&copied, "").unwrap();
    let harness = harness_refusing_to_fork(dir.path());
    let mut spec = scorer_session(dir.path());
    let reports = reports_of(&mut spec);

    let error = harness
        .resume(&spec, &SessionRef::Record(copied), "Review it.")
        .await
        .unwrap_err();

    let SessionError::CannotContinue(reason) = error else {
        panic!("expected that it cannot continue, got {error:?}");
    };
    assert_eq!(
        reason,
        "No conversation found with session ID: 0e136eb8-4571-49bd-a297-24faa5f7684e"
    );
    assert_eq!(
        reports.lock().unwrap().last(),
        Some(&Reported::TurnEnded(TurnSpend::OfTurn(Figures::default())))
    );
}

#[test_log::test(tokio::test)]
async fn a_session_that_claude_code_finds_no_conversation_of_by_its_id_ended_with_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_refusing_to_fork(dir.path());

    let error = harness
        .resume(
            &scorer_session(dir.path()),
            &SessionRef::Id(SESSION.into()),
            "Again.",
        )
        .await
        .unwrap_err();

    assert!(
        matches!(&error, SessionError::Errored { kind, .. } if kind == "error_during_execution"),
        "{error:?}"
    );
}

#[test_log::test(tokio::test)]
async fn a_fork_reports_the_spend_of_its_own_turn_alone() {
    let dir = tempfile::tempdir().unwrap();
    let copied = dir.path().join("copied.jsonl");
    std::fs::write(&copied, "{\"type\":\"user\"}\n").unwrap();
    let mut result = recorded_result();
    let opus = &mut result["modelUsage"]["claude-opus-5-5"];
    opus["inputTokens"] = 1_258.into();
    opus["costUSD"] = 7.5.into();
    let harness = harness_streaming(dir.path(), &[recorded_init(), result]);
    let mut spec = scorer_session(dir.path());
    let reports = reports_of(&mut spec);

    harness
        .resume(&spec, &SessionRef::Record(copied), "Review it.")
        .await
        .unwrap();

    assert_eq!(
        reports.lock().unwrap().last(),
        Some(&Reported::TurnEnded(TurnSpend::OfTurn(recorded_figures())))
    );
}

#[test_log::test(tokio::test)]
async fn a_fork_whose_result_gives_no_usage_of_its_own_reports_no_figures() {
    let dir = tempfile::tempdir().unwrap();
    let copied = dir.path().join("copied.jsonl");
    std::fs::write(&copied, "{\"type\":\"user\"}\n").unwrap();
    let harness = harness_streaming(
        dir.path(),
        &[recorded_init(), recorded_result_without_own_usage()],
    );
    let mut spec = scorer_session(dir.path());
    let reports = reports_of(&mut spec);

    harness
        .resume(&spec, &SessionRef::Record(copied), "Review it.")
        .await
        .unwrap();

    assert_eq!(
        reports.lock().unwrap().last(),
        Some(&Reported::TurnEnded(TurnSpend::None))
    );
}

#[test_log::test(tokio::test)]
async fn a_cancelled_turn_keeps_the_sessions_transcript_in_its_record() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config");
    let marks = Marks::new();
    let mut kept = Bell::new(marks.path("kept"));
    let harness = harness_running(
        dir.path(),
        vec![
            Step::Keep {
                projects: config.join("projects/repo"),
                entry: json!({"type": "said"}),
            },
            Step::Ring(kept.path().to_path_buf()),
            Step::Hold,
        ],
    );
    let spec = stage_session(dir.path(), &config, "implement");
    let record = spec.record.join("transcript.jsonl");

    let turn = tokio::spawn(async move { harness.start(&spec).await });
    kept.rung().await;
    turn.abort();
    assert!(turn.await.unwrap_err().is_cancelled());

    assert_eq!(
        std::fs::read_to_string(record).unwrap(),
        "{\"type\":\"said\"}\n"
    );
}

#[test_log::test(tokio::test)]
async fn a_resumed_or_forked_turn_goes_on_whichever_account_started_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let copied = dir.path().join("copied.jsonl");
    std::fs::write(&copied, "{\"type\":\"user\"}\n").unwrap();
    let harness = harness_done(dir.path());
    let spec = scorer_session(dir.path());

    harness
        .resume(&spec, &SessionRef::Id(SESSION.into()), "Again.")
        .await
        .unwrap();
    let resumed = std::fs::read_to_string(dir.path().join("env.log")).unwrap();
    harness
        .resume(&spec, &SessionRef::Record(copied), "Again.")
        .await
        .unwrap();
    let forked = std::fs::read_to_string(dir.path().join("env.log")).unwrap();

    for env in [resumed, forked] {
        assert_eq!(
            session_variable(&env, "CLAUDE_CODE_DISABLE_ACCOUNT_DIALOG"),
            Some("1"),
            "{env}"
        );
    }
}

/// Claude Code's stream-json line that keeps a quiet stream open, as Claude
/// Code 2.1.352 streams it.
fn keep_alive() -> Value {
    json!({"type": "keep_alive"})
}

#[test_log::test(tokio::test)]
async fn a_turns_keep_alive_lines_are_not_kept_or_logged() {
    let dir = tempfile::tempdir().unwrap();
    let harness = harness_streaming(
        dir.path(),
        &[keep_alive(), saying("Done."), keep_alive(), done()],
    );

    let turn = harness.start(&scorer_session(dir.path())).await.unwrap();

    assert_eq!(turn.message, "Done.");
    let output = std::fs::read_to_string(dir.path().join(transcript::OUTPUT)).unwrap();
    assert!(!output.contains("keep_alive"), "{output}");
    let session = transcript_of(dir.path());
    let [kept] = &session.turns[..] else {
        panic!("expected one turn, got {:?}", session.turns);
    };
    let shown: Vec<&What> = kept.entries.iter().map(|entry| &entry.what).collect();
    assert_eq!(
        shown,
        [&What::Message("Done.".into()), &What::Event(done())]
    );
}

#[test_log::test(tokio::test)]
async fn a_failed_turns_log_tail_has_what_the_agent_said_then_the_harnesss_notices() {
    let dir = tempfile::tempdir().unwrap();
    let notice = "Warning: stdout has not been read for 30s; output may be delayed";
    let harness = harness_running(
        dir.path(),
        vec![
            Step::Stream(vec![
                saying("Reading the spec."),
                saying("Writing the test."),
            ]),
            Step::Stderr(format!("{notice}\n")),
        ],
    );

    let error = harness
        .start(&scorer_session(dir.path()))
        .await
        .unwrap_err();

    let SessionError::NoResult { log_tail, .. } = error else {
        panic!("expected no result, got {error:?}");
    };
    assert_eq!(
        log_tail,
        format!("Reading the spec.\nWriting the test.\n{notice}")
    );
}

/// Claude Code's program, as every harness's.
fn claude_code_programs() -> linewright_core::harness::Programs {
    linewright_core::harness::Programs::new(|_| linewright_claude::PROGRAM)
}
