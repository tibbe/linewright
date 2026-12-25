//! A worker's session in a run on OpenAI Codex continues the worker's
//! earlier session on the item, and a trial of a task captured mid-run goes
//! on from the task's session at `start`, each in a thread the fake `codex`
//! forks.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::TimeDelta;
use linewright::fake_codex::scenario::{Scenario, Step, thread_id, turn_id};
use linewright_core::domain::ReviewState;
use linewright_core::harness::{Harness, Harnesses};
use linewright_core::repo_files::RepoLayer;
use linewright_core::runs::{Ending, Outcome, RunId};
use linewright_core::task::{BenchmarkChoice, Criteria, Target};
use linewright_core::testing::*;
use linewright_core::transcript::{self, SessionRecord, StartedFrom, Written};
use linewright_db::benchmarks::Benchmarks;
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;
use linewright_shell::task::{self, Task};
use linewright_shell::testing::trial_runs::under_unread;
use linewright_shell::testing::*;
use linewright_shell::trial;
use serde_json::json;

use crate::codex::{answering, codex_on, requests};
use crate::programs::fake_codex_running;

/// The worker `builder`, whose `design` stage leads to `implement` for an
/// issue labeled `ready-for-agent`, and whose `implement` stage opens a
/// pull request and answers each review of one.
const PIPELINE: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: design
  - event: pull_request_review_submitted
    then: implement
stages:
  design:
    worker: builder
    prompt: prompts/design.md
    result: results/design.schema.json
    next:
      designed:
        then: implement
  implement:
    worker: builder
    prompt: prompts/implement.md
    result: results/implement.schema.json
    can:
      create_pull_request: {}
    next:
      done: {}
";

fn schema(outcome: &str) -> String {
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "object",
        "properties": { "outcome": { "const": outcome } },
        "required": ["outcome"]
    })
    .to_string()
}

/// The fake `codex` in `programs`: a thread's first turn designs, a turn in
/// a thread it resumed opens a pull request, and a turn in a thread it
/// forked is done.
fn fake_codex(programs: &Path) -> PathBuf {
    let mut opening = vec![Step::Commit {
        path: "src/report.txt".into(),
        contents: "streamed\n".into(),
        message: "Stream the report".into(),
    }];
    opening.extend(answering(&json!({
        "outcome": "done",
        "outputs": [
            { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
        ]
    })));
    fake_codex_running(
        programs,
        &Scenario {
            turn: answering(&json!({ "outcome": "designed" })),
            resumed: Some(opening),
            forked: Some(answering(&json!({ "outcome": "done" }))),
            ..Scenario::default()
        },
    )
}

/// A world on Codex as the fake in `programs`, whose repository holds the
/// pipeline on `codex/gpt-5.5`, in which run 1, on an issue, designed and
/// then opened a pull request, which is given.
async fn with_a_pull_request_opened(programs: &Path) -> (World, linewright_core::domain::Number) {
    std::fs::create_dir_all(programs).unwrap();
    let program = fake_codex(programs);
    let mut world = World::on_harnesses(
        crate::WRAPPER,
        |clock, _| {
            let codex: Arc<dyn Harness> = Arc::new(codex_on(&program, clock));
            Harnesses::new(|_| codex.clone())
        },
        |_| {},
    )
    .await;
    let (design, implement) = (schema("designed"), schema("done"));
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/config.yaml", "model: codex/gpt-5.5\n"),
                (".linewright/pipeline.yaml", PIPELINE),
                (".linewright/prompts/design.md", "Design {{item}}.\n"),
                (".linewright/prompts/implement.md", "Build {{item}}.\n"),
                (".linewright/results/design.schema.json", &design),
                (".linewright/results/implement.schema.json", &implement),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.store.open_issue(
        "alice",
        "Stream the report",
        "It fails.",
        &["ready-for-agent"],
    );
    world.poll().await;
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    (world, pull)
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

#[test_log::test(tokio::test)]
async fn a_later_runs_codex_session_on_the_item_goes_on_in_a_fork_of_the_earlier_ones_thread() {
    let dir = tempfile::tempdir().unwrap();
    let programs = dir.path().join("programs");
    let (mut world, pull) = with_a_pull_request_opened(&programs).await;
    let runs = runs_of(&world).await;

    world
        .store
        .review_as("bob", pull, ReviewState::Commented, "Why stream it?", &[])
        .await
        .unwrap();
    world.poll().await;

    let answered = runs.get(run(2)).await.unwrap().unwrap();
    assert_eq!(
        answered.outcome(),
        Outcome::Done,
        "{:?}",
        answered.state.reason()
    );
    let [fork] = requests(&programs, "thread/fork").try_into().unwrap();
    assert_eq!(fork["threadId"], thread_id(1));
    assert_eq!(fork["lastTurnId"], turn_id(2), "after run 1's last turn");
    let [second] = &answered.sessions[..] else {
        panic!("one session: {:?}", answered.sessions);
    };
    let started = transcript::parse(&SessionRecord::read(&second.dir).unwrap(), Written::Whole)
        .start
        .map(|start| start.from);
    assert_eq!(
        started,
        Some(StartedFrom::Continued {
            continued_from_run: run(1)
        })
    );
}

#[test_log::test(tokio::test)]
async fn a_trial_of_a_task_captured_mid_run_on_codex_forks_its_session_at_start() {
    let dir = tempfile::tempdir().unwrap();
    let programs = dir.path().join("programs");
    let (world, _) = with_a_pull_request_opened(&programs).await;
    let runs = runs_of(&world).await;
    let benchmarks = Benchmarks::new(runs.database().clone());
    let choice = BenchmarkChoice::New {
        name: "implements".parse().unwrap(),
        target: Target::Stage("implement".parse().unwrap()),
    };
    let capturable = task::capturable(
        &runs,
        &benchmarks,
        &run(1),
        &"report".parse().unwrap(),
        &choice,
    )
    .await
    .unwrap();
    let criteria = Criteria::parse("It streams the report.\n").unwrap();
    let captured = task::capture(&*world.store, capturable, &criteria, &benchmarks)
        .await
        .unwrap();
    let task = Task::open(&captured.dir).await.unwrap();
    let pipeline = RepoLayer::read_with_files(&*world.store, "main")
        .await
        .unwrap()
        .1;
    let under = tempfile::tempdir().unwrap();
    let output =
        trial::Output::make(Arc::new(FakeClock::new()), &under.path().join("out")).unwrap();
    let config = config(&under.path().join("work").join(REPO), crate::WRAPPER).await;
    let winding_up = config.winding_up.clone();
    let harness: Arc<dyn Harness> = Arc::new(codex_on(
        &programs.join("codex"),
        Arc::new(FakeClock::new()),
    ));

    let ended = trial::run(
        &task,
        &output,
        Harnesses::new(|_| harness.clone()),
        config,
        &pipeline,
        None,
        &under_unread(),
    )
    .await;
    winding_up.wait().await;

    assert_eq!(ended.unwrap(), Ending::Done);
    let [fork] = requests(&programs, "thread/fork").try_into().unwrap();
    assert_eq!(fork["threadId"], thread_id(1));
    assert_eq!(
        fork["lastTurnId"],
        turn_id(1),
        "the task's session at the start of `implement`: after `design`"
    );
}
