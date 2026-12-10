//! The commit a wait tracks: the head that the run's own writes moved its
//! branch to in the agent stage just before the wait, though the store's
//! read of the pull request's head lags them, and otherwise the head as
//! the store shows it when the wait starts.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::TimeDelta;
use linewright_core::database::{Database, UpgradeSettings};
use linewright_core::domain::{CheckState, Number, PullState};
use linewright_core::harness::Purpose;
use linewright_core::runs::{Outcome, RunId, Runs, Standing};
use linewright_core::store::Store;
use linewright_core::store::local::{AttachRefusal, LocalStore};
use linewright_core::testing::*;
use serde_json::json;

/// An issue labeled `ready-for-agent` starts `implement`, which opens a
/// pull request; then the loop `fix-checks` waits for its checks and has
/// `fix-ci` fix them, with a comment, two rounds at most.
const FIXING: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: implement
stages:
  implement:
    worker: builder
    prompt: prompts/work.md
    result: results/done.schema.json
    can:
      create_pull_request: { draft: true }
    next:
      done:
        then: fix-checks
  fix-checks:
    loop: 2
    start: checks
    stages:
      checks:
        wait: checks
        deadline: 6h
        next:
          passed:
            then: end
          failed:
            then: fix-ci
      fix-ci:
        worker: builder
        prompt: prompts/work.md
        result: results/done.schema.json
        can:
          push_to_pull_request_branch: {}
          add_comment: {}
        next:
          done:
            then: checks
    next:
      passed: {}
";

/// As [`FIXING`], but each round has `refresh` bring the pull request's
/// branch up to date with `main` before the wait for its checks.
const REFRESHING: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: implement
stages:
  implement:
    worker: builder
    prompt: prompts/work.md
    result: results/done.schema.json
    can:
      create_pull_request: { draft: true }
    next:
      done:
        then: refreshing
  refreshing:
    loop: 2
    start: refresh
    stages:
      refresh:
        worker: builder
        prompt: prompts/work.md
        result: results/done.schema.json
        can:
          update_pull_request: {}
        next:
          done:
            then: checks
      checks:
        wait: checks
        deadline: 6h
        next:
          passed:
            then: end
          failed:
            then: refresh
    next:
      passed: {}
";

/// `implement` opens a pull request, whose checks are waited for, and then
/// whether its merge is allowed.
const TWO_WAITS: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: implement
stages:
  implement:
    worker: builder
    prompt: prompts/work.md
    result: results/done.schema.json
    can:
      create_pull_request: { draft: false }
    next:
      done:
        then: checks
  checks:
    wait: checks
    deadline: 6h
    next:
      passed:
        then: mergeable
      failed:
        then: end
  mergeable:
    wait: merge-allowed
    deadline: 2h
    next:
      allowed:
        then: end
      behind:
        then: end
";

/// `implement` opens a draft pull request, which `ready` marks ready for
/// review before the wait for its checks.
const READYING: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: implement
stages:
  implement:
    worker: builder
    prompt: prompts/work.md
    result: results/done.schema.json
    can:
      create_pull_request: { draft: true }
    next:
      done:
        then: ready
  ready:
    worker: builder
    prompt: prompts/work.md
    result: results/done.schema.json
    can:
      mark_pull_request_as_ready_for_review: {}
    next:
      done:
        then: checks
  checks:
    wait: checks
    deadline: 6h
    next:
      passed:
        then: end
      failed:
        then: end
";

const DONE_SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "done" }
  },
  "required": ["outcome"]
}
"#;

