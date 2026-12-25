//! `max-daily-cost`: once the day's cost reaches it, no run starts until the
//! next 00:00 UTC, while the runs that work go on. The day's cost counts the
//! turns of runs' sessions by when they ended, and never a trial's.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chrono::{NaiveDate, TimeDelta};
use linewright_core::clock::Clock as _;
use linewright_core::cost::{Figures, Money, Spend, TurnSpend, Usd};
use linewright_core::domain::Timestamp;
use linewright_core::engine::{Hold, Why};
use linewright_core::runs::Outcome;
use linewright_core::task::Target;
use linewright_core::testing::*;
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;
use linewright_shell::api::Served;
use linewright_shell::testing::*;
use linewright_shell::webhook::Pending;
use serde_json::json;

use crate::trial::{captured, ran_trial_with, repository_files, scripted_to_build, worked};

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
    result: results/implement.schema.json
    next:
      done: {}
";

const SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "done" }
  },
  "required": ["outcome"]
}
"#;

/// Each turn's spend: `amount` dollars on one model.
fn costing(amount: f64) -> TurnSpend {
    TurnSpend::OfTurn(Figures(BTreeMap::from([(
        "opus".to_string(),
        Spend {
            tokens: None,
            usd: Usd::new(amount),
        },
    )])))
}

