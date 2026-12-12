use std::num::NonZeroU64;

use serde_json::{Value, json};
use url::Url;

use super::*;

/// The check runs on microsoft/vscode's
/// a76475c15686026b00ea1bbc485b363f3ce10aa7, as GitHub listed them, with
/// six checks run again in a later suite: by GitHub Actions, GitHub
/// Advanced Security and Microsoft's policy service.
fn vscode_runs() -> Vec<Value> {
    let page: Value =
        serde_json::from_str(include_str!("fixtures/check-runs-vscode.json")).unwrap();
    page["check_runs"].as_array().unwrap().clone()
}

/// The workflow runs whose head is microsoft/vscode's
/// a76475c15686026b00ea1bbc485b363f3ce10aa7, as GitHub listed them:
/// `CodeQL`, `Component Fixtures` and `Code OSS`, each run on
/// `pull_request`, then triggered again on the same head.
fn vscode_workflow_runs() -> Vec<Value> {
    let page: Value =
        serde_json::from_str(include_str!("fixtures/workflow-runs-vscode.json")).unwrap();
    page["workflow_runs"].as_array().unwrap().clone()
}

/// The statuses in kubernetes/kubernetes's combined status of
/// fee04db066bba6fa9408c137f95fdf9a45032f58, as GitHub gave it.
fn kubernetes_statuses() -> Vec<Value> {
    let page: Value =
        serde_json::from_str(include_str!("fixtures/status-kubernetes.json")).unwrap();
    page["statuses"].as_array().unwrap().clone()
}

fn text(text: &str) -> NonBlank {
    NonBlank::new(text).unwrap()
}

fn commit() -> CommitId {
    CommitId::from("a76475c15686026b00ea1bbc485b363f3ce10aa7")
}

fn read(check_runs: Vec<Value>, statuses: Vec<Value>) -> CommitChecks {
    CommitChecks::read(
        commit(),
        &CheckAnswers {
            check_runs,
            statuses,
            workflow_runs: vscode_workflow_runs(),
        },
    )
    .unwrap()
}

fn named<'a>(checks: &'a CommitChecks, name: &str) -> Vec<&'a Check> {
    checks.iter().filter(|check| check.name == name).collect()
}

/// The ID of vscode's workflow `CodeQL`.
const CODEQL: u64 = 1_472_838;
/// The ID of vscode's workflow `Code OSS`.
const CODE_OSS: u64 = 4_196_599;

/// Job `id` of a run of `workflow` on `event`.
fn job_of(id: u64, workflow: u64, event: &str) -> Reporter {
    Reporter::Job {
        job: JobId(NonZeroU64::new(id).unwrap()),
        workflow: WorkflowId(NonZeroU64::new(workflow).unwrap()),
        event: text(event),
    }
}

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

/// The recorded run of `name`, the first listed.
fn run_named(runs: &[Value], name: &str) -> Value {
    runs.iter().find(|run| run["name"] == name).unwrap().clone()
}

#[test_log::test]
fn each_check_run_again_in_a_later_suite_appears_once_with_its_latest_run() {
    let checks = read(vscode_runs(), vec![]);

    assert_eq!(checks.commit(), &commit());
    assert_eq!(checks.iter().count(), 54, "60 runs of 54 checks");
    assert_eq!(
        named(&checks, "Analyze (rust)"),
        [&Check {
            name: text("Analyze (rust)"),
            reporter: job_of(150_408_673_171, CODEQL, "pull_request"),
            state: CheckState::Passed,
            description: None,
            url: Some(url(
                "https://github.com/microsoft/vscode/actions/runs/48905917435/job/150408673171"
            )),
        }]
    );
    let mut reversed = vscode_runs();
    reversed.reverse();
    assert_eq!(
        read(reversed, vec![]),
        checks,
        "the latest run is the one of the highest ID, wherever it is listed"
    );
}

#[test_log::test]
fn a_check_run_of_a_workflow_run_has_its_job_and_another_apps_has_none() {
    let checks = read(vscode_runs(), vec![]);

    assert_eq!(
        named(&checks, "PR Gate")[0].reporter,
        job_of(150_411_876_864, CODE_OSS, "pull_request")
    );
    assert_eq!(
        named(&checks, "PR Gate")[0].job(),
        Some(job_id(150_411_876_864))
    );
    assert_eq!(
        named(&checks, "CodeQL"),
        [&Check {
            name: text("CodeQL"),
            reporter: Reporter::App(AppId(57789)),
            state: CheckState::Passed,
            description: Some(text("No new alerts in code changed by this pull request")),
            url: Some(url("https://github.com/microsoft/vscode/runs/150397545583")),
        }]
    );
    assert_eq!(named(&checks, "CodeQL")[0].job(), None);
    assert_eq!(
        named(&checks, "license/cla")[0].reporter,
        Reporter::App(AppId(95686))
    );
}

