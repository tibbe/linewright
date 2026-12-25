//! Capturing a run's visit to a group as a task, and running a trial of
//! it: the trial enters the group where the run did, goes on in a copy of
//! each worker's session, and ends with the group's outcome.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::TimeDelta;
use linewright_core::harness::{Purpose, SessionRef};
use linewright_core::name::Name;
use linewright_core::pipeline::FilesRead;
use linewright_core::runs::{Ending, RunId};
use linewright_core::task::{BenchmarkChoice, Criteria, Target};
use linewright_core::testing::*;
use linewright_db::benchmarks::Benchmarks;
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;
use linewright_shell::task::{self, Task};
use linewright_shell::testing::*;
use serde_json::{Value, json};

use crate::trial::{ran_trial_with, repository_files, stages_gone};

/// A pipeline whose `implement` leads to the loop `fix-checks`, in which
/// `fix`, of the worker `builder`, and `review`, of the worker `reviewer`,
/// take turns until `review` finds it good, which leads on to `announce`.
const PIPELINE: &str = "\
workers:
  builder: {}
  reviewer: {}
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
      add_comment: {}
    next:
      done:
        then: fix-checks
  fix-checks:
    loop: 3
    start: fix
    stages:
      fix:
        worker: builder
        prompt: prompts/fix.md
        result: results/fix.schema.json
        can:
          add_comment: {}
        next:
          fixed:
            then: review
      review:
        worker: reviewer
        prompt: prompts/review.md
        result: results/review.schema.json
        can:
          add_comment: {}
        next:
          again:
            then: fix
          good: {}
    next:
      good:
        then: announce
  announce:
    worker: builder
    prompt: prompts/announce.md
    result: results/done.schema.json
    can:
      add_comment: {}
    next:
      done: {}
";

/// A schema of a result whose outcome is one of `outcomes`.
fn schema(outcomes: &[&str]) -> String {
    json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "type": "object",
        "properties": { "outcome": { "enum": outcomes } },
        "required": ["outcome"],
    })
    .to_string()
}

/// A world whose repository holds `pipeline` and the files it names, seen
/// once.
async fn with_pipeline(pipeline: &str) -> World {
    let mut world = World::new(crate::WRAPPER).await;
    let (done, fix, review) = (
        schema(&["done"]),
        schema(&["fixed"]),
        schema(&["again", "good"]),
    );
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
                (".linewright/prompts/fix.md", "Fix the checks.\n"),
                (".linewright/prompts/review.md", "Review the fix.\n"),
                (".linewright/prompts/announce.md", "Announce it.\n"),
                (".linewright/results/done.schema.json", &done),
                (".linewright/results/fix.schema.json", &fix),
                (".linewright/results/review.schema.json", &review),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
}

/// Has `harness` answer each stage with its one outcome, and `review` ask
/// for another round once before it finds the fix good.
fn scripted(harness: &ScriptedHarness) {
    let answer = |outcome: &'static str| {
        move |_: &Call| {
            Ok(json!({
                "outcome": outcome,
                "outputs": [{ "type": "add_comment", "body": outcome }]
            })
            .into())
        }
    };
    harness.on_stage("implement", answer("done"));
    harness.on_stage("fix", answer("fixed"));
    harness.on_stage("announce", answer("done"));
    let reviews = AtomicUsize::new(0);
    harness.on_stage("review", move |_| {
        let outcome = match reviews.fetch_add(1, Ordering::SeqCst) {
            0 => "again",
            _ => "good",
        };
        Ok(json!({ "outcome": outcome, "outputs": [] }).into())
    });
}

/// A world in which run 1 worked an issue labeled `ready-for-agent` through
/// `implement`, two rounds of `fix-checks` and `announce`.
async fn worked() -> World {
    let mut world = with_pipeline(PIPELINE).await;
    scripted(&world.harness);
    world.store.open_issue(
        "alice",
        "Export the report",
        "It fails.",
        &["ready-for-agent"],
    );
    world.poll().await;
    world
}