/// A world whose repository holds `pipeline`, seen once, where `implement`
/// opens a pull request.
async fn world_with(pipeline: &str) -> World {
    let mut world = World::new().await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", pipeline),
                (".linewright/prompts/work.md", "Work on it.\n\n{{item}}\n"),
                (".linewright/results/done.schema.json", DONE_SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.harness.on_stage("implement", |call| {
        commit_in(&call.spec.dir, &[("report.txt", "built\n")], "Build it");
        Ok(json!({
            "outcome": "done",
            "outputs": [{ "type": "create_pull_request", "title": "Build it", "body": "Built." }]
        })
        .into())
    });
    world
}

/// Starts the run 1 on a new issue, and gives its pull request once it
/// waits.
async fn started(world: &mut World) -> Number {
    world
        .store
        .open_issue("alice", "Build the report", "Please.", &["ready-for-agent"]);
    world.poll().await;
    the_pull(&world.store)
}

/// The one pull request in `store`.
fn the_pull(store: &LocalStore) -> Number {
    let [pull] = store.pulls()[..] else {
        panic!("one pull request: {:?}", store.pulls());
    };
    pull
}

async fn runs_of(world: &World) -> Runs {
    Runs::new(
        Database::upgrade(&world.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    )
}

fn run_1() -> RunId {
    RunId::new(1).unwrap()
}

async fn outcome(world: &World) -> Outcome {
    runs_of(world)
        .await
        .get(run_1())
        .await
        .unwrap()
        .unwrap()
        .outcome()
}

/// The stage that run 1 waits at, and the commit its wait tracks.
async fn waits_on(world: &World) -> (String, String) {
    let in_flight = runs_of(world).await.in_flight().await.unwrap();
    let run = in_flight
        .iter()
        .find(|run| run.id == run_1())
        .expect("run 1 in flight");
    let (_, position, _) = run.at.as_ref().expect("run 1 is at a stage");
    let Standing::Waiting(commit) = &position.standing else {
        panic!("run 1 waits: {:?}", position.standing);
    };
    (position.stage.clone(), commit.as_str().to_string())
}

/// The head of the branch of `pull` in the store.
async fn branch_head(world: &World, pull: Number) -> String {
    world.store.pull(pull).await.unwrap().head_sha
}

/// The head of `main` in the store: a commit that no read of a pull
/// request's head shows unless it lags.
async fn main_head(world: &World) -> String {
    world.store.heads(&["main".into()]).await.unwrap()["main"]
        .as_str()
        .to_string()
}

async fn set_checks(world: &World, pull: Number, state: CheckState) {
    world
        .store
        .set_checks(pull, vec![check("test", state, "")])
        .await
        .unwrap();
}

#[test_log::test(tokio::test)]
async fn a_wait_after_the_runs_push_tracks_the_commit_pushed_though_the_read_of_the_head_lags_it() {
    let mut world = world_with(FIXING).await;
    world.harness.on_stage("fix-ci", |call| {
        commit_in(&call.spec.dir, &[("report.txt", "fixed\n")], "Fix it");
        Ok(
            json!({ "outcome": "done", "outputs": [{ "type": "push_to_pull_request_branch" }] })
                .into(),
        )
    });
    let pull = started(&mut world).await;
    let before = branch_head(&world, pull).await;
    world.store.lag_pull_head(pull, &before);

    world.clock.advance(TimeDelta::minutes(1));
    set_checks(&world, pull, CheckState::Failed).await;
    world.poll().await;

    let pushed = branch_head(&world, pull).await;
    assert_ne!(pushed, before, "fix-ci pushed");
    assert_eq!(waits_on(&world).await, ("checks".into(), pushed));

    world.clock.advance(TimeDelta::minutes(1));
    set_checks(&world, pull, CheckState::Passed).await;
    world.poll().await;
    assert_eq!(outcome(&world).await, Outcome::Done);
}

#[test_log::test(tokio::test)]
async fn a_wait_after_a_push_whose_result_was_sent_back_and_made_again_tracks_the_commit_pushed() {
    let mut world = world_with(FIXING).await;
    let calls = AtomicUsize::new(0);
    world.harness.on_stage("fix-ci", move |call| {
        let comment = match calls.fetch_add(1, Ordering::SeqCst) {
            0 => {
                commit_in(&call.spec.dir, &[("report.txt", "fixed\n")], "Fix it");
                std::fs::create_dir_all(&call.spec.attachments).unwrap();
                let notes = call.spec.attachments.join("notes.txt");
                std::fs::write(&notes, "Notes.\n").unwrap();
                format!("See [the notes](file://{}).", notes.display())
            }
            _ => "Fixed.".to_string(),
        };
        Ok(json!({
            "outcome": "done",
            "outputs": [
                { "type": "push_to_pull_request_branch" },
                { "type": "add_comment", "body": comment }
            ]
        })
        .into())
    });
    let pull = started(&mut world).await;
    let before = branch_head(&world, pull).await;
    world.store.lag_pull_head(pull, &before);

    world.clock.advance(TimeDelta::minutes(1));
    set_checks(&world, pull, CheckState::Failed).await;
    world.poll().await;

    let fix_ci = world
        .harness
        .turns()
        .into_iter()
        .filter(|turn| turn.purpose == Purpose::Stage("fix-ci".into()))
        .count();
    assert_eq!(fix_ci, 2, "fix-ci's result went back to it once");
    let pushed = branch_head(&world, pull).await;
    assert_ne!(pushed, before, "fix-ci pushed");
    assert_eq!(waits_on(&world).await, ("checks".into(), pushed));
}

#[test_log::test(tokio::test)]
async fn a_wait_after_an_update_of_the_branch_that_the_clone_does_not_follow_tracks_the_head_it_moved_to()
 {
    let mut world = world_with(REFRESHING).await;
    world.harness.on_stage("refresh", |call| {
        commit_in(&call.spec.dir, &[("report.txt", call.session)], "Rework it");
        Ok(json!({
            "outcome": "done",
            "outputs": [{ "type": "update_pull_request", "update_branch": true }]
        })
        .into())
    });
    let pull = started(&mut world).await;
    let before = branch_head(&world, pull).await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[("CHANGELOG.md", "1.0\n")],
            "Release",
        )
        .await
        .unwrap();
    world.store.lag_pull_head(pull, &before);

    world.clock.advance(TimeDelta::minutes(1));
    set_checks(&world, pull, CheckState::Failed).await;
    world.poll().await;

    let updated = branch_head(&world, pull).await;
    assert_ne!(updated, before, "refresh updated the branch");
    assert_eq!(waits_on(&world).await, ("checks".into(), updated));
}

#[test_log::test(tokio::test)]
async fn a_wait_after_a_stage_that_found_the_branch_up_to_date_reads_the_head_though_an_earlier_stage_pushed()
 {
    let mut world = world_with(REFRESHING).await;
    let store = Arc::clone(&world.store);
    let lagging = main_head(&world).await;
    let shown = lagging.clone();
    world.harness.on_stage("refresh", move |_| {
        store.lag_pull_head(the_pull(&store), &shown);
        Ok(json!({
            "outcome": "done",
            "outputs": [{ "type": "update_pull_request", "update_branch": true }]
        })
        .into())
    });

    started(&mut world).await;

    assert_eq!(waits_on(&world).await, ("checks".into(), lagging));
}

#[test_log::test(tokio::test)]
async fn a_wait_after_a_stage_that_marked_the_pull_request_ready_reads_the_head() {
    let mut world = world_with(READYING).await;
    let store = Arc::clone(&world.store);
    let lagging = main_head(&world).await;
    let shown = lagging.clone();
    world.harness.on_stage("ready", move |_| {
        store.lag_pull_head(the_pull(&store), &shown);
        Ok(json!({
            "outcome": "done",
            "outputs": [{ "type": "mark_pull_request_as_ready_for_review", "reason": "Built." }]
        })
        .into())
    });

    let pull = started(&mut world).await;

    assert_eq!(
        world.store.pull(pull).await.unwrap().state,
        PullState::Open { draft: false },
        "ready marked it"
    );
    assert_eq!(waits_on(&world).await, ("checks".into(), lagging));
}

#[test_log::test(tokio::test)]
async fn a_wait_after_a_wait_reads_the_head() {
    let mut world = world_with(TWO_WAITS).await;
    let pull = started(&mut world).await;
    let lagging = main_head(&world).await;
    world.store.lag_pull_head(pull, &lagging);

    world.clock.advance(TimeDelta::minutes(1));
    set_checks(&world, pull, CheckState::Passed).await;
    world.poll().await;

    assert_eq!(waits_on(&world).await, ("mergeable".into(), lagging));
}

#[test_log::test(tokio::test)]
async fn a_resumed_wait_reads_the_head() {
    let mut world = world_with(TWO_WAITS).await;
    let pull = started(&mut world).await;
    world.clock.advance(TimeDelta::hours(6));
    world.poll().await;
    assert_eq!(outcome(&world).await, Outcome::Failed);
    let lagging = main_head(&world).await;
    world.store.lag_pull_head(pull, &lagging);

    world.clock.advance(TimeDelta::minutes(1));
    world.factory.resume(run_1()).await.unwrap();
    world.poll().await;

    assert_eq!(waits_on(&world).await, ("checks".into(), lagging));
}

#[test_log::test(tokio::test)]
async fn a_wait_of_a_run_resumed_after_its_push_reads_the_head_that_someone_pushed_since() {
    let mut world = world_with(FIXING).await;
    world.harness.on_stage("fix-ci", |call| {
        commit_in(&call.spec.dir, &[("report.txt", "fixed\n")], "Fix it");
        std::fs::create_dir_all(&call.spec.attachments).unwrap();
        let shot = call.spec.attachments.join("shot.png");
        std::fs::write(&shot, b"\x89PNG").unwrap();
        Ok(json!({
            "outcome": "done",
            "outputs": [
                { "type": "push_to_pull_request_branch" },
                { "type": "add_comment", "body": format!("![the fix](file://{})", shot.display()) }
            ]
        })
        .into())
    });
    let pull = started(&mut world).await;
    world
        .store
        .refuse_attachments(AttachRefusal::Token("no write access".into()));
    world.clock.advance(TimeDelta::minutes(1));
    set_checks(&world, pull, CheckState::Failed).await;
    world.poll().await;
    assert_eq!(outcome(&world).await, Outcome::Failed);
    let pushed = branch_head(&world, pull).await;

    let branch = world.store.pull(pull).await.unwrap().head_ref;
    let theirs = world
        .store
        .commit(
            "bob",
            &branch,
            &[("report.txt", "bob's\n")],
            "Fix it better",
        )
        .await
        .unwrap();
    world.store.accept_attachments();
    world.clock.advance(TimeDelta::minutes(1));
    world.factory.resume(run_1()).await.unwrap();
    world.poll().await;

    assert_ne!(theirs, pushed);
    assert_eq!(waits_on(&world).await, ("checks".into(), theirs));
}
