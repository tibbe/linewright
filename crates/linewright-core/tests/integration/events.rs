use std::collections::BTreeSet;

use chrono::TimeDelta;
use linewright_core::clock::Clock;
use linewright_core::domain::{Item, Login};
use linewright_core::store::changes::Reviewer;
use linewright_core::store::filters::EventName;
use linewright_core::store::json::{EventJson, StatusState};
use linewright_core::store::local::ReadCounts;
use linewright_core::store::schemas;
use linewright_core::testing::*;
use linewright_core::webhook::{Ci, Delivered, Pending};
use linewright_core::workflow_run::{
    AttemptConclusion, AttemptId, CompletedAttempt, Conclusion, WorkflowRunId,
};
use serde_json::json;

/// An entry of `on` for each event that Linewright reads the store for only
/// while an entry uses it, each with a filter that starts no run.
const OPTIONAL_ENTRIES: &[(&str, &str)] = &[
    ("push", "branches: [never]"),
    ("pull_request_synchronized", "pr_numbers: [999999]"),
    ("check_suite_completed", "branches: [never]"),
    ("commit_status", "contexts: [never]"),
    ("workflow_run_completed", "workflows: [never]"),
];

/// A pipeline whose `on` has an entry for each of `entries`, an event and
/// its filter, each starting the stage `watch`.
fn pipeline_of(entries: &[(&str, &str)]) -> String {
    let on: String = entries
        .iter()
        .map(|(event, filter)| {
            format!("  - event: {event}\n    filter:\n      {filter}\n    then: watch\n")
        })
        .collect();
    format!(
        "workers:\n  watcher: {{}}\non:\n{on}stages:\n  watch:\n    worker: watcher\n    \
         prompt: prompts/watch.md\n    result: results/watch.schema.json\n    next:\n      \
         done: {{}}\n"
    )
}

/// Has `world`'s default branch hold `pipeline` and the files it names.
async fn add_pipeline(world: &World, pipeline: &str) {
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", pipeline),
                (".linewright/prompts/watch.md", "Watch.\n"),
                (
                    ".linewright/results/watch.schema.json",
                    r#"{"type": "object", "properties": {"outcome": {"const": "done"}}, "required": ["outcome"]}"#,
                ),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
}

/// A world whose pipeline's entries are [`OPTIONAL_ENTRIES`], which
/// Linewright has not seen yet.
async fn watching() -> World {
    let world = World::new().await;
    add_pipeline(&world, &pipeline_of(OPTIONAL_ENTRIES)).await;
    world
}

/// Has `world`'s factory take in `delivered` as arrived now.
async fn deliver(world: &mut World, delivered: Delivered) {
    let now = world.clock.now();
    world.factory.refresh(vec![(delivered, now)]).await.unwrap();
}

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

    deliver(&mut world, Delivered::Item(Item::Issue(named))).await;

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
    let mut world = watching().await;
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
    let mut world = watching().await;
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

/// The latest push to a branch of `world`'s repository, as a webhook
/// delivers it.
fn last_push(world: &World) -> Delivered {
    Delivered::Push(world.store.branch_pushes().pop().unwrap())
}

/// Has Linewright see `world`'s repository, and polls again so that what
/// happens next is no change made while it first saw it.
async fn seen_twice(world: &mut World) {
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(10));
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
}

#[test_log::test(tokio::test)]
async fn a_push_to_the_default_branch_delivered_reads_every_open_pull_request() {
    let mut world = watching().await;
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
    seen_twice(&mut world).await;
    world
        .store
        .commit("bob", "feature", &[("src/import.rs", "b\n")], "Import")
        .await
        .unwrap();
    let to_feature = last_push(&world);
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
    let to_main = last_push(&world);
    let items_read = world.store.items_read();

    deliver(&mut world, to_feature).await;
    let elsewhere = (seen(&world), world.store.items_read() - items_read);
    deliver(&mut world, to_main).await;

    assert_eq!(elsewhere, (vec![(EventName::Push, None)], 0));
    assert_eq!(
        seen(&world),
        [
            (EventName::Push, None),
            (EventName::Push, None),
            (EventName::PullRequestConflicted, Some(Item::Pull(peoples))),
        ],
        "alice's pull request, which did not change, comes to conflict"
    );
}

