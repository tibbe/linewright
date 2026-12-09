//! The outputs that a result asks for, made through the local store: in
//! order, each after the outputs it depends on, a failure stopping no other
//! output and failing the run after them, and a resume making again only
//! what failed and what needs it.

use chrono::TimeDelta;
use linewright_core::database::{Database, UpgradeSettings};
use linewright_core::domain::Number;
use linewright_core::harness::Purpose;
use linewright_core::runs::{End, Outcome, RunId, Runs};
use linewright_core::testing::*;
use serde_json::{Value, json};

/// A pipeline of one stage, `act`, whose agent can ask for comments,
/// labels, issues and statuses; an issue labeled `go` starts it.
const PIPELINE: &str = "\
workers:
  w: {}
on:
  - event: issue_labeled
    filter:
      labels: [go]
    then: act
stages:
  act:
    worker: w
    prompt: prompts/act.md
    result: results/act.schema.json
    can:
      add_comment: { max: 3 }
      add_labels: { max: 2 }
      remove_labels: { required-labels: [needs-triage] }
      create_issue: { max: 2 }
      set_issue_type: {}
      close_issue: {}
      set_issue_status: {}
    next:
      done: {}
";

const SCHEMA: &str =
    r#"{"type": "object", "properties": {"outcome": {"const": "done"}}, "required": ["outcome"]}"#;