/// A world limited to `limit` dollars a day, whose repository holds the
/// pipeline, seen once, each turn of its sessions costing `turn` dollars
/// and ending done.
async fn limited_to(limit: f64, turn: f64) -> World {
    let mut world = World::with(crate::WRAPPER, |config| {
        config.max_daily_cost = Some(daily_limit(limit));
    })
    .await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", PIPELINE),
                (".linewright/prompts/implement.md", "Build {{item}}.\n"),
                (".linewright/results/implement.schema.json", SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world
        .harness
        .on_stage("implement", |_| Ok(json!({ "outcome": "done" }).into()));
    world.harness.reports_spend(costing(turn));
    world.clock.advance(TimeDelta::minutes(1));
    world
}

async fn runs_in(work_dir: &Path) -> Runs {
    Runs::new(
        Database::upgrade(work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    )
}

async fn runs_of(world: &World) -> Runs {
    runs_in(&world.work_dir).await
}

/// Each run's outcome, by ID.
async fn outcomes(world: &World) -> Vec<(u64, Outcome)> {
    outcomes_in(&world.work_dir).await
}

/// Each run's outcome in the record of `work_dir`, by ID.
async fn outcomes_in(work_dir: &Path) -> Vec<(u64, Outcome)> {
    let mut runs: Vec<(u64, Outcome)> = runs_in(work_dir)
        .await
        .read()
        .await
        .unwrap()
        .iter()
        .map(|run| (run.id.get(), run.outcome()))
        .collect();
    runs.sort_by_key(|(id, _)| *id);
    runs
}

fn day(text: &str) -> NaiveDate {
    text.parse().unwrap()
}

/// Moves `world`'s clock on to `to`, which each reading of the clock then
/// moves on a second.
fn advance_to(world: &World, to: &str) {
    let to: Timestamp = to.parse().unwrap();
    world.clock.advance(to - world.clock.now());
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn once_the_days_cost_reaches_the_limit_no_run_starts_until_midnight_utc_and_working_runs_finish()
 {
    let mut world = limited_to(5.0, 5.0).await;
    let held = world.harness.hold();
    held.writes("building\n");
    world
        .store
        .open_issue("alice", "Build the first", "", &["ready-for-agent"]);
    world.factory.cycle().await.unwrap();
    held.written("building").await;
    world
        .store
        .open_issue("alice", "Build the second", "", &["ready-for-agent"]);
    world.factory.cycle().await.unwrap();
    assert!(world.factory.next_run_end().await);

    world
        .store
        .open_issue("alice", "Build the third", "", &["ready-for-agent"]);
    world.factory.cycle().await.unwrap();

    assert_eq!(
        outcomes(&world).await,
        [(1, Outcome::Working), (2, Outcome::Done)],
        "the third starts no run once the second's $5 reached the limit"
    );

    drop(held);
    assert!(world.factory.next_run_end().await);
    advance_to(&world, "2026-10-01T23:50:00Z");
    world.poll().await;

    assert_eq!(
        outcomes(&world).await,
        [(1, Outcome::Done), (2, Outcome::Done)],
        "the working run finished, and the third waits until the day ends"
    );

    advance_to(&world, "2026-10-02T00:00:00Z");
    world.poll().await;

    assert_eq!(
        outcomes(&world).await,
        [(1, Outcome::Done), (2, Outcome::Done), (3, Outcome::Done)],
        "the third's run starts once the next day begins"
    );
}

/// Whether `served` shows an event that waits for the daily cost limit.
fn held_by_the_daily_cost(served: Option<&Served>) -> bool {
    served.is_some_and(|served| {
        served
            .view()
            .work
            .waiting
            .iter()
            .any(|waiting| matches!(waiting.why, Why::Hold(Hold::DailyCost { .. })))
    })
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn serve_starts_the_runs_the_limit_held_as_the_next_day_begins_without_waiting_for_a_poll() {
    let mut world = limited_to(5.0, 5.0).await;
    world
        .store
        .open_issue("alice", "Build the first", "", &["ready-for-agent"]);
    world.poll().await;
    world
        .store
        .open_issue("alice", "Build the second", "", &["ready-for-agent"]);
    let mut serving = Serving::start(world.factory, Duration::from_hours(48), Pending::default());
    serving
        .served
        .wait_for(|served| held_by_the_daily_cost(served.as_ref()))
        .await
        .unwrap();

    let to: Timestamp = "2026-10-02T00:00:00Z".parse().unwrap();
    world.clock.advance(to - world.clock.now());
    serving
        .served
        .wait_for(|served| {
            served
                .as_ref()
                .is_some_and(|s| s.view().work.waiting.is_empty())
        })
        .await
        .unwrap();
    serving.stop().await;

    let runs = outcomes_in(&world.work_dir).await;
    assert_eq!(
        runs.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        [1, 2],
        "the second's run started at midnight, with the next poll two days away: {runs:?}"
    );
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_sessions_spend_so_far_counts_each_of_its_turns_once() {
    let mut world = limited_to(100.0, 0.0).await;
    world
        .harness
        .reports_spend(TurnSpend::OfSessionSoFar(Figures(BTreeMap::from([(
            "opus".to_string(),
            Spend {
                tokens: None,
                usd: Usd::new(2.0),
            },
        )]))));
    let answered = Arc::new(AtomicUsize::new(0));
    world.harness.on_stage("implement", move |_| {
        let outcome = match answered.fetch_add(1, Ordering::SeqCst) {
            0 => "unfinished",
            _ => "done",
        };
        Ok(json!({ "outcome": outcome }).into())
    });
    world
        .store
        .open_issue("alice", "Build it", "", &["ready-for-agent"]);

    world.poll().await;

    assert_eq!(outcomes(&world).await, [(1, Outcome::Done)]);
    assert_eq!(
        runs_of(&world)
            .await
            .day_cost(day("2026-10-01"))
            .await
            .unwrap(),
        dollars(2.0),
        "the second turn's session spent nothing beyond the first's"
    );
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_turn_that_ends_after_midnight_counts_toward_the_new_day() {
    let mut world = limited_to(100.0, 2.5).await;
    advance_to(&world, "2026-10-01T23:50:00Z");
    let held = world.harness.hold();
    held.writes("building\n");
    world
        .store
        .open_issue("alice", "Build it", "", &["ready-for-agent"]);
    world.factory.cycle().await.unwrap();
    held.written("building").await;

    advance_to(&world, "2026-10-02T00:10:00Z");
    drop(held);
    assert!(world.factory.next_run_end().await);

    let runs = runs_of(&world).await;
    assert_eq!(
        (
            runs.day_cost(day("2026-10-01")).await.unwrap(),
            runs.day_cost(day("2026-10-02")).await.unwrap(),
        ),
        (Money::ZERO, dollars(2.5))
    );
}

#[test_log::test(tokio::test)]
async fn a_trials_sessions_never_count_toward_the_days_cost() {
    let world = worked().await;
    let task = captured(&world, "exports", Target::Pipeline).await;
    let pipeline = repository_files(&world).await;
    let harness = Arc::new(ScriptedHarness::default());
    scripted_to_build(&harness);
    harness.reports_spend(costing(0.25));
    let under = tempfile::tempdir().unwrap();

    let ran = ran_trial_with(&task, under.path(), &pipeline, None, harness.clone()).await;

    assert!(ran.ended.is_ok(), "{:?}", ran.ended);
    assert!(
        ran.spent.is_some(),
        "the trial's sessions spent: {:?}",
        ran.spent
    );
    let runs = Runs::new(
        Database::upgrade(
            &under.path().join("work").join(REPO),
            &UpgradeSettings::for_tests(),
        )
        .await
        .unwrap(),
    );
    assert_eq!(runs.day_cost(day("2026-10-01")).await.unwrap(), Money::ZERO);
}
