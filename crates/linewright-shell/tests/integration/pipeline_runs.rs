//! The repository's pipeline, run: an event that an entry of `on` fits
//! starts a run, which goes through its agent stages and their outputs to
//! its end, goes on where it was after a restart, and is cancelled when a
//! person stops it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::TimeDelta;
use linewright_core::clock::Clock as _;
use linewright_core::cost::{Figures, Spend, Tokens, TurnSpend, Usd};
use linewright_core::domain::{Login, Number};
use linewright_core::harness::{HarnessKind, NotInstalled, Purpose, SessionError, SessionRef};
use linewright_core::runs::{AfterFailing, Outcome, Output, RunId, StageVisit};
use linewright_core::store::events::OVERLAP;
use linewright_core::testing::*;
use linewright_core::transcript::SessionRecord;
use linewright_core::work_settings::Effort;
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;
use linewright_shell::store::local::Write;
use linewright_shell::testing::*;
use serde_json::json;

/// A pipeline of one worker, `builder`, whose `design` stage can comment
/// and file issues and leads to `implement`, which can open a pull
/// request. An issue labeled `ready-for-agent` starts it.
const PIPELINE: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: design
stages:
  design:
    worker: builder
    prompt: prompts/design.md
    result: results/design.schema.json
    can:
      add_comment: {}
      create_issue: { max: 2 }
    next:
      designed:
        then: implement
  implement:
    worker: builder
    prompt: prompts/implement.md
    result: results/implement.schema.json
    can:
      create_pull_request: { draft: true }
    next:
      done: {}
";

const DESIGN_SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "designed" }
  },
  "required": ["outcome"]
}
"#;

const IMPLEMENT_SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "done" }
  },
  "required": ["outcome"]
}
"#;

const DESIGN_PROMPT: &str = "Design the item.\n\n{{facts}}\n\n{{item}}\n\n{{event}}\n";
const IMPLEMENT_PROMPT: &str = "Build what you designed.\n\n{{item}}\n";

/// Commits the pipeline's files to `main`, with `pipeline` as its file.
async fn commit_pipeline(world: &World, pipeline: &str) {
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", pipeline),
                (".linewright/prompts/design.md", DESIGN_PROMPT),
                (".linewright/prompts/implement.md", IMPLEMENT_PROMPT),
                (".linewright/results/design.schema.json", DESIGN_SCHEMA),
                (
                    ".linewright/results/implement.schema.json",
                    IMPLEMENT_SCHEMA,
                ),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
}

/// The result schema that ends `prompt`, in `result.md`'s `json` fence.
fn schema_sent(prompt: &str) -> serde_json::Value {
    let (before, fenced) = prompt
        .rsplit_once("```json\n")
        .unwrap_or_else(|| panic!("no json fence: {prompt}"));
    assert!(
        before.ends_with(
            "matches this JSON Schema, and nothing else. Put no text and no code fence\n\
             around it.\n\n"
        ),
        "{prompt}"
    );
    let schema = fenced
        .strip_suffix("```\n")
        .unwrap_or_else(|| panic!("the fence does not end the prompt: {prompt}"));
    serde_json::from_str(schema).unwrap()
}

