//! Waits, loops and runs without an item, run: a run that waits holds no
//! clone, no place under `max-runs` and not its item, and goes on as the
//! store's checks say, a later wait on its pull request cancels it, a loop
//! that runs out of rounds and a wait past its deadline fail the run, and
//! schedules and workflow runs start runs without an item, one at a time.

use std::path::Path;
use std::process::Command;

use chrono::TimeDelta;
use linewright_core::checks::{Check, JobId, NonBlank, Reporter, WorkflowId};
use linewright_core::clock::Clock;
use linewright_core::database::{Database, UpgradeSettings};
use linewright_core::domain::{
    CheckState, IssueCloseReason, Login, Mergeability, Number, Required, Requirement, ReviewState,
};
use linewright_core::harness::{Purpose, SessionRef};
use linewright_core::runs::{Outcome, RunId, Runs};
use linewright_core::store::Store;
use linewright_core::store::local::CheckRecord;
use linewright_core::testing::*;
use linewright_core::webhook::{Ci, Delivered};
use linewright_core::workflow_run::{
    AttemptConclusion, AttemptId, CompletedAttempt, Conclusion, WorkflowRunId,
};
use serde_json::json;

/// A pipeline of one worker, `builder`: an issue labeled
/// `ready-for-agent` starts `implement`, which opens a pull request; then
/// the loop `fix-checks` waits for its checks and has `fix-ci` fix them, two
/// rounds at most. A review of the pull request starts `rework` once the
/// run that holds it lets go of it.
const PIPELINE: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: implement
  - event: pull_request_review_submitted
    then: rework
stages:
  implement:
    worker: builder
    prompt: prompts/implement.md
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
        prompt: prompts/fix-ci.md
        result: results/done.schema.json
        can:
          push_to_pull_request_branch: {}
        next:
          done:
            then: checks
    next:
      passed: {}
  rework:
    worker: builder
    prompt: prompts/rework.md
    result: results/done.schema.json
    can:
      push_to_pull_request_branch: {}
    next:
      done: {}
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

/// Commits `pipeline` to `main` as the pipeline file, with the prompts and
/// schema of [`PIPELINE`] and the files of `more`, each a path and a text.
async fn commit_pipeline(world: &World, pipeline: &str, more: &[(&str, &str)]) {
    let mut files = vec![
        (".linewright/pipeline.yaml", pipeline),
        (
            ".linewright/prompts/implement.md",
            "Build it.\n\n{{item}}\n",
        ),
        (
            ".linewright/prompts/fix-ci.md",
            "Fix the checks.\n\n{{item}}\n",
        ),
        (
            ".linewright/prompts/rework.md",
            "Address the feedback.\n\n{{event}}\n",
        ),
        (".linewright/results/done.schema.json", DONE_SCHEMA),
    ];
    files.extend_from_slice(more);
    world
        .store
        .commit("maintainer", "main", &files, "Add the pipeline")
        .await
        .unwrap();
}

/// A world whose repository holds `pipeline` and `more`, as
/// [`commit_pipeline`] commits them, seen once, with `max_runs`.
async fn with(pipeline: &str, more: &[(&str, &str)], max_runs: usize) -> World {
    let mut world = World::with(|config| config.max_runs = max_runs).await;
    commit_pipeline(&world, pipeline, more).await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
}

