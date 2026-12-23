use std::collections::BTreeSet;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::Arc;

use super::{FakeClock, REPO, copy_dir, write_files};
use crate::api::{BenchmarkRunsLink, EnvironmentLink, Sources};
use crate::clock::Clock;
use crate::database::{Database, UpgradeSettings};
use crate::domain::{Number, Timestamp};
use crate::ending::Ends;
use crate::input::Input;
use crate::runs::{RepoWorkDir, Runs};
use crate::status::Serving;
use crate::store::Store;
use crate::store::local::LocalStore;
use crate::winding_up::WindingUp;

/// A work directory whose repository's directory holds each of `files`, a
/// path under it and what it holds, as runs left them.
pub fn work_dir_holding(files: &[(&str, &str)]) -> (tempfile::TempDir, RepoWorkDir) {
    let base = tempfile::tempdir().unwrap();
    write_files(&base.path().join(REPO), files);
    let work_dir = RepoWorkDir {
        base: base.path().to_path_buf(),
        repo: REPO.parse().unwrap(),
    };
    (base, work_dir)
}

/// A work directory as [`work_dir_holding`] makes it, whose database keeps
/// each of `records`, a run's record in the form a run's record file has.
pub async fn work_dir_keeping(
    records: &[&str],
    files: &[(&str, &str)],
) -> (tempfile::TempDir, RepoWorkDir) {
    let (base, work_dir) = work_dir_holding(files);
    let records: Vec<serde_json::Value> = records
        .iter()
        .map(|record| {
            serde_json::from_str(record).unwrap_or_else(|e| panic!("the record {record}: {e}"))
        })
        .collect();
    let dir = work_dir.resolve();
    drop(
        Database::upgrade(&dir, &UpgradeSettings::for_tests())
            .await
            .unwrap_or_else(|e| panic!("opening the database: {e:#}")),
    );
    for record in &records {
        keep_record(&dir, record).await;
    }
    (base, work_dir)
}

/// The record of the run `id` of `stage` on `item`, started at 2026-10-14
/// 12:00 with the outcome `outcome`, ended a minute later where the outcome
/// is an end, and working where it is `None`, whose sessions are `sessions`.
pub fn item_run_record(
    id: u64,
    item: u64,
    stage: &str,
    outcome: Option<&str>,
    sessions: &serde_json::Value,
) -> String {
    let ended_at = outcome.map(|_| "2026-10-14T12:01:00Z");
    serde_json::json!({
        "id": id,
        "item": item,
        "stage": stage,
        "started_at": "2026-10-14T12:00:00Z",
        "outcome": outcome.unwrap_or("working"),
        "ended_at": ended_at,
        "sessions": sessions,
    })
    .to_string()
}

/// The runs of the database of `work_dir`, made if there is none.
pub async fn runs_in(work_dir: &Path) -> Runs {
    let db = Database::upgrade(work_dir, &UpgradeSettings::for_tests())
        .await
        .unwrap_or_else(|e| panic!("opening the database: {e:#}"));
    Runs::new(db)
}

/// The database of `work_dir`, which must exist, opened as no handle of
/// Linewright's: for the back door.
pub async fn back_door(work_dir: &Path) -> sqlx::SqlitePool {
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(work_dir.join("linewright.db"))
        .foreign_keys(true)
        .busy_timeout(std::time::Duration::from_secs(5));
    sqlx::SqlitePool::connect_with(options)
        .await
        .unwrap_or_else(|e| panic!("opening the database: {e}"))
}