/// The paths of the files that each `push` event seen changes.
fn pushed_paths(world: &World) -> Vec<Vec<String>> {
    world
        .factory
        .events()
        .iter()
        .filter(|event| event.name() == EventName::Push)
        .map(|event| event.facts.paths.clone())
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_push_delivered_is_its_push_event_with_the_paths_of_one_comparison_and_no_other_read() {
    let mut world = watching().await;
    seen_twice(&mut world).await;
    world
        .store
        .commit("alice", "stream", &[("src/export.rs", "a\n")], "Stream it")
        .await
        .unwrap();
    let (reads, items_read) = (world.store.reads(), world.store.items_read());

    let push = last_push(&world);
    deliver(&mut world, push).await;

    assert_eq!(seen(&world), [(EventName::Push, None)]);
    assert_eq!(pushed_paths(&world), [["src/export.rs"]]);
    assert_eq!(
        (world.store.reads(), world.store.items_read()),
        (
            ReadCounts {
                comparisons: reads.comparisons + 1,
                ..reads
            },
            items_read
        )
    );
}

#[test_log::test(tokio::test)]
async fn a_push_polled_and_delivered_in_either_order_is_one_event() {
    for delivered_first in [false, true] {
        let mut world = watching().await;
        seen_twice(&mut world).await;
        world
            .store
            .commit("alice", "stream", &[("src/export.rs", "a\n")], "Stream it")
            .await
            .unwrap();
        let push = last_push(&world);
        let comparisons = world.store.reads().comparisons;

        if delivered_first {
            deliver(&mut world, push).await;
            world.clock.advance(TimeDelta::minutes(1));
            world.poll().await;
        } else {
            world.poll().await;
            world.clock.advance(TimeDelta::minutes(1));
            deliver(&mut world, push).await;
        }

        assert_eq!(
            seen(&world),
            [(EventName::Push, None)],
            "delivered first: {delivered_first}"
        );
        assert_eq!(
            world.store.reads().comparisons - comparisons,
            1,
            "delivered first: {delivered_first}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn a_push_delivered_with_no_entry_for_push_or_a_ci_event_sends_no_comparison() {
    let mut world = World::new().await;
    add_pipeline(
        &world,
        &pipeline_of(&[("pull_request_synchronized", "pr_numbers: [999999]")]),
    )
    .await;
    seen_twice(&mut world).await;
    world
        .store
        .commit("alice", "stream", &[("src/export.rs", "a\n")], "Stream it")
        .await
        .unwrap();
    let requests = world.store.requests();

    let push = last_push(&world);
    deliver(&mut world, push).await;

    assert_eq!(seen(&world), []);
    assert_eq!(world.store.requests() - requests, 0);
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
    let mut world = watching().await;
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
    let mut world = watching().await;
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
    let mut world = watching().await;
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
    let suite = world.store.complete_check_suite(
        &commit,
        Some("stream"),
        AttemptConclusion::Known(Conclusion::Failure),
        "alice",
        &[],
    );
    world.poll().await;
    let polled = seen_after(&world, earlier);
    let (items_read, ci_read) = (world.store.items_read(), world.store.ci_read().len());

    deliver(&mut world, Delivered::Ci(Ci::Suite(suite))).await;

    assert_eq!(polled, [], "the commit was pushed over a day ago");
    assert_eq!(
        seen_after(&world, earlier),
        [(EventName::CheckSuiteCompleted, None)]
    );
    assert_eq!(
        (world.store.items_read(), world.store.ci_read().len()),
        (items_read, ci_read),
        "the event comes from the delivery alone"
    );
}

#[test_log::test(tokio::test)]
async fn a_ci_delivery_that_is_no_event_sends_no_request() {
    let mut world = watching().await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let commit = world
        .store
        .commit("alice", "stream", &[("src/export.rs", "a\n")], "Stream it")
        .await
        .unwrap();
    let suite = world.store.complete_check_suite(
        &commit,
        Some("stream"),
        AttemptConclusion::Known(Conclusion::Success),
        "alice",
        &[],
    );
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let earlier = seen(&world).len();
    let requests = world.store.requests();

    let check_run = Delivered::Ci(Ci::Commit(commit.clone()));
    let polled_before = Delivered::Ci(Ci::Suite(suite));
    deliver(&mut world, check_run).await;
    deliver(&mut world, polled_before.clone()).await;
    deliver(&mut world, polled_before).await;

    assert_eq!(seen_after(&world, earlier), []);
    assert_eq!(world.store.requests() - requests, 0);
}

#[test_log::test(tokio::test)]
async fn a_ci_change_delivered_as_a_poll_falls_due_is_an_event_after_the_poll() {
    let (log, _guard) = Log::capture();
    let mut world = watching().await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let suite = world.store.complete_check_suite(
        "0123456789abcdef0123456789abcdef01234567",
        None,
        AttemptConclusion::Known(Conclusion::Failure),
        "alice",
        &[],
    );
    let pending = Pending::default();
    pending.add(Delivered::Ci(Ci::Suite(suite)), world.clock.now());
    let World {
        factory,
        store: _store,
        harness: _harness,
        dir: _dir,
        ..
    } = world;

    let serving = Serving::start(factory, std::time::Duration::ZERO, pending);

    log.until(|logged| logged.contains("event=check_suite_completed"))
        .await;
    serving.stop().await;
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
    let mut world = watching().await;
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

/// Has a workflow run attempt complete on `commit` now. Returns it.
fn complete_attempt_on(world: &World, commit: &str) -> CompletedAttempt {
    let now = world.clock.now();
    let attempt = CompletedAttempt {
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
    };
    world.store.complete_attempt(attempt.clone());
    attempt
}

#[test_log::test(tokio::test)]
async fn a_workflow_run_attempt_completing_on_a_settled_commit_has_the_next_poll_read_it() {
    let mut world = watching().await;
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
    let mut world = watching().await;
    let (running, settled) = running_and_settled(&mut world).await;
    world.clock.advance(TimeDelta::minutes(11));
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let attempt = complete_attempt_on(&world, &settled);
    deliver(&mut world, Delivered::Ci(Ci::Attempt(attempt))).await;
    world.clock.advance(TimeDelta::minutes(1));

    assert_eq!(
        ci_read_by_poll(&mut world, &[&running, &settled]).await,
        BTreeSet::from([running, settled])
    );
}

/// The reads of the pushes, the workflow runs and the CI, and the
/// comparisons of pushes, that two polls send, in a world whose pipeline's
/// `on` has an entry for each of `entries`, where Linewright has seen the
/// repository, a commit is pushed and a workflow run completes.
async fn reads_with(entries: &[(&str, &str)]) -> ReadCounts {
    let mut world = World::new().await;
    add_pipeline(&world, &pipeline_of(entries)).await;
    seen_twice(&mut world).await;
    let commit = world
        .store
        .commit("alice", "stream", &[("src/export.rs", "a\n")], "Stream it")
        .await
        .unwrap();
    complete_attempt_on(&world, &commit);
    let before = world.store.reads();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.poll().await;
    let after = world.store.reads();
    ReadCounts {
        pushes: after.pushes - before.pushes,
        attempts: after.attempts - before.attempts,
        open_heads: after.open_heads - before.open_heads,
        commits_ci: after.commits_ci - before.commits_ci,
        comparisons: after.comparisons - before.comparisons,
    }
}

#[test_log::test(tokio::test)]
async fn a_poll_sends_only_the_reads_that_the_events_its_entries_use_need() {
    let counts = |pushes, attempts, ci, comparisons| ReadCounts {
        pushes,
        attempts,
        open_heads: ci,
        commits_ci: ci,
        comparisons,
    };

    let read = futures_util::future::join_all([
        reads_with(&[("issue_labeled", "labels: [never]")]),
        reads_with(&[("push", "branches: [never]")]),
        reads_with(&[("pull_request_synchronized", "pr_numbers: [999999]")]),
        reads_with(&[("workflow_run_completed", "workflows: [never]")]),
        reads_with(&[("check_suite_completed", "branches: [never]")]),
        reads_with(&[("commit_status", "contexts: [never]")]),
    ])
    .await;

    assert_eq!(
        read,
        [
            counts(0, 0, 0, 0),
            counts(2, 0, 0, 1),
            counts(2, 0, 0, 0),
            counts(0, 2, 0, 0),
            counts(2, 2, 2, 1),
            counts(2, 2, 2, 1),
        ],
        "two polls each: no entry for a CI event reads no CI; none for push, \
         pull_request_synchronized or a CI event lists no push; none for \
         workflow_run_completed or a CI event lists no workflow run; none for \
         push or a CI event compares no push, and the one push is compared once"
    );
}

#[test_log::test(tokio::test)]
async fn a_commit_pushed_before_the_poll_that_first_sees_a_ci_entry_has_no_ci_read() {
    let mut world = World::new().await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let before_entry = world
        .store
        .commit("alice", "stream", &[("src/export.rs", "a\n")], "Stream it")
        .await
        .unwrap();
    add_pipeline(
        &world,
        &pipeline_of(&[("check_suite_completed", "branches: [never]")]),
    )
    .await;
    world.clock.advance(TimeDelta::minutes(1));
    let first = ci_read_by_poll(&mut world, &[&before_entry]).await;
    world.clock.advance(TimeDelta::minutes(1));
    let after_entry = world
        .store
        .commit("alice", "later", &[("src/export.rs", "b\n")], "Stream more")
        .await
        .unwrap();
    world.clock.advance(TimeDelta::minutes(1));

    let second = ci_read_by_poll(&mut world, &[&before_entry, &after_entry]).await;

    assert_eq!(first, BTreeSet::new(), "pushed before the entry was seen");
    assert_eq!(second, BTreeSet::from([after_entry]));
}

/// Has the first attempt of the workflow run `run` complete now.
fn complete_run(world: &World, run: u64) {
    let now = world.clock.now();
    world.store.complete_attempt(CompletedAttempt {
        id: AttemptId {
            run: WorkflowRunId(run),
            attempt: std::num::NonZeroU32::MIN,
        },
        workflow: "CI".into(),
        run_created_at: now - TimeDelta::minutes(5),
        completed_at: now,
        conclusion: AttemptConclusion::Known(Conclusion::Success),
        branch: Some("main".into()),
        commit: "5ff00348cb5a392276a772be09ca518186fc4e3e".into(),
        link: run_link(run),
        actor: Login::new("alice"),
        pulls: vec![],
    });
}

/// The links of the `workflow_run_completed` events seen since `earlier` of
/// them were.
fn runs_seen_after(world: &World, earlier: usize) -> Vec<String> {
    world.factory.events()[earlier..]
        .iter()
        .filter_map(|event| {
            if let EventJson::WorkflowRunCompleted(run) = &event.json {
                Some(run.url.clone())
            } else {
                None
            }
        })
        .collect()
}

/// The link of the first attempt of the workflow run `run`.
fn run_link(run: u64) -> String {
    format!("https://github.com/acme/widgets/actions/runs/{run}/attempts/1")
}

#[test_log::test(tokio::test)]
async fn an_entry_for_workflow_run_completed_starts_events_only_for_attempts_after_the_poll_that_saw_it()
 {
    let mut world = World::new().await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    complete_run(&world, 7);
    world.clock.advance(TimeDelta::minutes(1));
    add_pipeline(
        &world,
        &pipeline_of(&[("workflow_run_completed", "workflows: [never]")]),
    )
    .await;
    world.poll().await;
    let first = runs_seen_after(&world, 0);
    let earlier = world.factory.events().len();
    world.clock.advance(TimeDelta::minutes(1));
    complete_run(&world, 8);
    world.clock.advance(TimeDelta::minutes(1));

    world.poll().await;

    assert_eq!(
        first,
        Vec::<String>::new(),
        "run 7 completed before the entry was seen"
    );
    assert_eq!(runs_seen_after(&world, earlier), [run_link(8)]);
}

#[test_log::test(tokio::test)]
async fn an_attempt_completed_while_linewright_was_stopped_is_an_event_after_the_restart() {
    let mut world = World::new().await;
    add_pipeline(
        &world,
        &pipeline_of(&[("workflow_run_completed", "workflows: [never]")]),
    )
    .await;
    world.poll().await;
    world.factory.stop().await;
    world.clock.advance(TimeDelta::minutes(10));
    complete_run(&world, 7);
    world.clock.advance(TimeDelta::minutes(10));

    world.restart(|_| {}).await;
    world.poll().await;

    assert_eq!(runs_seen_after(&world, 0), [run_link(7)]);
}

#[test_log::test(tokio::test)]
async fn an_attempt_completed_while_linewright_was_stopped_is_an_event_though_the_files_broke_meanwhile()
 {
    let mut world = World::new().await;
    add_pipeline(
        &world,
        &pipeline_of(&[("workflow_run_completed", "workflows: [never]")]),
    )
    .await;
    world.poll().await;
    world.factory.stop().await;
    world.clock.advance(TimeDelta::minutes(10));
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[(".linewright/pipeline.yaml", "on: [\n")],
            "Break the pipeline",
        )
        .await
        .unwrap();
    complete_run(&world, 7);
    world.clock.advance(TimeDelta::minutes(10));

    world.restart(|_| {}).await;
    world.poll().await;

    assert_eq!(runs_seen_after(&world, 0), [run_link(7)]);
}