/// Commits a change in the clone at `dir`, writing `text` to a file.
fn commit_in(dir: &Path, text: &str) {
    std::fs::write(dir.join("src/report.txt"), text).unwrap();
    for args in [
        &["add", "-A"][..],
        &["commit", "--quiet", "--allow-empty", "-m", text.trim()],
    ] {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

/// Has `implement` open a pull request, and `fix-ci` and `rework` push a
/// fix.
fn scripted(world: &World) {
    world.harness.on_stage("implement", |call| {
        commit_in(&call.spec.dir, "built\n");
        Ok(json!({
            "outcome": "done",
            "outputs": [{ "type": "create_pull_request", "title": "Build it", "body": "Built." }]
        })
        .into())
    });
    world.harness.on_stage("fix-ci", |call| {
        commit_in(&call.spec.dir, "fixed\n");
        Ok(
            json!({ "outcome": "done", "outputs": [{ "type": "push_to_pull_request_branch" }] })
                .into(),
        )
    });
    world.harness.on_stage("rework", |call| {
        commit_in(&call.spec.dir, "reworked\n");
        Ok(
            json!({ "outcome": "done", "outputs": [{ "type": "push_to_pull_request_branch" }] })
                .into(),
        )
    });
}

fn ask_for_work(world: &World, title: &str) -> Number {
    world
        .store
        .open_issue("alice", title, "Please.", &["ready-for-agent"])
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

/// Run `n`, as the record keeps it.
async fn recorded(world: &World, n: u64) -> linewright_core::runs::Recorded {
    runs_of(world).await.get(run(n)).await.unwrap().unwrap()
}

/// The one pull request in the store.
fn the_pull(world: &World) -> Number {
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    pull
}

/// The stages that run `n` came to, with their rounds and outcomes.
async fn stages_of(world: &World, n: u64) -> Vec<(String, u32, Option<String>)> {
    runs_of(world)
        .await
        .get(run(n))
        .await
        .unwrap()
        .unwrap()
        .stages
        .leaves()
        .map(|s| (s.stage.clone(), s.round.get(), s.outcome.clone()))
        .collect()
}

/// The visits of run `n`, groups' among them, as its tree's rows: each
/// with its depth, its stage, its round and its outcome.
async fn tree_of(world: &World, n: u64) -> Vec<(usize, String, u32, Option<String>)> {
    recorded(world, n)
        .await
        .stages
        .rows()
        .map(|(depth, s)| (depth, s.stage.clone(), s.round.get(), s.outcome.clone()))
        .collect()
}

fn row(
    depth: usize,
    name: &str,
    round: u32,
    outcome: Option<&str>,
) -> (usize, String, u32, Option<String>) {
    (depth, name.into(), round, outcome.map(Into::into))
}

/// The record of the loop `fix-checks` of [`PIPELINE`], done in two rounds
/// once the checks failed once and then passed.
fn two_rounds_passed() -> Vec<(usize, String, u32, Option<String>)> {
    vec![
        row(0, "implement", 1, Some("done")),
        row(0, "fix-checks", 1, Some("passed")),
        row(1, "checks", 1, Some("failed")),
        row(1, "fix-ci", 1, Some("done")),
        row(1, "checks", 2, Some("passed")),
    ]
}

fn stage(name: &str, round: u32, outcome: Option<&str>) -> (String, u32, Option<String>) {
    (name.into(), round, outcome.map(Into::into))
}

/// The names of the directories under the work directory's `clones`.
async fn clone_dirs(world: &World) -> Vec<String> {
    world.factory.winding_up().wait().await;
    let mut names: Vec<String> = std::fs::read_dir(world.work_dir.join("clones"))
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap())
                .filter(|entry| entry.file_type().unwrap().is_dir())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn purposes(world: &World) -> Vec<String> {
    world
        .harness
        .turns()
        .into_iter()
        .map(|t| match t.purpose {
            Purpose::Stage(stage) => stage,
            Purpose::Scorer => "scorer".into(),
        })
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_run_waits_for_checks_without_a_clone_or_a_place_has_them_fixed_and_ends_once_they_pass()
{
    let mut world = with(PIPELINE, &[], 1).await;
    scripted(&world);
    let issue = ask_for_work(&world, "Build the report");

    world.poll().await;

    let pull = the_pull(&world);
    let the_run = recorded(&world, 1).await;
    assert_eq!(the_run.outcome(), Outcome::Waiting);
    assert_eq!(
        clone_dirs(&world).await,
        Vec::<String>::new(),
        "no clone while it waits"
    );

    let other = ask_for_work(&world, "Build another report");
    world.poll().await;
    let second = recorded(&world, 2).await;
    assert_eq!(
        second.item_number(),
        Some(other),
        "the waiting run holds no place under max-runs"
    );
    assert_eq!(second.outcome(), Outcome::Waiting);

    world.clock.advance(TimeDelta::minutes(1));
    fail_checks(&world, pull).await;
    world.poll().await;

    assert_eq!(
        stages_of(&world, 1).await,
        [
            stage("implement", 1, Some("done")),
            stage("checks", 1, Some("failed")),
            stage("fix-ci", 1, Some("done")),
            stage("checks", 2, None),
        ]
    );
    let turns = world.harness.turns();
    let fix = turns
        .iter()
        .find(|t| t.purpose == Purpose::Stage("fix-ci".into()))
        .expect("fix-ci worked");
    let Some(SessionRef::Id(_)) = &fix.from else {
        panic!("fix-ci goes on in the worker's session: {:?}", fix.from);
    };
    assert_eq!(
        clone_dirs(&world).await,
        Vec::<String>::new(),
        "the new clone is gone again"
    );

    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .set_checks(pull, vec![check("test", CheckState::Passed, "ok")])
        .await
        .unwrap();
    world.poll().await;

    let ended = recorded(&world, 1).await;
    assert_eq!(ended.outcome(), Outcome::Done);
    assert_eq!(
        tree_of(&world, 1).await,
        two_rounds_passed(),
        "one visit of the loop, which ends with the outcome that ended it, holds both rounds"
    );
    assert!(
        !world
            .issue(issue)
            .assignees
            .contains(&Login::new(LINEWRIGHT)),
        "Linewright lets go once the run is done"
    );
}

#[test_log::test(tokio::test)]
async fn a_check_run_delivered_for_the_commit_a_run_waits_on_ends_that_wait_alone() {
    let mut world = with(PIPELINE, &[], 2).await;
    scripted(&world);
    let built = std::sync::atomic::AtomicUsize::new(0);
    world.harness.on_stage("implement", move |call| {
        let n = built.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        commit_in(&call.spec.dir, &format!("built {n}\n"));
        Ok(json!({
            "outcome": "done",
            "outputs": [{ "type": "create_pull_request", "title": "Build it", "body": "Built." }]
        })
        .into())
    });
    ask_for_work(&world, "Build the report");
    ask_for_work(&world, "Build another report");
    world.poll().await;
    let pulls = world.store.pulls();
    assert_eq!(pulls.len(), 2, "{pulls:?}");
    world.clock.advance(TimeDelta::minutes(1));
    for pull in pulls {
        world
            .store
            .set_checks(pull, vec![check("test", CheckState::Passed, "ok")])
            .await
            .unwrap();
    }
    let first = recorded(&world, 1)
        .await
        .pull
        .expect("run 1 opened a pull request");
    let head = world.store.pull_read(first).await.head_sha;

    world.deliver(Delivered::Ci(Ci::Commit(head))).await;

    let outcomes = [
        recorded(&world, 1).await.outcome(),
        recorded(&world, 2).await.outcome(),
    ];
    assert_eq!(
        outcomes,
        [Outcome::Done, Outcome::Waiting],
        "the second run's checks passed too, but no delivery named its commit"
    );
}

/// Has the checks on `pull` fail.
async fn fail_checks(world: &World, pull: Number) {
    world
        .store
        .set_checks(pull, vec![check("test", CheckState::Failed, "1 failed")])
        .await
        .unwrap();
}

#[test_log::test(tokio::test)]
async fn a_loop_that_runs_out_of_rounds_fails_the_run_on_its_item() {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    let issue = ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);

    for _ in 0..2 {
        world.clock.advance(TimeDelta::minutes(1));
        fail_checks(&world, pull).await;
        world.poll().await;
    }

    assert_eq!(purposes(&world), ["implement", "fix-ci", "fix-ci"]);
    let the_run = recorded(&world, 1).await;
    assert_eq!(the_run.outcome(), Outcome::Failed);
    let reason = "the loop `fix-checks` did not end in 2 rounds";
    assert_eq!(the_run.state.reason(), Some(reason));
    assert_eq!(
        last_comment(&world.issue(issue)),
        format!("The run failed: {reason}.")
    );
    let open = the_run
        .stages
        .rows()
        .find(|(_, visit)| visit.stage == "fix-checks")
        .map(|(_, visit)| (visit.outcome.clone(), visit.ended_at))
        .expect("the loop's visit");
    assert_eq!(open, (None, None), "the failed run leaves the loop open");
}

#[test_log::test(tokio::test)]
async fn a_run_resumed_in_a_loop_goes_on_in_the_same_visit_of_it_counting_rounds_from_the_first() {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    for _ in 0..2 {
        world.clock.advance(TimeDelta::minutes(1));
        fail_checks(&world, pull).await;
        world.poll().await;
    }
    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Failed);

    world.clock.advance(TimeDelta::minutes(1));
    world.factory.resume(run(1)).await.unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .set_checks(pull, vec![check("test", CheckState::Passed, "ok")])
        .await
        .unwrap();
    world.poll().await;

    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Done);
    assert_eq!(
        tree_of(&world, 1).await,
        [
            row(0, "implement", 1, Some("done")),
            row(0, "fix-checks", 1, Some("passed")),
            row(1, "checks", 1, Some("failed")),
            row(1, "fix-ci", 1, Some("done")),
            row(1, "checks", 2, Some("failed")),
            row(1, "fix-ci", 2, Some("done")),
            row(1, "checks", 2, Some("passed")),
        ]
    );
}

/// A run in flight in a loop of a release before the syntax of groups, as
/// the database of that release kept its pipeline file, with the loop's
/// `then`, is taken up after the upgrade and goes on to its end.
#[test_log::test(tokio::test)]
async fn a_run_in_a_loop_of_a_pipeline_file_kept_with_a_loops_then_goes_on_after_the_upgrade() {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    world.clock.advance(TimeDelta::minutes(1));
    fail_checks(&world, pull).await;
    world.poll().await;
    let earlier = PIPELINE.replace(
        "    next:\n      passed: {}\n  rework:",
        "    then: end\n  rework:",
    );
    assert_ne!(earlier, PIPELINE);

    let mut world = world
        .restart_changed(async |work_dir| kept_in_earlier_syntax(work_dir, &earlier).await)
        .await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .set_checks(pull, vec![check("test", CheckState::Passed, "ok")])
        .await
        .unwrap();
    world.poll().await;

    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Done);
    assert_eq!(tree_of(&world, 1).await, two_rounds_passed());
}

