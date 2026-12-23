//! Settled checks on a pull request's head start runs: a failed check, with
//! the excerpt of its job's log, and later the checks of a new head that
//! pass; and, on a CI delivery for the head, before the next poll.

use chrono::TimeDelta;
use linewright_core::domain::{CheckState, Number};
use linewright_core::harness::Purpose;
use linewright_core::store::local::CheckRecord;
use linewright_core::testing::*;
use linewright_core::webhook::{Ci, Delivered};
use serde_json::{Value, json};

/// A pipeline of one worker, `builder`, whose `fix` answers a pull
/// request's settled checks, with the event in its prompt.
const PIPELINE: &str = "\
workers:
  builder: {}
on:
  - event: pull_request_checks_completed
    then: fix
stages:
  fix:
    worker: builder
    prompt: prompts/fix.md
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

/// The check `name` in `state`, that the GitHub Actions job `job` reported,
/// with `log`.
fn job_record(name: &str, job: u64, state: CheckState, log: &str) -> CheckRecord {
    CheckRecord {
        check: job_check(name, job, state),
        log: log.into(),
    }
}

/// The event of the prompt of each turn of `fix`, in order.
fn fixed_events(world: &World) -> Vec<Value> {
    world
        .harness
        .turns()
        .iter()
        .filter(|turn| turn.purpose == Purpose::Stage("fix".into()))
        .map(|turn| {
            let event = turn
                .prompt
                .split_once("EVENT ")
                .unwrap_or_else(|| panic!("a prompt with the event: {}", turn.prompt))
                .1;
            serde_json::Deserializer::from_str(event)
                .into_iter::<Value>()
                .next()
                .unwrap_or_else(|| panic!("no event: {event}"))
                .unwrap_or_else(|e| panic!("{e}: {event}"))
        })
        .collect()
}

/// A world whose pipeline is [`PIPELINE`], with alice's pull request,
/// which a poll has seen with no checks on its head, a minute before.
async fn world_with_a_pull() -> (World, Number) {
    let mut world = World::new().await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", PIPELINE),
                (".linewright/prompts/fix.md", "Fix it.\n\nEVENT {{event}}\n"),
                (".linewright/results/done.schema.json", DONE_SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .harness
        .on_stage("fix", |_| Ok(json!({ "outcome": "done" }).into()));
    let pull: Number = world
        .store
        .open_pull_as(
            "alice",
            "report",
            "Stream the report",
            "It streams.",
            &[("src/report.txt", "streamed\n")],
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    (world, pull)
}

#[test_log::test(tokio::test)]
async fn a_failed_check_starts_a_run_with_its_excerpt_and_a_later_push_that_passes_one_with_success()
 {
    let (mut world, pull) = world_with_a_pull().await;
    let failed_log = "Compiling report\nerror[E0425]: cannot find value `rows`\n\
                      ##[error]Process completed with exit code 101.\nCleaning up";
    world
        .store
        .set_checks(
            pull,
            vec![
                job_record("build", 7, CheckState::Failed, failed_log),
                job_record("lint", 8, CheckState::Passed, "clean"),
            ],
        )
        .await
        .unwrap();
    let failed_head = world.store.pull_read(pull).await.head_sha;

    world.poll().await;

    assert_eq!(
        fixed_events(&world),
        [json!({
            "event": "pull_request_checks_completed",
            "commit": failed_head,
            "conclusion": "failure",
            "failed_checks": [{
                "name": "build",
                "job": 7,
                "log": "Compiling report\nerror[E0425]: cannot find value `rows`\n\
                        ##[error]Process completed with exit code 101.",
            }],
        })]
    );

    world.clock.advance(TimeDelta::minutes(1));
    let fixed_head = world
        .store
        .commit(
            "alice",
            "report",
            &[("src/report.txt", "rows\n")],
            "Find the rows",
        )
        .await
        .unwrap();
    world
        .store
        .set_checks(
            pull,
            vec![
                job_record("build", 9, CheckState::Passed, "built"),
                job_record("lint", 10, CheckState::Passed, "clean"),
            ],
        )
        .await
        .unwrap();
    world.poll().await;

    assert_eq!(
        fixed_events(&world)[1..],
        [json!({
            "event": "pull_request_checks_completed",
            "commit": fixed_head,
            "conclusion": "success",
            "failed_checks": [],
        })]
    );
}

#[test_log::test(tokio::test)]
async fn a_check_run_delivered_for_a_pulls_head_whose_checks_settled_starts_a_run_before_the_next_poll()
 {
    let (mut world, pull) = world_with_a_pull().await;
    world
        .store
        .set_checks(
            pull,
            vec![job_record("build", 7, CheckState::Passed, "built")],
        )
        .await
        .unwrap();
    let head = world.store.pull_read(pull).await.head_sha;

    world.deliver(Delivered::Ci(Ci::Commit(head.clone()))).await;

    assert_eq!(
        fixed_events(&world),
        [json!({
            "event": "pull_request_checks_completed",
            "commit": head,
            "conclusion": "success",
            "failed_checks": [],
        })]
    );
}

#[test_log::test(tokio::test)]
async fn a_check_run_delivered_for_a_commit_that_is_no_open_pulls_head_reads_no_checks() {
    let (mut world, pull) = world_with_a_pull().await;
    world
        .store
        .set_checks(
            pull,
            vec![job_record("build", 7, CheckState::Passed, "built")],
        )
        .await
        .unwrap();
    let reads = world.store.reads().head_checks;

    world
        .deliver(Delivered::Ci(Ci::Commit(
            "0123456789abcdef0123456789abcdef01234567".into(),
        )))
        .await;

    assert_eq!(world.store.reads().head_checks - reads, 0);
    assert_eq!(fixed_events(&world), Vec::<Value>::new());
}
