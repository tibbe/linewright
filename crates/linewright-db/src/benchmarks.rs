//! Benchmarks and their tasks, kept in the database.

pub mod runs;

pub use runs::*;

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use sqlx::SqliteConnection;

use crate::database::Database;
pub use linewright_core::benchmarks::*;
use linewright_core::name::{self, Name};
use linewright_core::pipeline::StageName;
use linewright_core::runs::RunId;
use linewright_core::task::{self, CaptureError, Criteria, Target, TaskFacts, TaskRefusal};

pub struct Benchmarks {
    db: Database,
}

impl Benchmarks {
    pub fn new(db: Database) -> Benchmarks {
        Benchmarks { db }
    }

    /// The directory that holds the tasks, under the work directory.
    pub fn tasks_dir(&self) -> PathBuf {
        self.db.work_dir().join(task::TASKS)
    }

    /// The directory of the task `id`.
    pub fn task_dir(&self, id: TaskId) -> PathBuf {
        self.tasks_dir().join(id.to_string())
    }

    /// Makes the benchmark `name` of `target`, with the next benchmark's ID,
    /// refused when a benchmark has the name.
    pub async fn make(&self, name: &Name, target: &Target) -> Result<Benchmark, MakeError> {
        let making = || format!("making the benchmark {name}");
        let mut tx = self
            .db
            .pool()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .with_context(making)?;
        let benchmark = insert_benchmark(&mut tx, name, target).await?;
        tx.commit().await.with_context(making)?;
        Ok(benchmark)
    }

    /// Whether the benchmark `benchmark` holds a task named `name`.
    pub async fn has_task(&self, benchmark: BenchmarkId, name: &Name) -> Result<bool> {
        let row: Option<i64> =
            sqlx::query_scalar("SELECT id FROM tasks WHERE benchmark = ? AND name = ?")
                .bind(benchmark.row())
                .bind(name.as_str())
                .fetch_optional(self.db.pool())
                .await
                .context(READING)?;
        Ok(row.is_some())
    }

