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
        },
    )
    .unwrap()
}

fn named<'a>(checks: &'a CommitChecks, name: &str) -> Vec<&'a Check> {
    checks.iter().filter(|check| check.name == name).collect()
}

fn job(id: u64) -> Reporter {
    Reporter::Actions {
        job: JobId(NonZeroU64::new(id).unwrap()),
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
            reporter: job(150_408_673_171),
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
fn a_check_run_of_actions_has_its_job_and_another_apps_has_none() {
    let checks = read(vscode_runs(), vec![]);

    assert_eq!(
        named(&checks, "PR Gate")[0].reporter.job(),
        Some(JobId(NonZeroU64::new(150_411_876_864).unwrap()))
    );
    assert_eq!(
        named(&checks, "CodeQL"),
        [&Check {
            name: text("CodeQL"),
            reporter: Reporter::App {
                app: Some(AppId(57789))
            },
            state: CheckState::Passed,
            description: Some(text("No new alerts in code changed by this pull request")),
            url: Some(url("https://github.com/microsoft/vscode/runs/150397545583")),
        }]
    );
    assert_eq!(named(&checks, "CodeQL")[0].reporter.job(), None);
    assert_eq!(
        named(&checks, "license/cla")[0].reporter,
        Reporter::App {
            app: Some(AppId(95686))
        }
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
fn same_named_checks_of_different_reporters_appear_apart_sorted_by_reporter() {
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
        .map(|check| check.reporter)
        .collect();
    assert_eq!(
        reporters,
        [
            job(150_411_876_864),
            Reporter::App {
                app: Some(AppId(57789))
            },
            Reporter::App {
                app: Some(AppId(95686))
            },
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
        statuses: vec![],
    };

    assert!(CommitChecks::read(commit(), &answers).is_err());
}

#[test_log::test]
fn a_check_run_of_no_app_has_none_and_is_listed_before_those_of_apps() {
    let mut runs = vec![run_named(&vscode_runs(), "CodeQL")];
    let mut appless = runs[0].clone();
    appless["id"] = json!(1);
    appless["app"] = Value::Null;
    runs.push(appless);

    let reporters: Vec<Reporter> = read(runs, vec![])
        .iter()
        .map(|check| check.reporter)
        .collect();

    assert_eq!(
        reporters,
        [
            Reporter::App { app: None },
            Reporter::App {
                app: Some(AppId(57789))
            },
        ]
    );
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
            statuses: vec![],
        },
        CheckAnswers {
            check_runs: vec![],
            statuses: vec![status],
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
