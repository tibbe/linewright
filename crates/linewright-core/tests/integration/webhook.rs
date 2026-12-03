use linewright_core::domain::{Item, Number, Pull, PullState, Snapshot};
use linewright_core::store::changes::Watched;
use linewright_core::testing::*;
use linewright_core::webhook::{self, Listener, Pending, Received, Subject};

async fn listen() -> Listener {
    Listener::bind(
        &webhooks("127.0.0.1:0"),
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
        r#"{"sha":"6dcb09b","branches":[{"name":"linewright/7"}]}"#,
        "commit 6dcb09b",
    ),
    (
        "push",
        r#"{"ref":"refs/heads/main"}"#,
        "a push to branch main",
    ),
    (
        "workflow_run",
        r#"{"action":"completed","workflow_run":{"id":18000000001,"run_attempt":2}}"#,
        "the workflow runs",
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
async fn an_event_outside_the_table_is_accepted_and_ignored() {
    let (log, _guard) = Log::capture();
    let listener = listen().await;

    let ping = signed(&listener, "ping", r#"{"zen":"Keep it logically awesome."}"#).await;
    let star = signed(&listener, "star", r#"{"action":"created"}"#).await;

    assert!(ping.is_success(), "{ping}");
    assert!(star.is_success(), "{star}");
    assert!(log.lines("WARN").is_empty(), "{:?}", log.lines("WARN"));
    let ignored: Vec<String> = log
        .lines("INFO")
        .into_iter()
        .filter(|line| line.contains("ignored"))
        .collect();
    assert_eq!(ignored.len(), 2, "{ignored:?}");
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
async fn a_signed_push_to_something_other_than_a_branch_is_accepted_and_ignored() {
    let (log, _guard) = Log::capture();
    let listener = listen().await;

    let status = signed(&listener, "push", r#"{"ref":"refs/tags/v1.0"}"#).await;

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

/// Linewright's pull request #`number`, open or not, whose head is `head`.
fn linewrights_pull(number: u64, head: &str, open: bool) -> Pull {
    let pull = open_pull(number, LINEWRIGHT, &[], &[]);
    Pull {
        head_sha: head.into(),
        state: if open {
            pull.state
        } else {
            PullState::Closed {
                at: at("2026-10-01T11:00:00Z"),
            }
        },
        ..pull
    }
}

#[test_log::test]
fn a_delivery_names_its_item_the_open_pull_request_whose_head_its_commit_is_or_on_a_push_to_the_default_branch_every_open_one()
 {
    let snapshot = Snapshot {
        default_branch: "main".into(),
        pulls: vec![
            linewrights_pull(50, "9b2c4f1", true),
            linewrights_pull(51, "7e8e2de", true),
            linewrights_pull(52, "6dcb09b", false),
        ],
        ..Snapshot::default()
    };
    let cases = [
        (
            "an issue",
            Subject::Item(Item::Issue(Number(7))),
            vec![Item::Issue(Number(7))],
        ),
        (
            "a pull request",
            Subject::Item(Item::Pull(Number(9))),
            vec![Item::Pull(Number(9))],
        ),
        (
            "the head of an open pull request",
            Subject::Commit("7e8e2de".into()),
            vec![Item::Pull(Number(51))],
        ),
        (
            "the head of a closed pull request",
            Subject::Commit("6dcb09b".into()),
            vec![],
        ),
        (
            "the head of no pull request",
            Subject::Commit("0123456".into()),
            vec![],
        ),
        (
            "a push to the default branch",
            Subject::Push("main".into()),
            vec![Item::Pull(Number(50)), Item::Pull(Number(51))],
        ),
        (
            "a push to a pull request's branch",
            Subject::Push("50-pull".into()),
            vec![],
        ),
        ("the workflow runs", Subject::WorkflowRuns, vec![]),
    ];

    for (case, subject, items) in cases {
        assert_eq!(subject.items(&snapshot), items, "{case}");
    }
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

#[test_log::test]
fn a_delivered_commit_or_push_has_what_changed_read_with_the_commits_checks_or_every_open_pull_request()
 {
    let watch = |subjects: &[Subject]| {
        let mut watched = Watched::default();
        let names_changes =
            webhook::watch(&subjects.iter().cloned().collect(), "main", &mut watched);
        (names_changes, watched.commits, watched.open_pulls)
    };
    let commits = |list: &[&str]| list.iter().map(ToString::to_string).collect();

    assert_eq!(
        watch(&[Subject::Item(Item::Issue(Number(7))), Subject::WorkflowRuns]),
        (false, commits(&[]), false),
        "an item and the workflow runs are read alone"
    );
    assert_eq!(
        watch(&[Subject::Commit("7e8e2de".into())]),
        (true, commits(&["7e8e2de"]), false)
    );
    assert_eq!(
        watch(&[Subject::Push("50-pull".into())]),
        (true, commits(&[]), false)
    );
    assert_eq!(
        watch(&[
            Subject::Push("main".into()),
            Subject::Commit("6dcb09b".into())
        ]),
        (true, commits(&["6dcb09b"]), true)
    );
}