#[test_log::test]
fn commit_statuses_read_with_their_description_and_link() {
    let checks = read(vec![], kubernetes_statuses());

    assert_eq!(checks.iter().count(), 13);
    assert_eq!(
        named(&checks, "EasyCLA"),
        [&Check {
            name: text("EasyCLA"),
            reporter: Reporter::Status,
            state: CheckState::Passed,
            description: Some(text(
                "EasyCLA check passed. You are authorized to contribute."
            )),
            url: Some(url("https://easycla.lfx.linuxfoundation.org/#/?version=2")),
        }]
    );
}

#[test_log::test]
fn same_named_checks_of_different_sources_appear_apart_sorted_by_source() {
    let mut runs = vscode_runs();
    for run in &mut runs {
        if run["name"] == "license/cla" || run["name"] == "PR Gate" {
            run["name"] = json!("CodeQL");
        }
    }
    let mut statuses = kubernetes_statuses();
    statuses[1]["context"] = json!("CodeQL");

    let checks = read(runs, statuses);

    let reporters: Vec<Reporter> = named(&checks, "CodeQL")
        .iter()
        .map(|check| check.reporter.clone())
        .collect();
    assert_eq!(
        reporters,
        [
            job_of(150_411_876_864, CODE_OSS, "pull_request"),
            Reporter::App(AppId(57789)),
            Reporter::App(AppId(95686)),
            Reporter::Status,
        ]
    );
}

#[test_log::test]
fn the_checks_are_sorted_by_name() {
    let checks = read(vscode_runs(), kubernetes_statuses());

    let names: Vec<&str> = checks.iter().map(|check| check.name.as_str()).collect();
    assert_eq!(
        names[..5],
        [
            "Analyze (javascript-typescript)",
            "Analyze (rust)",
            "Cancel Run",
            "CodeQL",
            "Compile & Hygiene",
        ]
    );
    assert_eq!(names.last(), Some(&"tide"));
    assert!(names.is_sorted(), "{names:?}");
}

#[test_log::test]
fn a_check_runs_conclusion_decides_its_state_whatever_its_status() {
    let recorded = run_named(&vscode_runs(), "PR Gate");
    let state = |status: &str, conclusion: Value| {
        let mut run = recorded.clone();
        run["status"] = json!(status);
        run["conclusion"] = conclusion;
        read(vec![run], vec![]).iter().next().unwrap().state
    };

    for passed in ["success", "neutral", "skipped"] {
        assert_eq!(
            state("completed", json!(passed)),
            CheckState::Passed,
            "{passed}"
        );
    }
    for failed in [
        "failure",
        "cancelled",
        "timed_out",
        "action_required",
        "startup_failure",
        "stale",
    ] {
        assert_eq!(
            state("completed", json!(failed)),
            CheckState::Failed,
            "{failed}"
        );
    }
    assert_eq!(
        state("completed", Value::Null),
        CheckState::Failed,
        "completed without a conclusion"
    );
    for running in ["queued", "in_progress", "waiting", "requested", "pending"] {
        assert_eq!(
            state(running, Value::Null),
            CheckState::Running,
            "{running}"
        );
    }
    assert_eq!(state("in_progress", json!("success")), CheckState::Passed);
    assert_eq!(state("in_progress", json!("failure")), CheckState::Failed);
}

#[test_log::test]
fn a_commit_status_is_running_while_pending() {
    let recorded = kubernetes_statuses()[0].clone();
    let state = |state: &str| {
        let mut status = recorded.clone();
        status["state"] = json!(state);
        read(vec![], vec![status]).iter().next().unwrap().state
    };

    assert_eq!(state("success"), CheckState::Passed);
    assert_eq!(state("failure"), CheckState::Failed);
    assert_eq!(state("error"), CheckState::Failed);
    assert_eq!(state("pending"), CheckState::Running);
}

#[test_log::test]
fn a_blank_description_or_link_is_none() {
    let mut run = run_named(&vscode_runs(), "CodeQL");
    run["output"]["title"] = json!(" \n");
    run["details_url"] = json!("");
    let mut status = kubernetes_statuses()[0].clone();
    status["description"] = json!("   ");
    status["target_url"] = Value::Null;

    let checks = read(vec![run], vec![status]);

    let check = &named(&checks, "CodeQL")[0];
    assert_eq!(check.description, None);
    assert_eq!(
        check.url,
        Some(url("https://github.com/microsoft/vscode/runs/150397545583")),
        "a blank details link falls back to the run's page"
    );
    let pending = &named(&checks, "pull-kubernetes-e2e-gce")[0];
    assert_eq!((&pending.description, &pending.url), (&None, &None));
}

