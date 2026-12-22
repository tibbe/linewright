//! A worker's session in a run continues the worker's earlier session on
//! the run's item, even one of a run that failed in its turn, and starts
//! fresh where the harness cannot continue it; a restarted stage starts its
//! new session as the interrupted one started.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::TimeDelta;
use linewright_core::database::{Database, UpgradeSettings};
use linewright_core::domain::{Number, ReviewState};
use linewright_core::harness::{SessionError, SessionRef};
use linewright_core::runs::{Outcome, RunId, Runs};
use linewright_core::session::{FreshReason, SessionOrigin};
use linewright_core::testing::*;
use serde_json::json;

/// A pipeline of one worker, `builder`, whose `implement` stage opens a
/// pull request for an issue labeled `ready-for-agent`, and answers each
/// review of a pull request.
const PIPELINE: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: implement
  - event: pull_request_review_submitted
    then: implement
stages:
  implement:
    worker: builder
    prompt: prompts/implement.md
    result: results/implement.schema.json
    can:
      create_pull_request: {}
    next:
      done: {}
";

const SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "done" }
  },
  "required": ["outcome"]
}
"#;

/// A world whose repository holds the pipeline, seen once.
async fn with_the_pipeline() -> World {
    let mut world = World::new().await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", PIPELINE),
                (".linewright/prompts/implement.md", "Build {{item}}.\n"),
                (".linewright/results/implement.schema.json", SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
}

/// The answer of an `implement` that opens a pull request where the run
/// has none.
fn opening_a_pull_request(call: &Call) -> Answer {
    let dir = &call.spec.dir;
    std::fs::write(dir.join("src/report.txt"), "streamed\n").unwrap();
    for args in [
        &["add", "-A"][..],
        &["commit", "--quiet", "-m", "Stream it"],
    ] {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    json!({
        "outcome": "done",
        "outputs": [
            { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
        ]
    })
    .into()
}

/// A world in which run 1, on an issue, opened a pull request, which is
/// given.
async fn with_a_pull_request_opened() -> (World, Number) {
    let mut world = with_the_pipeline().await;
    world
        .harness
        .on_stage("implement", |call| Ok(opening_a_pull_request(call)));
    world
        .store
        .open_issue("alice", "Stream the report", "", &["ready-for-agent"]);
    world.poll().await;
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    world
        .harness
        .on_stage("implement", |_| Ok(json!({ "outcome": "done" }).into()));
    (world, pull)
}

/// Bob reviews `pull`, and Linewright sees it.
async fn reviewed(world: &mut World, pull: Number) {
    world
        .store
        .review_as("bob", pull, ReviewState::Commented, "Why stream it?", &[])
        .await
        .unwrap();
    world.poll().await;
}

async fn runs_of(world: &World) -> Runs {
    Runs::new(
        Database::upgrade(&world.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    )
}

fn run(n: u64) -> RunId {
    RunId::new(n).unwrap()
}

/// The record of the first session of run `n`'s, as a later session
/// continues it.
async fn first_record(world: &World, n: u64) -> PathBuf {
    let recorded = runs_of(world).await.get(run(n)).await.unwrap().unwrap();
    recorded.sessions[0].dir.join("transcript.jsonl")
}

/// Where the session of `builder` in run `n` started from.
async fn origin(world: &World, n: u64) -> Option<SessionOrigin> {
    runs_of(world)
        .await
        .interrupted_origin(run(n), "builder")
        .await
        .unwrap()
}

/// The reason the session of `builder` in run `n` started fresh.
async fn fresh_reason(world: &World, n: u64) -> FreshReason {
    match origin(world, n).await {
        Some(SessionOrigin::Fresh(Some(reason))) => reason,
        other => panic!("expected a fresh session with a reason, got {other:?}"),
    }
}

#[test_log::test(tokio::test)]
async fn a_session_whose_earlier_session_the_harness_cannot_continue_starts_fresh_in_the_same_session()
 {
    let (mut world, pull) = with_a_pull_request_opened().await;
    let calls = Arc::new(AtomicUsize::new(0));
    world.harness.on_stage("implement", move |_| {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(SessionError::CannotContinue(
                "No conversation found with session ID: 0e136eb8".into(),
            ));
        }
        Ok(json!({ "outcome": "done" }).into())
    });
    let earlier = first_record(&world, 1).await;

    reviewed(&mut world, pull).await;

    let from: Vec<_> = world.harness.turns().into_iter().map(|t| t.from).collect();
    assert_eq!(from, [None, Some(SessionRef::Record(earlier)), None]);
    let recorded = runs_of(&world).await.get(run(2)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Done);
    assert_eq!(recorded.sessions.len(), 1, "{:?}", recorded.sessions);
    let reason = fresh_reason(&world, 2).await;
    assert_eq!(
        reason.to_string(),
        "the session of run 1 could not be continued: No conversation found with session ID: 0e136eb8"
    );
}

#[test_log::test(tokio::test)]
async fn a_session_continues_the_earlier_session_of_a_run_that_failed_in_its_turn() {
    let mut world = with_the_pipeline().await;
    world
        .harness
        .on_stage("implement", |_| failed_session("the harness crashed"));
    let issue = world
        .store
        .open_issue("alice", "Stream the report", "", &["ready-for-agent"]);
    world.poll().await;
    let failed = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(failed.outcome(), Outcome::Failed);
    let earlier = first_record(&world, 1).await;
    world
        .harness
        .on_stage("implement", |call| Ok(opening_a_pull_request(call)));
    world.clock.advance(TimeDelta::minutes(1));

    world.store.unlabel_as(issue, "ready-for-agent").unwrap();
    world.poll().await;
    world
        .store
        .label_as("alice", issue, "ready-for-agent")
        .unwrap();
    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(turns.len(), 2, "{turns:?}");
    assert_eq!(turns[1].from, Some(SessionRef::Record(earlier)));
    let continued = runs_of(&world).await.get(run(2)).await.unwrap().unwrap();
    assert_eq!(continued.outcome(), Outcome::Done);
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_restarted_stage_starts_its_new_session_as_the_interrupted_one_started() {
    let (mut world, pull) = with_a_pull_request_opened().await;
    let earlier = first_record(&world, 1).await;
    let held = world.harness.hold();
    held.writes("answering\n");
    world
        .store
        .review_as("bob", pull, ReviewState::Commented, "Why stream it?", &[])
        .await
        .unwrap();
    world.factory.cycle().await.unwrap();
    held.written("answering").await;
    world
        .clock
        .advance(TimeDelta::days(14) + TimeDelta::minutes(1));

    world.stop_and_restart().await;
    world.poll().await;

    let from: Vec<_> = world.harness.turns().into_iter().map(|t| t.from).collect();
    assert_eq!(
        from,
        [None, Some(SessionRef::Record(earlier))],
        "the earlier session is older than 14 days by the restart, but the new session continues it as the interrupted one did"
    );
    let recorded = runs_of(&world).await.get(run(2)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Done);
    assert_eq!(recorded.sessions.len(), 2, "{:?}", recorded.sessions);
    drop(held);
}
