//! The checks of a task's pull request in a trial: `{{item}}` shows the
//! checks that were on its head commit when the task was recorded, until a
//! stage of the trial pushes, and the pushed commit has none.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use chrono::TimeDelta;
use linewright_core::checks::{Check, JobId, NonBlank, Reporter, WorkflowId};
use linewright_core::domain::CheckState;
use linewright_core::harness::Purpose;
use linewright_core::name::Name;
use linewright_core::runs::{Ending, RunId};
use linewright_core::task::{BenchmarkChoice, Criteria, Target};
use linewright_core::testing::*;
use linewright_db::benchmarks::Benchmarks;
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;
use linewright_shell::store::local::CheckRecord;
use linewright_shell::task;
use linewright_shell::testing::*;
use serde_json::{Value, json};

use crate::trial::{ran_trial_with, repository_files};

/// A pipeline of one worker, `builder`: labeling a pull request `fix`
/// starts `fix`, which pushes to its branch and leads to `recheck`.
const PIPELINE: &str = "\
workers:
  builder: {}
on:
  - event: pull_request_labeled
    filter:
      labels: [fix]
    then: fix
stages:
  fix:
    worker: builder
    prompt: prompts/fix.md
    result: results/done.schema.json
    can:
      push_to_pull_request_branch: {}
    next:
      done:
        then: recheck
  recheck:
    worker: builder
    prompt: prompts/recheck.md
    result: results/done.schema.json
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

/// Has `fix` commit and push, and `recheck` do nothing.
fn scripted(harness: &ScriptedHarness) {
    harness.on_stage("fix", |call| {
        commit_in(&call.spec.dir);
        Ok(
            json!({ "outcome": "done", "outputs": [{ "type": "push_to_pull_request_branch" }] })
                .into(),
        )
    });
    harness.on_stage("recheck", |_| Ok(json!({ "outcome": "done" }).into()));
}

/// Commits a change in the clone at `dir`.
fn commit_in(dir: &Path) {
    std::fs::write(dir.join("fixed.txt"), "fixed\n").unwrap();
    for args in [&["add", "-A"][..], &["commit", "--quiet", "-m", "Fix it"]] {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
}

/// The failed check that GitHub Actions' job 4242 reported.
fn failed_test() -> Check {
    Check {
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
    }
}

/// A world in which run 1 worked a pull request, with a failed and a
/// passed check on its head, labeled `fix`, through `fix` and `recheck`;
/// with the pull request's head.
async fn worked() -> (World, String) {
    let mut world = World::new(crate::WRAPPER).await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", PIPELINE),
                (".linewright/prompts/fix.md", "Fix it.\n\n{{item}}\n"),
                (
                    ".linewright/prompts/recheck.md",
                    "Check it again.\n\n{{item}}\n",
                ),
                (".linewright/results/done.schema.json", DONE_SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    scripted(&world.harness);
    let pull = world
        .store
        .open_pull_as(
            "alice",
            "report",
            "Stream the report",
            "It streams.",
            &[("report.txt", "streamed\n")],
        )
        .await
        .unwrap();
    let head = world.store.pull_read(pull).await.head_sha;
    world
        .store
        .set_checks(
            pull,
            vec![
                CheckRecord {
                    check: failed_test(),
                    log: "1 failed".into(),
                },
                check("lint", CheckState::Passed, "ok"),
            ],
        )
        .await
        .unwrap();
    world.store.label_as("alice", pull, "fix").unwrap();
    world.poll().await;
    (world, head)
}

/// Captures run 1 of `world` as the task `report` of a new benchmark of
/// the whole pipeline, and gives the task's directory.
async fn captured(world: &World) -> PathBuf {
    let runs = Runs::new(
        Database::upgrade(&world.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );
    let benchmarks = Benchmarks::new(runs.database().clone());
    let choice = BenchmarkChoice::New {
        name: "fixes".parse().unwrap(),
        target: Target::Pipeline,
    };
    let name: Name = "report".parse().unwrap();
    let capturable = task::capturable(&runs, &benchmarks, &RunId::new(1).unwrap(), &name, &choice)
        .await
        .unwrap_or_else(|e| panic!("capturing run 1: {e}"));
    let criteria = Criteria::parse("The tests pass.\n").unwrap();
    task::capture(&*world.store, capturable, &criteria, &benchmarks)
        .await
        .unwrap_or_else(|e| panic!("capturing run 1: {e}"))
        .dir
}

/// The pull request in the `{{item}}` of `prompt`.
fn pull_in_prompt(prompt: &str) -> Value {
    let (_, item) = prompt
        .split_once("\n\n")
        .unwrap_or_else(|| panic!("a prompt with an item: {prompt}"));
    let item: Value = serde_json::Deserializer::from_str(item)
        .into_iter()
        .next()
        .expect("the item")
        .unwrap_or_else(|e| panic!("{e}: {prompt}"));
    item["pull_request"].clone()
}

#[test_log::test(tokio::test)]
async fn a_trials_item_shows_the_tasks_checks_until_a_stage_pushes() {
    let (world, head) = worked().await;
    let task = captured(&world).await;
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
            Purpose::Stage("recheck".into())
        ]
    );
    let before = pull_in_prompt(&turns[0].prompt);
    assert_eq!(before["head_commit"], json!(head), "{before}");
    assert_eq!(
        before["checks"],
        json!([
            { "name": "lint", "state": "passed" },
            {
                "name": "test",
                "state": "failed",
                "description": "1 test failed",
                "url": "https://github.com/owner/widgets/actions/runs/9/job/4242",
                "job": 4242
            }
        ]),
        "the checks on the task's head"
    );
    let after = pull_in_prompt(&turns[1].prompt);
    assert_ne!(after["head_commit"], json!(head), "fix pushed: {after}");
    assert_eq!(
        after["checks"],
        json!([]),
        "the pushed commit has no checks"
    );
}