#[test_log::test]
fn an_answer_that_is_no_check_run_is_an_error() {
    let answers = CheckAnswers {
        check_runs: vec![json!({"name": "ci"})],
        ..CheckAnswers::default()
    };

    assert!(CommitChecks::read(commit(), &answers).is_err());
}

#[test_log::test]
fn a_check_run_of_no_app_is_apart_from_those_of_apps_and_listed_after_them() {
    let mut runs = vec![run_named(&vscode_runs(), "CodeQL")];
    let mut appless = runs[0].clone();
    appless["id"] = json!(1);
    appless["app"] = Value::Null;
    runs.push(appless);

    let reporters: Vec<Reporter> = read(runs, vec![])
        .iter()
        .map(|check| check.reporter.clone())
        .collect();

    assert_eq!(reporters, [Reporter::App(AppId(57789)), Reporter::NoApp]);
}

#[test_log::test]
fn a_check_with_a_blank_name_is_an_error() {
    let mut run = run_named(&vscode_runs(), "CodeQL");
    run["name"] = json!(" ");
    let mut status = kubernetes_statuses()[0].clone();
    status["context"] = json!("");

    for answers in [
        CheckAnswers {
            check_runs: vec![run],
            ..CheckAnswers::default()
        },
        CheckAnswers {
            statuses: vec![status],
            ..CheckAnswers::default()
        },
    ] {
        assert!(CommitChecks::read(commit(), &answers).is_err());
    }
}

#[test_log::test]
fn a_commit_without_answers_has_no_checks() {
    assert!(read(vec![], vec![]).is_empty());
}

#[test_log::test]
fn a_check_kept_before_its_reporter_was_read_still_reads() {
    let check: Check = serde_json::from_value(json!({"name": "ci", "state": "pending"})).unwrap();

    assert_eq!(
        check,
        Check {
            name: text("ci"),
            reporter: Reporter::Status,
            state: CheckState::Running,
            description: None,
            url: None,
        }
    );
}

#[test_log::test]
fn a_check_kept_before_checks_had_sources_reads_with_its_app_and_no_job() {
    let kept = |reporter: Value| {
        serde_json::from_value::<Check>(
            json!({"name": "ci", "state": "passed", "reporter": reporter}),
        )
        .unwrap()
        .reporter
    };

    assert_eq!(
        kept(json!({"actions": {"job": 7}})),
        Reporter::App(ACTIONS_APP.0)
    );
    assert_eq!(
        kept(json!({"app": {"app": 57789}})),
        Reporter::App(AppId(57789))
    );
    assert_eq!(kept(json!({"app": {"app": null}})), Reporter::NoApp);
    assert_eq!(kept(json!("status")), Reporter::Status);
}

#[test_log::test]
fn a_check_reads_as_it_is_kept() {
    for reporter in [
        job_of(150_411_876_864, CODE_OSS, "pull_request"),
        Reporter::App(AppId(57789)),
        Reporter::NoApp,
        Reporter::Status,
    ] {
        let check = Check {
            name: text("ci"),
            reporter,
            state: CheckState::Failed,
            description: Some(text("1 failed")),
            url: Some(url("https://example.com/ci")),
        };

        let kept = serde_json::to_value(&check).unwrap();

        assert_eq!(serde_json::from_value::<Check>(kept).unwrap(), check);
    }
}

/// A check run `name` of ID `id` that concluded `conclusion`, of check
/// suite `suite`: a copy of vscode's run of `PR Gate` with those changed.
fn copied_run(id: u64, name: &str, conclusion: &str, suite: u64) -> Value {
    let mut run = run_named(&vscode_runs(), "PR Gate");
    run["id"] = json!(id);
    run["name"] = json!(name);
    run["conclusion"] = json!(conclusion);
    run["check_suite"]["id"] = json!(suite);
    run
}

/// A workflow run of `workflow` on `event`, with check suite `suite`: a
/// copy of vscode's `Code OSS` run with those changed.
fn copied_workflow_run(suite: u64, workflow: u64, event: &str) -> Value {
    let mut run = vscode_workflow_runs()
        .into_iter()
        .find(|run| run["name"] == "Code OSS")
        .unwrap();
    run["id"] = json!(suite);
    run["check_suite_id"] = json!(suite);
    run["workflow_id"] = json!(workflow);
    run["event"] = json!(event);
    run
}

