//! The migrations that remove the records that this release cannot make
//! whole: the runs, benchmarks, tasks, benchmark runs and trials, with their
//! files, and the bookkeeping of the fixed stages and the automations.
//!
//! [`OF_0_27`] removes them from a database of 0.27, as 0.27 kept them, and
//! drops its bookkeeping's tables. [`OF_UNRELEASED_BUILDS`] removes those that
//! builds after 0.27 kept, from a database that one of them changed past it,
//! and finds none in a database that came from 0.27.

use std::path::Path;

use futures_util::future::BoxFuture;
use sqlx::SqliteConnection;

use super::Migration;
use super::removal::{RecordKind, Removal, RemovedEnd, RemovedRun, WorkDirPath};
use linewright_core::domain::Number;

/// The removal of the records of 0.27, which then drops its bookkeeping
/// as [`super::FIXED_STAGES_REMOVED`] does.
pub(super) const OF_0_27: Migration = Migration::Removes(remove_of_0_27);

/// The removal of the runs, benchmarks, tasks, benchmark runs and trials
/// that builds after 0.27 kept.
pub(super) const OF_UNRELEASED_BUILDS: Migration = Migration::Removes(remove_of_unreleased_builds);

/// The tables of the bookkeeping of 0.27 that no person sets: the record of
/// its pull requests, its automations' schedules and workflow runs, and the
/// ticket branches it pushed.
const BOOKKEEPING_OF_0_27: [&str; 8] = [
    "failed_merges",
    "pull_records",
    "kept",
    "automation_schedules",
    "automation_workflow_triggers",
    "workflow_attempts",
    "pushed_branches",
    "adopted",
];

/// The tables of what the runs of the builds after 0.27 recorded, beside
/// `runs` and `sessions`, children first.
const RUN_PARTS: [&str; 7] = [
    "run_output_ends",
    "run_writes",
    "run_stage_inputs",
    "run_outputs",
    "run_stages",
    "run_inputs",
    "run_files",
];

fn remove_of_0_27(conn: &mut SqliteConnection) -> BoxFuture<'_, anyhow::Result<Removal>> {
    Box::pin(async move {
        let mut removal = Removal::default();
        remove_runs(conn, &mut removal, "ending", |ending| match ending {
            "handed-back" => Some(RemovedEnd::Waited),
            "failed" => Some(RemovedEnd::Failed),
            _ => None,
        })
        .await?;
        delete(conn, "run_inputs").await?;
        remove_sessions(conn, &mut removal).await?;
        remove_benchmarks(conn, &mut removal).await?;
        for table in BOOKKEEPING_OF_0_27 {
            let rows = delete(conn, table).await?;
            removal.removed(RecordKind::Bookkeeping, rows);
        }
        sqlx::raw_sql(sqlx::AssertSqlSafe(super::FIXED_STAGES_REMOVED))
            .execute(&mut *conn)
            .await?;
        Ok(removal)
    })
}

fn remove_of_unreleased_builds(
    conn: &mut SqliteConnection,
) -> BoxFuture<'_, anyhow::Result<Removal>> {
    Box::pin(async move {
        let mut removal = Removal::default();
        remove_runs(conn, &mut removal, "outcome", |outcome| match outcome {
            "waiting" => Some(RemovedEnd::Waited),
            "failed" => Some(RemovedEnd::Failed),
            _ => None,
        })
        .await?;
        for table in RUN_PARTS {
            delete(conn, table).await?;
        }
        remove_sessions(conn, &mut removal).await?;
        remove_benchmarks(conn, &mut removal).await?;
        Ok(removal)
    })
}

