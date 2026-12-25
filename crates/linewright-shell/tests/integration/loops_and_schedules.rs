//! Loops, runs without an item and runs on closed items, run: a loop that
//! runs out of rounds fails the run, a resumed run counts its loop's rounds
//! from the first, schedules and workflow runs start runs without an item
//! one at a time, and a run that started on a closed item is not taken as
//! stopped.

use std::collections::VecDeque;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};

use chrono::TimeDelta;
use linewright_core::checks::{Check, JobId, NonBlank, Reporter, WorkflowId};
use linewright_core::clock::Clock;
use linewright_core::domain::{CheckState, IssueCloseReason, Login, Number};
use linewright_core::harness::Purpose;
use linewright_core::runs::{Outcome, RunId};
use linewright_core::testing::*;
use linewright_core::workflow_run::{
    AttemptConclusion, AttemptId, CompletedAttempt, Conclusion, WorkflowRunId,
};
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;
use linewright_db::testing::*;
use linewright_shell::store::local::CheckRecord;
use linewright_shell::testing::*;
use serde_json::json;

/// A pipeline of one worker, `builder`: an issue labeled `ready-for-agent`
/// starts `implement`, which opens a pull request; then the loop
/// `fix-checks` has `checks` look at its checks and `fix-ci` fix them, two
/// rounds at most.
const PIPELINE: &str = "\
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
      create_pull_request: { draft: true }
    next:
      done:
        then: fix-checks
  fix-checks:
    loop: 2
    start: checks
    stages:
      checks:
        worker: builder
        prompt: prompts/checks.md
        result: results/checks.schema.json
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

const CHECKS_SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "enum": ["passed", "failed"] }
  },
  "required": ["outcome"]
}
"#;