#[test_log::test(tokio::test)]
async fn a_run_records_its_input_as_it_enters_a_loop_with_the_sessions_of_the_loops_workers() {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    ask_for_work(&world, "Build the report");

    world.poll().await;

    let runs = runs_of(&world).await;
    let the_run = runs.get(run(1)).await.unwrap().unwrap();
    let (visit, _) = the_run
        .stages
        .first("fix-checks")
        .expect("the run entered the loop");
    let input = runs
        .read_stage_input(run(1), visit)
        .await
        .unwrap()
        .expect("input recorded as the run entered the loop");
    let workers: Vec<&str> = input
        .sessions
        .iter()
        .map(|session| session.worker.as_str())
        .collect();
    assert_eq!(workers, ["builder"]);
    assert!(input.sessions[0].bytes > 0, "{:?}", input.sessions);
}

#[test_log::test(tokio::test)]
async fn a_wait_for_checks_past_its_deadline_fails_the_run_naming_the_checks_still_running() {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    let issue = ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    world
        .store
        .set_checks(
            pull,
            vec![
                check("lint", CheckState::Passed, "ok"),
                check("test", CheckState::Running, ""),
                check("build", CheckState::Running, ""),
            ],
        )
        .await
        .unwrap();
    world.clock.advance(TimeDelta::hours(5));
    world.poll().await;
    assert_eq!(
        runs_of(&world)
            .await
            .get(run(1))
            .await
            .unwrap()
            .unwrap()
            .outcome(),
        Outcome::Waiting
    );

    world.clock.advance(TimeDelta::hours(1));
    world.poll().await;

    let the_run = recorded(&world, 1).await;
    assert_eq!(the_run.outcome(), Outcome::Failed);
    let reason = "the checks did not finish within 6h: `build`, `test`";
    assert_eq!(the_run.state.reason(), Some(reason));
    let issue_now = world.issue(issue);
    assert_eq!(
        last_comment(&issue_now),
        format!("The run failed: {reason}.")
    );
    assert!(labels(&issue_now).contains(&"ready-for-human"));
}

