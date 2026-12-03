use std::num::NonZeroU32;

use chrono::TimeDelta;
use linewright_core::clock::Clock;
use linewright_core::domain::{IssueCloseReason, Item, Login, ReviewState};
use linewright_core::store::filters::EventName;
use linewright_core::store::schemas;
use linewright_core::testing::*;
use linewright_core::webhook::Subject;
use linewright_core::workflow_run::{
    AttemptConclusion, AttemptId, CompletedAttempt, Conclusion, WorkflowRunId,
};
use serde_json::json;

fn seen(world: &World) -> Vec<(EventName, Option<Item>)> {
    world
        .factory
        .events()
        .iter()
        .map(|event| (event.name(), event.item))
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_poll_keeps_what_changed_as_events_and_a_restart_goes_on_from_what_it_saw() {
    let mut world = World::new().await;
    let there = world
        .store
        .open_issue("alice", "There already", "", &["ready-for-agent"]);
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let labeled = world
        .store
        .open_issue("alice", "Export fails", "", &["needs-triage"]);

    world.poll().await;

    assert_eq!(
        seen(&world),
        [
            (EventName::IssueCreated, Some(Item::Issue(labeled))),
            (EventName::IssueLabeled, Some(Item::Issue(labeled))),
        ]
    );

    world.clock.advance(TimeDelta::minutes(1));
    world.store.comment_as("bob", there, "Any news?").unwrap();
    world.restart(|_| {}).await;
    world.poll().await;

    assert_eq!(
        seen(&world),
        [(EventName::IssueCommented, Some(Item::Issue(there)))],
        "the comment made while Linewright was down, and nothing seen before it"
    );
}

#[test_log::test(tokio::test)]
async fn a_poll_reads_the_items_that_changed_and_not_the_open_items_of_the_repository() {
    let mut world = World::new().await;
    for n in 0..20 {
        world
            .store
            .open_issue("alice", &format!("Open {n}"), "", &["needs-triage"]);
    }
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(10));
    world.poll().await;
    let before = world.store.items_read();
    world.clock.advance(TimeDelta::minutes(1));
    let changed = world.store.open_issue("alice", "Changed", "", &[]);

    world.poll().await;

    assert_eq!(world.store.items_read() - before, 1, "{changed} alone");
}

#[test_log::test(tokio::test)]
async fn a_delivery_has_the_item_it_names_read_at_once_and_no_other() {
    let mut world = World::new().await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(10));
    let other = world.store.open_issue("alice", "Other", "", &[]);
    let named = world
        .store
        .open_issue("alice", "Named", "", &["needs-triage"]);
    let before = world.store.items_read();

    world
        .factory
        .refresh([Subject::Item(Item::Issue(named))].into())
        .await
        .unwrap();

    assert_eq!(
        seen(&world),
        [
            (EventName::IssueCreated, Some(Item::Issue(named))),
            (EventName::IssueLabeled, Some(Item::Issue(named))),
        ]
    );
    assert_eq!(world.store.items_read() - before, 1, "{named}, not {other}");
}

/// Each event that `world` kept, with its item and who caused it, each
/// checked against the event's schema.
fn seen_by(world: &World) -> Vec<(EventName, Option<Item>, Option<String>)> {
    let schema = schemas::validator(&json!({"$ref": "linewright:event"})).unwrap();
    world
        .factory
        .events()
        .iter()
        .map(|event| {
            let value = serde_json::to_value(&event.json).unwrap();
            let errors: Vec<String> = schema.iter_errors(&value).map(|e| e.to_string()).collect();
            assert!(errors.is_empty(), "{value}: {errors:?}");
            (
                event.name(),
                event.item,
                event.facts.actor.as_ref().map(|a| a.login().to_string()),
            )
        })
        .collect()
}

