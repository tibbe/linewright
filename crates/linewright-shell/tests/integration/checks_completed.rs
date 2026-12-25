//! Settled checks on a pull request's head start runs: a failed check, with
//! the excerpt of its job's log, and later the checks of a new head that
//! pass; on a CI delivery for the head, before the next poll; and, with a
//! limit, only until the entry has started as many runs on the pull request
//! without a person acting on it.

use chrono::TimeDelta;
use linewright_core::domain::{CheckState, Login, Number, label};
use linewright_core::harness::Purpose;
use linewright_core::testing::*;
use linewright_shell::store::local::CheckRecord;
use linewright_shell::testing::*;
use linewright_shell::webhook::{Ci, Delivered};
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
    world_with_a_pull_and(PIPELINE).await
}

/// As [`world_with_a_pull`], with `pipeline` the pipeline.
async fn world_with_a_pull_and(pipeline: &str) -> (World, Number) {
    let mut world = World::new(crate::WRAPPER).await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", pipeline),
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

/// Pushes a commit to the branch of `pull` as Linewright, as a run that
/// fixes checks does, and has its checks fail, a minute after the last
/// poll, then polls. `attempt` tells the commits and the checks' jobs
/// apart.
async fn push_failing(world: &mut World, pull: Number, attempt: u64) {
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .commit(
            LINEWRIGHT,
            "report",
            &[("src/report.txt", &format!("attempt {attempt}\n"))],
            "Try again",
        )
        .await
        .unwrap();
    world
        .store
        .set_checks(
            pull,
            vec![job_record(
                "build",
                attempt,
                CheckState::Failed,
                "##[error]failed",
            )],
        )
        .await
        .unwrap();
    world.poll().await;
}

/// Linewright's comments on `pull`, in order.
pub(crate) async fn linewrights_comments(world: &World, pull: Number) -> Vec<String> {
    world
        .store
        .pull_read(pull)
        .await
        .comments
        .into_iter()
        .filter(|comment| comment.author == Login::new(LINEWRIGHT))
        .map(|comment| comment.body)
        .collect()
}

#[test_log::test(tokio::test)]
async fn an_entry_with_a_limit_hands_a_pull_whose_checks_keep_failing_to_a_person_once_until_they_comment()
 {
    let limited = PIPELINE.replace("    then: fix", "    limit: 2\n    then: fix");
    let (mut world, pull) = world_with_a_pull_and(&limited).await;

    for n in 1..=4 {
        push_failing(&mut world, pull, n).await;
    }

    assert_eq!(fixed_events(&world).len(), 2);
    assert!(
        world
            .store
            .pull_labels(pull)
            .iter()
            .any(|had| had == label::READY_FOR_HUMAN),
        "{:?}",
        world.store.pull_labels(pull)
    );
    assert_eq!(
        linewrights_comments(&world, pull).await,
        ["Linewright started 2 runs on this pull request from \
          `pull_request_checks_completed`, which is the pipeline's limit. It starts no more runs \
          from `pull_request_checks_completed` until a person acts on the pull request, such as \
          by commenting."]
    );

    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .comment_as("alice", pull, "Try once more.")
        .unwrap();
    world.poll().await;
    push_failing(&mut world, pull, 5).await;

    assert_eq!(fixed_events(&world).len(), 3);
    assert_eq!(linewrights_comments(&world, pull).await.len(), 1);
}
