//! The outputs on a pull request, made by a run on it through the local
//! store: review comments held for one review, and replies whose comments
//! the pull request lacks sent back.

use chrono::TimeDelta;
use linewright_core::domain::{Login, Number, ReviewState};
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