/// The `type` of each output that `schema`'s `outputs` allows.
fn output_types(schema: &serde_json::Value) -> Vec<String> {
    schema["properties"]["outputs"]["items"]["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|shape| {
            shape["properties"]["type"]["const"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

/// A world whose repository holds the pipeline, seen once.
async fn with_the_pipeline() -> World {
    let mut world = World::new(crate::WRAPPER).await;
    commit_pipeline(&world, PIPELINE).await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
}

/// Opens an issue that asks for the pipeline's work.
fn ask_for_work(world: &World) -> Number {
    world.store.open_issue(
        "alice",
        "Export the report",
        "It fails.",
        &["ready-for-agent"],
    )
}

fn designed() -> serde_json::Value {
    json!({
        "outcome": "designed",
        "outputs": [
            { "type": "add_comment", "body": "Stream the report." },
            { "type": "create_issue", "temporary_id": "lw_stream", "title": "Stream the report",
              "body": "Write it as it goes." },
            { "type": "create_issue", "title": "Export it", "body": "Then export.",
              "blocked_by": "lw_stream" }
        ]
    })
}

/// Commits a change in the session's clone at `dir`.
fn commit_in(dir: &Path) {
    std::fs::write(dir.join("src/report.txt"), "streamed\n").unwrap();
    for args in [
        &["add", "-A"][..],
        &[
            "commit",
            "--quiet",
            "--allow-empty",
            "-m",
            "Stream the report",
        ],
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

/// Has the stages design and build as asked.
fn scripted_to_build(world: &World) {
    world.harness.on_stage("design", |_| Ok(designed().into()));
    world.harness.on_stage("implement", |call| {
        commit_in(&call.spec.dir);
        Ok(json!({
            "outcome": "done",
            "outputs": [
                { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
            ]
        })
        .into())
    });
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
async fn a_stages_session_is_given_and_records_the_effort_its_model_maps_it_to() {
    let mut world = with_the_pipeline().await;
    let name = model(MODEL).name().to_string();
    world.harness.supports_effort(&name, &[Effort::High]);
    scripted_to_build(&world);
    ask_for_work(&world);

    world.poll().await;

    let given: Vec<Option<Effort>> = world.harness.turns().iter().map(|t| t.effort).collect();
    assert_eq!(given, [Some(Effort::High), Some(Effort::High)]);
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    let efforts: Vec<Option<Effort>> = recorded.sessions.iter().map(|s| s.ran.effort).collect();
    assert_eq!(efforts, [Some(Effort::High)]);
}

#[test_log::test(tokio::test)]
async fn a_stages_session_on_a_model_without_effort_is_given_and_records_none() {
    let mut world = with_the_pipeline().await;
    let name = model(MODEL).name().to_string();
    world.harness.supports_effort(&name, &[]);
    scripted_to_build(&world);
    ask_for_work(&world);

    world.poll().await;

    let given: Vec<Option<Effort>> = world.harness.turns().iter().map(|t| t.effort).collect();
    assert_eq!(given, [None, None]);
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    let efforts: Vec<Option<Effort>> = recorded.sessions.iter().map(|s| s.ran.effort).collect();
    assert_eq!(efforts, [None]);
}

#[test_log::test(tokio::test)]
async fn a_labeled_issue_starts_a_run_through_two_stages_of_one_worker_to_a_pull_request() {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    let issue = ask_for_work(&world);

    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(
        turns.iter().map(|t| t.purpose.clone()).collect::<Vec<_>>(),
        [
            Purpose::Stage("design".into()),
            Purpose::Stage("implement".into())
        ]
    );
    assert_eq!(turns[0].from, None, "the first stage starts the session");
    let Some(SessionRef::Id(_)) = &turns[1].from else {
        panic!("the second stage resumes the session: {:?}", turns[1].from);
    };
    assert!(
        turns[0].prompt.starts_with("Design the item."),
        "{}",
        turns[0].prompt
    );
    assert!(
        turns[0].prompt.contains("\"event\": \"issue_labeled\""),
        "{}",
        turns[0].prompt
    );
    assert!(
        turns[0].prompt.contains("\"title\": \"Export the report\""),
        "{}",
        turns[0].prompt
    );
    assert!(
        turns[1].prompt.contains("Stream the report."),
        "the later stage reads the item as it is then, with the design's comment: {}",
        turns[1].prompt
    );
    let design_schema = schema_sent(&turns[0].prompt);
    assert_eq!(
        design_schema["properties"]["outcome"],
        json!({"const": "designed"}),
        "the stage's schema ends its prompt"
    );
    assert_eq!(
        output_types(&design_schema),
        ["add_comment", "create_issue"],
        "with the outputs that its stage can ask for"
    );
    let implement_schema = schema_sent(&turns[1].prompt);
    assert_eq!(
        implement_schema["properties"]["outcome"],
        json!({"const": "done"}),
        "a later stage's schema ends its prompt too"
    );
    assert_eq!(output_types(&implement_schema), ["create_pull_request"]);

    let runs = runs_of(&world).await;
    let recorded = runs.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Done);
    let stages: Vec<(&str, Option<&str>)> = recorded
        .stages
        .leaves()
        .map(|s| (s.stage.as_str(), s.outcome.as_deref()))
        .collect();
    assert_eq!(
        stages,
        [("design", Some("designed")), ("implement", Some("done"))]
    );
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    let filed: Vec<Output> = recorded.stages.top()[0].outputs();
    assert_eq!(filed.len(), 2, "{filed:?}");
    assert_eq!(
        recorded.stages.top()[1].outputs(),
        [Output::PullRequest(pull.0)]
    );
    let sessions = &recorded.sessions;
    assert_eq!(
        sessions.len(),
        1,
        "one session for the worker: {sessions:?}"
    );
    assert_eq!(sessions[0].worker, "builder");
    let record = SessionRecord::read(&sessions[0].dir).unwrap();
    let prompts: Vec<(&str, &str)> = record
        .stages
        .iter()
        .map(|(file, stage)| (file.as_str(), stage.as_str()))
        .collect();
    assert_eq!(
        prompts,
        [("brief.md", "design"), ("followup-1.md", "implement")],
        "each stage's prompt is recorded as that stage's"
    );
    let worked_in = linewright_db::testing::BackDoor::open(&world.work_dir)
        .await
        .unwrap()
        .column_opt_i64("SELECT session FROM run_stages WHERE run = 1 ORDER BY visit")
        .await
        .unwrap();
    assert_eq!(
        worked_in,
        [Some(0), Some(0)],
        "each stage is recorded as working in the worker's session"
    );

    let journal: Vec<String> = runs
        .writes(run(1))
        .await
        .unwrap()
        .into_iter()
        .map(|action| action.intent["write"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        journal,
        ["comment", "file-issue", "file-issue", "push", "open-pull"],
        "the outputs in the order of the result, each write once"
    );

    let issue_now = world.issue(issue);
    assert_eq!(last_comment(&issue_now), "Stream the report.");
    assert!(
        !issue_now.assignees.contains(&Login::new(LINEWRIGHT)),
        "Linewright lets go of the item once the run ends"
    );
    let read = world.store.pull_read(pull).await;
    assert_eq!(read.head_ref, "linewright/1-export-the-report");
    assert_eq!(read.body, format!("It streams.\n\nFixes {issue}"));
    let [stream, export] = filed[..] else {
        panic!("{filed:?}")
    };
    let export = world.issue(export.number());
    assert_eq!(
        export
            .blocked_by
            .iter()
            .map(|b| b.number)
            .collect::<Vec<_>>(),
        [stream.number()],
        "an issue blocked by the `temporary_id` of another is marked as blocked by it"
    );
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn an_event_on_an_item_that_a_working_run_holds_waits_and_starts_its_run_when_that_one_ends()
{
    let mut world = with_the_pipeline().await;
    let (mut gate, post) = gate();
    let post = std::sync::Arc::new(post);
    let first_design = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    world.harness.on_stage("design", move |_| {
        if first_design.swap(false, std::sync::atomic::Ordering::SeqCst) {
            post.wait();
        }
        Ok(designed().into())
    });
    world.harness.on_stage("implement", |call| {
        commit_in(&call.spec.dir);
        Ok(json!({
            "outcome": "done",
            "outputs": [
                { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
            ]
        })
        .into())
    });
    let issue = ask_for_work(&world);
    world.factory.cycle().await.unwrap();
    gate.begun().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.store.unlabel_as(issue, "ready-for-agent").unwrap();
    world
        .store
        .label_as("alice", issue, "ready-for-agent")
        .unwrap();

    world.factory.cycle().await.unwrap();

    let runs = runs_of(&world).await;
    assert!(
        runs.get(run(2)).await.unwrap().is_none(),
        "the event waits while the first run works"
    );

    gate.release();
    world.factory.settle().await;

    let first = runs.get(run(1)).await.unwrap().unwrap();
    let second = runs.get(run(2)).await.unwrap().unwrap();
    assert_eq!(first.outcome(), Outcome::Done);
    assert_eq!(second.outcome(), Outcome::Done);
    assert_eq!(second.item_number(), Some(issue));
    assert!(
        second.started_at >= first.state.ended_at().unwrap(),
        "the second run starts once the first ends"
    );
    assert_eq!(
        second.branch.as_deref(),
        Some("linewright/1-export-the-report"),
        "a later run on the issue goes on from its branch"
    );
}

/// A world whose repository holds the pipeline, seen once, with a comment
/// on an issue starting a run at `design` too.
async fn with_comments_starting_runs() -> World {
    let mut world = World::new(crate::WRAPPER).await;
    let on_comments = "  - event: issue_commented\n    then: design\nstages:\n";
    commit_pipeline(&world, &PIPELINE.replacen("stages:\n", on_comments, 1)).await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn the_board_shows_two_comments_waiting_for_a_hold_as_one_event_waiting_since_the_first() {
    let mut world = with_comments_starting_runs().await;
    world.factory.draining().cancel();
    let issue = ask_for_work(&world);
    world.factory.cycle().await.unwrap();
    let mut before_comments = vec![];
    for author in ["alice", "bob"] {
        world.clock.advance(TimeDelta::minutes(1));
        before_comments.push(world.clock.now());
        world
            .store
            .comment_as(author, issue, "Stream it instead.")
            .unwrap();
        world.factory.cycle().await.unwrap();
    }

    let view = view_served(world).await;

    let waiting: Vec<_> = view
        .work
        .waiting
        .iter()
        .map(|waiting| (waiting.item, waiting.at))
        .collect();
    let [labeled, commented] = waiting[..] else {
        panic!("not the label's event and one comment's: {waiting:?}");
    };
    assert_eq!(labeled.0, Some(issue));
    assert!(labeled.1 < before_comments[0], "{waiting:?}");
    assert_eq!(commented.0, Some(issue));
    assert!(
        (before_comments[0]..before_comments[1]).contains(&commented.1),
        "since the first comment: {waiting:?}"
    );
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn two_comments_on_an_item_that_a_working_run_holds_start_one_run_once_it_ends_for_the_newer()
{
    let mut world = with_comments_starting_runs().await;
    let (mut gate, post) = gate();
    let post = Arc::new(post);
    let designs = Arc::new(AtomicUsize::new(0));
    world.harness.on_stage("design", move |_| {
        if designs.fetch_add(1, Ordering::SeqCst) == 0 {
            post.wait();
        }
        Ok(json!({ "outcome": "designed" }).into())
    });
    world
        .harness
        .on_stage("implement", |_| Ok(json!({ "outcome": "done" }).into()));
    let issue = ask_for_work(&world);
    world.factory.cycle().await.unwrap();
    gate.begun().await;
    for author in ["alice", "bob"] {
        world.clock.advance(TimeDelta::minutes(1));
        world
            .store
            .comment_as(author, issue, "Stream it instead.")
            .unwrap();
        world.factory.cycle().await.unwrap();
    }

    gate.release();
    world.factory.settle().await;

    let runs = runs_of(&world).await;
    let second = runs.get(run(2)).await.unwrap().unwrap();
    assert_eq!(second.item_number(), Some(issue));
    assert_eq!(
        second.started_by.event,
        json!({ "event": "issue_commented", "actor": "bob" })
    );
    assert!(
        runs.get(run(3)).await.unwrap().is_none(),
        "the newer comment replaced the older as it waited"
    );
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_conflict_on_a_pull_request_that_a_working_run_holds_starts_its_run_once_that_one_ends() {
    let mut world = World::new(crate::WRAPPER).await;
    let pipeline = PIPELINE
        .replacen(
            "stages:\n",
            "  - event: pull_request_conflicted\n    then: polish\nstages:\n",
            1,
        )
        .replace(
            "      done: {}\n",
            "      done:\n        then: polish\n  polish:\n    worker: builder\n    \
             prompt: prompts/implement.md\n    result: results/implement.schema.json\n    \
             next:\n      done: {}\n",
        );
    commit_pipeline(&world, &pipeline).await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .harness
        .on_stage("design", |_| Ok(json!({ "outcome": "designed" }).into()));
    world.harness.on_stage("implement", |call| {
        commit_in(&call.spec.dir);
        Ok(json!({
            "outcome": "done",
            "outputs": [
                { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
            ]
        })
        .into())
    });
    let (mut gate, post) = gate();
    let post = Arc::new(post);
    let polished = Arc::new(AtomicUsize::new(0));
    world.harness.on_stage("polish", move |_| {
        if polished.fetch_add(1, Ordering::SeqCst) == 0 {
            post.wait();
        }
        Ok(json!({ "outcome": "done" }).into())
    });
    ask_for_work(&world);
    world.factory.cycle().await.unwrap();
    gate.begun().await;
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

    let runs = runs_of(&world).await;
    assert!(
        runs.get(run(2)).await.unwrap().is_none(),
        "the conflict waits while the first run works"
    );

    gate.release();
    world.factory.settle().await;

    let second = runs.get(run(2)).await.unwrap().unwrap();
    assert_eq!(
        second.started_by.event_name(),
        Some("pull_request_conflicted"),
        "the conflict is still about the pull request's head"
    );
}

#[test_log::test(tokio::test)]
async fn a_result_that_fails_its_schema_goes_back_and_then_fails_the_run_on_its_item() {
    let mut world = with_the_pipeline().await;
    world.harness.on_stage("design", |_| {
        Ok(json!({ "outcome": "designed", "outputs": "none" }).into())
    });
    world
        .harness
        .reports_spend(TurnSpend::OfTurn(Figures(BTreeMap::from([(
            "opus".to_string(),
            Spend {
                tokens: None,
                usd: Usd::new(0.25),
            },
        )]))));
    let issue = ask_for_work(&world);

    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(turns.len(), 2, "the result goes back once: {turns:?}");
    assert_eq!(
        turns[1].prompt,
        "Your final message could not be used: `/outputs`: \"none\" is not of type \"array\"\n\nAnswer again with only the result JSON object.\n"
    );
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Failed);
    let reason = "its result was not accepted: `/outputs`: \"none\" is not of type \"array\"";
    assert_eq!(recorded.state.reason(), Some(reason));
    assert_eq!(
        stage_dollars(&recorded.stages.top()[0]),
        Some(0.5),
        "the stage where the run failed costs both its turns"
    );
    let issue_now = world.issue(issue);
    assert_eq!(
        last_comment(&issue_now),
        format!(
            "The run failed: {reason}.\n\nThe end of the session's log:\n\n```\n{{\"outcome\":\"designed\",\"outputs\":\"none\"}}\n```"
        ),
        "the log's tail is the last message the result was read from"
    );
    assert!(
        labels(&issue_now).contains(&"ready-for-human"),
        "{:?}",
        labels(&issue_now)
    );
}

/// What a session spent so far, in dollars, as a harness that gives the
/// session's figures at the end of each turn.
fn session_so_far(dollars: f64) -> TurnSpend {
    TurnSpend::OfSessionSoFar(Figures(BTreeMap::from([(
        "opus".to_string(),
        Spend {
            tokens: None,
            usd: Usd::new(dollars),
        },
    )])))
}

/// A stage's cost in dollars, as its run's record keeps it.
fn stage_dollars(stage: &StageVisit) -> Option<f64> {
    stage
        .cost()
        .as_ref()
        .and_then(|figures| figures.0.get("opus"))
        .and_then(|spend| spend.usd)
        .map(Usd::dollars)
}

#[test_log::test(tokio::test)]
async fn a_stage_whose_result_went_back_once_costs_both_its_turns_and_a_later_stage_only_its_own() {
    let mut world = with_the_pipeline().await;
    let designer = world.harness.clone();
    let design_turns = Arc::new(AtomicUsize::new(0));
    world.harness.on_stage("design", move |_| {
        if design_turns.fetch_add(1, Ordering::SeqCst) == 0 {
            designer.reports_spend(session_so_far(0.25));
            Ok(json!({ "outcome": "designed", "outputs": "none" }).into())
        } else {
            designer.reports_spend(session_so_far(0.75));
            Ok(designed().into())
        }
    });
    let implementer = world.harness.clone();
    world.harness.on_stage("implement", move |call| {
        implementer.reports_spend(session_so_far(2.0));
        commit_in(&call.spec.dir);
        Ok(json!({
            "outcome": "done",
            "outputs": [
                { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
            ]
        })
        .into())
    });
    ask_for_work(&world);

    world.poll().await;

    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Done);
    let costs: Vec<(&str, Option<f64>)> = recorded
        .stages
        .leaves()
        .map(|stage| (stage.stage.as_str(), stage_dollars(stage)))
        .collect();
    assert_eq!(costs, [("design", Some(0.75)), ("implement", Some(1.25))]);
}

#[test_log::test(tokio::test)]
async fn tokens_the_harness_gives_without_a_cost_cost_the_pricing_catalogs_estimate() {
    let mut world = with_the_pipeline().await;
    let designer = world.harness.clone();
    world.harness.on_stage("design", move |_| {
        designer.reports_spend(TurnSpend::OfTurn(Figures(BTreeMap::from([(
            "claude-opus-5-5".to_string(),
            Spend {
                tokens: Some(Tokens {
                    input: 1_000_000,
                    output: 100_000,
                    cache_write: 0,
                    cache_read: 0,
                }),
                usd: None,
            },
        )]))));
        Ok(json!({ "outcome": "designed", "outputs": "none" }).into())
    });
    ask_for_work(&world);

    world.poll().await;

    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    let stage = recorded.stages.top()[0].cost().unwrap();
    let dollars = |model: &str| stage.0[model].usd.map(Usd::dollars);
    assert_eq!(
        dollars("claude-opus-5-5"),
        Some(2.0 * (4.0 + 2.0)),
        "both turns of the stage cost Claude Opus 5.5's $4 and $20 per million input and output tokens"
    );
    let total = recorded.cost().spend.unwrap().all.usd.map(Usd::dollars);
    assert_eq!(total, Some(12.0));
}

#[test_log::test(tokio::test)]
async fn a_session_that_times_out_fails_the_run_with_the_timeouts_comment_and_the_logs_tail() {
    let mut world = with_the_pipeline().await;
    world.harness.on_stage("design", |_| {
        Err(SessionError::TimedOut {
            log_tail: "running the tests\nstill running".into(),
        })
    });
    let issue = ask_for_work(&world);

    world.poll().await;

    assert_eq!(
        last_comment(&world.issue(issue)),
        "The run failed: it timed out after 30m. The work may need cutting smaller, or \
         `session-timeout` may need to be longer.\n\nThe end of the session's log:\n\n```\n\
         running the tests\nstill running\n```"
    );
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Failed);
}

#[test_log::test(tokio::test)]
async fn files_with_a_problem_leave_runs_on_the_last_good_files_and_status_names_the_problem() {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    commit_pipeline(&world, &format!("{PIPELINE}    extra: true\n")).await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    ask_for_work(&world);

    world.poll().await;

    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(
        recorded.outcome(),
        Outcome::Done,
        "the last good files ran it"
    );
    let view = view_served(world).await;
    let unusable: Vec<String> = view
        .unusable
        .iter()
        .map(|file| format!("{}: {}", file.path, file.error))
        .collect();
    assert_eq!(
        unusable,
        [
            ".linewright/pipeline.yaml: the stage `implement` has the key `extra`: an agent \
          stage's keys are `worker`, `prompt`, `result`, `can` and `next`"
        ]
    );
}

#[test_log::test(tokio::test)]
async fn a_repository_that_never_had_files_that_linewright_can_use_starts_no_run() {
    let mut world = World::with_repository(
        crate::WRAPPER,
        Repository {
            pipeline: None,
            ..Repository::default()
        },
        |_| {},
    )
    .await;
    scripted_to_build(&world);
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    ask_for_work(&world);

    world.poll().await;

    assert_eq!(world.harness.turns(), []);
    assert_eq!(runs_of(&world).await.read().await.unwrap(), []);
}

/// Linewright's comments on `issue` whose body is `body`.
fn linewrights_comments(world: &World, issue: Number, body: &str) -> usize {
    world
        .issue(issue)
        .comments
        .iter()
        .filter(|c| c.author == Login::new(LINEWRIGHT) && c.body == body)
        .count()
}

/// The issues that runs filed: those that alice did not open.
fn filed(world: &World) -> Vec<String> {
    world
        .store
        .issues()
        .into_iter()
        .filter(|issue| issue.author != Login::new("alice"))
        .map(|issue| issue.title)
        .collect()
}

/// The names of the directories under the work directory's `clones`.
fn clone_dirs(world: &World) -> Vec<String> {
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

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_serve_killed_at_any_write_of_a_results_outputs_makes_those_left_and_none_twice() {
    for at in [
        Write::Comment { number: Number(1) },
        Write::CreateIssue {
            title: "Stream the report".into(),
        },
        Write::CreateIssue {
            title: "Export it".into(),
        },
        Write::OpenPull {
            head: "linewright/1-export-the-report".into(),
        },
    ] {
        let mut world = with_the_pipeline().await;
        scripted_to_build(&world);
        let issue = ask_for_work(&world);
        let mut landed = world.store.pause_after(at.clone());
        world.factory.cycle().await.unwrap();
        landed.reached().await;

        world.restart(|_| {}).await;
        world.poll().await;

        assert_eq!(
            linewrights_comments(&world, issue, "Stream the report."),
            1,
            "{at:?}: the comment is posted once"
        );
        assert_eq!(
            filed(&world),
            ["Stream the report", "Export it"],
            "{at:?}: each issue is filed once"
        );
        assert_eq!(world.store.pulls().len(), 1, "{at:?}: one pull request");
        assert_eq!(
            world
                .store
                .pushed_to("linewright/1-export-the-report")
                .len(),
            1,
            "{at:?}: one push"
        );
        let purposes: Vec<Purpose> = world
            .harness
            .turns()
            .into_iter()
            .map(|t| t.purpose)
            .collect();
        assert_eq!(
            purposes,
            [
                Purpose::Stage("design".into()),
                Purpose::Stage("implement".into())
            ],
            "{at:?}: the stage whose outputs were left is not worked again"
        );
        let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
        assert_eq!(recorded.outcome(), Outcome::Done, "{at:?}");
        let stages: Vec<(&str, Option<&str>, usize)> = recorded
            .stages
            .leaves()
            .map(|s| (s.stage.as_str(), s.outcome.as_deref(), s.outputs().len()))
            .collect();
        assert_eq!(
            stages,
            [
                ("design", Some("designed"), 2),
                ("implement", Some("done"), 1)
            ],
            "{at:?}"
        );
        drop(landed);
    }
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_serve_stopped_while_a_stage_works_starts_it_again_in_the_workers_session_and_the_runs_clone()
 {
    let mut world = with_the_pipeline().await;
    let (holds, mut held) = tokio::sync::mpsc::unbounded_channel();
    world.harness.on_stage("design", {
        let harness = world.harness.clone();
        move |call| {
            std::fs::write(call.spec.dir.join("notes.txt"), "left by design\n").unwrap();
            let turn = harness.hold();
            turn.writes("implementing\n");
            holds.send(turn).unwrap();
            Ok(designed().into())
        }
    });
    let notes_found = std::sync::Arc::new(std::sync::Mutex::new(None));
    world.harness.on_stage("implement", {
        let notes_found = notes_found.clone();
        move |call| {
            *notes_found.lock().unwrap() = Some(call.spec.dir.join("notes.txt").exists());
            std::fs::remove_file(call.spec.dir.join("notes.txt")).unwrap();
            commit_in(&call.spec.dir);
            Ok(json!({
                "outcome": "done",
                "outputs": [
                    { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
                ]
            })
            .into())
        }
    });
    ask_for_work(&world);
    world.factory.cycle().await.unwrap();
    let held = held.recv().await.unwrap();
    held.written("implementing").await;

    world.stop_and_restart().await;
    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(
        turns.iter().map(|t| t.purpose.clone()).collect::<Vec<_>>(),
        [
            Purpose::Stage("design".into()),
            Purpose::Stage("implement".into())
        ],
        "the stopped turn ended unfinished, and the stage started again"
    );
    let Some(SessionRef::Id(_)) = &turns[1].from else {
        panic!(
            "the stage goes on in the worker's session that design used: {:?}",
            turns[1].from
        );
    };
    assert_eq!(
        *notes_found.lock().unwrap(),
        Some(true),
        "the stage works again in the run's clone"
    );
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Done);
    let stages: Vec<(&str, Option<&str>)> = recorded
        .stages
        .leaves()
        .map(|s| (s.stage.as_str(), s.outcome.as_deref()))
        .collect();
    assert_eq!(
        stages,
        [("design", Some("designed")), ("implement", Some("done"))],
        "the run came to implement once"
    );
    assert_eq!(recorded.sessions.len(), 1, "{:?}", recorded.sessions);
    assert_eq!(world.store.pulls().len(), 1);
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_serve_stopped_while_a_workers_first_stage_works_starts_it_again_in_a_new_session() {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    let held = world.harness.hold();
    held.writes("designing\n");
    ask_for_work(&world);
    world.factory.cycle().await.unwrap();
    held.written("designing").await;

    world.stop_and_restart().await;
    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(
        turns
            .iter()
            .map(|t| (t.purpose.clone(), t.from.is_some()))
            .collect::<Vec<_>>(),
        [
            (Purpose::Stage("design".into()), false),
            (Purpose::Stage("implement".into()), true)
        ],
        "no earlier stage used the worker's session, so design starts a new one"
    );
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Done);
    let [ended, after] = &recorded.sessions[..] else {
        panic!(
            "the session that the restart ended, and the one after it: {:?}",
            recorded.sessions
        );
    };
    assert!(
        std::fs::read_to_string(ended.dir.join(linewright_core::transcript::OUTPUT))
            .unwrap()
            .contains("designing"),
        "the session that the restart ended keeps its transcript"
    );
    assert_ne!(ended.dir, after.dir);
    drop(held);
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_workers_first_session_is_in_the_runs_record_while_it_works() {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    let held = world.harness.hold();
    ask_for_work(&world);
    world.factory.cycle().await.unwrap();
    let design_records = world.work_dir.join("sessions/1/stage-design");
    held.writes("designing\n");
    held.written("designing").await;

    let runs = runs_of(&world).await;
    let recorded = runs.get(run(1)).await.unwrap().unwrap();
    assert_eq!(
        recorded.live(),
        linewright_core::transcript::Live::InFlight { working: Some(1) }
    );
    let [working] = &recorded.sessions[..] else {
        panic!("the working session: {:?}", recorded.sessions);
    };
    assert_eq!(working.worker, "builder");
    assert!(working.dir.starts_with(&design_records), "{working:?}");
    let transcript = linewright_shell::logs::answer(
        Some(&runs),
        &linewright_shell::logs::Which::Run {
            id: run(1),
            item: None,
        },
    )
    .await
    .unwrap();
    let shown = linewright_core::transcript::render(
        &transcript,
        linewright_core::transcript::Verbosity::Compact,
        false,
    );
    assert!(shown.starts_with("Run 1\nSession 1, started "), "{shown}");
    drop(held);
    world.factory.settle().await;
}

#[test_log::test(tokio::test)]
async fn a_stage_that_failed_on_its_infrastructure_before_a_turn_ended_is_retried_in_a_new_session_after_it()
 {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    let tries = Arc::new(AtomicUsize::new(0));
    world.harness.on_stage("design", {
        let tries = tries.clone();
        move |_| {
            if tries.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(SessionError::Infrastructure("the harness lost it".into()));
            }
            Ok(designed().into())
        }
    });
    ask_for_work(&world);

    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(
        turns
            .iter()
            .map(|t| (t.purpose.clone(), t.from.is_some()))
            .collect::<Vec<_>>(),
        [
            (Purpose::Stage("design".into()), false),
            (Purpose::Stage("design".into()), false),
            (Purpose::Stage("implement".into()), true)
        ],
        "the retry starts a new session, which implement goes on in"
    );
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Done);
    assert_eq!(
        recorded.sessions.len(),
        2,
        "the session that failed and the retry's: {:?}",
        recorded.sessions
    );
}

/// The harness claude, its program `claude` not on `serve`'s `PATH`.
fn claude_not_installed() -> SessionError {
    SessionError::NotInstalled(NotInstalled {
        harness: HarnessKind::Claude,
        program: "claude".into(),
    })
}

#[test_log::test(tokio::test)]
async fn a_stage_whose_harness_is_not_installed_fails_its_run_at_once_and_resumed_once_installed_starts_its_session()
 {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    let installed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    world.harness.on_stage("design", {
        let installed = installed.clone();
        move |_| {
            if !installed.load(Ordering::SeqCst) {
                return Err(claude_not_installed());
            }
            Ok(designed().into())
        }
    });
    let issue = ask_for_work(&world);

    world.poll().await;

    assert_eq!(world.harness.turns().len(), 1, "one attempt, not retried");
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Failed);
    let reason = "the harness claude is not installed: claude is not on `PATH`";
    assert_eq!(recorded.state.reason(), Some(reason));
    let issue_now = world.issue(issue);
    assert_eq!(
        last_comment(&issue_now),
        format!("The run failed: {reason}."),
        "with no log tail"
    );
    assert!(labels(&issue_now).contains(&"ready-for-human"));

    installed.store(true, Ordering::SeqCst);
    world.clock.advance(TimeDelta::minutes(1));
    world.factory.resume(run(1)).await.unwrap();
    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(
        turns
            .iter()
            .map(|t| (t.purpose.clone(), t.from.is_some()))
            .collect::<Vec<_>>(),
        [
            (Purpose::Stage("design".into()), false),
            (Purpose::Stage("design".into()), false),
            (Purpose::Stage("implement".into()), true)
        ],
        "the resumed stage starts its session as it would have started"
    );
    let resumed = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(resumed.outcome(), Outcome::Done);
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_person_who_closes_the_item_while_the_run_makes_its_outputs_cancels_it_after_them() {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    let issue = ask_for_work(&world);
    let comment_landed = {
        let mut paused = world.store.pause_after(Write::Comment { number: issue });
        world.factory.cycle().await.unwrap();
        paused.reached().await;
        paused
    };
    world.clock.advance(TimeDelta::minutes(1));
    world.store.close_issue_as_completed(issue).unwrap();

    world.factory.cycle().await.unwrap();
    comment_landed.release();
    world.factory.settle().await;

    assert_eq!(
        filed(&world),
        ["Stream the report", "Export it"],
        "the outputs in progress are made"
    );
    let purposes: Vec<Purpose> = world
        .harness
        .turns()
        .into_iter()
        .map(|t| t.purpose)
        .collect();
    assert_eq!(
        purposes,
        [Purpose::Stage("design".into())],
        "no stage follows"
    );
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Cancelled);
    let issue_now = world.issue(issue);
    assert_eq!(
        last_comment(&issue_now),
        "Stream the report.",
        "a cancelled run posts nothing more"
    );
    assert!(!issue_now.assignees.contains(&Login::new(LINEWRIGHT)));
    world.factory.winding_up().wait().await;
    assert_eq!(
        clone_dirs(&world),
        Vec::<String>::new(),
        "its clone is removed"
    );
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_person_who_unassigns_linewright_while_a_stage_works_cancels_the_run() {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    let _held = world.harness.hold();
    let issue = ask_for_work(&world);
    world.factory.cycle().await.unwrap();
    world.clock.advance(TimeDelta::minutes(1));
    world.factory.cycle().await.unwrap();
    world.clock.advance(TimeDelta::minutes(1));
    world.store.unassign_as("alice", issue, LINEWRIGHT).unwrap();

    world.factory.cycle().await.unwrap();
    world.factory.settle().await;

    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Cancelled);
    assert_eq!(world.harness.turns(), [], "the stage's session ended");
    assert!(
        world.issue(issue).comments.is_empty(),
        "a cancelled run posts nothing: {:?}",
        world.issue(issue).comments
    );
}

#[test_log::test(tokio::test)]
async fn at_start_a_failed_runs_clone_is_kept_and_a_clone_of_no_run_is_removed() {
    let mut world = with_the_pipeline().await;
    world.harness.on_stage("design", |_| {
        Ok(json!({ "outcome": "designed", "outputs": "none" }).into())
    });
    ask_for_work(&world);
    world.poll().await;
    let runs = runs_of(&world).await;
    let kept = runs.clones().await.unwrap();
    assert_eq!(kept.len(), 1, "the failed run keeps its clone: {kept:?}");
    std::fs::create_dir_all(world.work_dir.join("clones/stage-design-orphan/repo")).unwrap();

    world.restart(|_| {}).await;
    world.factory.winding_up().wait().await;

    assert_eq!(clone_dirs(&world), kept);
}

/// A poll reads what the board shows of the items of Linewright's work: the
/// run's issue, the issues that it filed and its pull request.
#[test_log::test(tokio::test)]
async fn a_poll_reads_the_items_of_linewrights_work_for_the_board() {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    let issue = ask_for_work(&world);
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));

    world.poll().await;

    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    let recorded = runs_of(&world).await.read().await.unwrap();
    let view = view_served(world).await;
    let read: Vec<Number> = view.work.items.keys().copied().collect();
    assert_eq!(read, [issue, Number(2), Number(3), pull]);
    let board = linewright_core::board::board(&view.work, &recorded, view.polls.last);
    let cards: Vec<(Number, linewright_core::board::Column)> = board
        .lanes
        .iter()
        .flat_map(|lane| {
            linewright_core::board::Column::ALL
                .into_iter()
                .flat_map(move |column| lane.cards(column).iter().map(move |c| (c.number, column)))
        })
        .collect();
    assert_eq!(
        cards,
        [(issue, linewright_core::board::Column::InReview)],
        "the pull request fixes the issue, whose card it is"
    );
}

/// A world whose run built a pull request, polled until the board has read
/// the run's issue, the issues that it filed and its pull request as they
/// are, with no change of theirs left to read.
async fn with_the_board_read() -> (World, Number) {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    let issue = ask_for_work(&world);
    world.poll().await;
    for _ in 0..2 {
        world.clock.advance(TimeDelta::minutes(1));
        world.poll().await;
    }
    (world, issue)
}

/// After a restart, the first poll reads for the board no more than a poll
/// after a pause of the same length: the items that changed since the cursor
/// and the open pull requests. The board shows the items it last read from
/// that poll.
#[test_log::test(tokio::test)]
async fn the_first_poll_after_a_restart_reads_no_more_than_a_poll_after_a_pause() {
    let (mut world, issue) = with_the_board_read().await;
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    world.clock.advance(TimeDelta::minutes(1));
    world.store.comment_as("bob", pull, "Any news?").unwrap();
    let before_the_pause = world.store.any_items_read().len();
    world.poll().await;
    let after_a_pause: BTreeSet<Number> = world.store.any_items_read()[before_the_pause..]
        .iter()
        .copied()
        .collect();
    world.clock.advance(TimeDelta::minutes(1));
    world.store.comment_as("bob", pull, "Any news?").unwrap();

    world.stop_and_restart().await;
    let store = world.store.clone();
    let before_the_restart = store.any_items_read().len();
    let view = view_served(world).await;

    let after_the_restart: BTreeSet<Number> = store.any_items_read()[before_the_restart..]
        .iter()
        .copied()
        .collect();
    assert_eq!(after_a_pause, [pull].into());
    assert_eq!(after_the_restart, [pull].into());
    let shown: Vec<Number> = view.work.items.keys().copied().collect();
    assert_eq!(shown, [issue, Number(2), Number(3), pull]);
}

/// An item that changed, whose read for the board failed before a stop, is
/// read at the first poll after the next start, though the read of what
/// changed has gone past its change.
#[test_log::test(tokio::test)]
async fn an_item_that_changed_and_was_not_read_again_before_a_stop_is_read_after_the_start() {
    let (mut world, _) = with_the_board_read().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.store.label_as("alice", Number(2), "later").unwrap();
    world.store.fail_any_item_reads("GitHub is down");
    world.poll().await;
    world.clock.advance(OVERLAP + TimeDelta::minutes(1));
    world.poll().await;

    world.stop_and_restart().await;
    world.store.restore_reads();
    world.clock.advance(TimeDelta::minutes(1));
    let view = view_served(world).await;

    assert_eq!(view.work.items[&Number(2)].labels(), ["later"]);
}

/// A run whose read of its item for a prompt fails, after the client's
/// retry, fails with what GitHub gave, says so on its item, and does not
/// stay in flight: a person can resume it once GitHub answers.
#[test_log::test(tokio::test)]
async fn a_run_whose_read_of_github_fails_fails_with_the_request_and_can_be_resumed() {
    let mut world = with_the_pipeline().await;
    let store = world.store.clone();
    world.harness.on_stage("design", move |_| {
        store.fail_item_reads("502 Bad Gateway");
        Ok(json!({ "outcome": "designed", "outputs": [] }).into())
    });
    world.harness.on_stage("implement", |_| {
        Ok(json!({ "outcome": "done", "outputs": [] }).into())
    });
    let issue = ask_for_work(&world);

    world.poll().await;

    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Failed);
    let reason = "the request to GitHub failed: 502 Bad Gateway";
    assert_eq!(recorded.state.reason(), Some(reason));
    let issue_now = world.issue(issue);
    assert_eq!(
        last_comment(&issue_now),
        format!("The run failed: {reason}.")
    );
    assert!(labels(&issue_now).contains(&"ready-for-human"));

    world.store.restore_reads();
    world.clock.advance(TimeDelta::minutes(1));
    world.factory.resume(run(1)).await.unwrap();
    world.poll().await;

    let resumed = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(resumed.outcome(), Outcome::Done);
}

/// The board reads the items of one wave at once, not one after another.
#[test_log::test(tokio::test)]
async fn the_board_reads_the_items_of_a_wave_at_once() {
    let (mut world, issue) = with_the_board_read().await;
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    world.clock.advance(TimeDelta::minutes(1));
    for n in [issue, Number(2), Number(3), pull] {
        world.store.comment_as("bob", n, "Any news?").unwrap();
    }
    world.store.take_most_any_items_in_flight();

    world.poll().await;

    assert_eq!(world.store.take_most_any_items_in_flight(), 4);
}

/// What `git push` reports when GitHub refuses the token write access.
const PUSH_DENIED: &str =
    "remote: Permission to tibbe/linewright.git denied to linewright.\nfatal: unable to access\n";

#[test_log::test(tokio::test)]
async fn a_run_that_timed_out_resumed_goes_on_in_its_clone_and_its_session_and_ends_done() {
    let mut world = with_the_pipeline().await;
    let tries = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let notes_found = std::sync::Arc::new(std::sync::Mutex::new(None));
    let sessions = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    world.harness.on_stage("design", {
        let tries = tries.clone();
        let notes_found = notes_found.clone();
        let sessions = sessions.clone();
        move |call| {
            sessions.lock().unwrap().push(call.session.to_string());
            let notes = call.spec.dir.join("notes.txt");
            if tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                std::fs::write(&notes, "left before the timeout\n").unwrap();
                return Err(SessionError::TimedOut {
                    log_tail: "still running".into(),
                });
            }
            *notes_found.lock().unwrap() = Some(notes.exists());
            std::fs::remove_file(notes).unwrap();
            Ok(designed().into())
        }
    });
    world.harness.on_stage("implement", |call| {
        commit_in(&call.spec.dir);
        Ok(json!({
            "outcome": "done",
            "outputs": [
                { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
            ]
        })
        .into())
    });
    let issue = ask_for_work(&world);
    world.poll().await;
    assert_eq!(
        runs_of(&world)
            .await
            .get(run(1))
            .await
            .unwrap()
            .unwrap()
            .outcome(),
        Outcome::Failed
    );
    assert!(labels(&world.issue(issue)).contains(&"ready-for-human"));
    world.clock.advance(TimeDelta::minutes(1));

    world.factory.resume(run(1)).await.unwrap();
    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(
        turns.iter().map(|t| t.purpose.clone()).collect::<Vec<_>>(),
        [
            Purpose::Stage("design".into()),
            Purpose::Stage("design".into()),
            Purpose::Stage("implement".into())
        ],
        "the run starts again at the stage where it failed"
    );
    let Some(SessionRef::Id(_)) = &turns[1].from else {
        panic!(
            "the stage goes on in its worker's session: {:?}",
            turns[1].from
        );
    };
    let sessions = sessions.lock().unwrap().clone();
    assert_eq!(sessions[0], sessions[1], "the same session");
    assert_eq!(
        *notes_found.lock().unwrap(),
        Some(true),
        "the stage goes on in the run's clone"
    );
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Done);
    assert_eq!(
        recorded.sessions.len(),
        1,
        "the resumed stage goes on in the session that timed out: {:?}",
        recorded.sessions
    );
    assert!(
        !labels(&world.issue(issue)).contains(&"ready-for-human"),
        "Linewright removes `ready-for-human` as it resumes the run"
    );
    assert_eq!(world.store.pulls().len(), 1);
}

#[test_log::test(tokio::test)]
async fn a_run_that_failed_at_an_output_resumed_makes_it_again_and_no_agent_turn() {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world);
    world.store.refuse_pushes(PUSH_DENIED);
    let issue = ask_for_work(&world);
    world.poll().await;
    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Failed);
    assert!(
        recorded
            .state
            .reason()
            .is_some_and(|reason| reason.starts_with("outputs failed: `create_pull_request`: ")),
        "{:?}",
        recorded.state.reason()
    );
    world.store.accept_pushes();
    world.clock.advance(TimeDelta::minutes(1));

    world.factory.resume(run(1)).await.unwrap();
    world.poll().await;

    let purposes: Vec<Purpose> = world
        .harness
        .turns()
        .into_iter()
        .map(|t| t.purpose)
        .collect();
    assert_eq!(
        purposes,
        [
            Purpose::Stage("design".into()),
            Purpose::Stage("implement".into())
        ],
        "no agent works again"
    );
    let resumed = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(resumed.outcome(), Outcome::Done);
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    assert_eq!(
        world.store.pull_read(pull).await.head_ref,
        "linewright/1-export-the-report"
    );
    assert_eq!(
        linewrights_comments(&world, issue, "Stream the report."),
        1,
        "the outputs made before the failure are not made again"
    );
}

#[test_log::test(tokio::test)]
async fn a_run_that_cannot_be_resumed_is_refused_saying_why() {
    let mut world = with_the_pipeline().await;
    world.harness.on_stage("design", |_| {
        Ok(json!({ "outcome": "designed", "outputs": "none" }).into())
    });
    ask_for_work(&world);
    world.poll().await;

    let refused = |e: Result<(), linewright_shell::factory::NotDone>| e.unwrap_err().to_string();
    assert_eq!(
        refused(world.factory.resume(run(9)).await),
        "No such run 9."
    );
    world.factory.discard(run(1)).await.unwrap();
    assert_eq!(
        refused(world.factory.resume(run(1)).await),
        "Run 1 was discarded."
    );
    assert_eq!(
        refused(world.factory.discard(run(1)).await),
        "Run 1 was discarded."
    );
}

#[test_log::test(tokio::test)]
async fn discarding_a_failed_run_removes_its_clone_and_so_does_closing_its_item() {
    let mut world = with_the_pipeline().await;
    world.harness.on_stage("design", |_| {
        Ok(json!({ "outcome": "designed", "outputs": "none" }).into())
    });
    ask_for_work(&world);
    let second = world
        .store
        .open_issue("alice", "Import it", "Too.", &["ready-for-agent"]);
    world.poll().await;
    assert_eq!(
        clone_dirs(&world).len(),
        2,
        "each failed run keeps its clone"
    );
    world.clock.advance(TimeDelta::minutes(1));

    world.factory.discard(run(1)).await.unwrap();
    world.factory.winding_up().wait().await;

    let runs = runs_of(&world).await;
    let discarded = runs.get(run(1)).await.unwrap().unwrap();
    assert_eq!(discarded.outcome(), Outcome::Failed);
    assert!(discarded.state.discarded());
    assert_eq!(runs.clones().await.unwrap().len(), 1);
    assert_eq!(clone_dirs(&world).len(), 1);

    world.store.close_issue_as_completed(second).unwrap();
    world.poll().await;
    world.factory.winding_up().wait().await;

    let closed = runs.get(run(2)).await.unwrap().unwrap();
    assert!(closed.state.discarded(), "closing its item discards it");
    assert_eq!(clone_dirs(&world), Vec::<String>::new());
}

/// [`PIPELINE`], started by labeling a closed issue.
fn on_a_closed_issue() -> String {
    PIPELINE.replacen(
        "      labels: [ready-for-agent]\n",
        "      labels: [ready-for-agent]\n      states: [closed]\n",
        1,
    )
}

#[test_log::test(tokio::test)]
async fn a_failed_run_that_started_on_a_closed_item_is_kept() {
    let mut world = World::new(crate::WRAPPER).await;
    commit_pipeline(&world, &on_a_closed_issue()).await;
    world.poll().await;
    world.harness.on_stage("design", |_| {
        Ok(json!({ "outcome": "designed", "outputs": "none" }).into())
    });
    let issue = world
        .store
        .open_issue("alice", "Follow up on the export", "Please.", &[]);
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world.store.close_issue_as_completed(issue).unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .label_as("alice", issue, "ready-for-agent")
        .unwrap();
    world.poll().await;
    world.factory.winding_up().wait().await;
    let runs = runs_of(&world).await;
    assert_eq!(
        runs.get(run(1)).await.unwrap().unwrap().outcome(),
        Outcome::Failed
    );

    world.clock.advance(TimeDelta::minutes(1));
    world.store.label_as("bob", issue, "export").unwrap();
    world.poll().await;
    world.factory.winding_up().wait().await;

    assert!(
        !runs.get(run(1)).await.unwrap().unwrap().state.discarded(),
        "the run started after its item closed"
    );
    assert_eq!(clone_dirs(&world).len(), 1, "the run keeps its clone");
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_resumed_run_waiting_for_its_place_stays_failed_and_closing_its_item_discards_it() {
    let mut world = with_the_pipeline().await;
    world.restart(|config| config.max_runs = 1).await;
    let (mut gate, post) = gate();
    let turns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    world.harness.on_stage("design", move |_| {
        match turns.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
            0 => Err(SessionError::TimedOut {
                log_tail: String::new(),
            }),
            1 => {
                post.wait();
                Ok(json!({ "outcome": "designed", "outputs": "none" }).into())
            }
            _ => Ok(json!({ "outcome": "designed", "outputs": "none" }).into()),
        }
    });
    let first = ask_for_work(&world);
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .open_issue("alice", "Import it", "Too.", &["ready-for-agent"]);
    world.factory.cycle().await.unwrap();
    gate.begun().await;

    world.factory.resume(run(1)).await.unwrap();

    let runs = runs_of(&world).await;
    assert_eq!(
        runs.get(run(1)).await.unwrap().unwrap().outcome(),
        Outcome::Failed,
        "the run waits for its place, failed until it goes on"
    );
    world.store.close_issue_as_completed(first).unwrap();
    world.clock.advance(TimeDelta::minutes(1));
    world.factory.cycle().await.unwrap();
    gate.release();
    world.factory.settle().await;

    let first_run = runs.get(run(1)).await.unwrap().unwrap();
    assert!(
        first_run.state.discarded(),
        "closing its item discards it: {:?}",
        first_run.state
    );
    assert_eq!(
        world.harness.turns().len(),
        3,
        "the discarded run does not go on: {:?}",
        world.harness.turns()
    );
}

/// Has design time out on its first turn and finish on every later one,
/// and implement finish.
fn design_times_out_once(world: &World) {
    let turns = Arc::new(AtomicUsize::new(0));
    world.harness.on_stage("design", move |_| {
        if turns.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(SessionError::TimedOut {
                log_tail: String::new(),
            });
        }
        Ok(json!({ "outcome": "designed", "outputs": [] }).into())
    });
    world.harness.on_stage("implement", |_| {
        Ok(json!({ "outcome": "done", "outputs": [] }).into())
    });
}

/// What follows the failure of run `n`, as the record keeps it.
async fn after_failing(world: &World, n: u64) -> AfterFailing {
    let state = runs_of(world)
        .await
        .get(run(n))
        .await
        .unwrap()
        .unwrap()
        .state;
    let linewright_core::runs::State::Failed { then, .. } = state else {
        panic!("run {n} is failed: {state:?}");
    };
    then
}

#[test_log::test(tokio::test)]
async fn a_run_resumed_during_a_drain_stays_failed_and_goes_on_after_serve_restarts() {
    let mut world = with_the_pipeline().await;
    design_times_out_once(&world);
    ask_for_work(&world);
    world.poll().await;
    world.factory.draining().cancel();
    world.clock.advance(TimeDelta::minutes(1));
    world.factory.cycle().await.unwrap();

    world.factory.resume(run(1)).await.unwrap();
    let resuming = after_failing(&world, 1).await;
    world.clock.advance(TimeDelta::minutes(1));
    world.factory.resume(run(1)).await.unwrap();

    assert!(
        matches!(resuming, AfterFailing::Resuming { .. }),
        "the drain keeps it failed: {resuming:?}"
    );
    assert_eq!(
        after_failing(&world, 1).await,
        resuming,
        "resuming it again changes nothing"
    );
    world.factory.stop().await;
    world.restart(|_| {}).await;
    assert_eq!(
        after_failing(&world, 1).await,
        resuming,
        "a restart keeps the resume"
    );

    world.poll().await;

    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(
        recorded.outcome(),
        Outcome::Done,
        "{:?}",
        recorded.state.reason()
    );
}

#[test_log::test(tokio::test)]
async fn a_run_resumed_during_a_drain_shows_on_the_board_paused_until_the_drain_ends() {
    let mut world = with_the_pipeline().await;
    design_times_out_once(&world);
    let issue = ask_for_work(&world);
    world.poll().await;
    world.factory.draining().cancel();
    world.clock.advance(TimeDelta::minutes(1));
    world.factory.cycle().await.unwrap();

    world.factory.resume(run(1)).await.unwrap();
    world.factory.cycle().await.unwrap();

    let recorded = runs_of(&world).await.read().await.unwrap();
    let view = view_served(world).await;
    let board = linewright_core::board::board(&view.work, &recorded, view.polls.last);
    let (column, card) = board.card(issue).unwrap();
    assert_eq!(column, linewright_core::board::Column::NeedsAPerson);
    assert_eq!(
        card.detail,
        Some(linewright_core::board::StatusDetail::Held(
            linewright_core::board::Held::Paused(linewright_core::engine::Hold::Drain)
        ))
    );
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_run_resumed_while_max_runs_work_goes_on_once_one_stops_across_a_restart() {
    let mut world = with_the_pipeline().await;
    world.restart(|config| config.max_runs = 1).await;
    design_times_out_once(&world);
    ask_for_work(&world);
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    let before_restart = world.harness.hold();
    before_restart.writes("designing\n");
    world
        .store
        .open_issue("alice", "Import it", "Too.", &["ready-for-agent"]);
    world.factory.cycle().await.unwrap();
    before_restart.written("designing").await;

    world.factory.resume(run(1)).await.unwrap();

    assert!(
        matches!(
            after_failing(&world, 1).await,
            AfterFailing::Resuming { .. }
        ),
        "run 2 works, so run 1 stays failed, resuming"
    );
    world.factory.stop().await;
    drop(before_restart);
    world.restart(|config| config.max_runs = 1).await;
    let after_restart = world.harness.hold();
    world.factory.cycle().await.unwrap();
    assert!(
        matches!(
            after_failing(&world, 1).await,
            AfterFailing::Resuming { .. }
        ),
        "after the restart run 2 works again, so run 1 stays failed, resuming"
    );

    drop(after_restart);
    world.factory.settle().await;

    let runs = runs_of(&world).await;
    for n in [1, 2] {
        let recorded = runs.get(run(n)).await.unwrap().unwrap();
        assert_eq!(
            recorded.outcome(),
            Outcome::Done,
            "run {n}: {:?}",
            recorded.state.reason()
        );
    }
}

/// The repository's `config.yaml`, whose `session-pass-env` the operator's
/// must cover.
const CONFIG_PASSING_CARGO_HOME: &str = "session-pass-env: [CARGO_HOME]\n";

/// Has `config` start runs with the operator's `session-pass-env` of
/// `pass` and `session-env` setting `MODE` to `mode`, Linewright's
/// environment holding `CARGO_HOME`.
fn operator_settings(
    config: &mut linewright_shell::factory::FactoryConfig,
    pass: &[&str],
    mode: &str,
) {
    config.operator_env = linewright_db::testing::runs::operator_env(pass, mode);
    config.linewright_env = linewright_shell::run::LinewrightEnv {
        variables: Arc::new(vec![("CARGO_HOME".into(), "/cargo".into())]),
        set_by_linewright: vec![],
        harnesses: linewright_core::harness::ByHarness::default(),
    };
}

/// A world whose repository holds the pipeline and a `config.yaml` that
/// passes `CARGO_HOME`, seen once, where the operator's settings pass
/// `CARGO_*` and set `MODE` to `old`.
async fn with_the_pipeline_passing_cargo_home() -> World {
    let mut world = World::with(crate::WRAPPER, |config| {
        operator_settings(config, &["CARGO_*"], "old");
    })
    .await;
    commit_pipeline(&world, PIPELINE).await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[(".linewright/config.yaml", CONFIG_PASSING_CARGO_HOME)],
            "Pass CARGO_HOME",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
}

/// What each turn was given of `CARGO_HOME` and `MODE`, by its stage, in
/// order.
type GivenByTurn = Arc<std::sync::Mutex<Vec<(String, Vec<(String, String)>)>>>;

/// Records in `given` what each turn of `call`'s stage `stage` is given of
/// `CARGO_HOME` and `MODE`.
fn record_given(given: &GivenByTurn, stage: &str, call: &Call) {
    let mut shown: Vec<(String, String)> = call
        .spec
        .environment
        .iter()
        .filter_map(|(name, value)| {
            let name = name.to_str()?;
            ["CARGO_HOME", "MODE"]
                .contains(&name)
                .then(|| (name.to_owned(), value.to_string_lossy().into_owned()))
        })
        .collect();
    shown.sort();
    given.lock().unwrap().push((stage.to_owned(), shown));
}

/// What a session is given where the operator's settings pass `CARGO_*`
/// and set `MODE` to `mode`.
fn given_with(mode: &str) -> Vec<(String, String)> {
    vec![
        ("CARGO_HOME".to_owned(), "/cargo".to_owned()),
        ("MODE".to_owned(), mode.to_owned()),
    ]
}

/// Has each turn of design and implement record what it is given in
/// `given`, design failing its first turn where `fails_first`.
fn scripted_recording(world: &World, given: &GivenByTurn, fails_first: bool) {
    let tries = Arc::new(AtomicUsize::new(0));
    for stage in ["design", "implement"] {
        let given = given.clone();
        let tries = tries.clone();
        world.harness.on_stage(stage, move |call| {
            if fails_first && stage == "design" && tries.fetch_add(1, Ordering::SeqCst) == 0 {
                return Err(SessionError::TimedOut {
                    log_tail: String::new(),
                });
            }
            record_given(&given, stage, call);
            if stage == "implement" {
                commit_in(&call.spec.dir);
                return Ok(json!({ "outcome": "done", "outputs": [] }).into());
            }
            Ok(json!({ "outcome": "designed", "outputs": [] }).into())
        });
    }
}

/// Starts a run on a new issue whose design works until `serve` stops,
/// stops `serve`, and starts it again with `adjust`.
async fn restarted_while_a_run_designs(
    world: &mut World,
    adjust: impl FnOnce(&mut linewright_shell::factory::FactoryConfig),
) {
    let held = world.harness.hold();
    held.writes("designing\n");
    ask_for_work(world);
    world.factory.cycle().await.unwrap();
    held.written("designing").await;
    world.factory.stop().await;
    world.restart(adjust).await;
}

#[test_log::test(tokio::test)]
async fn a_failed_run_resumed_keeps_the_operators_settings_it_started_with() {
    let mut world = with_the_pipeline_passing_cargo_home().await;
    let given = GivenByTurn::default();
    scripted_recording(&world, &given, true);
    ask_for_work(&world);
    world.poll().await;
    assert_eq!(
        runs_of(&world)
            .await
            .get(run(1))
            .await
            .unwrap()
            .unwrap()
            .outcome(),
        Outcome::Failed
    );
    world
        .restart(|config| operator_settings(config, &[], "new"))
        .await;
    world.clock.advance(TimeDelta::minutes(1));

    world.factory.resume(run(1)).await.unwrap();
    world.poll().await;

    let recorded = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(
        recorded.outcome(),
        Outcome::Done,
        "{:?}",
        recorded.state.reason()
    );
    let given = given.lock().unwrap().clone();
    assert_eq!(
        given,
        [
            ("design".to_owned(), given_with("old")),
            ("implement".to_owned(), given_with("old"))
        ],
        "the resumed run's sessions are given what the settings allowed when it started"
    );
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_run_that_starts_after_the_operators_settings_change_gets_the_new_ones() {
    let mut world = with_the_pipeline_passing_cargo_home().await;
    let given = GivenByTurn::default();
    scripted_recording(&world, &given, false);
    restarted_while_a_run_designs(&mut world, |config| {
        operator_settings(config, &["CARGO_*"], "new");
    })
    .await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));

    world
        .store
        .open_issue("alice", "Import it", "Too.", &["ready-for-agent"]);
    world.poll().await;

    let given = given.lock().unwrap().clone();
    assert_eq!(
        given,
        [
            ("design".to_owned(), given_with("old")),
            ("implement".to_owned(), given_with("old")),
            ("design".to_owned(), given_with("new")),
            ("implement".to_owned(), given_with("new")),
        ],
        "the run in flight keeps the settings it started with; the run after the change gets the new"
    );
}

#[test_log::test(tokio::test)]
async fn an_exported_run_holds_none_of_the_operators_settings_that_it_started_with() {
    let mut world = World::with(crate::WRAPPER, |config| {
        operator_settings(config, &["CARGO_*"], "kept-not-exported");
    })
    .await;
    commit_pipeline(&world, PIPELINE).await;
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    scripted_recording(&world, &GivenByTurn::default(), false);
    ask_for_work(&world);
    world.poll().await;
    let runs = runs_of(&world).await;
    assert_eq!(
        runs.get(run(1)).await.unwrap().unwrap().outcome(),
        Outcome::Done
    );
    let under = tempfile::tempdir().unwrap();
    let out = under.path().join("out");

    linewright_shell::export::run(Some(&runs), &run(1), &out)
        .await
        .unwrap();

    let holding: Vec<std::path::PathBuf> = linewright_shell::testing::exports::files_under(&out)
        .into_iter()
        .filter(|file| {
            std::fs::read(out.join(file))
                .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains("kept-not-exported"))
        })
        .collect();
    assert_eq!(holding, Vec::<std::path::PathBuf>::new());
}