#[test_log::test(tokio::test)]
async fn a_wait_whose_read_of_github_fails_past_its_deadline_fails_the_run_with_the_request() {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    ask_for_work(&world, "Build the report");
    world.poll().await;
    world.store.fail_pull_reads("502 Bad Gateway");

    world.clock.advance(TimeDelta::hours(6));
    world.poll().await;

    let the_run = recorded(&world, 1).await;
    assert_eq!(the_run.outcome(), Outcome::Failed);
    assert_eq!(
        the_run.state.reason(),
        Some("the request to GitHub failed: 502 Bad Gateway")
    );
}

#[test_log::test(tokio::test)]
async fn a_review_on_a_waiting_runs_pull_request_starts_the_feedbacks_run_at_once_and_leaves_the_waiting_run_be()
 {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    world.clock.advance(TimeDelta::minutes(1));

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
    world.poll().await;

    let runs = runs_of(&world).await;
    let first = runs.get(run(1)).await.unwrap().unwrap();
    assert_eq!(first.outcome(), Outcome::Waiting);
    let second = runs.get(run(2)).await.unwrap().unwrap();
    assert_eq!(second.item_number(), Some(pull));
    assert_eq!(
        second.started_by.event_name(),
        Some("pull_request_review_submitted")
    );
    assert_eq!(
        second
            .stages
            .leaves()
            .map(|s| (s.stage.as_str(), s.outcome.as_deref()))
            .collect::<Vec<_>>(),
        [("rework", Some("done"))]
    );
    assert_eq!(purposes(&world), ["implement", "rework"]);
    assert!(
        assigned(&world, pull),
        "the waiting run is still on the pull request"
    );
}

/// A pipeline whose `implement` opens a draft pull request and waits for
/// its merge to be allowed, and in which a conflict on a pull request starts
/// `update`, which pushes and waits for the same.
const CONFLICTING: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: implement
  - event: pull_request_conflicted
    then: update
stages:
  implement:
    worker: builder
    prompt: prompts/implement.md
    result: results/done.schema.json
    can:
      create_pull_request: { draft: true }
    next:
      done:
        then: mergeable
  update:
    worker: builder
    prompt: prompts/update.md
    result: results/done.schema.json
    can:
      push_to_pull_request_branch: {}
    next:
      done:
        then: mergeable
  mergeable:
    wait: merge-allowed
    deadline: 2h
    next:
      allowed:
        then: end
      behind:
        then: end
";

