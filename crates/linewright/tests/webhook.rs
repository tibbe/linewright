use std::num::NonZeroU32;

use chrono::TimeDelta;
use linewright_core::domain::{Login, Number, Timestamp};
use linewright_core::store::changes::{BranchPush, Changes, Cursor, PushId, StatusRead, SuiteRead};
use linewright_core::store::events::{self, Observed, Observing, OptionalEvent, Read, Sight, Used};
use linewright_core::store::json::StatusState;
use linewright_core::testing::at;
use linewright_core::workflow_run::{
    AttemptConclusion, AttemptId, CompletedAttempt, Conclusion, WorkflowRunId,
};
use linewright_shell::testing::{Log, *};
use linewright_shell::webhook::{
    Ci, Delivered, Delivery, Headers, Listener, Pending, Received, Receiver as _, Secret,
};

async fn listen() -> Listener {
    Listener::bind(
        &webhooks("127.0.0.1:0"),
        std::sync::Arc::new(linewright_github::webhook::GitHubWebhooks),
        Pending::default(),
        std::sync::Arc::new(linewright_core::clock::SystemClock),
    )
    .await
    .unwrap()
}

#[test_log::test(tokio::test)]
async fn the_listener_logs_the_address_it_listens_on() {
    let (log, _guard) = Log::capture();

    let listener = listen().await;

    let address = listener.local_address().to_string();
    let info = log.lines("INFO");
    assert!(
        info.iter().any(|line| line.contains(&address)),
        "{address}: {info:?}"
    );
}

#[test_log::test(tokio::test)]
async fn a_delivery_signed_as_github_documents_is_accepted() {
    // The example in GitHub's documentation
    // (<https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries#testing-the-webhook-payload-validation>).
    let listener = listen().await;
    let signature = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";

    let response = Request {
        event: Some("ping"),
        signature: Some(signature.into()),
        ..Request::signed_json("Hello, World!")
    }
    .send(&listener)
    .await;

    assert!(response.status.is_success(), "{}", response.status);
}

#[test_log::test(tokio::test)]
async fn a_delivery_with_a_missing_or_wrong_signature_is_refused_and_logged() {
    let body = r#"{"issue":{"number":7}}"#;
    let other = signature(r#"{"issue":{"number":8}}"#);
    let deliveries = [
        (None, "no signature"),
        (Some(other.as_str()), "does not match"),
        (Some("sha256=zz"), "does not match"),
    ];

    for (signature, reason) in deliveries {
        let (log, _guard) = Log::capture();
        let listener = listen().await;

        let response = Request {
            event: Some("issues"),
            signature: signature.map(str::to_string),
            ..Request::signed_json(body)
        }
        .send(&listener)
        .await;

        assert!(
            response.status.is_client_error(),
            "{signature:?}: {}",
            response.status
        );
        assert_eq!(response.body, "", "{signature:?}");
        let refused = log.lines("WARN");
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains(reason), "{}", refused[0]);
        let info = log.lines("INFO");
        assert!(
            info.iter().all(|line| !line.contains("issue #7")),
            "{info:?}"
        );
    }
}

// The payloads under `fixtures/webhooks` are GitHub's documented examples, as
// octokit/webhooks keeps them
// (<https://github.com/octokit/webhooks/tree/main/payload-examples/api.github.com>),
// but for `check-suite-completed-fork.json`. No documented example is of a
// fork's check suite, so its `check_suite` and `repository` are GitHub's REST
// answer for a fork's commit on cli/cli
// (<https://docs.github.com/en/rest/checks/suites#list-check-suites-for-a-git-reference>),
// in the envelope of the documented `check_suite` example.

const CHECK_SUITE_COMPLETED: &str =
    include_str!("../../linewright-github/tests/fixtures/webhooks/check-suite-completed.json");
const CHECK_SUITE_COMPLETED_FORK: &str =
    include_str!("../../linewright-github/tests/fixtures/webhooks/check-suite-completed-fork.json");