/// Each check's name, job and state.
fn jobs_and_states(checks: &CommitChecks) -> Vec<(&str, Option<JobId>, CheckState)> {
    checks
        .iter()
        .map(|check| (check.name.as_str(), check.job(), check.state))
        .collect()
}

fn job_id(id: u64) -> JobId {
    JobId(NonZeroU64::new(id).unwrap())
}

#[test_log::test]
fn same_named_jobs_of_two_workflows_are_two_checks() {
    let answers = CheckAnswers {
        check_runs: vec![
            copied_run(11, "test", "failure", 1),
            copied_run(22, "test", "success", 2),
        ],
        workflow_runs: vec![
            copied_workflow_run(1, CODEQL, "pull_request"),
            copied_workflow_run(2, CODE_OSS, "pull_request"),
        ],
        ..CheckAnswers::default()
    };

    let checks = CommitChecks::read(commit(), &answers).unwrap();

    assert_eq!(
        jobs_and_states(&checks),
        [
            ("test", Some(job_id(11)), CheckState::Failed),
            ("test", Some(job_id(22)), CheckState::Passed),
        ]
    );
}

#[test_log::test]
fn one_job_on_push_and_on_pull_request_is_two_checks() {
    let answers = CheckAnswers {
        check_runs: vec![
            copied_run(11, "test", "success", 1),
            copied_run(22, "test", "failure", 2),
        ],
        workflow_runs: vec![
            copied_workflow_run(1, CODE_OSS, "push"),
            copied_workflow_run(2, CODE_OSS, "pull_request"),
        ],
        ..CheckAnswers::default()
    };

    let checks = CommitChecks::read(commit(), &answers).unwrap();

    let sources: Vec<Source> = checks.iter().map(Check::source).collect();
    assert_eq!(
        sources,
        [
            Source::Workflow {
                workflow: WorkflowId(NonZeroU64::new(CODE_OSS).unwrap()),
                event: text("pull_request"),
            },
            Source::Workflow {
                workflow: WorkflowId(NonZeroU64::new(CODE_OSS).unwrap()),
                event: text("push"),
            },
        ]
    );
    assert_eq!(
        jobs_and_states(&checks),
        [
            ("test", Some(job_id(22)), CheckState::Failed),
            ("test", Some(job_id(11)), CheckState::Passed),
        ]
    );
}

/// vscode's workflow `CodeQL` ran on `pull_request` twice on the head, in
/// suites 132201656458 and then 132212281476.
#[test_log::test]
fn a_workflow_triggered_again_on_the_head_is_a_newer_run_of_its_checks() {
    let checks = read(vscode_runs(), vec![]);

    assert_eq!(
        jobs_and_states(&checks)
            .into_iter()
            .filter(|(name, ..)| *name == "Analyze (rust)")
            .collect::<Vec<_>>(),
        [(
            "Analyze (rust)",
            Some(job_id(150_408_673_171)),
            CheckState::Passed
        )],
        "the run of the later suite, not 150395164886 of the earlier one"
    );
}

#[test_log::test]
fn a_check_run_of_actions_with_no_listed_workflow_run_has_its_app_and_no_job() {
    let mut workflow_runs = vscode_workflow_runs();
    workflow_runs.retain(|run| run["name"] != "Code OSS");

    let checks = CommitChecks::read(
        commit(),
        &CheckAnswers {
            check_runs: vscode_runs(),
            workflow_runs,
            ..CheckAnswers::default()
        },
    )
    .unwrap();

    assert_eq!(
        named(&checks, "PR Gate")[0].reporter,
        Reporter::App(AppId(15368))
    );
    assert_eq!(named(&checks, "PR Gate")[0].job(), None);
}

#[test_log::test]
fn answers_kept_without_workflow_runs_read_each_check_run_with_its_app() {
    let checks = CommitChecks::read(
        commit(),
        &CheckAnswers {
            check_runs: vscode_runs(),
            ..CheckAnswers::default()
        },
    )
    .unwrap();

    assert_eq!(checks.iter().count(), 54);
    assert!(checks.iter().all(|check| check.job().is_none()));
    assert_eq!(
        named(&checks, "Analyze (rust)")[0].reporter,
        Reporter::App(AppId(15368))
    );
    assert_eq!(
        named(&checks, "Analyze (rust)")[0].url,
        Some(url(
            "https://github.com/microsoft/vscode/actions/runs/48905917435/job/150408673171"
        )),
        "the latest run"
    );
}