/// Whether Linewright is assigned to the pull request `pull`.
fn assigned(world: &World, pull: Number) -> bool {
    world
        .store
        .pull_assignees(pull)
        .contains(&Login::new(LINEWRIGHT))
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_conflict_on_a_pull_request_that_a_run_waits_on_starts_its_update_at_once_whose_wait_cancels_the_first()
 {
    let mut world = World::new().await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", CONFLICTING),
                (
                    ".linewright/prompts/implement.md",
                    "Build it.\n\n{{item}}\n",
                ),
                (".linewright/prompts/update.md", "Update it.\n\n{{item}}\n"),
                (".linewright/results/done.schema.json", DONE_SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    scripted(&world);
    let (mut updating, update_post) = gate();
    world.harness.on_stage("update", move |call| {
        update_post.wait();
        for args in [
            &["fetch", "--quiet", "origin", "main"][..],
            &["merge", "--quiet", "--no-edit", "-X", "ours", "FETCH_HEAD"],
        ] {
            let status = Command::new("git")
                .arg("-C")
                .arg(&call.spec.dir)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        }
        Ok(
            json!({ "outcome": "done", "outputs": [{ "type": "push_to_pull_request_branch" }] })
                .into(),
        )
    });
    let issue = ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Waiting);
    assert!(assigned(&world, pull));

    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[("src/report.txt", "reported elsewhere\n")],
            "Report elsewhere",
        )
        .await
        .unwrap();
    world.factory.cycle().await.unwrap();
    updating.begun().await;

    let second = recorded(&world, 2).await;
    assert_eq!(
        second.started_by.event_name(),
        Some("pull_request_conflicted")
    );
    assert_eq!(second.item_number(), Some(pull));
    assert_eq!(
        recorded(&world, 1).await.outcome(),
        Outcome::Waiting,
        "the update starts at once beside the waiting run"
    );
    assert!(assigned(&world, pull));

    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[("src/report.txt", "built\n")],
            "Report as the pull request does",
        )
        .await
        .unwrap();
    world.store.mark_ready_as("alice", pull).unwrap();
    world.factory.cycle().await.unwrap();

    assert!(
        matches!(
            Store::pull(&*world.store, pull).await.unwrap().mergeability,
            Mergeability::Clean | Mergeability::Behind
        ),
        "the first run's wait for the merge to be allowed has ended"
    );
    assert_eq!(
        stages_of(&world, 1).await,
        [
            stage("implement", 1, Some("done")),
            stage("mergeable", 1, None)
        ],
        "the first run's wait ended, but the update holds the pull request"
    );

    world.store.block_merge(pull, vec![Requirement::Approval]);
    updating.release();
    assert!(world.factory.next_run_end().await);

    assert_eq!(recorded(&world, 2).await.outcome(), Outcome::Waiting);
    assert_eq!(
        recorded(&world, 1).await.outcome(),
        Outcome::Cancelled,
        "the update's wait cancels the first run's"
    );
    assert_eq!(
        stages_of(&world, 1).await,
        [
            stage("implement", 1, Some("done")),
            stage("mergeable", 1, None)
        ],
        "the first run never went on"
    );
    assert!(
        assigned(&world, pull),
        "the update waits on the pull request"
    );
    assert!(
        !world
            .issue(issue)
            .assignees
            .contains(&Login::new(LINEWRIGHT)),
        "no run is on the issue"
    );

    world.clock.advance(TimeDelta::minutes(1));
    world.poll().await;

    assert_eq!(purposes(&world), ["implement", "update"]);
    assert_eq!(recorded(&world, 2).await.outcome(), Outcome::Waiting);
    assert!(assigned(&world, pull));
}

const SWEEP_SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": { "outcome": { "const": "swept" } },
  "required": ["outcome"]
}
"#;

/// A pipeline whose runs have no item: a schedule every Monday at 06:00, and
/// a failed workflow run of `CI`, each start `sweep`.
const SWEEPING: &str = "\
workers:
  sweeper: {}
on:
  - event: cron_fired
    schedule:
      cron: \"0 6 * * 1\"
    then: sweep
  - event: workflow_run_completed
    filter:
      workflows: [CI]
    then: sweep
stages:
  sweep:
    worker: sweeper
    prompt: prompts/sweep.md
    result: results/sweep.schema.json
    next:
      swept:
        then: end
";

const SWEEP_FILES: &[(&str, &str)] = &[
    (
        ".linewright/prompts/sweep.md",
        "Sweep.\n\nITEM {{item}}\n\nEVENT {{event}}\n",
    ),
    (".linewright/results/sweep.schema.json", SWEEP_SCHEMA),
];

/// A world whose pipeline is [`SWEEPING`], seen once.
async fn sweeping() -> World {
    let mut world = World::new().await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[&[(".linewright/pipeline.yaml", SWEEPING)], SWEEP_FILES].concat(),
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
}

#[test_log::test(tokio::test)]
async fn a_schedule_missed_while_linewright_was_down_starts_one_run_without_an_item() {
    let mut world = sweeping().await;
    world
        .harness
        .on_stage("sweep", |_| Ok(json!({ "outcome": "swept" }).into()));
    world.poll().await;
    assert_eq!(
        purposes(&world),
        Vec::<String>::new(),
        "a new schedule starts nothing"
    );

    world.factory.stop().await;
    world.clock.advance(TimeDelta::days(20));
    world.restart(|_| {}).await;
    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(
        turns.len(),
        1,
        "one run however many Mondays passed: {turns:?}"
    );
    assert!(turns[0].prompt.contains("ITEM {}\n"), "{}", turns[0].prompt);
    assert!(
        turns[0].prompt.contains("\"event\": \"cron_fired\""),
        "{}",
        turns[0].prompt
    );
    let the_run = recorded(&world, 1).await;
    assert_eq!(the_run.item, None);
    assert_eq!(the_run.outcome(), Outcome::Done);

    world.clock.advance(TimeDelta::hours(1));
    world.poll().await;
    assert_eq!(
        world.harness.turns().len(),
        1,
        "the schedule's last time is kept"
    );
}