const CHECK_SUITE_REQUESTED: &str =
    include_str!("../../linewright-github/tests/fixtures/webhooks/check-suite-requested.json");
const CHECK_RUN_COMPLETED: &str =
    include_str!("../../linewright-github/tests/fixtures/webhooks/check-run-completed.json");
const STATUS: &str = include_str!("../../linewright-github/tests/fixtures/webhooks/status.json");
const WORKFLOW_RUN_COMPLETED: &str =
    include_str!("../../linewright-github/tests/fixtures/webhooks/workflow-run-completed.json");
const WORKFLOW_RUN_REQUESTED: &str =
    include_str!("../../linewright-github/tests/fixtures/webhooks/workflow-run-requested.json");
const PUSH_NEW_BRANCH: &str =
    include_str!("../../linewright-github/tests/fixtures/webhooks/push-new-branch.json");
const PUSH_TAG_DELETED: &str =
    include_str!("../../linewright-github/tests/fixtures/webhooks/push-tag-deleted.json");

const DELIVERIES: [(&str, &str, &str); 10] = [
    (
        "issues",
        r#"{"action":"labeled","issue":{"number":7}}"#,
        "issue #7",
    ),
    (
        "issue_comment",
        r#"{"issue":{"number":8,"pull_request":{"url":"x"}}}"#,
        "pull request #8",
    ),
    (
        "pull_request",
        r#"{"number":9,"pull_request":{"number":9}}"#,
        "pull request #9",
    ),
    (
        "pull_request_review",
        r#"{"pull_request":{"number":10}}"#,
        "pull request #10",
    ),
    (
        "pull_request_review_comment",
        r#"{"pull_request":{"number":12}}"#,
        "pull request #12",
    ),
    (
        "check_run",
        r#"{"check_run":{"head_sha":"9b2c4f1"}}"#,
        "commit 9b2c4f1",
    ),
    (
        "check_suite",
        r#"{"check_suite":{"head_sha":"7e8e2de","pull_requests":[{"number":11}]}}"#,
        "commit 7e8e2de",
    ),
    (
        "status",
        STATUS,
        "status default of commit 6113728f27ae82c7b1a177c8d03f9e96e0adf246",
    ),
    ("push", PUSH_NEW_BRANCH, "a push to branch master"),
    (
        "workflow_run",
        WORKFLOW_RUN_REQUESTED,
        "commit 3484a3fb816e0859fd6e1cea078d76385ff50625",
    ),
];

