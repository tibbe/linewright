//! The change that keeps a task's sessions by their workers: the one
//! session that a task of an earlier release held, in `session/`, goes to
//! `sessions/WORKER/`. That covers the tasks in the work directory and the
//! copies of tasks that the benchmark runs kept, which their trials run.
//!
//! The worker is the one that the task's run recorded, in its input, as
//! having a session as the run first came to the task's stage. A task whose
//! run recorded none cannot be made whole, and is removed: a task of the
//! benchmarks with its row, and a benchmark run's copy with its directory.
//! A `session/` that holds no transcript held no session, and goes.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use serde_json::Value;
use sqlx::SqliteConnection;

use super::Migration;
use super::moves::{exists, rename};
use super::removal::{RecordKind, Removal, WorkDirPath};
use super::stage_tree::{BENCHMARK_RUNS, subdirs};
use linewright_core::pipeline::WorkerName;

/// The change.
pub(super) const SESSIONS_BY_WORKER: Migration = Migration::WorkDirRemoves(sessions_by_worker);

/// The directory of the tasks under the work directory, and of the copies
/// of tasks under a benchmark run's `.kept/`.
const TASKS: &str = "tasks";

/// The directory, in a task's directory, of the one session that a task of
/// an earlier release held.
const SESSION: &str = "session";

/// The directory, in a task's directory, of its sessions by their workers.
const SESSIONS: &str = "sessions";

/// The file, in a task's session, of the harness's transcript.
const TRANSCRIPT: &str = "transcript.jsonl";

fn sessions_by_worker<'a>(
    conn: &'a mut SqliteConnection,
    work_dir: &'a Path,
) -> BoxFuture<'a, anyhow::Result<Removal>> {
    Box::pin(async move {
        let mut removal = Removal::default();
        let copies = subdirs(&work_dir.join(BENCHMARK_RUNS))?
            .into_iter()
            .map(|benchmark_run| benchmark_run.join(".kept").join(TASKS));
        let mut dirs = vec![];
        for task in subdirs(&work_dir.join(TASKS))? {
            dirs.push((task, Kind::Task));
        }
        for kept in copies {
            for copy in subdirs(&kept)? {
                dirs.push((copy, Kind::Copy));
            }
        }
        for (dir, kind) in dirs {
            let kept = by_worker(&mut *conn, &dir).await.with_context(|| {
                format!("keeping the session of {} by its worker", dir.display())
            })?;
            match (kept, kind) {
                (Session::Kept, _) => {}
                (Session::Empty, _) => removal.path(under(work_dir, &dir.join(SESSION))?),
                (Session::WorkerUnknown, Kind::Task) => {
                    remove_task(&mut *conn, work_dir, &dir, &mut removal).await?;
                }
                (Session::WorkerUnknown, Kind::Copy) => {
                    removal.removed(RecordKind::TaskCopy, 1);
                    removal.path(under(work_dir, &dir)?);
                }
            }
        }
        Ok(removal)
    })
}

/// Which directory of a task: a task of the benchmarks, or the copy of one
/// that a benchmark run kept.
#[derive(Clone, Copy)]
enum Kind {
    Task,
    Copy,
}

/// How a task's session stands after it was kept by its worker.
enum Session {
    /// It is kept by its worker, or the task holds none.
    Kept,
    /// The task's [`SESSION`] holds no transcript, so it held no session,
    /// and the directory is to be removed.
    Empty,
    /// No worker is known for it: the task is to be removed.
    WorkerUnknown,
}

/// Moves the session of the task in `dir`, where it holds one in
/// [`SESSION`], to its worker's directory in [`SESSIONS`], the worker read
/// through `conn`.
async fn by_worker(conn: &mut SqliteConnection, dir: &Path) -> anyhow::Result<Session> {
    let session = dir.join(SESSION);
    if !exists(&session)? {
        return Ok(Session::Kept);
    }
    if !exists(&session.join(TRANSCRIPT))? {
        return Ok(Session::Empty);
    }
    let Some(worker) = worker_of(conn, dir).await? else {
        return Ok(Session::WorkerUnknown);
    };
    let sessions = dir.join(SESSIONS);
    std::fs::create_dir_all(&sessions).with_context(|| format!("making {}", sessions.display()))?;
    rename(&session, &sessions.join(worker.as_str()))?;
    Ok(Session::Kept)
}

/// The worker whose session the task in `dir` holds: the first that its
/// run, as `task.json` names it, recorded in its input as it first came to
/// the task's agent stage; `None` where it recorded none then, or the task
/// is of no stage, or `task.json` does not read.
async fn worker_of(conn: &mut SqliteConnection, dir: &Path) -> anyhow::Result<Option<WorkerName>> {
    let Ok(text) = std::fs::read_to_string(dir.join("task.json")) else {
        return Ok(None);
    };
    let Ok(file) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    let (Some(run), Some(stage)) = (
        file.get("run").and_then(Value::as_i64),
        file.pointer("/target/stage").and_then(Value::as_str),
    ) else {
        return Ok(None);
    };
    let input: Option<Option<String>> = sqlx::query_scalar(
        "SELECT run_stage_inputs.input FROM run_stages
            LEFT JOIN run_stage_inputs ON run_stage_inputs.run = run_stages.run
                AND run_stage_inputs.visit = run_stages.visit
            WHERE run_stages.run = ? AND run_stages.stage = ? AND run_stages.kind = 'agent'
            ORDER BY run_stages.visit LIMIT 1",
    )
    .bind(run)
    .bind(stage)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(input
        .flatten()
        .and_then(|input| serde_json::from_str::<Value>(&input).ok())
        .and_then(|input| {
            input
                .pointer("/sessions/0/worker")
                .and_then(Value::as_str)
                .and_then(WorkerName::new)
        }))
}

/// Removes the task in `dir`, a directory of the tasks of `work_dir`: its
/// row, which goes to the removed tasks with its name, and its directory.
async fn remove_task(
    conn: &mut SqliteConnection,
    work_dir: &Path,
    dir: &Path,
    removal: &mut Removal,
) -> anyhow::Result<()> {
    let id: Option<i64> = dir
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.parse().ok());
    if let Some(id) = id {
        let removed: Option<(i64, String)> =
            sqlx::query_as("DELETE FROM tasks WHERE id = ? RETURNING benchmark, name")
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?;
        if let Some((benchmark, name)) = removed {
            sqlx::query("INSERT INTO removed_tasks (id, benchmark, name) VALUES (?, ?, ?)")
                .bind(id)
                .bind(benchmark)
                .bind(name)
                .execute(&mut *conn)
                .await?;
            removal.removed(RecordKind::Task, 1);
        }
    }
    removal.path(under(work_dir, dir)?);
    Ok(())
}

/// `path`, under `work_dir`, as a path of the work directory.
fn under(work_dir: &Path, path: &Path) -> anyhow::Result<WorkDirPath> {
    let relative: PathBuf = path
        .strip_prefix(work_dir)
        .with_context(|| format!("{} is not under the work directory", path.display()))?
        .to_path_buf();
    WorkDirPath::of(relative)
}