/// The first attempt of the `CI` workflow run `run`, failed at `at`.
fn ci_failed(run: u64, at: linewright_core::domain::Timestamp) -> CompletedAttempt {
    CompletedAttempt {
        id: AttemptId {
            run: WorkflowRunId(run),
            attempt: std::num::NonZeroU32::MIN,
        },
        workflow: "CI".into(),
        run_created_at: at - TimeDelta::minutes(5),
        completed_at: at,
        conclusion: AttemptConclusion::Known(Conclusion::Failure),
        branch: Some("main".into()),
        commit: "5ff00348cb5a392276a772be09ca518186fc4e3e".into(),
        link: format!("https://github.com/acme/widgets/actions/runs/{run}/attempts/1"),
        actor: Login::new("alice"),
        pulls: vec![],
    }
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn two_workflow_runs_that_complete_start_their_runs_without_an_item_one_after_the_other() {
    let mut world = sweeping().await;
    let (mut gate, post) = gate();
    let post = std::sync::Arc::new(post);
    let held = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    world.harness.on_stage("sweep", move |_| {
        if held.swap(false, std::sync::atomic::Ordering::SeqCst) {
            post.wait();
        }
        Ok(json!({ "outcome": "swept" }).into())
    });
    let now = world.clock.now();
    world.store.complete_attempt(ci_failed(1, now));
    world
        .store
        .complete_attempt(ci_failed(2, now + TimeDelta::seconds(30)));
    world.clock.advance(TimeDelta::minutes(1));

    world.factory.cycle().await.unwrap();
    gate.begun().await;

    let runs = runs_of(&world).await;
    assert!(
        runs.get(run(2)).await.unwrap().is_none(),
        "the second waits while the first is in flight"
    );

    gate.release();
    world.factory.settle().await;

    let first = runs.get(run(1)).await.unwrap().unwrap();
    let second = runs.get(run(2)).await.unwrap().unwrap();
    let link = |run: &linewright_core::runs::Recorded| run.started_by.event["url"].clone();
    assert_eq!(
        (link(&first), link(&second)),
        (
            json!("https://github.com/acme/widgets/actions/runs/1/attempts/1"),
            json!("https://github.com/acme/widgets/actions/runs/2/attempts/1")
        ),
        "in the order in which they completed"
    );
    assert_eq!((first.item, second.item), (None, None));
    assert_eq!(second.outcome(), Outcome::Done);
    assert!(second.started_at >= first.state.ended_at().unwrap());
}

/// The files hold applies only to the runs about to start: a run that
/// waits goes on from its wait while the default branch has never had files
/// that this start of `serve` could use.
#[test_log::test(tokio::test)]
async fn a_run_that_a_restart_left_waiting_goes_on_though_the_files_never_could_be_used_since() {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[(".linewright/pipeline.yaml", "stagez: {}\n")],
            "Break the pipeline",
        )
        .await
        .unwrap();

    world.restart(|_| {}).await;
    world.clock.advance(TimeDelta::minutes(1));
    fail_checks(&world, pull).await;
    world.poll().await;

    assert_eq!(purposes(&world), ["implement", "fix-ci"]);
}

/// Has bob push a commit onto the branch of `pull`, and the checks pass on
/// it, and gives the head of `pull` before the push.
async fn bob_pushes_and_the_checks_pass(world: &World, pull: Number) -> String {
    let before = world.store.pull(pull).await.unwrap();
    world
        .store
        .commit(
            "bob",
            &before.head_ref,
            &[("src/report.txt", "bob's\n")],
            "Change the report",
        )
        .await
        .unwrap();
    world
        .store
        .set_checks(pull, vec![check("test", CheckState::Passed, "ok")])
        .await
        .unwrap();
    before.head_sha
}

#[test_log::test(tokio::test)]
async fn a_run_that_a_restart_left_waiting_keeps_the_commit_that_its_wait_is_about() {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    world.clock.advance(TimeDelta::minutes(1));
    let waited_on = bob_pushes_and_the_checks_pass(&world, pull).await;

    world.restart(|_| {}).await;
    world.poll().await;

    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Waiting);
    world.clock.advance(TimeDelta::hours(6));
    world.poll().await;
    assert_eq!(
        recorded(&world, 1).await.state.reason(),
        Some(
            format!(
                "the checks did not finish within 6h: the head of the pull request is not `{waited_on}`"
            )
            .as_str()
        )
    );
}

#[test_log::test(tokio::test)]
async fn a_wait_for_checks_goes_on_once_the_required_checks_have_reported_and_the_workflows_finished()
 {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    world
        .store
        .set_required_checks(Required::Read(["test".to_string()].into()));
    world
        .store
        .set_checks(pull, vec![check("lint", CheckState::Passed, "ok")])
        .await
        .unwrap();
    world
        .store
        .set_unfinished_workflows(pull, &["CI"])
        .await
        .unwrap();

    world.clock.advance(TimeDelta::minutes(1));
    world.poll().await;
    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Waiting);

    world
        .store
        .set_checks(
            pull,
            vec![
                check("lint", CheckState::Passed, "ok"),
                check("test", CheckState::Passed, "ok"),
            ],
        )
        .await
        .unwrap();
    world
        .store
        .set_unfinished_workflows(pull, &[])
        .await
        .unwrap();
    world.clock.advance(TimeDelta::minutes(1));
    world.poll().await;
    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Done);
    assert_eq!(
        stages_of(&world, 1).await.last(),
        Some(&stage("checks", 1, Some("passed")))
    );
}