fn assert_each_accepted(log: &Log) {
    let accepted = log.lines("INFO");
    for (event, _, names) in DELIVERIES {
        assert!(
            accepted
                .iter()
                .any(|line| line.contains(&format!("event={event} ")) && line.contains(names)),
            "{event} naming {names}: {accepted:?}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn a_form_encoded_delivery_is_verified_against_its_body_as_sent() {
    let payload = r#"{"issue":{"number":7}}"#;
    let over_the_payload_not_the_body = Some(signature(payload));
    let deliveries = [
        (None, "no signature"),
        (over_the_payload_not_the_body, "does not match"),
    ];

    for (signature, reason) in deliveries {
        let (log, _guard) = Log::capture();
        let listener = listen().await;

        let response = Request {
            event: Some("issues"),
            signature: signature.clone(),
            ..Request::signed_form(payload)
        }
        .send(&listener)
        .await;

        assert_eq!(
            response.status,
            reqwest::StatusCode::UNAUTHORIZED,
            "{signature:?}"
        );
        assert_eq!(response.body, "", "{signature:?}");
        let refused = log.lines("WARN");
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains(reason), "{}", refused[0]);
    }
}

#[test_log::test(tokio::test)]
async fn an_accepted_delivery_is_logged_with_its_event_and_what_it_names() {
    let (log, _guard) = Log::capture();
    let listener = listen().await;

    for (event, body, _) in DELIVERIES {
        let status = signed(&listener, event, body).await;
        assert!(status.is_success(), "{event}: {status}");
    }

    assert_each_accepted(&log);
}

#[test_log::test(tokio::test)]
async fn a_delivery_sent_form_encoded_names_what_its_json_counterpart_does() {
    let (log, _guard) = Log::capture();
    let listener = listen().await;

    for (event, payload, _) in DELIVERIES {
        let status = signed_form(&listener, event, payload).await;
        assert!(status.is_success(), "{event}: {status}");
    }

    assert!(log.lines("WARN").is_empty(), "{:?}", log.lines("WARN"));
    assert_each_accepted(&log);
}

#[test_log::test(tokio::test)]
async fn a_content_type_with_parameters_is_read_by_its_media_type() {
    let (log, _guard) = Log::capture();
    let listener = listen().await;
    let content_types = [
        (
            "application/json; charset=utf-8",
            Request::signed_json(r#"{"issue":{"number":7}}"#),
        ),
        (
            "Application/JSON",
            Request::signed_json(r#"{"issue":{"number":8}}"#),
        ),
        (
            "application/x-www-form-urlencoded;charset=UTF-8",
            Request::signed_form(r#"{"issue":{"number":9}}"#),
        ),
    ];

    for (content_type, request) in content_types {
        let response = Request {
            event: Some("issues"),
            content_type: Some(content_type),
            ..request
        }
        .send(&listener)
        .await;
        assert!(
            response.status.is_success(),
            "{content_type}: {}",
            response.status
        );
    }

    let accepted = log.lines("INFO");
    for names in ["issue #7", "issue #8", "issue #9"] {
        assert!(
            accepted.iter().any(|line| line.contains(names)),
            "{names}: {accepted:?}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn the_same_delivery_sent_twice_is_accepted_both_times() {
    let listener = listen().await;
    let body = r#"{"issue":{"number":7}}"#;

    let first = signed(&listener, "issues", body).await;
    let second = signed(&listener, "issues", body).await;

    assert!(first.is_success(), "{first}");
    assert!(second.is_success(), "{second}");
}

#[test_log::test(tokio::test)]
async fn a_signed_delivery_that_names_no_event_or_that_cannot_be_read_is_refused_saying_why() {
    let form = "payload=%7B%22issue%22%3A%7B%22number%22%3A7%7D%7D";
    let deliveries = [
        (
            None,
            Some("application/json"),
            r#"{"issue":{"number":7}}"#,
            "names no event",
        ),
        (
            Some("issues"),
            Some("application/x-www-form-urlencoded"),
            r#"{"issue":{"number":7}}"#,
            "no `payload` field",
        ),
        (
            Some("issues"),
            Some("application/x-www-form-urlencoded"),
            "zen=%7B%7D",
            "no `payload` field",
        ),
        (
            Some("issues"),
            Some("application/x-www-form-urlencoded"),
            "payload=not+json",
            "`issues` payload",
        ),
        (
            Some("issues"),
            Some("application/x-www-form-urlencoded"),
            "payload=%7B%22issue%22%3A%7B%22title%22%3A%22x%22%7D%7D",
            "missing field `number`",
        ),
        (
            Some("issues"),
            None,
            r#"{"issue":{"number":7}}"#,
            "content type",
        ),
        (
            Some("issues"),
            Some("text/plain"),
            r#"{"issue":{"number":7}}"#,
            "`text/plain`",
        ),
        (
            Some("issues"),
            Some("application/json"),
            form,
            "`issues` payload",
        ),
        (
            Some("issues"),
            Some("application/json"),
            r#"{"action":"labeled","issue":{"title":"x"}}"#,
            "missing field `number`",
        ),
        (
            Some("check_run"),
            Some("application/json"),
            r#"{"action":"completed"}"#,
            "missing field `check_run`",
        ),
    ];

    for (event, content_type, body, reason) in deliveries {
        let (log, _guard) = Log::capture();
        let listener = listen().await;

        let response = Request {
            event,
            content_type,
            ..Request::signed_json(body)
        }
        .send(&listener)
        .await;

        let case = format!("{event:?} {content_type:?} {body}");
        assert!(
            response.status.is_client_error(),
            "{case}: {}",
            response.status
        );
        assert!(response.body.contains(reason), "{case}: {}", response.body);
        let refused = log.lines("WARN");
        assert_eq!(refused.len(), 1, "{case}: {refused:?}");
        assert!(refused[0].contains("refused"), "{case}: {}", refused[0]);
        assert!(refused[0].contains(reason), "{case}: {}", refused[0]);
    }
}

#[test_log::test(tokio::test)]
async fn a_signed_delivery_of_an_event_outside_the_table_is_ignored_whatever_its_payload() {
    let (log, _guard) = Log::capture();
    let listener = listen().await;
    let deliveries = [
        (Some("application/json"), r#"{"deployment":{"id":1}}"#),
        (Some("application/json"), "not json"),
        (Some("application/x-www-form-urlencoded"), "payload=%7B%7D"),
        (None, "anything"),
    ];

    for (content_type, body) in deliveries {
        let response = Request {
            event: Some("deployment"),
            content_type,
            ..Request::signed_json(body)
        }
        .send(&listener)
        .await;

        assert!(
            response.status.is_success(),
            "{content_type:?} {body}: {}",
            response.status
        );
    }

    assert!(log.lines("WARN").is_empty(), "{:?}", log.lines("WARN"));
    let ignored: Vec<String> = log
        .lines("INFO")
        .into_iter()
        .filter(|line| line.contains("ignored"))
        .collect();
    assert_eq!(ignored.len(), deliveries.len(), "{ignored:?}");
}

#[test_log::test(tokio::test)]
async fn a_signed_push_to_a_tag_is_accepted_and_ignored() {
    let (log, _guard) = Log::capture();
    let listener = listen().await;

    let status = signed(&listener, "push", PUSH_TAG_DELETED).await;

    assert!(status.is_success(), "{status}");
    assert!(log.lines("WARN").is_empty(), "{:?}", log.lines("WARN"));
    let info = log.lines("INFO");
    assert!(info.iter().any(|line| line.contains("ignored")), "{info:?}");
}

#[test_log::test(tokio::test)]
async fn a_stopped_listener_takes_no_more_deliveries() {
    let listener = listen().await;
    let address = listener.local_address();

    listener.stop().await;

    let refused = tokio::net::TcpStream::connect(address).await;
    assert!(refused.is_err(), "still listening on {address}");
}

/// A delivery refused is a hold until a delivery is accepted.
#[test_log::test]
fn a_refused_delivery_holds_until_a_later_one_is_accepted() {
    let tally = |last_accepted: Option<&str>, last_refused: Option<&str>| Received {
        last_accepted: last_accepted.map(at),
        refused: u64::from(last_refused.is_some()),
        last_refused: last_refused.map(at),
    };
    let cases = [
        ("none received", tally(None, None), None),
        (
            "only accepted",
            tally(Some("2026-10-01T12:00:00Z"), None),
            None,
        ),
        (
            "refused, none accepted",
            tally(None, Some("2026-10-01T12:00:00Z")),
            Some("2026-10-01T12:00:00Z"),
        ),
        (
            "refused after the last accepted",
            tally(Some("2026-10-01T11:00:00Z"), Some("2026-10-01T12:00:00Z")),
            Some("2026-10-01T12:00:00Z"),
        ),
        (
            "accepted after the last refused",
            tally(Some("2026-10-01T13:00:00Z"), Some("2026-10-01T12:00:00Z")),
            None,
        ),
    ];

    for (case, received, held) in cases {
        assert_eq!(received.refused_since_accepted(), held.map(at), "{case}");
    }
}

/// What `webhook::receive` makes of `body`, a delivery of `event` signed
/// with the secret.
fn received(event: &str, body: &str) -> Delivered {
    let secret = Secret::new(SECRET.into()).unwrap();
    let signature = signature(body);
    let headers = Headers {
        event: Some(event),
        content_type: Some("application/json"),
        signature: Some(&signature),
    };
    match linewright_github::webhook::GitHubWebhooks
        .receive(&secret, headers, body.as_bytes())
        .unwrap()
    {
        Delivery::Accepted(delivered) => *delivered,
        Delivery::Ignored => panic!("{event} ignored"),
    }
}

#[test_log::test]
fn a_completed_check_suite_delivered_is_its_suite_with_its_branch_and_the_repositorys_pull_requests()
 {
    assert_eq!(
        received("check_suite", CHECK_SUITE_COMPLETED),
        Delivered::Ci(Ci::Suite(SuiteRead {
            id: 118_578_147,
            commit: "ec26c3e57ca3a959ca5aad62de7213c562f8c821".into(),
            branch: Some("changes".into()),
            conclusion: AttemptConclusion::Known(Conclusion::Success),
            completed_at: at("2019-05-15T15:21:14Z"),
            by: Some(Login::new("Codertocat")),
            pulls: vec![Number(2)],
        }))
    );
}

#[test_log::test]
fn a_forks_completed_check_suite_delivered_has_no_branch() {
    assert_eq!(
        received("check_suite", CHECK_SUITE_COMPLETED_FORK),
        Delivered::Ci(Ci::Suite(SuiteRead {
            id: 132_150_212_977,
            commit: "9551184a5ade1fb72ee3e77439ecbaff608cb636".into(),
            branch: None,
            conclusion: AttemptConclusion::Known(Conclusion::Success),
            completed_at: at("2026-12-11T21:47:41Z"),
            by: Some(Login::new("Codertocat")),
            pulls: vec![],
        }))
    );
}

#[test_log::test]
fn a_status_delivered_is_the_commits_status_of_its_name() {
    assert_eq!(
        received("status", STATUS),
        Delivered::Ci(Ci::Status(StatusRead {
            commit: "6113728f27ae82c7b1a177c8d03f9e96e0adf246".into(),
            context: "default".into(),
            state: StatusState::Success,
            at: at("2019-05-15T15:20:55Z"),
            by: Some(Login::new("Codertocat")),
        }))
    );
}

#[test_log::test]
fn a_completed_workflow_run_delivered_is_its_attempt() {
    assert_eq!(
        received("workflow_run", WORKFLOW_RUN_COMPLETED),
        Delivered::Ci(Ci::Attempt(CompletedAttempt {
            id: AttemptId {
                run: WorkflowRunId(289_782_451),
                attempt: NonZeroU32::MIN,
            },
            workflow: String::new(),
            run_created_at: at("2020-10-05T16:33:24Z"),
            completed_at: at("2020-10-05T16:33:49Z"),
            conclusion: AttemptConclusion::Known(Conclusion::Success),
            branch: Some("master".into()),
            commit: "3484a3fb816e0859fd6e1cea078d76385ff50625".into(),
            link: "https://github.com/octo-org/octo-repo/actions/runs/289782451/attempts/1".into(),
            actor: Login::new("Codertocat"),
            pulls: vec![],
        }))
    );
}

#[test_log::test]
fn a_push_delivered_is_its_branch_its_heads_before_and_after_who_pushed_and_when() {
    assert_eq!(
        received("push", PUSH_NEW_BRANCH),
        Delivered::Push(BranchPush {
            id: PushId {
                branch: "master".into(),
                before: None,
                after: "6113728f27ae82c7b1a177c8d03f9e96e0adf246".into(),
            },
            by: Some(Login::new("Codertocat")),
            at: at("2019-05-15T15:20:57Z"),
        }),
        "a new branch has no head before"
    );
}

#[test_log::test]
fn a_check_run_or_a_suite_or_workflow_run_that_has_not_completed_delivered_names_its_commit_alone()
{
    let cases = [
        (
            "check_run",
            CHECK_RUN_COMPLETED,
            "ec26c3e57ca3a959ca5aad62de7213c562f8c821",
        ),
        (
            "check_suite",
            CHECK_SUITE_REQUESTED,
            "f95f852bd8fca8fcc58a9a2d6c842781e32a215e",
        ),
        (
            "workflow_run",
            WORKFLOW_RUN_REQUESTED,
            "3484a3fb816e0859fd6e1cea078d76385ff50625",
        ),
    ];

    for (event, body, commit) in cases {
        assert_eq!(
            received(event, body),
            Delivered::Ci(Ci::Commit(commit.into())),
            "{event}"
        );
    }
}

/// The events that Linewright, which first saw the repository a day before
/// `arrived_at`, derives from `delivered`, delivered at `arrived_at`, with
/// every optional event used.
fn events_of(delivered: Delivered, arrived_at: Timestamp) -> Vec<serde_json::Value> {
    let first_sight = arrived_at - TimeDelta::days(1);
    let used = Used::of(OptionalEvent::ALL.map(OptionalEvent::event));
    let seen = Observed {
        sight: Some(Sight {
            first_sight,
            cursor: Cursor(first_sight),
        }),
        heeded: OptionalEvent::ALL
            .into_iter()
            .map(|event| (event, first_sight))
            .collect(),
        ..Observed::default()
    };
    let mut read = Changes::default();
    match delivered {
        Delivered::Ci(Ci::Suite(suite)) => read.suites.push(suite),
        Delivered::Ci(Ci::Status(status)) => read.statuses.push(status),
        Delivered::Ci(Ci::Attempt(attempt)) => read.attempts.push(attempt),
        other @ (Delivered::Ci(Ci::Commit(_)) | Delivered::Item(_) | Delivered::Push(_)) => {
            panic!("no change: {other:?}")
        }
    }
    let linewright = Login::new(LINEWRIGHT);
    let events = events::observe(
        &seen,
        read,
        Observing {
            linewright: &linewright,
            now: arrived_at,
            read: Read::Delivered { arrived_at },
            used: &used,
        },
    )
    .events;
    events
        .iter()
        .map(|event| serde_json::to_value(&event.json).unwrap())
        .collect()
}

#[test_log::test]
fn each_ci_delivery_that_shows_a_change_is_its_event() {
    let cases = [
        (
            "check_suite",
            CHECK_SUITE_COMPLETED,
            "2019-05-15T15:22:00Z",
            serde_json::json!({
                "event": "check_suite_completed",
                "conclusion": "success",
                "commit": "ec26c3e57ca3a959ca5aad62de7213c562f8c821",
                "branch": "changes",
                "actor": "Codertocat",
            }),
        ),
        (
            "check_suite",
            CHECK_SUITE_COMPLETED_FORK,
            "2026-12-11T21:48:00Z",
            serde_json::json!({
                "event": "check_suite_completed",
                "conclusion": "success",
                "commit": "9551184a5ade1fb72ee3e77439ecbaff608cb636",
                "actor": "Codertocat",
            }),
        ),
        (
            "status",
            STATUS,
            "2019-05-15T15:21:00Z",
            serde_json::json!({
                "event": "commit_status",
                "state": "success",
                "context": "default",
                "commit": "6113728f27ae82c7b1a177c8d03f9e96e0adf246",
                "actor": "Codertocat",
            }),
        ),
    ];

    for (event, body, arrived_at, json) in cases {
        assert_eq!(
            events_of(received(event, body), at(arrived_at)),
            [json],
            "{event}"
        );
    }
    let [attempt] = &events_of(
        received("workflow_run", WORKFLOW_RUN_COMPLETED),
        at("2020-10-05T16:34:00Z"),
    )[..] else {
        panic!("one event");
    };
    assert_eq!(attempt["event"], "workflow_run_completed");
    assert_eq!(
        attempt["url"],
        "https://github.com/octo-org/octo-repo/actions/runs/289782451/attempts/1"
    );
}