    /// Every benchmark, in the order of their names by the Unicode Collation
    /// Algorithm, with how many tasks it holds.
    pub async fn list(&self) -> Result<Vec<BenchmarkListed>> {
        let rows: Vec<(i64, String, Option<String>, i64)> = sqlx::query_as(
            "SELECT benchmarks.id, benchmarks.name, benchmarks.stage, COUNT(tasks.id)
             FROM benchmarks
             LEFT JOIN tasks ON tasks.benchmark = benchmarks.id
             GROUP BY benchmarks.id",
        )
        .fetch_all(self.db.pool())
        .await
        .context(READING)?;
        let mut listed = rows
            .into_iter()
            .map(|(id, name, stage, tasks)| {
                Ok(BenchmarkListed {
                    benchmark: benchmark_of(id, &name, stage.as_deref())?,
                    tasks: usize::try_from(tasks).context(READING)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        name::collated(&mut listed, |listed| &listed.benchmark.name);
        Ok(listed)
    }

    /// The benchmark `id`, if there is one.
    pub async fn find(&self, id: BenchmarkId) -> Result<Option<Benchmark>> {
        let mut conn = self.db.pool().acquire().await.context(READING)?;
        find_benchmark(&mut conn, id).await
    }

    /// The benchmark named `name`, if there is one.
    pub async fn named(&self, name: &Name) -> Result<Option<Benchmark>> {
        let row: Option<(i64, Option<String>)> =
            sqlx::query_as("SELECT id, stage FROM benchmarks WHERE name = ?")
                .bind(name.as_str())
                .fetch_optional(self.db.pool())
                .await
                .context(READING)?;
        row.map(|(id, stage)| benchmark_of(id, name.as_str(), stage.as_deref()))
            .transpose()
    }

    /// The benchmark `id` with its tasks, in its order, each with its
    /// criteria as its directory holds them now, and its benchmark runs, latest
    /// first; `None` when there is no such benchmark.
    pub async fn show_with(
        &self,
        id: BenchmarkId,
        read_criteria: impl Fn(&Path) -> Result<Criteria, TaskRefusal>,
    ) -> Result<Option<BenchmarkShown>> {
        let Some(benchmark) = self.find(id).await? else {
            return Ok(None);
        };
        let rows: Vec<(i64, String, i64)> =
            sqlx::query_as("SELECT id, name, run FROM tasks WHERE benchmark = ? ORDER BY seq")
                .bind(id.row())
                .fetch_all(self.db.pool())
                .await
                .context(READING)?;
        let tasks = rows
            .into_iter()
            .map(|(task, name, run)| {
                let task = TaskId::from_row(task)?;
                Ok(TaskEntry {
                    id: task,
                    name: Name::parse(&name)?,
                    run: RunId::of_row(run)?,
                    criteria: read_criteria(&self.task_dir(task)),
                })
            })
            .collect::<Result<_>>()
            .context(READING)?;
        let benchmark_runs = BenchmarkRuns::new(self.db.clone()).of_benchmark(id).await?;
        Ok(Some(BenchmarkShown {
            benchmark,
            tasks,
            benchmark_runs,
        }))
    }

    /// The task `id` with its benchmark, and what its directory gives of it
    /// now; `None` when there is no such task, such as once it is removed.
    pub async fn task_with(
        &self,
        id: TaskId,
        read_facts: impl Fn(&Path) -> Result<TaskFacts, TaskRefusal>,
        read_criteria: impl Fn(&Path) -> Result<Criteria, TaskRefusal>,
    ) -> Result<Option<TaskShown>> {
        let row: Option<(String, i64, i64, String, Option<String>)> = sqlx::query_as(
            "SELECT tasks.name, tasks.run, benchmarks.id, benchmarks.name, benchmarks.stage
             FROM tasks JOIN benchmarks ON benchmarks.id = tasks.benchmark
             WHERE tasks.id = ?",
        )
        .bind(id.row())
        .fetch_optional(self.db.pool())
        .await
        .context(READING)?;
        let Some((name, run, benchmark, benchmark_name, stage)) = row else {
            return Ok(None);
        };
        let dir = self.task_dir(id);
        Ok(Some(TaskShown {
            id,
            name: Name::parse(&name).context(READING)?,
            benchmark: benchmark_of(benchmark, &benchmark_name, stage.as_deref())?,
            run: RunId::of_row(run).context(READING)?,
            facts: read_facts(&dir),
            criteria: read_criteria(&dir),
        }))
    }

    /// The task `id` as it was when it was removed; `None` when no task with
    /// that ID was removed.
    pub async fn removed_task(&self, id: TaskId) -> Result<Option<RemovedTask>> {
        let row: Option<(i64, String)> =
            sqlx::query_as("SELECT benchmark, name FROM removed_tasks WHERE id = ?")
                .bind(id.row())
                .fetch_optional(self.db.pool())
                .await
                .context(READING)?;
        row.map(|(benchmark, name)| -> Result<RemovedTask> {
            Ok(RemovedTask {
                benchmark: BenchmarkId::from_row(benchmark)?,
                name: Name::parse(&name)?,
            })
        })
        .transpose()
        .context(READING)
    }

    /// Removes the task `task` from the benchmark `benchmark`, and with it the
    /// task, and gives its name: its row goes to the removed tasks, with its
    /// name, as its directory goes, or neither does.
    pub async fn remove_task(
        &self,
        benchmark: BenchmarkId,
        task: TaskId,
    ) -> Result<Name, RemoveError> {
        let removing = format!("removing the task {task} from the benchmark {benchmark}");
        let mut tx = self
            .db
            .pool()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .context(removing.clone())?;
        if find_benchmark(&mut tx, benchmark)
            .await
            .context(removing.clone())?
            .is_none()
        {
            return Err(RemoveError::NoSuchBenchmark(benchmark));
        }
        let name: Option<String> =
            sqlx::query_scalar("DELETE FROM tasks WHERE id = ? AND benchmark = ? RETURNING name")
                .bind(task.row())
                .bind(benchmark.row())
                .fetch_optional(&mut *tx)
                .await
                .context(removing.clone())?;
        let Some(name) = name else {
            return Err(RemoveError::NoSuchTask { benchmark, task });
        };
        sqlx::query("INSERT INTO removed_tasks (id, benchmark, name) VALUES (?, ?, ?)")
            .bind(task.row())
            .bind(benchmark.row())
            .bind(&name)
            .execute(&mut *tx)
            .await
            .context(removing.clone())?;
        let name = Name::parse(&name).context(removing.clone())?;
        let tasks_dir = self.tasks_dir();
        let place = self.task_dir(task);
        std::fs::create_dir_all(&tasks_dir)
            .context("creating the tasks' directory")
            .context(removing.clone())?;
        let bin = tempfile::Builder::new()
            .prefix(".removing-")
            .tempdir_in(&tasks_dir)
            .context(removing.clone())?;
        let binned = bin.path().join(task.to_string());
        match std::fs::rename(&place, &binned) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => {
                return Err(anyhow::Error::from(e)
                    .context(format!("moving {} out of the tasks", place.display()))
                    .context(removing)
                    .into());
            }
        }
        if let Err(e) = tx.commit().await {
            if binned.exists()
                && let Err(back) = std::fs::rename(&binned, &place)
            {
                tracing::warn!(task = %task, error = %back, "putting back a task whose removal failed failed");
                let _kept = bin.keep();
            }
            return Err(anyhow::Error::from(e).context(removing).into());
        }
        Ok(name)
    }

    /// Changes the name of the benchmark `id` to `name`, refused when
    /// another benchmark has it. Of two changes at once, the last is kept.
    pub async fn rename(&self, id: BenchmarkId, name: &Name) -> Result<(), RenameError> {
        let renaming = || format!("renaming the benchmark {id} to {name}");
        let updated = sqlx::query("UPDATE benchmarks SET name = ? WHERE id = ?")
            .bind(name.as_str())
            .bind(id.row())
            .execute(self.db.pool())
            .await;
        match updated {
            Ok(done) if done.rows_affected() == 0 => Err(RenameError::NoSuchBenchmark(id)),
            Ok(_) => Ok(()),
            Err(e) if unique_violation(&e) => Err(RenameError::Taken(BenchmarkTaken(name.clone()))),
            Err(e) => Err(anyhow::Error::from(e).context(renaming()).into()),
        }
    }

    /// Changes the task `task` of the benchmark `benchmark` as `change` says:
    /// in one transaction, its name changes and its criteria file is replaced
    /// by a rename, so that both are kept or neither is. Refused as
    /// [`EditTaskError::Taken`] when another task of the benchmark has the
    /// name. Of two changes at once, the last is kept.
    pub async fn edit_task_with<R>(
        &self,
        benchmark: BenchmarkId,
        task: TaskId,
        change: &TaskChange,
        replace_criteria: impl FnOnce(&Path, &Criteria) -> Result<R>,
        put_back: impl FnOnce(R) -> Result<()>,
    ) -> Result<(), EditTaskError> {
        let editing = format!("changing the task {task} of the benchmark {benchmark}");
        let mut tx = self
            .db
            .pool()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .context(editing.clone())?;
        let Some(found) = find_benchmark(&mut tx, benchmark)
            .await
            .context(editing.clone())?
        else {
            return Err(EditTaskError::NoSuchBenchmark(benchmark));
        };
        let held: Option<i64> =
            sqlx::query_scalar("SELECT id FROM tasks WHERE id = ? AND benchmark = ?")
                .bind(task.row())
                .bind(benchmark.row())
                .fetch_optional(&mut *tx)
                .await
                .context(editing.clone())?;
        if held.is_none() {
            return Err(EditTaskError::NoSuchTask { benchmark, task });
        }
        if let Some(name) = change.name() {
            let updated = sqlx::query("UPDATE tasks SET name = ? WHERE id = ?")
                .bind(name.as_str())
                .bind(task.row())
                .execute(&mut *tx)
                .await;
            match updated {
                Ok(_) => {}
                Err(e) if unique_violation(&e) => {
                    return Err(EditTaskError::Taken {
                        task: name.clone(),
                        benchmark: found.name,
                    });
                }
                Err(e) => return Err(anyhow::Error::from(e).context(editing).into()),
            }
        }
        let replaced = change
            .criteria()
            .map(|criteria| replace_criteria(&self.task_dir(task), criteria))
            .transpose()
            .context(editing.clone())?;
        if let Err(e) = tx.commit().await {
            if let Some(replaced) = replaced
                && let Err(back) = put_back(replaced)
            {
                tracing::warn!(task = %task, error = %back, "the criteria of a task whose change failed were not put back");
            }
            return Err(anyhow::Error::from(e).context(editing).into());
        }
        Ok(())
    }

    /// Keeps the task `name`, captured from `run` and built in the
    /// directory `built`, in `chosen`, made first when it is new, with the
    /// next task's ID: in one transaction, the rows are inserted and `built`
    /// is renamed into its place in the tasks, so that all are written or
    /// none is. Refused as [`CaptureError::Taken`] when another task of the
    /// benchmark has the name.
    pub async fn keep_task(
        &self,
        chosen: &ChosenBenchmark,
        name: &Name,
        run: &RunId,
        built: &Path,
    ) -> Result<KeptTask, CaptureError> {
        let keeping = format!("keeping the task {name} in the benchmark {}", chosen.name());
        let mut tx = self
            .db
            .pool()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .context(keeping.clone())?;
        let benchmark = match chosen {
            ChosenBenchmark::Existing(benchmark) => benchmark.clone(),
            ChosenBenchmark::New { name: new, target } => {
                match insert_benchmark(&mut tx, new, target).await {
                    Ok(benchmark) => benchmark,
                    Err(MakeError::Taken(taken)) => {
                        return Err(CaptureError::BenchmarkTaken(taken));
                    }
                    Err(MakeError::Failed(e)) => return Err(e.context(keeping).into()),
                }
            }
        };
        let tasks_dir = self.tasks_dir();
        let id = next_task_id(&mut tx, &tasks_dir)
            .await
            .context(keeping.clone())?;
        let inserted = sqlx::query(
            "INSERT INTO tasks (id, name, benchmark, run, seq) VALUES (?1, ?2, ?3, ?4,
                 (SELECT COALESCE(MAX(seq), 0) + 1 FROM tasks WHERE benchmark = ?3))",
        )
        .bind(id.row())
        .bind(name.as_str())
        .bind(benchmark.id.row())
        .bind(run.row()?)
        .execute(&mut *tx)
        .await;
        match inserted {
            Ok(_) => {}
            Err(e) if unique_violation(&e) => {
                let benchmark = find_benchmark(&mut tx, benchmark.id)
                    .await
                    .context(keeping)?
                    .map_or(benchmark.name, |now| now.name);
                return Err(CaptureError::Taken {
                    task: name.clone(),
                    benchmark,
                });
            }
            Err(e) if foreign_key_violation(&e) => {
                return Err(CaptureError::NoSuchBenchmark(benchmark.id));
            }
            Err(e) => return Err(anyhow::Error::from(e).context(keeping).into()),
        }
        let place = self.task_dir(id);
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            built,
            rustix::fs::CWD,
            &place,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(std::io::Error::from)
        .with_context(|| format!("moving the task into {}", place.display()))?;
        if let Err(e) = tx.commit().await {
            if let Err(back) = std::fs::rename(&place, built) {
                tracing::warn!(task = %name, error = %back, "taking back a task whose row was not kept failed");
            }
            return Err(anyhow::Error::from(e).context(keeping).into());
        }
        Ok(KeptTask {
            id,
            benchmark,
            dir: place,
        })
    }
}

/// The next task's ID, past the counter's last and past every directory in
/// `tasks_dir` named as one, such as of a task captured into no benchmark,
/// with the counter advanced to it.
async fn next_task_id(conn: &mut SqliteConnection, tasks_dir: &Path) -> Result<TaskId> {
    let mut next: i64 = sqlx::query_scalar("SELECT last FROM ids WHERE of = 'tasks'")
        .fetch_one(&mut *conn)
        .await?;
    loop {
        next = next
            .checked_add(1)
            .context("there is no ID left for a task")?;
        if tasks_dir.join(next.to_string()).symlink_metadata().is_err() {
            break;
        }
    }
    sqlx::query("UPDATE ids SET last = ? WHERE of = 'tasks'")
        .bind(next)
        .execute(&mut *conn)
        .await?;
    TaskId::from_row(next)
}

/// Inserts the row of the benchmark `name` of `target` with `conn`, with the
/// next benchmark's ID, refused when a benchmark has its name.
async fn insert_benchmark(
    conn: &mut SqliteConnection,
    name: &Name,
    target: &Target,
) -> Result<Benchmark, MakeError> {
    let making = || format!("making the benchmark {name}");
    let id: i64 =
        sqlx::query_scalar("UPDATE ids SET last = last + 1 WHERE of = 'benchmarks' RETURNING last")
            .fetch_one(&mut *conn)
            .await
            .with_context(making)?;
    let inserted = sqlx::query("INSERT INTO benchmarks (id, name, stage) VALUES (?, ?, ?)")
        .bind(id)
        .bind(name.as_str())
        .bind(target.stage().map(StageName::as_str))
        .execute(&mut *conn)
        .await;
    match inserted {
        Ok(_) => Ok(Benchmark {
            id: BenchmarkId::from_row(id)?,
            name: name.clone(),
            target: target.clone(),
        }),
        Err(e) if unique_violation(&e) => Err(MakeError::Taken(BenchmarkTaken(name.clone()))),
        Err(e) => Err(anyhow::Error::from(e).context(making()).into()),
    }
}

/// The benchmark `id`, if there is one.
async fn find_benchmark(conn: &mut SqliteConnection, id: BenchmarkId) -> Result<Option<Benchmark>> {
    let row: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT name, stage FROM benchmarks WHERE id = ?")
            .bind(id.row())
            .fetch_optional(&mut *conn)
            .await
            .context(READING)?;
    row.map(|(name, stage)| benchmark_of(id.row(), &name, stage.as_deref()))
        .transpose()
}

const READING: &str = "reading the benchmarks";

/// The benchmark a row holds: of its stage, or of the whole pipeline
/// without one.
fn benchmark_of(id: i64, name: &str, stage: Option<&str>) -> Result<Benchmark> {
    Ok(Benchmark {
        id: BenchmarkId::from_row(id).context(READING)?,
        name: Name::parse(name).context(READING)?,
        target: match stage {
            None => Target::Pipeline,
            Some(stage) => Target::Stage(
                StageName::parse(stage)
                    .map_err(anyhow::Error::msg)
                    .context(READING)?,
            ),
        },
    })
}

fn unique_violation(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(e) if e.is_unique_violation())
}

fn foreign_key_violation(e: &sqlx::Error) -> bool {
    matches!(e, sqlx::Error::Database(e) if e.is_foreign_key_violation())
}