/// A pipeline whose `implement` opens a pull request, then waits for its
/// merge to be allowed.
const MERGING: &str = "\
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
    prompt: prompts/implement.md
    result: results/done.schema.json
    can:
      create_pull_request: { draft: false }
    next:
      done:
        then: mergeable
  mergeable:
    wait: merge-allowed
    deadline: 2h
    next:
      allowed:
        then: end
      behind:
        then: end
";

#[test_log::test(tokio::test)]
async fn a_wait_for_merge_allowed_past_its_deadline_says_what_github_requires() {
    let mut world = World::new().await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", MERGING),
                (
                    ".linewright/prompts/implement.md",
                    "Build it.\n\n{{item}}\n",
                ),
                (".linewright/results/done.schema.json", DONE_SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    scripted(&world);
    let issue = ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    world.store.block_merge(pull, vec![Requirement::Approval]);

    world.clock.advance(TimeDelta::hours(2));
    world.poll().await;

    let reason = "the merge was not allowed within 2h: GitHub requires an approving review";
    assert_eq!(recorded(&world, 1).await.state.reason(), Some(reason));
    assert_eq!(
        last_comment(&world.issue(issue)),
        format!("The run failed: {reason}.")
    );
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_review_of_a_pull_request_that_a_working_run_holds_waits_and_starts_its_run_once_that_run_comes_to_a_wait()
 {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    let (mut fixing, fix_post) = gate();
    world.harness.on_stage("fix-ci", move |call| {
        fix_post.wait();
        commit_in(&call.spec.dir, "fixed\n");
        Ok(
            json!({ "outcome": "done", "outputs": [{ "type": "push_to_pull_request_branch" }] })
                .into(),
        )
    });
    let (mut reworking, rework_post) = gate();
    world.harness.on_stage("rework", move |call| {
        rework_post.wait();
        commit_in(&call.spec.dir, "reworked\n");
        Ok(
            json!({ "outcome": "done", "outputs": [{ "type": "push_to_pull_request_branch" }] })
                .into(),
        )
    });
    ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    world.clock.advance(TimeDelta::minutes(1));
    fail_checks(&world, pull).await;
    world.factory.cycle().await.unwrap();
    fixing.begun().await;

    world.clock.advance(TimeDelta::minutes(1));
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
    world.factory.cycle().await.unwrap();

    assert!(
        runs_of(&world).await.get(run(2)).await.unwrap().is_none(),
        "the review waits while the run that holds its pull request works"
    );
    fixing.release();
    assert!(world.factory.next_run_end().await);
    assert_eq!(
        recorded(&world, 1).await.outcome(),
        Outcome::Waiting,
        "no event stops the run that fix-ci worked in: its session ends, and it comes to its wait"
    );

    world.factory.cycle().await.unwrap();
    reworking.begun().await;
    let second = recorded(&world, 2).await;
    assert_eq!(
        second.started_by.event_name(),
        Some("pull_request_review_submitted")
    );
    assert_eq!(second.item_number(), Some(pull));
    assert!(
        Store::pull(&*world.store, pull)
            .await
            .unwrap()
            .assignees
            .contains(&Login::new(LINEWRIGHT)),
        "the new run holds the pull request"
    );
    reworking.release();
    world.factory.settle().await;
}

/// A pipeline whose `implement` starts when an issue is closed, as a pull
/// request is merged into the default branch: an entry that only a closed
/// item fits.
const ON_CLOSING: &str = "\
workers:
  builder: {}
on:
  - event: issue_closed
    filter:
      states: [closed]
    then: implement
stages:
  implement:
    worker: builder
    prompt: prompts/implement.md
    result: results/done.schema.json
    next:
      done: {}
";

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_run_that_a_closed_issue_starts_works_on_it_and_is_not_taken_as_stopped() {
    let mut world = World::new().await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", ON_CLOSING),
                (
                    ".linewright/prompts/implement.md",
                    "Build it.\n\n{{item}}\n",
                ),
                (".linewright/results/done.schema.json", DONE_SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let issue = ask_for_work(&world, "Follow up on the export");
    world.poll().await;
    let (mut gate, post) = gate();
    world.harness.on_stage("implement", move |_| {
        post.wait();
        Ok(json!({ "outcome": "done" }).into())
    });
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .close_issue_by(Some("alice"), issue, IssueCloseReason::Completed)
        .unwrap();

    world.factory.cycle().await.unwrap();
    gate.begun().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.factory.cycle().await.unwrap();
    gate.release();
    world.factory.settle().await;

    let the_run = recorded(&world, 1).await;
    assert_eq!(the_run.item_number(), Some(issue));
    assert_eq!(
        the_run.outcome(),
        Outcome::Done,
        "the issue was closed before the run took it"
    );
}

#[test_log::test(tokio::test)]
async fn a_person_who_closes_the_item_of_a_run_taken_up_after_a_restart_stops_it() {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    let issue = ask_for_work(&world, "Build the report");
    world.poll().await;
    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Waiting);

    world.restart(|_| {}).await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .close_issue_by(Some("alice"), issue, IssueCloseReason::NotPlanned)
        .unwrap();
    world.poll().await;

    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Cancelled);
}

/// [`PIPELINE`], with `implement` started by labeling a closed issue.
fn on_a_closed_issue() -> String {
    PIPELINE.replacen(
        "      labels: [ready-for-agent]\n",
        "      labels: [ready-for-agent]\n      states: [closed]\n",
        1,
    )
}

/// A world whose run 1 waits, started by labeling the closed issue that it
/// gives.
async fn waiting_on_a_closed_issue() -> (World, Number) {
    let mut world = with(&on_a_closed_issue(), &[], 4).await;
    scripted(&world);
    let issue = world
        .store
        .open_issue("alice", "Follow up on the export", "Please.", &[]);
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .close_issue_by(Some("alice"), issue, IssueCloseReason::Completed)
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .label_as("alice", issue, "ready-for-agent")
        .unwrap();
    world.poll().await;
    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Waiting);
    (world, issue)
}

