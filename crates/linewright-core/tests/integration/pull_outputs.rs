//! The outputs on a pull request, made by a run on it through the local
//! store: review comments held for one review, and replies whose comments
//! the pull request lacks sent back.

use chrono::TimeDelta;
use linewright_core::database::{Database, UpgradeSettings};
use linewright_core::domain::{Login, Number, ReviewState};
use linewright_core::runs::{Outcome, RunId, Runs};
use linewright_core::store::Store as _;
use linewright_core::store::changes::ItemRead;
use linewright_core::testing::*;
use serde_json::{Value, json};

/// A pipeline of one stage, `review`, that a review of a pull request
/// starts.
const PIPELINE: &str = "\
workers:
  w: {}
on:
  - event: pull_request_review_submitted
    then: review
stages:
  review:
    worker: w
    prompt: prompts/review.md
    result: results/review.schema.json
    can:
      create_pull_request_review_comment: {}
      submit_pull_request_review: {}
      reply_to_pull_request_review_comment: {}
      resolve_pull_request_review_thread: {}
      add_comment: {}
    next:
      done: {}
";

const SCHEMA: &str =
    r#"{"type": "object", "properties": {"outcome": {"const": "done"}}, "required": ["outcome"]}"#;

/// A world whose stage answers with `outputs`, and a pull request of
/// alice's that changes `src/export.rs`, which bob has just reviewed with
/// a comment on it, not yet seen.
async fn reviewed(outputs: Value) -> (World, Number) {
    reviewed_in(PIPELINE, outputs).await
}

