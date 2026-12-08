use std::num::NonZeroU32;

use chrono::TimeDelta;
use linewright_core::clock::Clock;
use linewright_core::domain::{IssueCloseReason, Item, Login, ReviewState};
use linewright_core::store::Store as _;
use linewright_core::store::changes::Reviewer;
use linewright_core::store::filters::EventName;
use linewright_core::store::json::StatusState;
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
        seen[..7],
        [
            (EventName::Push, None, by("alice")),
            (EventName::PullRequestOpened, on(pull), by("alice")),
            (EventName::PullRequestCommented, on(pull), by("bob")),
            (EventName::PullRequestReviewSubmitted, on(pull), by("bob")),
            (EventName::Push, None, by("alice")),
            (EventName::PullRequestOpened, on(closed), by("alice")),
            (EventName::PullRequestClosed, on(closed), by("carol")),
        ]
    );
    let mut later = seen[7..].to_vec();
    later.sort();
    let mut expected = vec![
        (EventName::Push, None, by("dave")),
        (EventName::Push, None, by("dave")),
        (EventName::PullRequestOpened, on(merged), by("dave")),
        (EventName::PullRequestMerged, on(merged), by("dave")),
        (EventName::PullRequestConflicted, on(pull), None),
        (EventName::WorkflowRunCompleted, on(pull), by("alice")),
    ];
    expected.sort();
    assert_eq!(later, expected);
}

#[test_log::test(tokio::test)]
async fn each_transition_of_a_pull_request_is_its_event_by_who_made_it() {
    let mut world = World::new().await;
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
    world.store.close_pull_by(Some("alice"), pull).unwrap();
    world.poll().await;
    let step = |w: &World| w.clock.advance(TimeDelta::minutes(1));
    step(&world);
    world.store.reopen_pull_as("bob", pull).unwrap();
    step(&world);
    world.store.mark_ready_as("bob", pull).unwrap();
    step(&world);
    world.store.label_as("carol", pull, "needs-review").unwrap();
    step(&world);
    world.store.assign_as("carol", pull, "dave").unwrap();
    step(&world);
    world
        .store
        .request_review_as("carol", pull, Reviewer::Account(Login::new("dave")))
        .unwrap();
    step(&world);
    world
        .store
        .comment_as("dave", pull, "@carol, which part first?")
        .unwrap();
    step(&world);
    world
        .store
        .commit("erin", "stream", &[("src/export.rs", "b\n")], "Stream more")
        .await
        .unwrap();
    step(&world);
    world.store.enqueue_as("carol", pull).unwrap();
    step(&world);
    world
        .store
        .dequeue_as("github-merge-queue[bot]", pull)
        .unwrap();

    world.poll().await;

    let on = Some(Item::Pull(pull));
    let by = |login: &str| Some(login.to_string());
    assert_eq!(
        seen_by(&world),
        [
            (EventName::PullRequestReopened, on, by("bob")),
            (EventName::PullRequestReady, on, by("bob")),
            (EventName::PullRequestLabeled, on, by("carol")),
            (EventName::PullRequestAssigned, on, by("carol")),
            (EventName::PullRequestReviewRequested, on, by("carol")),
            (EventName::PullRequestCommented, on, by("dave")),
            (EventName::PullRequestMentioned, on, by("dave")),
            (EventName::Push, None, by("erin")),
            (EventName::PullRequestSynchronized, on, by("erin")),
            (
                EventName::PullRequestDequeued,
                on,
                by("github-merge-queue[bot]")
            ),
        ],
        "the entry to the merge queue was undone by its exit"
    );
}

#[test_log::test(tokio::test)]
async fn a_mention_in_an_issue_and_a_check_suite_and_status_of_a_pushed_commit_are_events() {
    let mut world = World::new().await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let issue = world
        .store
        .open_issue("alice", "Export fails", "@linewright, look", &[]);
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
    let head = world.store.pull_read(pull).await.head_sha;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.store.complete_check_suite(
        &head,
        Some("stream"),
        AttemptConclusion::Known(Conclusion::Failure),
        "alice",
        &[pull],
    );
    world
        .store
        .set_commit_status(&head, "ci/build", StatusState::Error, "circleci[bot]");

    world.poll().await;

    let by = |login: &str| Some(login.to_string());
    assert_eq!(
        seen_by(&world),
        [
            (
                EventName::IssueCreated,
                Some(Item::Issue(issue)),
                by("alice")
            ),
            (
                EventName::IssueMentioned,
                Some(Item::Issue(issue)),
                by("alice")
            ),
            (EventName::Push, None, by("alice")),
            (
                EventName::PullRequestOpened,
                Some(Item::Pull(pull)),
                by("alice")
            ),
            (
                EventName::CheckSuiteCompleted,
                Some(Item::Pull(pull)),
                by("alice")
            ),
            (EventName::CommitStatus, None, by("circleci[bot]")),
        ],
        "the commit pushed at the poll before is still read"
    );
}

#[test_log::test(tokio::test)]
async fn a_push_to_the_default_branch_delivered_reads_every_open_pull_request() {
    let mut world = World::new().await;
    let peoples = world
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
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(10));
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .commit(
            "bob",
            "main",
            &[("src/export.rs", "b\n")],
            "Export another way",
        )
        .await
        .unwrap();

    world
        .factory
        .refresh([Subject::Push("feature".into())].into())
        .await
        .unwrap();
    let elsewhere = seen(&world);
    world
        .factory
        .refresh([Subject::Push("main".into())].into())
        .await
        .unwrap();

    assert_eq!(elsewhere, [(EventName::Push, None)]);
    assert_eq!(
        seen(&world),
        [
            (EventName::Push, None),
            (EventName::PullRequestConflicted, Some(Item::Pull(peoples))),
        ],
        "alice's pull request, which did not change, comes to conflict"
    );
}