#[test_log::test(tokio::test)]
async fn a_run_that_a_label_started_on_a_closed_issue_is_not_taken_as_stopped_after_a_restart() {
    let (mut world, issue) = waiting_on_a_closed_issue().await;

    world.restart(|_| {}).await;
    world.clock.advance(TimeDelta::minutes(1));
    world.store.label_as("bob", issue, "export").unwrap();
    world.poll().await;

    assert_eq!(
        recorded(&world, 1).await.outcome(),
        Outcome::Waiting,
        "the issue was closed before the run took it"
    );
}

/// The pull request in the `{{item}}` of the prompt of `turn`.
fn pull_in_prompt(turn: &ScriptedTurn) -> serde_json::Value {
    let (_, item) = turn
        .prompt
        .split_once("\n\n")
        .unwrap_or_else(|| panic!("a prompt with an item: {}", turn.prompt));
    let item: serde_json::Value = serde_json::Deserializer::from_str(item)
        .into_iter()
        .next()
        .expect("the item")
        .unwrap_or_else(|e| panic!("{e}: {}", turn.prompt));
    item["pull_request"].clone()
}

#[test_log::test(tokio::test)]
async fn a_prompts_item_shows_the_checks_the_store_gives_on_the_pull_requests_head_as_it_is_sent() {
    let mut world = with(PIPELINE, &[], 4).await;
    scripted(&world);
    ask_for_work(&world, "Build the report");
    world.poll().await;
    let pull = the_pull(&world);
    let failed_test = Check {
        name: NonBlank::new("test").unwrap(),
        reporter: Reporter::Job {
            job: JobId(std::num::NonZeroU64::new(4242).unwrap()),
            workflow: WorkflowId(std::num::NonZeroU64::new(9).unwrap()),
            event: NonBlank::new("pull_request").unwrap(),
        },
        state: CheckState::Failed,
        description: NonBlank::new("1 test failed"),
        url: Some(
            "https://github.com/owner/widgets/actions/runs/9/job/4242"
                .parse()
                .unwrap(),
        ),
    };
    let first_head = world.store.pull_read(pull).await.head_sha;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .set_checks(
            pull,
            vec![
                CheckRecord {
                    check: failed_test,
                    log: "1 failed".into(),
                },
                check("lint", CheckState::Passed, "ok"),
            ],
        )
        .await
        .unwrap();
    world.poll().await;
    let second_head = world.store.pull_read(pull).await.head_sha;
    assert_ne!(second_head, first_head, "fix-ci pushed");
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .set_checks(pull, vec![check("lint", CheckState::Failed, "")])
        .await
        .unwrap();
    world.poll().await;

    let fixes: Vec<serde_json::Value> = world
        .harness
        .turns()
        .iter()
        .filter(|t| t.purpose == Purpose::Stage("fix-ci".into()))
        .map(pull_in_prompt)
        .collect();
    assert_eq!(fixes.len(), 2, "{fixes:?}");
    assert_eq!(fixes[0]["head_commit"], json!(first_head));
    assert_eq!(
        fixes[0]["checks"],
        json!([
            { "name": "lint", "state": "passed" },
            {
                "name": "test",
                "state": "failed",
                "description": "1 test failed",
                "url": "https://github.com/owner/widgets/actions/runs/9/job/4242",
                "job": 4242
            }
        ])
    );
    assert_eq!(fixes[1]["head_commit"], json!(second_head));
    assert_eq!(
        fixes[1]["checks"],
        json!([{ "name": "lint", "state": "failed" }]),
        "the checks of the pushed head, not those of the earlier one"
    );
}