/// Removes every row of `runs`, counting them, and names each of an item
/// that `ended` gives an end from the run's column `end`.
async fn remove_runs(
    conn: &mut SqliteConnection,
    removal: &mut Removal,
    end: &str,
    ended: fn(&str) -> Option<RemovedEnd>,
) -> anyhow::Result<()> {
    let mut runs: Vec<(i64, Option<i64>, Option<String>)> = sqlx::query_as(sqlx::AssertSqlSafe(
        format!("DELETE FROM runs RETURNING id, item, {end}"),
    ))
    .fetch_all(&mut *conn)
    .await?;
    runs.sort_unstable_by_key(|(id, _, _)| *id);
    removal.removed(RecordKind::Run, runs.len() as u64);
    for (run, item, at_end) in runs {
        if let (Some(item), Some(ended)) = (item, at_end.as_deref().and_then(ended)) {
            removal.run(RemovedRun {
                run: run.try_into()?,
                item: Number(item.try_into()?),
                ended,
            });
        }
    }
    Ok(())
}

/// Removes every session, and each directory of the sessions' records.
async fn remove_sessions(conn: &mut SqliteConnection, removal: &mut Removal) -> anyhow::Result<()> {
    let dirs: Vec<String> = sqlx::query_scalar("DELETE FROM sessions RETURNING dir")
        .fetch_all(&mut *conn)
        .await?;
    let mut paths: Vec<WorkDirPath> = dirs.iter().filter_map(|dir| record_dir(dir)).collect();
    paths.sort_unstable();
    paths.dedup();
    for path in paths {
        removal.path(path);
    }
    Ok(())
}

/// The directory to remove for a session whose record is in `dir`, under
/// the work directory: the directory of its run's or its item's sessions,
/// the first under `sessions`, as no run is left that keeps another session
/// there. None where `dir` is no path of plain names under the work
/// directory, as of a session kept outside it, which is left as it is.
fn record_dir(dir: &str) -> Option<WorkDirPath> {
    let dir = Path::new(dir.trim_end_matches('/'));
    let path = match dir.strip_prefix(linewright_core::runs::SESSIONS) {
        Ok(under) => Path::new(linewright_core::runs::SESSIONS).join(under.components().next()?),
        Err(_) => dir.to_path_buf(),
    };
    WorkDirPath::of(path).ok()
}

/// Removes every benchmark, task, benchmark run and trial, and the
/// directories of the tasks and the benchmark runs, which hold the trials'
/// outputs.
async fn remove_benchmarks(
    conn: &mut SqliteConnection,
    removal: &mut Removal,
) -> anyhow::Result<()> {
    let trials = delete(conn, "trials").await?;
    removal.removed(RecordKind::Trial, trials);
    delete(conn, "benchmark_run_tasks").await?;
    delete(conn, "benchmark_run_configurations").await?;
    let benchmark_runs: Vec<i64> = sqlx::query_scalar("DELETE FROM benchmark_runs RETURNING id")
        .fetch_all(&mut *conn)
        .await?;
    removal.removed(RecordKind::BenchmarkRun, benchmark_runs.len() as u64);
    let tasks: Vec<i64> = sqlx::query_scalar("DELETE FROM tasks RETURNING id")
        .fetch_all(&mut *conn)
        .await?;
    removal.removed(RecordKind::Task, tasks.len() as u64);
    delete(conn, "removed_tasks").await?;
    let benchmarks = delete(conn, "benchmarks").await?;
    removal.removed(RecordKind::Benchmark, benchmarks);
    queue_dirs(removal, linewright_core::task::TASKS, tasks)?;
    queue_dirs(
        removal,
        linewright_core::benchmarks::BENCHMARK_RUNS,
        benchmark_runs,
    )
}

/// Removes the directory of each of `ids` in `root`, under the work
/// directory.
fn queue_dirs(removal: &mut Removal, root: &str, mut ids: Vec<i64>) -> anyhow::Result<()> {
    ids.sort_unstable();
    for id in ids {
        removal.path(WorkDirPath::of(format!("{root}/{id}"))?);
    }
    Ok(())
}

/// Deletes every row of `table`, giving how many.
async fn delete(conn: &mut SqliteConnection, table: &str) -> anyhow::Result<u64> {
    Ok(
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
            .execute(&mut *conn)
            .await?
            .rows_affected(),
    )
}