/// Captures run 1 of `world` as the task `export` of a new benchmark of
/// `target`, and gives the task's directory.
async fn captured(world: &World, target: Target) -> PathBuf {
    let runs = Runs::new(
        Database::upgrade(&world.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );
    let benchmarks = Benchmarks::new(runs.database().clone());
    let choice = BenchmarkChoice::New {
        name: format!("of-{}", target.in_text().replace(' ', "-"))
            .parse()
            .unwrap(),
        target,
    };
    let name: Name = "export".parse().unwrap();
    let capturable = task::capturable(&runs, &benchmarks, &RunId::new(1).unwrap(), &name, &choice)
        .await
        .unwrap_or_else(|e| panic!("capturing run 1: {e}"));
    let criteria = Criteria::parse("The checks pass.\n").unwrap();
    task::capture(&*world.store, capturable, &criteria, &benchmarks)
        .await
        .unwrap_or_else(|e| panic!("capturing run 1: {e}"))
        .dir
}

fn fix_checks() -> Target {
    Target::Stage("fix-checks".parse().unwrap())
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(
        &std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("reading {}: {e}", path.display())),
    )
    .unwrap()
}

/// Rewrites `task.json` of the task in `task` by `change`.
fn change_task_file(task: &Path, change: impl FnOnce(&mut Value)) {
    let path = task.join("task.json");
    let mut file = read_json(&path);
    change(&mut file);
    std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
}