/// A world whose repository holds `pipeline`, with the prompts and schemas
/// of [`PIPELINE`], seen once.
async fn with(pipeline: &str) -> World {
    let mut world = World::new(crate::WRAPPER).await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", pipeline),
                (
                    ".linewright/prompts/implement.md",
                    "Build it.\n\n{{item}}\n",
                ),
                (
                    ".linewright/prompts/checks.md",
                    "Look at the checks.\n\n{{item}}\n",
                ),
                (
                    ".linewright/prompts/fix-ci.md",
                    "Fix the checks.\n\n{{item}}\n",
                ),
                (".linewright/results/done.schema.json", DONE_SCHEMA),
                (".linewright/results/checks.schema.json", CHECKS_SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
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

/// Has `implement` open a pull request, `fix-ci` push a fix, and `checks`
/// end with each of `says` in turn, then with `passed`.
fn scripted(world: &World, says: &[&str]) {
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
    let left: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(
        says.iter().map(|outcome| (*outcome).to_owned()).collect(),
    ));
    world.harness.on_stage("checks", move |_| {
        let outcome = left
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| "passed".to_owned());
        Ok(json!({ "outcome": outcome }).into())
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

/// The record of a run of [`PIPELINE`] whose checks failed in both rounds
/// of `fix-checks`, which a person resumed, and whose checks then passed.
fn resumed_and_passed() -> Vec<(usize, String, u32, Option<String>)> {
    vec![
        row(0, "implement", 1, Some("done")),
        row(0, "fix-checks", 1, Some("passed")),
        row(1, "checks", 1, Some("failed")),
        row(1, "fix-ci", 1, Some("done")),
        row(1, "checks", 2, Some("failed")),
        row(1, "fix-ci", 2, Some("done")),
        row(1, "checks", 2, Some("passed")),
    ]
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
async fn a_loop_that_runs_out_of_rounds_fails_the_run_on_its_item() {
    let mut world = with(PIPELINE).await;
    scripted(&world, &["failed", "failed"]);
    let issue = ask_for_work(&world, "Build the report");

    world.poll().await;

    assert_eq!(
        purposes(&world),
        ["implement", "checks", "fix-ci", "checks", "fix-ci"]
    );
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
    let mut world = with(PIPELINE).await;
    scripted(&world, &["failed", "failed"]);
    ask_for_work(&world, "Build the report");
    world.poll().await;
    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Failed);

    world.clock.advance(TimeDelta::minutes(1));
    world.factory.resume(run(1)).await.unwrap();
    world.poll().await;

    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Done);
    assert_eq!(tree_of(&world, 1).await, resumed_and_passed());
}

/// A run failed in a loop of a release before the syntax of groups, as the
/// database of that release kept its pipeline file, with the loop's
/// `then`, is resumed after the upgrade and goes on to its end.
#[test_log::test(tokio::test)]
async fn a_run_in_a_loop_of_a_pipeline_file_kept_with_a_loops_then_goes_on_after_the_upgrade() {
    let mut world = with(PIPELINE).await;
    scripted(&world, &["failed", "failed"]);
    ask_for_work(&world, "Build the report");
    world.poll().await;
    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Failed);
    let earlier = PIPELINE.replace("    next:\n      passed: {}\n", "    then: end\n");
    assert_ne!(earlier, PIPELINE);

    let mut world = world
        .restart_changed(async |work_dir| kept_in_earlier_syntax(work_dir, &earlier).await)
        .await;
    scripted(&world, &[]);
    world.clock.advance(TimeDelta::minutes(1));
    world.factory.resume(run(1)).await.unwrap();
    world.poll().await;

    assert_eq!(recorded(&world, 1).await.outcome(), Outcome::Done);
    assert_eq!(tree_of(&world, 1).await, resumed_and_passed());
}

#[test_log::test(tokio::test)]
async fn a_run_records_its_input_as_it_enters_a_loop_with_the_sessions_of_the_loops_workers() {
    let mut world = with(PIPELINE).await;
    scripted(&world, &[]);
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
    let mut world = World::new(crate::WRAPPER).await;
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
    let mut world = World::new(crate::WRAPPER).await;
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

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_person_who_closes_the_item_of_a_run_taken_up_after_a_restart_stops_it() {
    let mut world = with(PIPELINE).await;
    scripted(&world, &[]);
    let first = world.harness.hold();
    first.writes("building\n");
    let issue = ask_for_work(&world, "Build the report");
    world.factory.cycle().await.unwrap();
    first.written("building").await;

    world.stop_and_restart().await;
    let again = world.harness.hold();
    again.writes("building again\n");
    world.factory.cycle().await.unwrap();
    again.written("building again").await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .close_issue_by(Some("alice"), issue, IssueCloseReason::NotPlanned)
        .unwrap();
    world.poll().await;
    world.factory.settle().await;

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

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_run_that_a_label_started_on_a_closed_issue_is_not_taken_as_stopped_after_a_restart() {
    let mut world = with(&on_a_closed_issue()).await;
    scripted(&world, &[]);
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
    let first = world.harness.hold();
    first.writes("building\n");
    world
        .store
        .label_as("alice", issue, "ready-for-agent")
        .unwrap();
    world.factory.cycle().await.unwrap();
    first.written("building").await;

    world.stop_and_restart().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.store.label_as("bob", issue, "export").unwrap();
    world.poll().await;
    world.factory.settle().await;

    assert_eq!(
        recorded(&world, 1).await.outcome(),
        Outcome::Done,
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

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_prompts_item_shows_the_checks_the_store_gives_on_the_pull_requests_head_as_it_is_sent() {
    let mut world = with(PIPELINE).await;
    scripted(&world, &[]);
    let (mut looking, post) = gate();
    world.harness.on_stage("checks", move |_| {
        post.wait();
        Ok(json!({ "outcome": "failed" }).into())
    });
    ask_for_work(&world, "Build the report");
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

    world.factory.cycle().await.unwrap();
    looking.begun().await;
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    let first_head = world.store.pull_read(pull).await.head_sha;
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
    looking.release();
    looking.begun().await;
    let second_head = world.store.pull_read(pull).await.head_sha;
    assert_ne!(second_head, first_head, "fix-ci pushed");
    world
        .store
        .set_checks(pull, vec![check("lint", CheckState::Failed, "")])
        .await
        .unwrap();
    looking.release();
    world.factory.settle().await;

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