/// Brings the database of `work_dir` back to the schema of the release
/// before the syntax of groups, as though each run had started from
/// `pipeline`, a pipeline file of that release's syntax, in place of its
/// own, and with no `trial_sessions`, `run_stages_by_start`, what the
/// entries' limits count or the turns' costs, which a later release made:
/// `serve`'s next start brings them to the syntax of groups again.
pub async fn kept_in_earlier_syntax(work_dir: &Path, pipeline: &str) {
    let pool = back_door(work_dir).await;
    let rows: Vec<(i64, String)> = sqlx::query_as("SELECT id, files FROM run_files")
        .fetch_all(&pool)
        .await
        .unwrap();
    for (id, files) in rows {
        let mut files: std::collections::BTreeMap<String, String> =
            serde_json::from_str(&files).unwrap();
        files.insert("pipeline.yaml".to_owned(), pipeline.to_owned());
        let text = serde_json::to_string(&files).unwrap();
        let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(text.as_bytes()));
        sqlx::query("UPDATE run_files SET hash = ?, files = ? WHERE id = ?")
            .bind(hash)
            .bind(text)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
    }
    let before = crate::database::BEFORE_GROUP_SYNTAX;
    sqlx::query("DROP TABLE trial_sessions")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DROP INDEX run_stages_by_start")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DROP TABLE observed_heeded")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DROP TABLE observed_settled")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "DROP TABLE turn_costs;
        DROP TABLE person_actions;
        DROP TABLE limit_refusals;
        ALTER TABLE runs DROP COLUMN entry_key;",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("DELETE FROM releases WHERE version > ?")
        .bind(before)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "PRAGMA user_version = {before}"
    )))
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
}

/// Keeps, through `conn`, the operator's settings of a run that started
/// with no `session-env` or `session-pass-env`, and gives their ID, which a
/// run's row refers to. Panics where the database fails.
pub async fn keep_no_operator_settings(conn: &mut sqlx::SqliteConnection) -> i64 {
    crate::runs::keep_operator_env(conn, &crate::session_env::OperatorEnv::default())
        .await
        .unwrap_or_else(|e| panic!("keeping the operator's settings: {e}"))
}

/// The column that keeps how a run's item, if it has one, stood at its
/// start, as the record's file form gives it in `item_at_start`: open where
/// it leaves it out.
fn item_at_start(item: Option<i64>, at_start: &serde_json::Value) -> Option<String> {
    item?;
    match (at_start["state"].as_str(), at_start["at"].as_str()) {
        (None | Some("open"), _) => Some("open".to_owned()),
        (Some("closed"), Some(at)) => Some(at.to_owned()),
        _ => panic!("how a run's item stood at its start: {at_start}"),
    }
}

/// What started a run whose record leaves it out: its item's label
/// `ready-for-agent`, which the first entry of `on` fitted.
fn started_by_default() -> serde_json::Value {
    serde_json::json!({
        "event": super::runs::labeled("ready-for-agent").event,
        "entry": 1,
    })
}

/// What a session whose record leaves it out ran with: the operator's
/// model and effort.
fn ran_default() -> serde_json::Value {
    serde_json::json!({
        "model": "claude/claude-opus-5-5",
        "effort": "high",
        "layers": {
            "settings": {"model": "operator", "effort": "operator"},
            "briefs": {},
        },
    })
}

/// The worker of a session whose record leaves it out.
const WORKER: &str = "worker";

/// The commit of a wait whose record leaves it out.
const WAIT_COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