#[test_log::test]
fn a_workflow_run_that_is_no_workflow_run_is_an_error() {
    let mut without_workflow = vscode_workflow_runs();
    without_workflow[0]
        .as_object_mut()
        .unwrap()
        .remove("workflow_id")
        .unwrap();
    let mut blank_event = vscode_workflow_runs();
    blank_event[0]["event"] = json!(" ");

    for workflow_runs in [without_workflow, blank_event] {
        let answers = CheckAnswers {
            check_runs: vscode_runs(),
            workflow_runs,
            ..CheckAnswers::default()
        };

        assert!(CommitChecks::read(commit(), &answers).is_err());
    }
}

/// A commit status `id` of `context` in `state`: a copy of kubernetes's
/// first status with those changed.
fn copied_status(id: u64, context: &str, state: &str) -> Value {
    let mut status = kubernetes_statuses()[0].clone();
    status["id"] = json!(id);
    status["context"] = json!(context);
    status["state"] = json!(state);
    status
}

/// The check suite of the `push` run of `Code OSS` in [`checks_of`].
const PUSH_SUITE: u64 = 1;
/// The check suite of the `pull_request` run of `Code OSS` in
/// [`checks_of`].
const PULL_REQUEST_SUITE: u64 = 2;

/// The checks of `check_runs` and `statuses`, with a `push` and a
/// `pull_request` run of `Code OSS`.
fn checks_of(check_runs: Vec<Value>, statuses: Vec<Value>) -> CommitChecks {
    let answers = CheckAnswers {
        check_runs,
        statuses,
        workflow_runs: vec![
            copied_workflow_run(PUSH_SUITE, CODE_OSS, "push"),
            copied_workflow_run(PULL_REQUEST_SUITE, CODE_OSS, "pull_request"),
        ],
    };
    CommitChecks::read(commit(), &answers).unwrap()
}

/// A check run `id` of `name` still in progress in `suite`.
fn copied_running_run(id: u64, name: &str, suite: u64) -> Value {
    let mut run = copied_run(id, name, "success", suite);
    run["status"] = json!("in_progress");
    run["conclusion"] = Value::Null;
    run
}

#[test_log::test]
fn a_name_with_no_check_has_not_passed() {
    let checks = checks_of(vec![copied_run(11, "test", "success", PUSH_SUITE)], vec![]);

    assert!(!checks.passed("docs"));
}

#[test_log::test]
fn a_name_has_passed_where_its_only_check_passed() {
    let checks = checks_of(vec![copied_run(11, "test", "success", PUSH_SUITE)], vec![]);

    assert!(checks.passed("test"));
}

#[test_log::test]
fn a_name_has_not_passed_where_its_only_check_failed_or_is_running() {
    let checks = checks_of(
        vec![
            copied_run(11, "test", "failure", PUSH_SUITE),
            copied_running_run(22, "build", PUSH_SUITE),
        ],
        vec![],
    );

    assert!(!checks.passed("test"), "its only check failed");
    assert!(!checks.passed("build"), "its only check is running");
}

#[test_log::test]
fn a_name_has_passed_only_where_its_push_and_pull_request_runs_both_passed() {
    let failed = checks_of(
        vec![
            copied_run(11, "test", "failure", PUSH_SUITE),
            copied_run(22, "test", "success", PULL_REQUEST_SUITE),
        ],
        vec![],
    );
    let pending = checks_of(
        vec![
            copied_running_run(11, "test", PUSH_SUITE),
            copied_run(22, "test", "success", PULL_REQUEST_SUITE),
        ],
        vec![],
    );
    let passed = checks_of(
        vec![
            copied_run(11, "test", "success", PUSH_SUITE),
            copied_run(22, "test", "success", PULL_REQUEST_SUITE),
        ],
        vec![],
    );

    assert!(!failed.passed("test"), "the push run failed");
    assert!(!pending.passed("test"), "the push run is running");
    assert!(passed.passed("test"));
}

#[test_log::test]
fn a_name_has_passed_only_where_its_check_run_and_commit_status_both_passed() {
    let run = || copied_run(11, "test", "success", PULL_REQUEST_SUITE);

    assert!(!checks_of(vec![run()], vec![copied_status(1, "test", "failure")]).passed("test"));
    assert!(!checks_of(vec![run()], vec![copied_status(1, "test", "pending")]).passed("test"));
    assert!(checks_of(vec![run()], vec![copied_status(1, "test", "success")]).passed("test"));
}

#[test_log::test]
fn a_failed_run_superseded_by_a_passing_run_of_its_source_does_not_count() {
    let checks = checks_of(
        vec![
            copied_run(11, "test", "failure", PULL_REQUEST_SUITE),
            copied_run(22, "test", "success", PULL_REQUEST_SUITE),
        ],
        vec![],
    );

    assert!(checks.passed("test"));
}
