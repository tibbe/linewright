//! `serve` makes the record of the issues that earlier runs filed the first
//! time it starts on a database that lacks it, and the record keeps it.

use std::collections::BTreeMap;

use chrono::{SecondsFormat, TimeDelta};
use linewright_core::clock::Clock as _;
use linewright_core::database::made::{Made, lacks};
use linewright_core::domain::{Number, Timestamp};
use linewright_core::runs::{EarlierRun, Output, RunId};
use linewright_core::testing::*;
use serde_json::json;

fn text(at: Timestamp) -> String {
    at.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

/// What an earlier run's session left.
enum Session {
    Result(serde_json::Value),
    Gone,
}

/// Keeps the run `id` on #`item` through `stage`, as an earlier release
/// kept it, from `started` to now, with one session that left `session`.
async fn keep_earlier(
    world: &World,
    id: u64,
    item: Option<u64>,
    stage: Option<&str>,
    started: Timestamp,
    session: Session,
) {
    let subject = item.map_or("automation-hourly.md".to_owned(), |n| format!("issue-{n}"));
    let dir = format!(
        "sessions/{subject}/{}-{}",
        started.format("%Y%m%dT%H%M%SZ"),
        stage.unwrap_or("automation")
    );
    if let Session::Result(result) = &session {
        let path = world.work_dir.join(&dir);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("result.json"), result.to_string()).unwrap();
    }
    keep_record(
        &world.work_dir,
        &json!({
            "id": id,
            "item": item,
            "stage": stage,
            "started_at": text(started),
            "ended_at": text(world.clock.now()),
            "sessions": [dir],
        }),
    )
    .await;
}

/// Leaves the database as one that an earlier release upgraded leaves it:
/// lacking the record.
async fn lacking_the_record(world: &World) {
    sqlx::query("DELETE FROM made")
        .execute(&back_door(&world.work_dir).await)
        .await
        .unwrap();
}

/// A design on #`item` that cuts it into tickets titled `tickets`.
fn designed(tickets: &[&str]) -> serde_json::Value {
    let tickets: Vec<serde_json::Value> = tickets
        .iter()
        .enumerate()
        .map(|(i, title)| json!({"id": i.to_string(), "title": title, "body": "Do it."}))
        .collect();
    json!({
        "outcome": "designed",
        "design": "The design.",
        "tickets": tickets,
        "comment": "In parts.",
    })
}

/// An earlier design run 3 on #1 that left `result`, while which Linewright
/// opened "Add gadgets" and "Show gadgets".
async fn earlier_design(world: &World, result: serde_json::Value) -> (Number, Number) {
    let parent = world
        .store
        .open_issue("maintainer", "Gadgets", "Please.", &[]);
    let started = world.clock.now();
    world.clock.advance(TimeDelta::minutes(1));
    let add = world
        .store
        .open_issue(LINEWRIGHT, "Add gadgets", "Do it.", &["ready-for-agent"]);
    let show = world
        .store
        .open_issue(LINEWRIGHT, "Show gadgets", "Do it.", &["ready-for-agent"]);
    world.clock.advance(TimeDelta::minutes(1));
    keep_earlier(
        world,
        3,
        Some(parent.0),
        Some("design"),
        started,
        Session::Result(result),
    )
    .await;
    (add, show)
}

async fn outputs(world: &World, run: u64) -> Vec<Output> {
    let run = runs_in(&world.work_dir)
        .await
        .get(RunId::new(run).unwrap())
        .await
        .unwrap()
        .unwrap();
    run.stages
        .into_iter()
        .flat_map(|visit| visit.outputs)
        .collect()
}

/// The WARN lines of `log` that name earlier runs, from the target on.
fn warned_of_earlier_runs(log: &Log) -> Vec<String> {
    log.lines("WARN")
        .into_iter()
        .filter(|line| line.contains("earlier run"))
        .map(|line| line.split_once(" WARN ").unwrap().1.to_owned())
        .collect()
}

async fn record_lacking(world: &World) -> bool {
    lacks(runs_in(&world.work_dir).await.database(), Made::Filed)
        .await
        .unwrap()
}

#[test_log::test(tokio::test)]
async fn an_earlier_design_run_gets_the_tickets_it_filed_as_its_outputs() {
    let mut world = World::new().await;
    let (add, show) = earlier_design(&world, designed(&["Add gadgets", "Show gadgets"])).await;
    lacking_the_record(&world).await;
    let (log, _guard) = Log::capture();

    world.restart(|_| {}).await;

    assert_eq!(
        outputs(&world, 3).await,
        [Output::Issue(add.0), Output::Issue(show.0)]
    );
    assert!(!record_lacking(&world).await);
    assert_eq!(warned_of_earlier_runs(&log), Vec::<String>::new());
}