/// Keeps `record`, a run's record in the form a run's record file has, in
/// the database of `work_dir` as Linewright keeps it, in place of any
/// record of the same run. Where the record leaves a part out, it is kept as
/// a run of this release has it: `outcome` is `done`; what started the run
/// is its item's label `ready-for-agent`; its `files`, the files that the
/// run started from by their paths, are none; its item was open at its
/// start; and `stage` stands for one stage, from the run's start to its
/// end, with the outcome `done` where the run ended done, and none where
/// the run's end ended it. A run's stage is in its first round and no wait
/// where its record leaves them out, and a wait is about [`WAIT_COMMIT`]. A
/// stage's `cost` is kept as the record gives it, and none where it leaves
/// it out. A stage's `session` is the number, from 1 among the run's sessions, of the
/// session it works in; the one stage of a working run that a `stage`
/// stands for works in its last session. A session given by its directory
/// alone is of [`WORKER`], and ran with [`ran_default`]. The run keeps the
/// operator's `session-env` and `session-pass-env` as a run that started
/// with neither.
pub async fn keep_record(work_dir: &Path, record: &serde_json::Value) {
    let unusable = |what: &str| -> ! { panic!("the record's {what}: {record}") };
    let id = record["id"].as_i64().unwrap_or_else(|| unusable("id"));
    let started_at = record["started_at"]
        .as_str()
        .unwrap_or_else(|| unusable("started_at"));
    let outcome = record["outcome"].as_str().unwrap_or("done");
    let ended_at = record["ended_at"].as_str();
    let pool = back_door(work_dir).await;
    let mut tx = pool
        .begin()
        .await
        .unwrap_or_else(|e| panic!("keeping a run's record: {e}"));
    sqlx::query("DELETE FROM runs WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap_or_else(|e| panic!("removing a run's record: {e}"));
    let given = |part: &str| {
        Some(&record[part])
            .filter(|given| !given.is_null())
            .cloned()
    };
    let started_by = given("started_by").unwrap_or_else(started_by_default);
    let files = given("files").unwrap_or_else(|| serde_json::json!({}));
    let files = files.to_string();
    sqlx::query("INSERT INTO run_files (hash, files) VALUES (?, ?) ON CONFLICT (hash) DO NOTHING")
        .bind(format!("kept: {files}"))
        .bind(&files)
        .execute(&mut *tx)
        .await
        .unwrap_or_else(|e| panic!("keeping a run's files: {e}"));
    let no_settings = keep_no_operator_settings(&mut tx).await;
    sqlx::query(
        "INSERT INTO runs
            (id, started_at, event, entry, item, item_at_start, pull, branch, files,
                operator_env, outcome, discarded, ended_at, reason)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?, (SELECT id FROM run_files WHERE hash = ?), ?, ?, ?, ?,
            ?)",
    )
    .bind(id)
    .bind(started_at)
    .bind(started_by["event"].to_string())
    .bind(started_by["entry"].as_i64())
    .bind(record["item"].as_i64())
    .bind(item_at_start(
        record["item"].as_i64(),
        &record["item_at_start"],
    ))
    .bind(record["pull"].as_i64())
    .bind(record["branch"].as_str())
    .bind(format!("kept: {files}"))
    .bind(no_settings)
    .bind(outcome)
    .bind(record["discarded"].as_bool().unwrap_or(false))
    .bind(ended_at)
    .bind(
        record["reason"]
            .as_str()
            .or((outcome == "failed").then_some("it failed")),
    )
    .execute(&mut *tx)
    .await
    .unwrap_or_else(|e| panic!("keeping a run's record: {e}"));
    let sessions = record["sessions"]
        .as_array()
        .unwrap_or_else(|| unusable("sessions"));
    let stages = match (&record["stages"], record["stage"].as_str()) {
        (serde_json::Value::Array(stages), _) => stages.clone(),
        (_, Some(stage)) => vec![serde_json::json!({
            "stage": stage,
            "started_at": started_at,
            "ended_at": ended_at,
            "outcome": (outcome == "done").then_some("done"),
            "session": (outcome == "working" && !sessions.is_empty()).then_some(sessions.len()),
        })],
        _ => vec![],
    };
    let mut visits = vec![];
    flatten_visits(&stages, None, &mut visits);
    for (visit, (stage, parent)) in visits.into_iter().enumerate() {
        let wait = stage["wait"].as_bool().unwrap_or(false);
        let visit_kind = match (stage["stages"].is_array(), wait) {
            (true, _) => "group",
            (false, true) => "wait",
            (false, false) => "agent",
        };
        sqlx::query(
            "INSERT INTO run_stages
                (run, visit, parent, stage, round, kind, wait_commit, outcome, started_at, ended_at,
                    cost)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(i64::try_from(visit + 1).unwrap())
        .bind(parent.map(|parent| i64::try_from(parent).unwrap()))
        .bind(stage["stage"].as_str().unwrap_or_else(|| unusable("stage")))
        .bind(stage["round"].as_i64().unwrap_or(1))
        .bind(visit_kind)
        .bind(wait.then(|| stage["wait_commit"].as_str().unwrap_or(WAIT_COMMIT)))
        .bind(stage["outcome"].as_str())
        .bind(stage["started_at"].as_str().unwrap_or(started_at))
        .bind(stage["ended_at"].as_str())
        .bind(
            stage
                .get("cost")
                .filter(|cost| !cost.is_null())
                .map(ToString::to_string),
        )
        .execute(&mut *tx)
        .await
        .unwrap_or_else(|e| panic!("keeping a run's stage: {e}"));
        let outputs = stage["outputs"].as_array().cloned().unwrap_or_default();
        for (seq, output) in outputs.iter().enumerate() {
            let (kind, number) = match (output["issue"].as_i64(), output["pull_request"].as_i64()) {
                (Some(number), None) => ("issue", number),
                (None, Some(number)) => ("pull-request", number),
                _ => unusable("stage's outputs"),
            };
            sqlx::query(
                "INSERT INTO run_outputs (run, visit, seq, kind, number) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(id)
            .bind(i64::try_from(visit + 1).unwrap())
            .bind(i64::try_from(seq).unwrap())
            .bind(kind)
            .bind(number)
            .execute(&mut *tx)
            .await
            .unwrap_or_else(|e| panic!("keeping a stage's output: {e}"));
        }
    }
    for (seq, session) in sessions.iter().enumerate() {
        let (dir, worker, ran, cost) = match session.as_str() {
            Some(dir) => (
                dir.to_owned(),
                WORKER.to_owned(),
                ran_default().to_string(),
                "{}".to_owned(),
            ),
            None => {
                let mut ran = session.clone();
                let ran_fields = ran.as_object_mut().unwrap_or_else(|| unusable("session"));
                let dir = ran_fields
                    .remove("dir")
                    .unwrap_or_else(|| unusable("session's directory"));
                let worker = ran_fields
                    .remove("worker")
                    .and_then(|worker| worker.as_str().map(str::to_owned))
                    .unwrap_or_else(|| WORKER.to_owned());
                let cost = ran_fields
                    .remove("cost")
                    .unwrap_or_else(|| serde_json::json!({}));
                (
                    dir.as_str()
                        .unwrap_or_else(|| unusable("session's directory"))
                        .to_owned(),
                    worker,
                    ran.to_string(),
                    cost.to_string(),
                )
            }
        };
        sqlx::query(
            "INSERT INTO sessions (run, seq, dir, ran, cost, worker, harness, counted, goes_on)
            VALUES (?, ?, ?, ?, ?, ?, ?, 0, 1)",
        )
        .bind(id)
        .bind(i64::try_from(seq).unwrap_or_else(|_| unusable("sessions")))
        .bind(dir)
        .bind(ran)
        .bind(cost)
        .bind(worker)
        .bind(format!("session-{seq}"))
        .execute(&mut *tx)
        .await
        .unwrap_or_else(|e| panic!("keeping a session's record: {e}"));
    }
    for (visit, stage) in stages.iter().enumerate() {
        let Some(session) = stage["session"].as_i64() else {
            continue;
        };
        sqlx::query("UPDATE run_stages SET session = ? WHERE run = ? AND visit = ?")
            .bind(session - 1)
            .bind(id)
            .bind(i64::try_from(visit + 1).unwrap())
            .execute(&mut *tx)
            .await
            .unwrap_or_else(|e| panic!("keeping the session of a run's stage: {e}"));
    }
    tx.commit()
        .await
        .unwrap_or_else(|e| panic!("keeping a run's record: {e}"));
    pool.close().await;
}

/// Keeps `input` as the input that the run `id`, kept in the database of
/// `work_dir`, recorded as the stage of its visit `visit` started.
pub async fn keep_stage_input(work_dir: &Path, id: &str, visit: u32, input: &serde_json::Value) {
    let id: crate::runs::RunId = id.parse().unwrap_or_else(|e| panic!("the run {id}: {e}"));
    let input = input.to_string();
    let pool = back_door(work_dir).await;
    sqlx::query("INSERT OR REPLACE INTO run_stage_inputs (run, visit, input) VALUES (?, ?, ?)")
        .bind(i64::try_from(id.get()).unwrap())
        .bind(i64::from(visit))
        .bind(input)
        .execute(&pool)
        .await
        .unwrap_or_else(|e| panic!("keeping a stage's input: {e}"));
    pool.close().await;
}

/// Keeps `input` as the input the run `id`, kept in the database of
/// `work_dir`, recorded.
pub async fn keep_input(work_dir: &Path, id: &str, input: &serde_json::Value) {
    let id: crate::runs::RunId = id.parse().unwrap_or_else(|e| panic!("the run {id}: {e}"));
    let input = input.to_string();
    let pool = back_door(work_dir).await;
    sqlx::query("INSERT OR REPLACE INTO run_inputs (run, input) VALUES (?, ?)")
        .bind(i64::try_from(id.get()).unwrap())
        .bind(input)
        .execute(&pool)
        .await
        .unwrap_or_else(|e| panic!("keeping a run's input: {e}"));
    pool.close().await;
}

/// The event that the runs that [`recorded_input`] records were started by:
/// `ready-for-agent` added to their item by `maintainer`.
pub fn labeled_event() -> serde_json::Value {
    serde_json::json!({
        "event": "issue_labeled",
        "label": "ready-for-agent",
        "actor": "maintainer",
    })
}

/// The input a run started at `start` by [`labeled_event`] records when it
/// is given `items` and `branches`, read from `store` as it holds them now,
/// through
/// [`Store::record_items`], [`Store::heads`] and
/// [`Store::record_properties`], with the current
/// [`API_VERSION`](crate::store::API_VERSION). Of `branches`, only those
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
        api_version: crate::store::API_VERSION.to_string(),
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

/// `events` as a session's output holds them, one to a line.
pub fn output_of(events: &[serde_json::Value]) -> String {
    events.iter().map(|event| format!("{event}\n")).collect()
}

/// The record of each session of each run `world` recorded, in the order of
/// its runs' records.
pub async fn session_records(world: &super::World) -> Vec<crate::transcript::SessionRecord> {
    let runs = runs_in(&world.dir.path().join("work"))
        .await
        .read()
        .await
        .unwrap_or_else(|e| panic!("reading the runs: {e:#}"));
    runs.iter()
        .flat_map(|run| &run.sessions)
        .map(|session| {
            crate::transcript::SessionRecord::read(&session.dir).unwrap_or_else(|e| {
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
/// the next benchmark's ID, and gives the ID.
pub async fn keep_benchmark(work_dir: &Path, name: &str, stage: &str) -> i64 {
    let pool = back_door(work_dir).await;
    let mut tx = pool.begin().await.unwrap();
    let id: i64 =
        sqlx::query_scalar("UPDATE ids SET last = last + 1 WHERE of = 'benchmarks' RETURNING last")
            .fetch_one(&mut *tx)
            .await
            .unwrap_or_else(|e| panic!("giving a benchmark's ID: {e}"));
    sqlx::query("INSERT INTO benchmarks (id, name, stage) VALUES (?, ?, ?)")
        .bind(id)
        .bind(name)
        .bind(stage)
        .execute(&mut *tx)
        .await
        .unwrap_or_else(|e| panic!("keeping a benchmark: {e}"));
    tx.commit().await.unwrap();
    pool.close().await;
    id
}

/// A benchmark run as [`keep_benchmark_run`] keeps it, just launched.
#[derive(Clone, Copy, Debug)]
pub struct KeptBenchmarkRun<'a> {
    pub id: i64,
    /// The benchmark's ID.
    pub benchmark: i64,
    /// When it was launched, in RFC 3339.
    pub launched_at: &'a str,
    pub repetitions: NonZeroU32,
    /// The IDs of its tasks, in its order.
    pub tasks: &'a [i64],
    /// The configurations after `as-is`, which comes first in every
    /// benchmark run: each its name and its files, a path under the
    /// configuration's directory and what it holds.
    pub configurations: &'a [(&'a str, &'a [(&'a str, &'a str)])],
}

/// Keeps `run` in the work directory `work_dir` as
/// [`BenchmarkRuns::launch`](crate::benchmarks::BenchmarkRuns::launch) keeps
/// it: its rows, with every trial pending, and its directory, holding a copy
/// of each of its tasks' directories in `work_dir` and of each
/// configuration's files.
///
/// # Panics
///
/// When `launched_at` is not a time, a task has no directory, or a row or a
/// file cannot be written.
pub async fn keep_benchmark_run(work_dir: &Path, run: &KeptBenchmarkRun<'_>) {
    let launched_at = kept_time(run.launched_at);
    let names: Vec<&str> = std::iter::once("as-is")
        .chain(run.configurations.iter().map(|(name, _)| *name))
        .collect();
    let pool = back_door(work_dir).await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO benchmark_runs (id, benchmark, launched_at, repetitions, state)
         VALUES (?, ?, ?, ?, 'open')",
    )
    .bind(run.id)
    .bind(run.benchmark)
    .bind(launched_at)
    .bind(run.repetitions.get())
    .execute(&mut *tx)
    .await
    .unwrap_or_else(|e| panic!("keeping a benchmark run: {e}"));
    for (seq, task) in (0_i64..).zip(run.tasks) {
        sqlx::query("INSERT INTO benchmark_run_tasks (benchmark_run, seq, task) VALUES (?, ?, ?)")
            .bind(run.id)
            .bind(seq)
            .bind(task)
            .execute(&mut *tx)
            .await
            .unwrap_or_else(|e| panic!("keeping a benchmark run's task: {e}"));
    }
    for (seq, name) in (0_i64..).zip(&names) {
        sqlx::query(
            "INSERT INTO benchmark_run_configurations (benchmark_run, seq, name) VALUES (?, ?, ?)",
        )
        .bind(run.id)
        .bind(seq)
        .bind(name)
        .execute(&mut *tx)
        .await
        .unwrap_or_else(|e| panic!("keeping a benchmark run's configuration: {e}"));
    }
    for repetition in 1..=run.repetitions.get() {
        for (task, _) in (0_i64..).zip(run.tasks) {
            for (configuration, _) in (0_i64..).zip(&names) {
                sqlx::query(
                    "INSERT INTO trials (benchmark_run, repetition, task_seq, configuration_seq, state)
                     VALUES (?, ?, ?, ?, 'pending')",
                )
                .bind(run.id)
                .bind(repetition)
                .bind(task)
                .bind(configuration)
                .execute(&mut *tx)
                .await
                .unwrap_or_else(|e| panic!("keeping a trial: {e}"));
            }
        }
    }
    tx.commit().await.unwrap();
    pool.close().await;
    let kept = work_dir
        .join("benchmark-runs")
        .join(run.id.to_string())
        .join(".kept");
    let tasks = kept.join("tasks");
    std::fs::create_dir_all(&tasks).unwrap();
    for task in run.tasks {
        let from = work_dir.join("tasks").join(task.to_string());
        assert!(from.is_dir(), "the task {task} has no directory to copy");
        copy_dir(&from, &tasks.join(task.to_string()));
    }
    std::fs::create_dir_all(kept.join("pipeline")).unwrap();
    let configurations = kept.join("configurations");
    std::fs::create_dir_all(configurations.join("1")).unwrap();
    for (id, (_, files)) in (2..).zip(run.configurations) {
        let dir = configurations.join(id.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        write_files(&dir, files);
    }
}

/// How [`benchmark_run_ended`] ends a benchmark run, and when: each holds
/// the time, in RFC 3339.
#[derive(Clone, Copy, Debug)]
pub enum BenchmarkRunEnd<'a> {
    /// Ended once its every trial had, as
    /// [`BenchmarkRuns::end`](crate::benchmarks::BenchmarkRuns::end) ends it.
    Ended(&'a str),
    /// Cancelled, as
    /// [`BenchmarkRuns::cancel`](crate::benchmarks::BenchmarkRuns::cancel)
    /// cancels it, its trials as they stand.
    Cancelled(&'a str),
}

/// Writes `end` for the open benchmark run `id` of the work directory
/// `work_dir`: its state and when it ended.
///
/// # Panics
///
/// When the benchmark run is not open, its time is not one, or, for
/// [`BenchmarkRunEnd::Ended`], a trial of it is yet to end: pending, running,
/// ran or scoring.
pub async fn benchmark_run_ended(work_dir: &Path, id: i64, end: BenchmarkRunEnd<'_>) {
    let (state, at) = match end {
        BenchmarkRunEnd::Ended(at) => ("ended", at),
        BenchmarkRunEnd::Cancelled(at) => ("cancelled", at),
    };
    let pool = back_door(work_dir).await;
    let open: Option<String> = sqlx::query_scalar("SELECT state FROM benchmark_runs WHERE id = ?")
        .bind(id)
        .fetch_optional(&pool)
        .await
        .unwrap_or_else(|e| panic!("reading benchmark run {id}: {e}"));
    assert_eq!(open.as_deref(), Some("open"), "benchmark run {id}'s state");
    if let BenchmarkRunEnd::Ended(_) = end {
        let unended: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM trials
             WHERE benchmark_run = ? AND state NOT IN ('scored', 'unscored')",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap_or_else(|e| panic!("reading benchmark run {id}'s trials: {e}"));
        assert_eq!(
            unended, 0,
            "benchmark run {id} ends only once its every trial has"
        );
    }
    sqlx::query("UPDATE benchmark_runs SET state = ?, ended_at = ? WHERE id = ?")
        .bind(state)
        .bind(kept_time(at))
        .bind(id)
        .execute(&pool)
        .await
        .unwrap_or_else(|e| panic!("ending benchmark run {id}: {e}"));
    pool.close().await;
}

/// `at`, an RFC 3339 time, as the database keeps a time.
///
/// # Panics
///
/// When `at` is not a time.
fn kept_time(at: &str) -> String {
    let at: Timestamp = at.parse().unwrap_or_else(|e| panic!("the time {at}: {e}"));
    crate::database::time_text(at)
}

/// Keeps the task `name` of the benchmark named `benchmark`, captured from
/// `run`, in the database of `work_dir`, with the next task's ID, without its
/// directory, last in the benchmark's order as a capture keeps it, and gives
/// its ID.
pub async fn keep_task_row(work_dir: &Path, benchmark: &str, name: &str, run: i64) -> i64 {
    let pool = back_door(work_dir).await;
    let mut tx = pool.begin().await.unwrap();
    let id: i64 =
        sqlx::query_scalar("UPDATE ids SET last = last + 1 WHERE of = 'tasks' RETURNING last")
            .fetch_one(&mut *tx)
            .await
            .unwrap_or_else(|e| panic!("giving a task's ID: {e}"));
    sqlx::query(
        "INSERT INTO tasks (id, name, benchmark, run, seq)
         SELECT ?1, ?2, benchmarks.id, ?3,
             (SELECT COALESCE(MAX(seq), 0) + 1 FROM tasks WHERE benchmark = benchmarks.id)
         FROM benchmarks WHERE benchmarks.name = ?4",
    )
    .bind(id)
    .bind(name)
    .bind(run)
    .bind(benchmark)
    .execute(&mut *tx)
    .await
    .unwrap_or_else(|e| panic!("keeping a task: {e}"));
    tx.commit().await.unwrap();
    pool.close().await;
    id
}

/// Keeps the task `name` of the benchmark named `benchmark`, captured from
/// `run`, in the database of `work_dir`, with its directory holding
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
/// [`API_VERSION`](crate::store::API_VERSION).
fn task_file(run: &str, stage: &str, item: Number, start: &serde_json::Value) -> serde_json::Value {
    let run: crate::runs::RunId = run.parse().unwrap_or_else(|e| panic!("the run {run}: {e}"));
    serde_json::json!({
        "target": { "stage": stage },
        "item": item,
        "start": start,
        "run": run,
        "api_version": crate::store::API_VERSION,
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
/// back door, so that what shows it is known.
pub async fn launched_at(work_dir: &Path, id: i64, at: &str) {
    let pool = back_door(work_dir).await;
    sqlx::query("UPDATE benchmark_runs SET launched_at = ? WHERE id = ?")
        .bind(at)
        .bind(id)
        .execute(&pool)
        .await
        .unwrap_or_else(|e| panic!("setting the launch: {e}"));
    pool.close().await;
}

/// Sets the trial `(repetition, task, configuration)` of the benchmark run
/// `id` of `work_dir` to the columns `set`, through the back door, as a
/// run of it under `serve` would leave it: a scored trial, or one whose
/// scorer made no score at a cost, with its scorer's session, started as
/// its benchmark run launched and at the cost of `scorer_money`.
pub async fn trial(
    work_dir: &Path,
    id: i64,
    (repetition, task, configuration): (i64, i64, i64),
    set: &str,
) {
    let pool = back_door(work_dir).await;
    let statement = format!(
        "UPDATE trials SET {set} WHERE benchmark_run = ? AND repetition = ? AND task_seq = ? AND configuration_seq = ?"
    );
    let updated = sqlx::query(sqlx::AssertSqlSafe(statement))
        .bind(id)
        .bind(repetition)
        .bind(task)
        .bind(configuration)
        .execute(&pool)
        .await
        .unwrap_or_else(|e| panic!("setting the trial: {e}"));
    assert_eq!(updated.rows_affected(), 1, "the trial set");
    sqlx::query(
        "DELETE FROM trial_sessions WHERE benchmark_run = ? AND repetition = ?
             AND task_seq = ? AND configuration_seq = ? AND of = 'scorer'",
    )
    .bind(id)
    .bind(repetition)
    .bind(task)
    .bind(configuration)
    .execute(&pool)
    .await
    .unwrap_or_else(|e| panic!("removing the trial's scorer's session: {e}"));
    sqlx::query(
        "INSERT INTO trial_sessions (benchmark_run, repetition, task_seq, configuration_seq,
                 of, seq, started_at, money)
             SELECT trials.benchmark_run, repetition, task_seq, configuration_seq, 'scorer', 1,
                     benchmark_runs.launched_at, scorer_money
                 FROM trials JOIN benchmark_runs ON benchmark_runs.id = trials.benchmark_run
                 WHERE trials.benchmark_run = ?1 AND repetition = ?2 AND task_seq = ?3
                     AND configuration_seq = ?4
                     AND (trials.state = 'scored'
                         OR (unscored = 'scorer' AND scorer_money IS NOT NULL))",
    )
    .bind(id)
    .bind(repetition)
    .bind(task)
    .bind(configuration)
    .execute(&pool)
    .await
    .unwrap_or_else(|e| panic!("keeping the trial's scorer's session: {e}"));
    pool.close().await;
}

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

/// Pushes onto `visits` each of `stages`, with the visit of the group it is
/// in, from 1, each group followed by its own `stages`.
fn flatten_visits(
    stages: &[serde_json::Value],
    parent: Option<usize>,
    visits: &mut Vec<(serde_json::Value, Option<usize>)>,
) {
    for stage in stages {
        visits.push((stage.clone(), parent));
        if let Some(under) = stage["stages"].as_array() {
            flatten_visits(under, Some(visits.len()), visits);
        }
    }
}