/// [`reviewed`], with `pipeline` as the repository's pipeline.
async fn reviewed_in(pipeline: &str, outputs: Value) -> (World, Number) {
    let mut world = World::new().await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", pipeline),
                (".linewright/prompts/review.md", "Review {{item}}.\n"),
                (".linewright/results/review.schema.json", SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    let pull = world
        .store
        .open_pull_as(
            "alice",
            "export",
            "Stream the export",
            "",
            &[("src/export.rs", "fn export() {}\n")],
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.harness.on_stage("review", move |_| {
        Ok(json!({ "outcome": "done", "outputs": outputs.clone() }).into())
    });
    world
        .store
        .review_as(
            "bob",
            pull,
            ReviewState::Commented,
            "",
            &[("src/export.rs", "Why?")],
        )
        .await
        .unwrap();
    (world, pull)
}

#[test_log::test(tokio::test)]
async fn review_comments_without_a_review_are_posted_as_one_comment_review() {
    let (mut world, pull) = reviewed(json!([
        { "type": "create_pull_request_review_comment", "path": "src/export.rs", "line": 1,
          "body": "Stream it here." },
        { "type": "add_comment", "body": "Reviewed." },
        { "type": "create_pull_request_review_comment", "path": "src/export.rs", "line": 1,
          "body": "And here." }
    ]))
    .await;

    world.poll().await;

    let read = world.store.pull_read(pull).await;
    let linewrights: Vec<_> = read
        .reviews
        .iter()
        .filter(|review| review.author.as_str() == LINEWRIGHT)
        .map(|review| review.state)
        .collect();
    assert_eq!(linewrights, [ReviewState::Commented], "one review");
    let opened: Vec<&str> = read
        .threads
        .iter()
        .filter(|thread| thread.opened_by().map(Login::as_str) == Some(LINEWRIGHT))
        .map(|thread| thread.comments[0].body.as_str())
        .collect();
    assert_eq!(opened, ["Stream it here.", "And here."]);
    assert_eq!(read.comments.len(), 1);
}

#[test_log::test(tokio::test)]
async fn a_reply_to_a_comment_that_the_pull_request_lacks_goes_back_and_nothing_is_written() {
    let (mut world, pull) = reviewed(json!([
        { "type": "add_comment", "body": "On it." },
        { "type": "reply_to_pull_request_review_comment", "comment_id": "PRRC_gone",
          "body": "Done." }
    ]))
    .await;

    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(turns.len(), 2, "the result goes back once");
    assert_eq!(
        turns[1].prompt,
        "Your final message could not be used: no review comment of the pull request has the \
         ID `PRRC_gone`\n\nAnswer again with only the result JSON object.\n"
    );
    let written: Vec<String> = world
        .store
        .pull_read(pull)
        .await
        .comments
        .into_iter()
        .map(|comment| comment.body)
        .filter(|body| !body.starts_with("The run failed"))
        .collect();
    assert_eq!(written, Vec::<String>::new(), "nothing is written");
}

#[test_log::test(tokio::test)]
async fn a_reply_to_a_comment_that_its_pull_request_lacks_goes_back_though_another_pull_request_cannot_be_read()
 {
    let pipeline = PIPELINE.replace(
        "reply_to_pull_request_review_comment: {}",
        "reply_to_pull_request_review_comment: { target: '*', max: 2 }",
    );
    let (mut world, pull) = reviewed_in(&pipeline, json!([])).await;
    world.harness.on_stage("review", move |_| {
        Ok(json!({ "outcome": "done", "outputs": [
            { "type": "reply_to_pull_request_review_comment", "comment_id": "PRRC_gone",
              "body": "Done.", "pull_request_number": pull.0 },
            { "type": "reply_to_pull_request_review_comment", "comment_id": "PRRC_else",
              "body": "Done.", "pull_request_number": 404 }
        ] })
        .into())
    });

    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(turns.len(), 2, "the result goes back once");
    assert_eq!(
        turns[1].prompt,
        "Your final message could not be used: no review comment of the pull request has the \
         ID `PRRC_gone`\n\nAnswer again with only the result JSON object.\n"
    );
}

#[test_log::test(tokio::test)]
async fn a_reply_is_posted_in_the_thread_of_its_comment_which_is_then_resolved() {
    let (mut world, pull) = reviewed(json!([])).await;
    let Some(ItemRead::Pull(reviewed)) = world.store.item(pull).await.unwrap() else {
        panic!("{pull} is not read as a pull request");
    };
    let thread = reviewed.review_threads[0].id.clone();
    let comment = reviewed.review_threads[0].comments[0].clone();
    world.harness.on_stage("review", move |_| {
        Ok(json!({ "outcome": "done", "outputs": [
            { "type": "reply_to_pull_request_review_comment", "comment_id": comment,
              "body": "Because." },
            { "type": "resolve_pull_request_review_thread", "thread_id": thread }
        ] })
        .into())
    });

    world.poll().await;

    let read = world.store.pull_read(pull).await;
    let bodies: Vec<&str> = read.threads[0]
        .comments
        .iter()
        .map(|c| c.body.as_str())
        .collect();
    assert_eq!(bodies, ["Why?", "Because."]);
    assert!(read.threads[0].resolved);
}

#[test_log::test(tokio::test)]
async fn with_target_any_a_thread_of_another_pull_request_than_the_runs_is_resolved() {
    let pipeline = PIPELINE.replace(
        "resolve_pull_request_review_thread: {}",
        "resolve_pull_request_review_thread: { target: '*' }",
    );
    let mut world = World::new().await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", pipeline.as_str()),
                (".linewright/prompts/review.md", "Review {{item}}.\n"),
                (".linewright/results/review.schema.json", SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    let other = world
        .store
        .open_pull_as(
            "carol",
            "import",
            "Stream the import",
            "",
            &[("src/import.rs", "fn import() {}\n")],
        )
        .await
        .unwrap();
    world
        .store
        .review_as(
            "bob",
            other,
            ReviewState::Commented,
            "",
            &[("src/import.rs", "Why?")],
        )
        .await
        .unwrap();
    let thread = world.store.pull_read(other).await.threads[0].id.clone();
    let pull = world
        .store
        .open_pull_as(
            "alice",
            "export",
            "Stream the export",
            "",
            &[("src/export.rs", "fn export() {}\n")],
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.harness.on_stage("review", move |_| {
        Ok(json!({ "outcome": "done", "outputs": [
            { "type": "resolve_pull_request_review_thread", "thread_id": thread }
        ] })
        .into())
    });
    world
        .store
        .review_as("bob", pull, ReviewState::Commented, "Looks fine.", &[])
        .await
        .unwrap();

    world.poll().await;

    assert_eq!(world.harness.turns().len(), 1, "one run, on {pull}");
    assert!(world.store.pull_read(other).await.threads[0].resolved);
}

/// [`PIPELINE`], whose agent can also ask for labels.
fn with_labels() -> String {
    PIPELINE.replace("add_comment: {}", "add_comment: {}\n      add_labels: {}")
}

/// A review with two comments, one of which depends on a label that the
/// repository lacks.
fn a_review_with_a_comment_whose_label_fails() -> Value {
    json!([
        { "type": "add_labels", "labels": ["missing"], "output_id": "label" },
        { "type": "create_pull_request_review_comment", "path": "src/export.rs", "line": 1,
          "body": "Stream it here.", "depends-on": "label" },
        { "type": "create_pull_request_review_comment", "path": "src/export.rs", "line": 1,
          "body": "And here." },
        { "type": "submit_pull_request_review", "body": "Two points." }
    ])
}

/// The reviews that Linewright posted on `pull`, each by its body and the
/// bodies of the threads that it opened.
async fn linewrights_reviews(world: &World, pull: Number) -> (Vec<String>, Vec<String>) {
    let read = world.store.pull_read(pull).await;
    let reviews = read
        .reviews
        .iter()
        .filter(|review| review.author.as_str() == LINEWRIGHT)
        .map(|review| review.body.clone())
        .collect();
    let opened = read
        .threads
        .iter()
        .filter(|thread| thread.opened_by().map(Login::as_str) == Some(LINEWRIGHT))
        .map(|thread| thread.comments[0].body.clone())
        .collect();
    (reviews, opened)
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

#[test_log::test(tokio::test)]
async fn a_review_whose_comment_fails_is_not_posted_and_fails_with_each_of_its_comments() {
    let (mut world, pull) =
        reviewed_in(&with_labels(), a_review_with_a_comment_whose_label_fails()).await;

    world.poll().await;

    assert_eq!(
        linewrights_reviews(&world, pull).await,
        (vec![], vec![]),
        "no review"
    );
    let recorded = run_1(&world).await;
    assert_eq!(recorded.outcome(), Outcome::Failed);
    assert_eq!(
        recorded.state.reason(),
        Some(
            "outputs failed: `add_labels`: the repository has no label `missing`; \
             `create_pull_request_review_comment`: `label` did not succeed; \
             `create_pull_request_review_comment`: a review comment that it posts did not \
             succeed; `submit_pull_request_review`: a review comment that it posts did not \
             succeed"
        )
    );
}

#[test_log::test(tokio::test)]
async fn a_resumed_run_whose_review_comment_failed_makes_the_whole_review_again() {
    let (mut world, pull) =
        reviewed_in(&with_labels(), a_review_with_a_comment_whose_label_fails()).await;
    world.poll().await;
    world.store.create_label("missing");
    world.clock.advance(TimeDelta::minutes(1));

    world.factory.resume(RunId::new(1).unwrap()).await.unwrap();
    world.poll().await;

    assert_eq!(
        linewrights_reviews(&world, pull).await,
        (
            vec!["Two points.".to_string()],
            vec!["Stream it here.".to_string(), "And here.".to_string()]
        )
    );
    assert_eq!(run_1(&world).await.outcome(), Outcome::Done);
}

#[test_log::test(tokio::test)]
async fn review_comments_without_a_review_on_two_pull_requests_are_posted_as_a_review_on_each() {
    let pipeline = PIPELINE.replace(
        "create_pull_request_review_comment: {}",
        "create_pull_request_review_comment: { target: '*', max: 3 }",
    );
    let (mut world, pull) = reviewed_in(&pipeline, json!([])).await;
    let other = world
        .store
        .open_pull_as(
            "carol",
            "import",
            "Stream the import",
            "",
            &[("src/import.rs", "fn import() {}\n")],
        )
        .await
        .unwrap();
    world.harness.on_stage("review", move |_| {
        Ok(json!({ "outcome": "done", "outputs": [
            { "type": "create_pull_request_review_comment", "path": "src/import.rs", "line": 1,
              "body": "Stream it here.", "pull_request_number": other.0 },
            { "type": "create_pull_request_review_comment", "path": "src/export.rs", "line": 1,
              "body": "Here too.", "pull_request_number": pull.0 },
            { "type": "create_pull_request_review_comment", "path": "src/import.rs", "line": 1,
              "body": "And here.", "pull_request_number": other.0 },
            { "type": "add_comment", "body": "Reviewed." }
        ] })
        .into())
    });

    world.poll().await;

    assert_eq!(
        linewrights_reviews(&world, other).await,
        (
            vec![String::new()],
            vec!["Stream it here.".to_string(), "And here.".to_string()]
        )
    );
    assert_eq!(
        linewrights_reviews(&world, pull).await,
        (vec![String::new()], vec!["Here too.".to_string()])
    );
    assert_eq!(run_1(&world).await.outcome(), Outcome::Done);
}
