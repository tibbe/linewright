use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use linewright_core::clock::Clock;
use linewright_core::domain::{Number, Timestamp};
use linewright_core::ending::Ends;
use linewright_core::input::Input;
use linewright_core::runs::RepoWorkDir;
use linewright_core::store::Store;
use linewright_core::testing::FakeClock;
pub use linewright_db::testing::records::*;

use crate::api::{BenchmarkRunsLink, EnvironmentLink, Sources};
use crate::store::local::LocalStore;
use linewright_core::status::Serving;
use linewright_core::winding_up::WindingUp;

/// the store has are given a head.
///
/// # Panics
///
/// When the store fails one of those reads.
pub async fn recorded_input(
    store: &LocalStore,
    items: &[Number],
    branches: &[&str],
    start: Timestamp,
) -> Input {
    let items: BTreeSet<Number> = items.iter().copied().collect();
    let branches: Vec<String> = branches.iter().map(ToString::to_string).collect();
    let read =
        |what: &str, e: anyhow::Error| -> ! { panic!("reading the {what} to record: {e:#}") };
    Input {
        api_version: linewright_core::store::API_VERSION.to_string(),
        start,
        items: Store::record_items(store, &items)
            .await
            .unwrap_or_else(|e| read("items", e)),
        heads: Store::heads(store, &branches)
            .await
            .unwrap_or_else(|e| read("heads", e)),
        properties: Store::record_properties(store)
            .await
            .unwrap_or_else(|e| read("properties", e)),
        event: labeled_event(),
        sessions: vec![],
    }
}

/// its runs' records.
pub async fn session_records(
    world: &super::World,
) -> Vec<linewright_core::transcript::SessionRecord> {
    let runs = runs_in(&world.dir.path().join("work"))
        .await
        .read()
        .await
        .unwrap_or_else(|e| panic!("reading the runs: {e:#}"));
    runs.iter()
        .flat_map(|run| &run.sessions)
        .map(|session| {
            linewright_core::transcript::SessionRecord::read(&session.dir).unwrap_or_else(|e| {
                panic!("reading the session in {}: {e:#}", session.dir.display())
            })
        })
        .collect()
}

/// The events of each session of each run `world` recorded, in the order of
/// its runs' records, each as its session's transcript holds it.
pub async fn session_events(world: &super::World) -> Vec<Vec<serde_json::Value>> {
    session_records(world)
        .await
        .into_iter()
        .map(|record| {
            record
                .output
                .lines()
                .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("an event: {e}")))
                .collect()
        })
        .collect()
}

/// Keeps the benchmark `name` of `stage` in the database of `work_dir`, with
/// `criteria`, and gives its ID.
pub async fn keep_task(
    work_dir: &Path,
    benchmark: &str,
    name: &str,
    run: i64,
    criteria: &str,
) -> i64 {
    let id = keep_task_row(work_dir, benchmark, name, run).await;
    let dir = work_dir.join("tasks").join(id.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("criteria.md"), criteria).unwrap();
    id
}

/// Writes into `dir`, made if missing, what a capture of the run `run`, the
/// ID and the stage, on the first of `items` leaves of its task, had the run started at `start` and been given
/// `items` and `branches`: its `task.json`, `items.json` and
/// `properties.json`, from [`recorded_input`]; its `repository.git`,
/// holding the heads, fetched from `store`; and its `criteria.md`, holding
/// `criteria`.
///
/// # Panics
///
/// When `run` is no run ID, when writing
/// the directory or fetching the heads into it fails, or as
/// [`recorded_input`] does.
pub async fn keep_task_dir(
    dir: &Path,
    store: &LocalStore,
    (run, stage): (&str, &str),
    start: Timestamp,
    items: &[Number],
    branches: &[&str],
    criteria: &str,
) {
    let input = recorded_input(store, items, branches, start).await;
    let item = *items.first().expect("a task has its item");
    let task = task_file(run, stage, item, &serde_json::json!(input.start));
    std::fs::create_dir_all(dir)
        .unwrap_or_else(|e| panic!("making the task's directory {}: {e}", dir.display()));
    let files = [
        ("task.json", pretty_json("task", &task)),
        ("items.json", pretty_json("items", &input.items)),
        ("event.json", pretty_json("event", &input.event)),
        (
            "properties.json",
            pretty_json("properties", &input.properties),
        ),
        ("criteria.md", criteria.to_owned()),
    ];
    for (file, contents) in files {
        std::fs::write(dir.join(file), contents)
            .unwrap_or_else(|e| panic!("writing the task's {file}: {e}"));
    }
    Store::fetch_commits(store, &dir.join("repository.git"), &input.heads)
        .await
        .unwrap_or_else(|e| panic!("fetching the task's heads: {e:#}"));
}

/// Writes into the directory of the task `id` of `work_dir` what a capture of
/// the run `run` of `stage`, started at `start`, leaves of its facts: its `task.json`,
/// and its `items.json` holding the run's item with its issue `issue`, as
/// GitHub gave it.
pub fn keep_task_facts(
    work_dir: &Path,
    id: i64,
    run: &str,
    stage: &str,
    start: &str,
    issue: &serde_json::Value,
) {
    let item = Number(issue["number"].as_u64().expect("the issue has its number"));
    let task = task_file(run, stage, item, &serde_json::json!(start));
    let dir = work_dir.join("tasks").join(id.to_string());
    let items = serde_json::json!([{
        "number": item.0,
        "resources": {format!("issues/{}", item.0): issue},
    }]);
    for (file, json) in [("task.json", task), ("items.json", items)] {
        std::fs::write(dir.join(file), json.to_string())
            .unwrap_or_else(|e| panic!("writing the task's {file}: {e}"));
    }
}

/// The `task.json` that a capture of the stage `stage` of the run `run` on `item`
/// leaves, had it started at `start`, with the current
/// [`API_VERSION`](linewright_core::store::API_VERSION).
fn task_file(run: &str, stage: &str, item: Number, start: &serde_json::Value) -> serde_json::Value {
    let run: linewright_core::runs::RunId =
        run.parse().unwrap_or_else(|e| panic!("the run {run}: {e}"));
    serde_json::json!({
        "target": { "stage": stage },
        "item": item,
        "start": start,
        "run": run,
        "api_version": linewright_core::store::API_VERSION,
    })
}

/// `value` as a capture writes a task's JSON file: pretty, ending in a
/// newline.
///
/// # Panics
///
/// When `value` does not serialize, naming `what` it is.
fn pretty_json(what: &str, value: &impl serde::Serialize) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|e| panic!("writing the task's {what}: {e}"))
        + "\n"
}

/// Sets when the benchmark run `id` of `work_dir` was launched, through the
/// What `serve`'s local API answers from before its first poll, over
/// `work_dir`.
pub async fn sources_before_polling(work_dir: RepoWorkDir) -> Sources {
    let runs = runs_in(&work_dir.resolve()).await;
    let clock = Arc::new(FakeClock::new());
    let (_, served) = tokio::sync::watch::channel(None);
    let (_, polling) = tokio::sync::watch::channel(None);
    Sources {
        serving: Serving {
            since: clock.now(),
            max_runs: 4,
            max_daily_cost: None,
        },
        served,
        polling,
        deliveries: None,
        clock: clock.clone(),
        work_dir,
        runs,
        ends: Ends::new(),
        environment: EnvironmentLink::default(),
        benchmark_runs: BenchmarkRunsLink::default(),
        failed_runs: crate::api::FailedRunsLink::default(),
        exiting: WindingUp::new(clock).exiting(),
    }
}