#[test_log::test(tokio::test)]
async fn an_earlier_run_whose_ticket_is_missing_gets_no_outputs_and_is_logged_once() {
    let mut world = World::new().await;
    earlier_design(
        &world,
        designed(&["Add gadgets", "Show gadgets", "Sell gadgets"]),
    )
    .await;
    lacking_the_record(&world).await;
    let (log, _guard) = Log::capture();

    world.restart(|_| {}).await;
    world.restart(|_| {}).await;

    assert_eq!(outputs(&world, 3).await, []);
    assert_eq!(
        warned_of_earlier_runs(&log),
        [
            "linewright_core::upgrades: the issues that an earlier run filed are not recorded run=3 item=1 reason=no issue titled \"Sell gadgets\" was found"
        ]
    );
}

#[test_log::test(tokio::test)]
async fn an_earlier_run_whose_session_files_are_gone_or_an_automations_run_is_logged() {
    let mut world = World::new().await;
    let started = world.clock.now();
    world.clock.advance(TimeDelta::minutes(1));
    world
        .store
        .open_issue(LINEWRIGHT, "Flaky test", "It flakes.", &[]);
    keep_earlier(&world, 3, Some(7), Some("design"), started, Session::Gone).await;
    keep_earlier(
        &world,
        4,
        None,
        None,
        started,
        Session::Result(json!({
            "summary": "Found one.",
            "issues": [{"title": "Flaky test", "body": "It flakes.", "label": "ready-for-agent"}],
        })),
    )
    .await;
    lacking_the_record(&world).await;
    let (log, _guard) = Log::capture();

    world.restart(|_| {}).await;

    assert_eq!(outputs(&world, 3).await, []);
    assert_eq!(
        warned_of_earlier_runs(&log),
        [
            "linewright_core::upgrades: the issues that an earlier run filed are not recorded run=3 item=7 reason=its session files are gone",
            "linewright_core::upgrades: the issues that an earlier run filed are not recorded run=4 reason=it has no stage to hold outputs, as an automation run has none",
        ]
    );
    assert!(!record_lacking(&world).await);
}

#[test_log::test(tokio::test)]
async fn a_start_on_the_record_made_reads_nothing_from_the_store() {
    let mut world = World::new().await;
    earlier_design(&world, designed(&["Add gadgets", "Sell gadgets"])).await;
    lacking_the_record(&world).await;
    world.restart(|_| {}).await;
    world.store.fail_reads("GitHub is down");
    let (log, _guard) = Log::capture();

    world.restart(|_| {}).await;

    assert_eq!(warned_of_earlier_runs(&log), Vec::<String>::new());
    assert!(!record_lacking(&world).await);
}

#[test_log::test(tokio::test)]
async fn a_store_that_fails_at_start_leaves_the_record_lacking_for_the_next_start() {
    let mut world = World::new().await;
    let (add, show) = earlier_design(&world, designed(&["Add gadgets", "Show gadgets"])).await;
    lacking_the_record(&world).await;
    world.store.fail_reads("GitHub is down");
    let (log, _guard) = Log::capture();

    world.restart(|_| {}).await;
    let lacking = record_lacking(&world).await;
    world.store.restore_reads();
    world.restart(|_| {}).await;

    assert!(lacking);
    assert_eq!(
        warned_of_earlier_runs(&log),
        [
            "linewright_core::factory: the record of the issues that earlier runs filed is not made yet: the next start tries again error=\"GitHub is down\""
        ]
    );
    assert_eq!(
        outputs(&world, 3).await,
        [Output::Issue(add.0), Output::Issue(show.0)]
    );
}

#[test_log::test(tokio::test)]
async fn the_record_is_made_wholly_or_not_at_all() {
    let world = World::new().await;
    let started = world.clock.now();
    for id in [3, 4] {
        keep_earlier(&world, id, Some(id), Some("design"), started, Session::Gone).await;
    }
    lacking_the_record(&world).await;
    let runs = runs_in(&world.work_dir).await;
    let earlier: Vec<EarlierRun> = runs
        .read()
        .await
        .unwrap()
        .iter()
        .filter_map(EarlierRun::of)
        .collect();
    sqlx::query("DELETE FROM runs WHERE id = 4")
        .execute(&back_door(&world.work_dir).await)
        .await
        .unwrap();
    let filed: BTreeMap<EarlierRun, Vec<Number>> = earlier
        .into_iter()
        .map(|run| (run, vec![Number(20)]))
        .collect();

    let made = runs.make_filed(&filed).await;

    assert!(made.is_err(), "{made:?}");
    assert_eq!(outputs(&world, 3).await, []);
    assert!(record_lacking(&world).await);
}

#[test_log::test(tokio::test)]
async fn the_record_made_is_not_made_again() {
    let world = World::new().await;
    let started = world.clock.now();
    keep_earlier(&world, 3, Some(7), Some("design"), started, Session::Gone).await;
    let runs = runs_in(&world.work_dir).await;
    let earlier = EarlierRun::of(&runs.read().await.unwrap()[0]).unwrap();
    let filed = BTreeMap::from([(earlier, vec![Number(20)])]);
    lacking_the_record(&world).await;

    let first = runs.make_filed(&filed).await.unwrap();
    let second = runs.make_filed(&filed).await.unwrap();

    assert!(first);
    assert!(!second);
    assert_eq!(outputs(&world, 3).await, [Output::Issue(20)]);
}