#[test_log::test(tokio::test)]
async fn a_delivery_about_a_commit_reads_its_check_suites_and_statuses() {
    let mut world = World::new().await;
    let commit = world
        .store
        .commit("alice", "stream", &[("src/export.rs", "a\n")], "Stream it")
        .await
        .unwrap();
    world.clock.advance(TimeDelta::minutes(10));
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(10));
    world
        .store
        .set_commit_status(&commit, "ci/build", StatusState::Failure, "circleci[bot]");
    world.poll().await;
    let before = seen(&world);

    world
        .factory
        .refresh([Subject::Commit(commit.clone())].into())
        .await
        .unwrap();

    assert_eq!(
        before,
        [],
        "no read names the commit, pushed before first sight"
    );
    assert_eq!(seen(&world), [(EventName::CommitStatus, None)]);
}

#[test_log::test(tokio::test)]
async fn a_reply_in_a_thread_is_a_review_of_its_own_and_its_mention_one_event() {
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
    world
        .store
        .review_as(
            "bob",
            pull,
            ReviewState::Commented,
            "Two things.",
            &[
                ("src/export.rs", "@carol is this right?"),
                ("src/export.rs", "@dave and this?"),
            ],
        )
        .await
        .unwrap();
    world.poll().await;
    step(&world);
    world
        .store
        .reply_in_thread(pull, &format!("T{}-1", pull.0), "Yes, @bob.")
        .await
        .unwrap();

    world.poll().await;

    let by = |login: &str| Some(login.to_string());
    let on = Some(Item::Pull(pull));
    assert_eq!(
        seen_by(&world)[1..],
        [
            (EventName::PullRequestOpened, on, by("alice")),
            (EventName::PullRequestReviewSubmitted, on, by("bob")),
            (EventName::PullRequestMentioned, on, by("bob")),
            (EventName::PullRequestReviewSubmitted, on, by(LINEWRIGHT)),
            (EventName::PullRequestMentioned, on, by(LINEWRIGHT)),
        ],
        "one mention for each review, and no comment for the reply"
    );
}

/// The events seen since `earlier` of them were.
fn seen_after(world: &World, earlier: usize) -> Vec<(EventName, Option<Item>)> {
    seen(world).split_off(earlier)
}

/// Opens alice's pull request, has Linewright see it, and lets more than
/// a day pass with no read of it. Returns it and its head.
async fn pull_untouched_for_a_day(world: &mut World) -> (Item, String) {
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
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
    let head = world.store.pull_read(pull).await.head_sha;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(10));
    world.poll().await;
    world.clock.advance(TimeDelta::hours(25));
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    (Item::Pull(pull), head)
}

#[test_log::test(tokio::test)]
async fn a_check_suite_on_the_head_of_a_pull_request_untouched_for_over_a_day_is_an_event() {
    let mut world = World::new().await;
    let (pull, head) = pull_untouched_for_a_day(&mut world).await;
    let earlier = seen(&world).len();
    world.store.complete_check_suite(
        &head,
        Some("stream"),
        AttemptConclusion::Known(Conclusion::Success),
        "alice",
        &[pull.number()],
    );

    world.poll().await;

    assert_eq!(
        seen_after(&world, earlier),
        [(EventName::CheckSuiteCompleted, Some(pull))],
        "the head of an open pull request is read on every poll"
    );
}

#[test_log::test(tokio::test)]
async fn a_check_suite_on_a_commit_inside_a_push_is_an_event_within_the_day() {
    let mut world = World::new().await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let one: &[(&str, &str)] = &[("src/export.rs", "a\n")];
    let two: &[(&str, &str)] = &[("src/export.rs", "b\n")];
    let commits = world
        .store
        .push_commits("alice", "stream", &[(one, "One"), (two, "Two")])
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(10));
    world.poll().await;
    world.clock.advance(TimeDelta::hours(23));
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let earlier = seen(&world).len();
    world.store.complete_check_suite(
        &commits[0],
        Some("stream"),
        AttemptConclusion::Known(Conclusion::Failure),
        "alice",
        &[],
    );

    world.poll().await;

    assert_eq!(
        seen_after(&world, earlier),
        [(EventName::CheckSuiteCompleted, None)]
    );
}

#[test_log::test(tokio::test)]
async fn a_check_suite_on_a_commit_neither_pushed_in_the_day_nor_a_head_is_an_event_only_delivered()
{
    let mut world = World::new().await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let commit = world
        .store
        .commit("alice", "stream", &[("src/export.rs", "a\n")], "Stream it")
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(10));
    world.poll().await;
    world.clock.advance(TimeDelta::hours(25));
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let earlier = seen(&world).len();
    world.store.complete_check_suite(
        &commit,
        Some("stream"),
        AttemptConclusion::Known(Conclusion::Failure),
        "alice",
        &[],
    );
    world.poll().await;
    let polled = seen_after(&world, earlier);

    world
        .factory
        .refresh([Subject::Commit(commit.clone())].into())
        .await
        .unwrap();

    assert_eq!(polled, [], "the commit was pushed over a day ago");
    assert_eq!(
        seen_after(&world, earlier),
        [(EventName::CheckSuiteCompleted, None)]
    );
}