/// A world whose repository holds the pipeline, seen once, whose stage
/// answers with `outputs`, and an issue labeled `go`, not yet seen.
async fn asked_for(outputs: Value) -> (World, Number) {
    let mut world = World::new().await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", PIPELINE),
                (".linewright/prompts/act.md", "Act on {{item}}.\n"),
                (".linewright/results/act.schema.json", SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.harness.on_stage("act", move |_| {
        Ok(json!({ "outcome": "done", "outputs": outputs.clone() }).into())
    });
    world.store.create_label("go");
    let issue = world
        .store
        .open_issue("alice", "Export", "It fails.", &["go"]);
    (world, issue)
}

async fn run_1(world: &World) -> linewright_core::runs::Recorded {
    Runs::new(
        Database::upgrade(&world.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    )
    .get(RunId::new(1).unwrap())
    .await
    .unwrap()
    .unwrap()
}

fn comments(world: &World, issue: Number) -> Vec<String> {
    world
        .issue(issue)
        .comments
        .iter()
        .map(|comment| comment.body.clone())
        .filter(|body| !body.starts_with("The run failed"))
        .collect()
}

/// A result whose label is missing from the repository, which a comment
/// depends on, between two comments that depend on nothing.
fn with_a_failing_label() -> Value {
    json!([
        { "type": "add_comment", "body": "First." },
        { "type": "add_labels", "labels": ["missing"], "output_id": "label" },
        { "type": "add_comment", "body": "Labeled.", "depends-on": "label" },
        { "type": "add_comment", "body": "Last." }
    ])
}

#[test_log::test(tokio::test)]
async fn a_failed_output_stops_no_other_and_fails_those_that_depend_on_it_and_then_the_run() {
    let (mut world, issue) = asked_for(with_a_failing_label()).await;

    world.poll().await;

    assert_eq!(comments(&world, issue), ["First.", "Last."]);
    let recorded = run_1(&world).await;
    assert_eq!(recorded.outcome(), Outcome::Failed);
    assert_eq!(
        recorded.state.reason(),
        Some(
            "outputs failed: `add_labels`: the repository has no label `missing`; \
             `add_comment`: `label` did not succeed"
        )
    );
    assert!(!world.store.has_label("missing"));
}

#[test_log::test(tokio::test)]
async fn a_resumed_run_makes_again_only_the_outputs_that_failed_and_those_that_need_them() {
    let (mut world, issue) = asked_for(with_a_failing_label()).await;
    world.poll().await;
    world.store.create_label("missing");
    world.clock.advance(TimeDelta::minutes(1));

    world.factory.resume(RunId::new(1).unwrap()).await.unwrap();
    world.poll().await;

    assert_eq!(comments(&world, issue), ["First.", "Last.", "Labeled."]);
    assert!(labels(&world.issue(issue)).contains(&"missing"));
    assert_eq!(run_1(&world).await.outcome(), Outcome::Done);
    let purposes: Vec<Purpose> = world
        .harness
        .turns()
        .into_iter()
        .map(|t| t.purpose)
        .collect();
    assert_eq!(
        purposes,
        [Purpose::Stage("act".into())],
        "no agent works again"
    );
}

#[test_log::test(tokio::test)]
async fn an_output_whose_item_lacks_its_required_labels_is_skipped_and_has_not_failed() {
    let (mut world, issue) = asked_for(json!([
        { "type": "remove_labels", "labels": ["go"] },
        { "type": "add_comment", "body": "Done." }
    ]))
    .await;

    world.poll().await;

    assert!(labels(&world.issue(issue)).contains(&"go"), "it is skipped");
    assert_eq!(comments(&world, issue), ["Done."]);
    assert_eq!(run_1(&world).await.outcome(), Outcome::Done);
}

#[test_log::test(tokio::test)]
async fn a_result_that_asks_for_more_than_max_goes_back_to_the_session() {
    let (mut world, issue) = asked_for(json!([
        { "type": "add_comment", "body": "1" },
        { "type": "add_comment", "body": "2" },
        { "type": "add_comment", "body": "3" },
        { "type": "add_comment", "body": "4" }
    ]))
    .await;

    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(turns.len(), 2, "the result goes back once");
    assert_eq!(
        turns[1].prompt,
        "Your final message could not be used: it asks for 4 `add_comment` outputs, and the \
         stage may ask for at most 3\n\nAnswer again with only the result JSON object.\n"
    );
    assert_eq!(
        comments(&world, issue),
        Vec::<String>::new(),
        "nothing is written"
    );
    assert_eq!(run_1(&world).await.outcome(), Outcome::Failed);
}

#[test_log::test(tokio::test)]
async fn an_issue_type_that_the_repository_lacks_goes_back_to_the_session() {
    let (mut world, issue) = asked_for(json!([
        { "type": "add_comment", "body": "Typed." },
        { "type": "set_issue_type", "issue_type": "Bug" }
    ]))
    .await;

    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(turns.len(), 2, "the result goes back once");
    assert_eq!(
        turns[1].prompt,
        "Your final message could not be used: its `issue_type` is `Bug`, and the repository \
         has no issue types\n\nAnswer again with only the result JSON object.\n"
    );
    assert_eq!(
        comments(&world, issue),
        Vec::<String>::new(),
        "nothing is written"
    );
}

#[test_log::test(tokio::test)]
async fn closing_the_runs_issue_comments_closes_it_and_ends_the_run_done() {
    let (mut world, issue) = asked_for(json!([
        { "type": "close_issue", "body": "Not a bug.", "state_reason": "not_planned" }
    ]))
    .await;

    world.poll().await;

    assert_eq!(comments(&world, issue), ["Not a bug."]);
    assert!(!world.issue(issue).open);
    assert_eq!(run_1(&world).await.outcome(), Outcome::Done);
}

#[test_log::test(tokio::test)]
async fn a_status_that_would_close_the_issue_without_allow_close_goes_back_and_nothing_is_written()
{
    let (mut world, issue) = asked_for(json!([
        { "type": "add_comment", "body": "Finished." },
        { "type": "set_issue_status", "status": "Done" }
    ]))
    .await;

    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(turns.len(), 2, "the result goes back once");
    assert_eq!(
        turns[1].prompt,
        format!(
            "Your final message could not be used: the status `Done` would close the issue \
             #{}, and the stage may not close an issue\n\nAnswer again with only the result JSON \
             object.\n",
            issue.0
        )
    );
    assert_eq!(
        comments(&world, issue),
        Vec::<String>::new(),
        "nothing is written"
    );
    assert!(world.issue(issue).open);
}

#[test_log::test(tokio::test)]
async fn a_status_whose_issue_was_closed_after_the_check_is_skipped_saying_why() {
    let (mut world, issue) = asked_for(json!([
        { "type": "close_issue", "body": "Not a bug." },
        { "type": "set_issue_status", "status": "In progress" }
    ]))
    .await;

    world.poll().await;

    assert_eq!(
        world.harness.turns().len(),
        1,
        "the result passes the check"
    );
    assert!(!world.issue(issue).open, "it is not opened again");
    let ends = Runs::new(
        Database::upgrade(&world.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    )
    .ends(RunId::new(1).unwrap())
    .await
    .unwrap();
    let whys: Vec<&End> = ends.values().collect();
    assert_eq!(
        whys,
        [
            &End::Done { warnings: vec![] },
            &End::Skipped {
                why: format!(
                    "the status `In progress` would open {issue}, which is closed now, and \
                     `allow-reopen` is false"
                )
            }
        ]
    );
}