#[test_log::test(tokio::test)]
async fn a_run_can_be_captured_from_each_agent_stage_and_group_that_it_went_through() {
    let world = worked().await;
    let runs = Runs::new(
        Database::upgrade(&world.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );

    let capturable = task::capturable_run(&runs, &RunId::new(1).unwrap())
        .await
        .unwrap();

    assert_eq!(
        capturable
            .stages()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["implement", "fix-checks", "fix", "review", "announce"],
        "in the order it first came to each"
    );
    assert!(capturable.takes(&fix_checks()));
}

#[test_log::test(tokio::test)]
async fn a_capture_of_a_group_keeps_where_the_run_entered_it_and_the_sessions_of_its_workers() {
    let world = worked().await;

    let task = captured(&world, fix_checks()).await;

    let file = read_json(&task.join("task.json"));
    assert_eq!(file["target"], json!({ "stage": "fix-checks" }), "{file}");
    assert_eq!(file["entry"], json!("fix"), "{file}");
    assert_eq!(
        std::fs::read_to_string(task.join("sessions/builder/transcript.jsonl")).unwrap(),
        "{\"type\":\"scripted\"}\n",
        "the builder's session as the run entered the group"
    );
    assert!(
        !task.join("sessions/reviewer").exists(),
        "the reviewer had no session as the run entered the group"
    );
    assert!(!task.join("session").exists());
    let opened = Task::open(&task).await.unwrap();
    assert_eq!(opened.entry().map(ToString::to_string), Some("fix".into()));
    assert_eq!(
        opened
            .sessions()
            .iter()
            .map(|(worker, _, _)| worker.to_string())
            .collect::<Vec<_>>(),
        ["builder"]
    );
}

#[test_log::test(tokio::test)]
async fn a_trial_of_a_loop_runs_its_rounds_and_ends_with_the_loops_outcome() {
    let world = worked().await;
    let task = captured(&world, fix_checks()).await;
    let pipeline = repository_files(&world).await;
    let harness = Arc::new(ScriptedHarness::default());
    scripted(&harness);
    let under = tempfile::tempdir().unwrap();

    let ran = ran_trial_with(&task, under.path(), &pipeline, None, harness.clone()).await;

    assert_eq!(
        ran.ended.as_ref().ok(),
        Some(&Ending::Done),
        "{:?}",
        ran.ended
    );
    let turns = harness.turns();
    assert_eq!(
        turns.iter().map(|t| t.purpose.clone()).collect::<Vec<_>>(),
        [
            Purpose::Stage("fix".into()),
            Purpose::Stage("review".into()),
            Purpose::Stage("fix".into()),
            Purpose::Stage("review".into()),
        ],
        "the group's rounds, and nothing before or after it"
    );
    let Some(SessionRef::Record(copy)) = &turns[0].from else {
        panic!("the builder goes on in a copy: {:?}", turns[0].from);
    };
    assert!(!copy.starts_with(&task), "a copy: {}", copy.display());
    assert_eq!(turns[1].from, None, "the reviewer starts its session");
    assert!(
        matches!(turns[2].from, Some(SessionRef::Id(_))),
        "{:?}",
        turns[2].from
    );
    assert_eq!(ran.read("outcome"), "done\n");
    assert_eq!(
        stages_gone(&ran.out),
        [
            ("fix".to_owned(), Some("fixed".to_owned())),
            ("review".to_owned(), Some("again".to_owned())),
            ("fix".to_owned(), Some("fixed".to_owned())),
            ("review".to_owned(), Some("good".to_owned())),
        ]
    );
    let record = read_json(&ran.out.join("runs/1.json"));
    let top = record["stages"].as_array().unwrap();
    assert_eq!(top.len(), 1, "{record}");
    assert_eq!(top[0]["stage"], json!("fix-checks"));
    assert_eq!(top[0]["outcome"], json!("good"), "the loop's outcome");
    let cost = read_json(&ran.out.join("cost.json"));
    assert_eq!(
        cost["stages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|stage| stage["stage"].clone())
            .collect::<Vec<_>>(),
        [json!("fix-checks"), json!("fix"), json!("review")],
        "each stage of the run: {cost}"
    );
    assert_eq!(
        cost["target_stages"],
        json!(["fix", "review"]),
        "the group's own stages: {cost}"
    );
}

/// [`PIPELINE`] with the stage `fix` of `fix-checks` named `repair`.
fn fix_renamed(read: &FilesRead) -> FilesRead {
    let pipeline = PIPELINE
        .replace("start: fix\n", "start: repair\n")
        .replace("      fix:\n", "      repair:\n")
        .replace("then: fix\n", "then: repair\n");
    FilesRead::new(read.paths().map(|path| {
        let bytes = match path {
            "pipeline.yaml" => pipeline.as_bytes().to_vec(),
            _ => read.get(path).unwrap().to_vec(),
        };
        (path.to_owned(), bytes)
    }))
}

#[test_log::test(tokio::test)]
async fn a_task_of_a_group_is_refused_where_the_group_lacks_its_entry_or_is_no_group() {
    let world = worked().await;
    let task = captured(&world, fix_checks()).await;
    let pipeline = repository_files(&world).await;
    let refused = async |of: &Path, on: &FilesRead| {
        let under = tempfile::tempdir().unwrap();
        ran_trial_with(
            of,
            under.path(),
            on,
            None,
            Arc::new(ScriptedHarness::default()),
        )
        .await
        .refused()
    };

    assert_eq!(
        refused(&task, &fix_renamed(&pipeline)).await,
        "the pipeline's group `fix-checks` has no stage named `fix`"
    );
    change_task_file(&task, |file| file["target"] = json!({ "stage": "checks" }));
    assert_eq!(
        refused(&task, &pipeline).await,
        "the pipeline has no agent stage or group named `checks`"
    );
}

#[test_log::test(tokio::test)]
async fn a_trial_of_a_group_without_an_entry_enters_at_its_start() {
    let world = worked().await;
    let task = captured(&world, fix_checks()).await;
    change_task_file(&task, |file| {
        file.as_object_mut().unwrap().remove("entry");
    });
    let pipeline = repository_files(&world).await;
    let harness = Arc::new(ScriptedHarness::default());
    scripted(&harness);
    let under = tempfile::tempdir().unwrap();

    let ran = ran_trial_with(&task, under.path(), &pipeline, None, harness.clone()).await;

    assert_eq!(ran.ended.as_ref().ok(), Some(&Ending::Done));
    assert_eq!(
        harness.turns()[0].purpose,
        Purpose::Stage("fix".into()),
        "the group's start"
    );
}

#[test_log::test(tokio::test)]
async fn a_trial_of_an_agent_stage_ignores_an_entry() {
    let world = worked().await;
    let task = captured(&world, Target::Stage("review".parse().unwrap())).await;
    change_task_file(&task, |file| file["entry"] = json!("nowhere"));
    let pipeline = repository_files(&world).await;
    let harness = Arc::new(ScriptedHarness::default());
    scripted(&harness);
    let under = tempfile::tempdir().unwrap();

    let ran = ran_trial_with(&task, under.path(), &pipeline, None, harness.clone()).await;

    assert_eq!(
        ran.ended.as_ref().ok(),
        Some(&Ending::Done),
        "{:?}",
        ran.ended
    );
    assert_eq!(
        harness
            .turns()
            .iter()
            .map(|t| t.purpose.clone())
            .collect::<Vec<_>>(),
        [Purpose::Stage("review".into())]
    );
}
