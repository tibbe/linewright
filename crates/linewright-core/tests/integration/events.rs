use std::collections::BTreeSet;

use chrono::TimeDelta;
use linewright_core::clock::Clock;
use linewright_core::domain::{Item, Login};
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
async fn a_check_suite_on_the_head_of_a_pull_request_untouched_for_over_a_day_is_an_event_within_the_hour()
 {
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
    world.clock.advance(TimeDelta::hours(1));

    world.poll().await;

    assert_eq!(
        seen_after(&world, earlier),
        [(EventName::CheckSuiteCompleted, Some(pull))],
        "the head of an open pull request is read at least hourly"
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
    world.clock.advance(TimeDelta::hours(22));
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
    world.clock.advance(TimeDelta::hours(1));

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

/// Pushes the commits `running`, whose CI runs, and `settled`, each on its
/// own branch, and has Linewright see them. Returns them.
async fn running_and_settled(world: &mut World) -> (String, String) {
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let running = world
        .store
        .commit("alice", "running", &[("src/export.rs", "a\n")], "Run it")
        .await
        .unwrap();
    let settled = world
        .store
        .commit("alice", "settled", &[("src/export.rs", "b\n")], "Settle it")
        .await
        .unwrap();
    world.store.set_ci_running(&running, true);
    world.poll().await;
    (running, settled)
}

/// The commits of `of` whose CI the next poll of `world` reads.
async fn ci_read_by_poll(world: &mut World, of: &[&String]) -> BTreeSet<String> {
    let before = world.store.ci_read().len();
    world.poll().await;
    world
        .store
        .ci_read()
        .split_off(before)
        .into_iter()
        .filter(|commit| of.contains(&commit))
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_running_commit_has_its_ci_read_every_poll_and_a_settled_one_again_only_after_an_hour() {
    let mut world = World::new().await;
    let (running, settled) = running_and_settled(&mut world).await;
    let mut read = vec![];
    for minutes in [11, 30, 20] {
        world.clock.advance(TimeDelta::minutes(minutes));
        read.push(ci_read_by_poll(&mut world, &[&running, &settled]).await);
    }

    assert_eq!(
        read,
        [
            BTreeSet::from([running.clone()]),
            BTreeSet::from([running.clone()]),
            BTreeSet::from([running, settled]),
        ],
        "polls 11, 41 and 61 minutes after the first read"
    );
}

/// Has a workflow run attempt complete on `commit` now.
fn complete_attempt_on(world: &World, commit: &str) {
    let now = world.clock.now();
    world.store.complete_attempt(CompletedAttempt {
        id: AttemptId {
            run: WorkflowRunId(7),
            attempt: std::num::NonZeroU32::MIN,
        },
        workflow: "CI".into(),
        run_created_at: now - TimeDelta::minutes(5),
        completed_at: now,
        conclusion: AttemptConclusion::Known(Conclusion::Success),
        branch: Some("settled".into()),
        commit: commit.into(),
        link: "https://github.com/acme/widgets/actions/runs/7/attempts/1".into(),
        actor: Login::new("alice"),
        pulls: vec![],
    });
}

#[test_log::test(tokio::test)]
async fn a_workflow_run_attempt_completing_on_a_settled_commit_has_the_next_poll_read_it() {
    let mut world = World::new().await;
    let (running, settled) = running_and_settled(&mut world).await;
    world.clock.advance(TimeDelta::minutes(11));
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    complete_attempt_on(&world, &settled);
    world.clock.advance(TimeDelta::minutes(1));

    assert_eq!(
        ci_read_by_poll(&mut world, &[&running, &settled]).await,
        BTreeSet::from([running, settled])
    );
}

#[test_log::test(tokio::test)]
async fn a_workflow_run_attempt_delivered_on_a_settled_commit_has_the_next_poll_read_it() {
    let mut world = World::new().await;
    let (running, settled) = running_and_settled(&mut world).await;
    world.clock.advance(TimeDelta::minutes(11));
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    complete_attempt_on(&world, &settled);
    world
        .factory
        .refresh([Subject::WorkflowRuns].into())
        .await
        .unwrap();
    world.clock.advance(TimeDelta::minutes(1));

    assert_eq!(
        ci_read_by_poll(&mut world, &[&running, &settled]).await,
        BTreeSet::from([running, settled])
    );
}