#[test_log::test(tokio::test)]
async fn each_change_to_an_issue_is_its_event_by_who_made_it() {
    let mut world = World::new().await;
    world.poll().await;
    let step = |w: &World| w.clock.advance(TimeDelta::minutes(1));
    step(&world);
    let issue = world
        .store
        .open_issue("alice", "Export fails", "It crashes.", &[]);
    step(&world);
    world.store.label_as("bob", issue, "bug").unwrap();
    step(&world);
    world.store.assign_as("bob", issue, "carol").unwrap();
    step(&world);
    world
        .store
        .comment_as("carol", issue, "Here is the trace.")
        .unwrap();
    step(&world);
    world
        .store
        .close_issue_by(Some("dave"), issue, IssueCloseReason::Completed)
        .unwrap();

    world.poll().await;

    let on = Some(Item::Issue(issue));
    let by = |login: &str| Some(login.to_string());
    assert_eq!(
        seen_by(&world),
        [
            (EventName::IssueCreated, on, by("alice")),
            (EventName::IssueLabeled, on, by("bob")),
            (EventName::IssueAssigned, on, by("bob")),
            (EventName::IssueCommented, on, by("carol")),
            (EventName::IssueClosed, on, by("dave")),
        ]
    );
}

#[test_log::test(tokio::test)]
async fn each_change_to_a_pull_request_and_a_workflow_run_is_its_event_by_who_made_it() {
    let mut world = World::new().await;
    world.poll().await;
    let step = |w: &World| w.clock.advance(TimeDelta::minutes(1));
    step(&world);
    let pull = world
        .store
        .open_pull_as(
            "alice",
            "stream",
            "Stream it",
            "",
            &[("src/export.rs", "a\n")],
        )
        .await
        .unwrap();
    step(&world);
    world.store.comment_as("bob", pull, "Nice.").unwrap();
    step(&world);
    world
        .store
        .review_as(
            "bob",
            pull,
            ReviewState::ChangesRequested,
            "Rename it.",
            &[],
        )
        .await
        .unwrap();
    step(&world);
    let closed = world
        .store
        .open_pull_as("alice", "drop", "Drop it", "", &[("src/drop.rs", "x\n")])
        .await
        .unwrap();
    world.store.close_pull_by(Some("carol"), closed).unwrap();
    world.poll().await;
    step(&world);
    let merged = world
        .store
        .merge_change("dave", "Export in one go", "", &[("src/export.rs", "b\n")])
        .await
        .unwrap();
    step(&world);
    world.store.complete_attempt(CompletedAttempt {
        id: AttemptId {
            run: WorkflowRunId(7),
            attempt: NonZeroU32::MIN,
        },
        workflow: "CI".into(),
        run_created_at: world.clock.now(),
        completed_at: world.clock.now(),
        conclusion: AttemptConclusion::Known(Conclusion::Failure),
        branch: Some("stream".into()),
        commit: "5ff00348cb5a392276a772be09ca518186fc4e3e".into(),
        link: "https://github.com/acme/widgets/actions/runs/7/attempts/1".into(),
        actor: Login::new("alice"),
        pulls: vec![pull],
    });

    world.poll().await;

    let by = |login: &str| Some(login.to_string());
    let on = |n| Some(Item::Pull(n));
    let seen = seen_by(&world);
    assert_eq!(
        seen[..5],
        [
            (EventName::PullRequestOpened, on(pull), by("alice")),
            (EventName::PullRequestCommented, on(pull), by("bob")),
            (EventName::PullRequestReviewSubmitted, on(pull), by("bob")),
            (EventName::PullRequestOpened, on(closed), by("alice")),
            (EventName::PullRequestClosed, on(closed), by("carol")),
        ]
    );
    let mut later = seen[5..].to_vec();
    later.sort();
    let mut expected = vec![
        (EventName::PullRequestOpened, on(merged), by("dave")),
        (EventName::PullRequestMerged, on(merged), by("dave")),
        (EventName::PullRequestConflicted, on(pull), None),
        (EventName::WorkflowRunCompleted, on(pull), by("alice")),
    ];
    expected.sort();
    assert_eq!(later, expected);
}
