//! What an earlier session's result asked to file, as the releases before
//! outputs filed it.

use linewright_core::upgrades::filed::{Asked, EarlierResult};
use serde_json::json;

/// What the result `result` kept in a session of `sessions/SUBJECT/`
/// asked to file.
fn read(subject: &str, result: Option<&serde_json::Value>) -> Option<Vec<Asked>> {
    let work_dir = tempfile::tempdir().unwrap();
    let dir = work_dir
        .path()
        .join("sessions")
        .join(subject)
        .join("20261001T120000Z-design");
    std::fs::create_dir_all(&dir).unwrap();
    if let Some(result) = result {
        std::fs::write(dir.join("result.json"), result.to_string()).unwrap();
    }
    EarlierResult::read(&dir).map(|read| read.asked)
}

fn issue(title: &str) -> Asked {
    Asked::Issue {
        title: title.to_owned(),
    }
}

fn gap(title: &str) -> Asked {
    Asked::SpecGap {
        title: title.to_owned(),
    }
}

#[test_log::test]
fn an_issues_design_filed_its_tickets_then_its_spec_gaps() {
    let result = json!({
        "outcome": "designed",
        "design": "Do it.",
        "tickets": [
            {"id": "b", "title": "Show gadgets", "body": "B", "blocked_by": ["a"]},
            {"id": "a", "title": "Add gadgets", "body": "A"},
        ],
        "comment": "Two parts.",
        "spec_gaps": [{"title": "Gadget colour", "body": "Which?"}],
    });

    assert_eq!(
        read("issue-7", Some(&result)),
        Some(vec![
            issue("Show gadgets"),
            issue("Add gadgets"),
            gap("Gadget colour")
        ])
    );
}

#[test_log::test]
fn a_spec_changes_design_filed_its_tracking_issue_and_tickets() {
    let result = json!({
        "outcome": "designed",
        "design": "Do it.",
        "tickets": [{"id": "a", "title": "Add gadgets", "body": "A"}],
        "comment": "One part.",
    });

    assert_eq!(
        read("pr-40", Some(&result)),
        Some(vec![Asked::Tracking, issue("Add gadgets")])
    );
}

#[test_log::test]
fn a_spec_changes_design_with_no_tickets_filed_no_tracking_issue() {
    let result = json!({"outcome": "designed", "design": "Do it."});

    assert_eq!(read("pr-40", Some(&result)), Some(vec![]));
}

/// The first releases' result for a spec change's tickets, which had no
/// outcome.
#[test_log::test]
fn a_spec_changes_tickets_of_the_first_releases_filed_their_tracking_issue() {
    let result = json!({
        "tickets": [{"title": "Add gadgets", "body": "A", "blocked_by": []}],
        "comment": "One part.",
    });

    assert_eq!(
        read("pr-40", Some(&result)),
        Some(vec![Asked::Tracking, issue("Add gadgets")])
    );
}

#[test_log::test]
fn a_blocked_or_done_result_filed_its_spec_gaps() {
    let gaps = json!([{"title": "Gadget colour", "body": "Which?"}]);
    let blocked = json!({"outcome": "blocked", "question": "Which?", "spec_gaps": gaps});
    let done = json!({"outcome": "done", "pr_title": "Gadgets", "pr_body": "B", "spec_gaps": gaps});

    assert_eq!(
        read("issue-7", Some(&blocked)),
        Some(vec![gap("Gadget colour")])
    );
    assert_eq!(
        read("issue-7", Some(&done)),
        Some(vec![gap("Gadget colour")])
    );
}

#[test_log::test]
fn an_automations_result_filed_its_issues() {
    let result = json!({
        "summary": "Found one.",
        "issues": [{"title": "Flaky test", "body": "It flakes.", "label": "ready-for-agent"}],
    });

    assert_eq!(
        read("automation-hourly", Some(&result)),
        Some(vec![issue("Flaky test")])
    );
}

#[rstest::rstest]
#[case::triaged(json!({"outcome": "triaged", "comment": "OK", "category": "bug"}))]
#[case::nothing_to_build(json!({"outcome": "nothing-to-build", "reason": "Done."}))]
#[case::gave_up(json!({"outcome": "gave-up", "reason": "Hard."}))]
#[test_log::test]
fn another_result_filed_nothing(#[case] result: serde_json::Value) {
    assert_eq!(read("issue-7", Some(&result)), Some(vec![]));
}

#[test_log::test]
fn a_session_with_no_result_or_one_of_no_earlier_shape_holds_none() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("result.json"), "Here is my result.").unwrap();

    assert_eq!(read("issue-7", None), None);
    assert_eq!(read("issue-7", Some(&json!({"title": "Gadgets"}))), None);
    assert_eq!(EarlierResult::read(dir.path()), None);
}
