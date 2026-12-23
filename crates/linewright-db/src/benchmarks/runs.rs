//! Benchmark runs, kept in the database.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context as _, Result};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row as _, SqliteConnection};

use crate::database::{self, Database};
pub use linewright_core::benchmarks::{
    BENCHMARK_RUNS, Benchmark, BenchmarkId, BenchmarkRunId, BenchmarkRunRecord, BenchmarkRunState,
    CancelRefusal, Cancelled, ConfigurationId, LaunchRefusal, Launched, NoScore,
    RenameConfigurationError, Repetitions, RunTask, ScoreFigures, TaskId, TrialChange, TrialEnd,
    TrialFigures, TrialKey, TrialName, TrialOf, TrialRef, TrialState, as_is_name,
};

pub const KEPT: &str = ".kept";
pub const CONFIGURATIONS: &str = "configurations";
pub const PIPELINE: &str = "pipeline";
use linewright_core::cost::Usd;
use linewright_core::domain::Timestamp;
use linewright_core::name::Name;
use linewright_core::results::Verdict;
use linewright_core::runs::OutcomeName;
use linewright_core::task;
use linewright_core::trial::{self, SessionSpent};

#[derive(Clone, Debug)]
pub struct BenchmarkRuns {
    db: Database,
}

const READING: &str = "reading the benchmark runs";

impl BenchmarkRuns {
    pub fn new(db: Database) -> BenchmarkRuns {
        BenchmarkRuns { db }
    }

    fn benchmark_runs_dir(&self) -> PathBuf {
        self.db.work_dir().join(BENCHMARK_RUNS)
    }

    /// The directory of the benchmark run `id`.
    pub fn dir(&self, id: BenchmarkRunId) -> PathBuf {
        self.benchmark_runs_dir().join(id.to_string())
    }

    /// The benchmark run `id`'s copy of the task `task`, as it was at the
    /// launch.
    pub fn task_dir(&self, id: BenchmarkRunId, task: TaskId) -> PathBuf {
        kept_task(&self.dir(id), task)
    }

    /// The benchmark run `id`'s copy of the configuration `configuration`,
    /// laid out as a repository's `.linewright/`.
    pub fn configuration_dir(&self, id: BenchmarkRunId, configuration: ConfigurationId) -> PathBuf {
        kept_configuration(&self.dir(id), configuration)
    }

    /// The database handle.
    pub fn database(&self) -> &Database {
        &self.db
    }

    /// The output of the trial of `task` under `configuration` in the
    /// repetition `repetition` of the benchmark run `id`.
    pub fn output_dir(
        &self,
        id: BenchmarkRunId,
        configuration: ConfigurationId,
        task: TaskId,
        repetition: NonZeroU32,
    ) -> PathBuf {
        self.dir(id)
            .join(configuration.to_string())
            .join(task.to_string())
            .join(repetition.to_string())
    }

    /// The output of the trial `key` of `record`; `None` when `record` lacks
    /// the trial's configuration or task.
    pub fn trial_output(&self, record: &BenchmarkRunRecord, key: &TrialKey) -> Option<PathBuf> {
        let of = record.trial_of(key)?;
        Some(self.output_dir(record.id, of.configuration, of.task.id, key.repetition))
    }

    /// Checks that `benchmark` exists, has tasks, and `configuration_names`
    /// holds no duplicate names (including `as-is`), returning the benchmark
    /// and its task IDs.
    pub async fn check_launch(
        &self,
        benchmark: BenchmarkId,
        configuration_names: &[Name],
    ) -> Result<(linewright_core::benchmarks::Benchmark, Vec<TaskId>), LaunchRefusal> {
        let mut names = BTreeSet::from([as_is_name()]);
        for name in configuration_names {
            if !names.insert(name.clone()) {
                return Err(LaunchRefusal::DuplicateConfiguration(name.clone()));
            }
        }
        let launching = format!("launching a benchmark run on the benchmark {benchmark}");
        let mut conn = self.db.pool().acquire().await.context(launching.clone())?;
        let tasks = benchmark_tasks(&mut conn, benchmark)
            .await
            .context(launching)?;
        let Some((found, tasks)) = tasks else {
            return Err(LaunchRefusal::NoSuchBenchmark(benchmark));
        };
        if tasks.is_empty() {
            return Err(LaunchRefusal::NoTasks(found.name));
        }
        Ok((found, tasks))
    }

    /// Keeps a benchmark run whose staged directory is at `staged_dir` in one
    /// transaction, checking that the benchmark's tasks still match `tasks`
    /// and `still_valid()` holds before moving `staged_dir` into place.
    #[expect(
        clippy::too_many_arguments,
        reason = "the staged launch's metadata, tasks, directory, and check are passed through together"
    )]
    pub async fn keep_launched(
        &self,
        benchmark: BenchmarkId,
        tasks: &[TaskId],
        configurations: &[Name],
        repetitions: Repetitions,
        at: Timestamp,
        staged_dir: &Path,
        still_valid: impl FnOnce() -> bool,
    ) -> Result<Launched> {
        let mut tx = self.db.pool().begin_with("BEGIN IMMEDIATE").await?;
        let now = benchmark_tasks(&mut tx, benchmark).await?;
        let unchanged = now.as_ref().map(|(_, now)| now.as_slice()) == Some(tasks) && still_valid();
        if !unchanged {
            anyhow::bail!("the benchmark's tasks changed as they were copied: launch again");
        }
        let id = BenchmarkRunId::from_row(next_id(&mut tx, &self.benchmark_runs_dir()).await?)?;
        let trials = insert_benchmark_run(
            &mut tx,
            id,
            benchmark,
            tasks,
            configurations,
            repetitions,
            at,
        )
        .await?;
        let place = self.dir(id);
        rustix::fs::renameat_with(
            rustix::fs::CWD,
            staged_dir,
            rustix::fs::CWD,
            &place,
            rustix::fs::RenameFlags::NOREPLACE,
        )
        .map_err(std::io::Error::from)
        .with_context(|| format!("moving the benchmark run into {}", place.display()))?;
        if let Err(e) = tx.commit().await {
            if let Err(back) = std::fs::rename(&place, staged_dir) {
                tracing::warn!(benchmark_run = %id, error = %back, "taking back a benchmark run whose rows were not kept failed");
            }
            return Err(e.into());
        }
        Ok(Launched { id, trials })
    }

    /// The benchmark run `id`, if there is one.
    pub async fn show(&self, id: BenchmarkRunId) -> Result<Option<BenchmarkRunRecord>> {
        let mut conn = self.db.pool().acquire().await.context(READING)?;
        read_record(&mut conn, id).await
    }

    /// The benchmark `benchmark`'s benchmark runs, latest first.
    pub async fn of_benchmark(&self, benchmark: BenchmarkId) -> Result<Vec<BenchmarkRunRecord>> {
        self.records_of(
            "SELECT id FROM benchmark_runs WHERE benchmark = ? ORDER BY id DESC",
            Some(benchmark.row()),
        )
        .await
    }

    /// Each benchmark's latest benchmark run, with when it was launched, by the
    /// benchmark's ID: none for a benchmark with no benchmark run.
    pub async fn latest(&self) -> Result<BTreeMap<BenchmarkId, (BenchmarkRunId, Timestamp)>> {
        let rows: Vec<(i64, i64, String)> = sqlx::query_as(
            "SELECT benchmark, id, launched_at FROM benchmark_runs
             WHERE id IN (SELECT MAX(id) FROM benchmark_runs GROUP BY benchmark)",
        )
        .fetch_all(self.db.pool())
        .await
        .context(READING)?;
        rows.into_iter()
            .map(|(benchmark, id, launched_at)| {
                Ok((
                    BenchmarkId::from_row(benchmark)?,
                    (
                        BenchmarkRunId::from_row(id)?,
                        database::parse_time(&launched_at)?,
                    ),
                ))
            })
            .collect::<Result<_>>()
            .context(READING)
    }

    /// The benchmark runs that are open, oldest first, each with its trials in
    /// start order.
    pub async fn open(&self) -> Result<Vec<BenchmarkRunRecord>> {
        self.records_of(
            "SELECT id FROM benchmark_runs WHERE state = 'open' ORDER BY id",
            None,
        )
        .await
    }

    /// The records of the benchmark runs whose IDs `selecting` selects, with
    /// `bound` for its one parameter if it has one, read together.
    async fn records_of(
        &self,
        selecting: &'static str,
        bound: Option<i64>,
    ) -> Result<Vec<BenchmarkRunRecord>> {
        let mut tx = self.db.pool().begin().await.context(READING)?;
        let mut query = sqlx::query_scalar(selecting);
        if let Some(bound) = bound {
            query = query.bind(bound);
        }
        let ids: Vec<i64> = query.fetch_all(&mut *tx).await.context(READING)?;
        let mut records = Vec::with_capacity(ids.len());
        for id in ids {
            let id = BenchmarkRunId::from_row(id).context(READING)?;
            if let Some(record) = read_record(&mut tx, id).await? {
                records.push(record);
            }
        }
        Ok(records)
    }

    /// Cancels the open benchmark run `id` at `at`. Its trials stand as they
    /// are.
    pub async fn cancel(&self, id: BenchmarkRunId, at: Timestamp) -> Result<(), CancelRefusal> {
        let cancelling = format!("cancelling benchmark run {id}");
        let mut tx = self
            .db
            .pool()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .context(cancelling.clone())?;
        match read_state(&mut tx, id).await.context(cancelling.clone())? {
            None => return Err(CancelRefusal::NoSuchBenchmarkRun(id)),
            Some(BenchmarkRunState::Open) => {}
            Some(state) => return Err(CancelRefusal::NotOpen { id, state }),
        }
        sqlx::query("UPDATE benchmark_runs SET state = 'cancelled', ended_at = ? WHERE id = ?")
            .bind(database::time_text(at))
            .bind(id.0)
            .execute(&mut *tx)
            .await
            .context(cancelling.clone())?;
        tx.commit().await.context(cancelling)?;
        Ok(())
    }

    /// Changes the name of the configuration `configuration` of the benchmark
    /// run `id` to `name`, also after its launch. Refuses `as-is` and a name
    /// another configuration of the benchmark run has. Of two changes at once,
    /// the last is kept.
    pub async fn rename_configuration(
        &self,
        id: BenchmarkRunId,
        configuration: ConfigurationId,
        name: &Name,
    ) -> Result<(), RenameConfigurationError> {
        let renaming =
            format!("renaming the configuration {configuration} of benchmark run {id} to {name}");
        let mut tx = self
            .db
            .pool()
            .begin_with("BEGIN IMMEDIATE")
            .await
            .context(renaming.clone())?;
        if read_state(&mut tx, id)
            .await
            .context(renaming.clone())?
            .is_none()
        {
            return Err(RenameConfigurationError::NoSuchBenchmarkRun(id));
        }
        if configuration == ConfigurationId::AS_IS {
            return Err(RenameConfigurationError::AsIs);
        }
        let Ok(place) = i64::try_from(configuration.place()) else {
            return Err(RenameConfigurationError::NoSuchConfiguration { id, configuration });
        };
        let held: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM benchmark_run_configurations WHERE benchmark_run = ? AND seq = ?",
        )
        .bind(id.0)
        .bind(place)
        .fetch_optional(&mut *tx)
        .await
        .context(renaming.clone())?;
        if held.is_none() {
            return Err(RenameConfigurationError::NoSuchConfiguration { id, configuration });
        }
        let other: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM benchmark_run_configurations
             WHERE benchmark_run = ? AND name = ? AND seq <> ?",
        )
        .bind(id.0)
        .bind(name.as_str())
        .bind(place)
        .fetch_optional(&mut *tx)
        .await
        .context(renaming.clone())?;
        if other.is_some() {
            return Err(RenameConfigurationError::Taken(name.clone()));
        }
        sqlx::query(
            "UPDATE benchmark_run_configurations SET name = ? WHERE benchmark_run = ? AND seq = ?",
        )
        .bind(name.as_str())
        .bind(id.0)
        .bind(place)
        .execute(&mut *tx)
        .await
        .context(renaming.clone())?;
        tx.commit().await.context(renaming)?;
        Ok(())
    }

    /// The state the benchmark run `id` is kept in, if there is one.
    pub async fn state(&self, id: BenchmarkRunId) -> Result<Option<BenchmarkRunState>> {
        let mut conn = self.db.pool().acquire().await.context(READING)?;
        read_state(&mut conn, id).await.context(READING)
    }

    /// Turns each trial a stop left running back into pending, and each
    /// left scoring back into ran, so that they start again. Of a
    /// benchmark run no longer open, such as one cancelled as it stopped, they
    /// end as cancelled instead, a running one with what its output kept of
    /// its cost.
    pub async fn interrupted_with(
        &self,
        kept_spent: impl Fn(&Path) -> Option<trial::Spent>,
    ) -> Result<()> {
        let interrupting = async {
            let mut tx = self.db.pool().begin_with("BEGIN IMMEDIATE").await?;
            sqlx::query(
                "UPDATE trials SET state = CASE state
                     WHEN 'running' THEN 'pending'
                     WHEN 'scoring' THEN 'ran'
                 END
                 WHERE state IN ('running', 'scoring')
                     AND benchmark_run IN (SELECT id FROM benchmark_runs WHERE state = 'open')",
            )
            .execute(&mut *tx)
            .await?;
            let left = sqlx::query(
                "SELECT trials.*, benchmark_run_tasks.task AS task_id
                 FROM trials
                 JOIN benchmark_runs ON benchmark_runs.id = trials.benchmark_run
                 JOIN benchmark_run_tasks
                     ON benchmark_run_tasks.benchmark_run = trials.benchmark_run
                     AND benchmark_run_tasks.seq = trials.task_seq
                 WHERE trials.state IN ('running', 'scoring') AND benchmark_runs.state != 'open'",
            )
            .fetch_all(&mut *tx)
            .await?;
            for row in &left {
                let benchmark_run = BenchmarkRunId::from_row(row.try_get("benchmark_run")?)?;
                let mut sessions = sessions_of(&mut tx, benchmark_run, Some(&key_of(row)?)).await?;
                let (key, state) = decode(row, &mut sessions)?;
                let stopped = if state == TrialState::Running {
                    let output = self.output_dir(
                        benchmark_run,
                        ConfigurationId::of_place(key.configuration),
                        TaskId::from_row(row.try_get("task_id")?)?,
                        key.repetition,
                    );
                    Some(linewright_core::benchmarks::runs::interrupted_run(
                        kept_spent(&output),
                    ))
                } else {
                    None
                };
                write_trial(
                    &mut tx,
                    benchmark_run,
                    &key,
                    &state.changed(TrialChange::Cancelled { stopped })?,
                )
                .await?;
            }
            tx.commit().await?;
            anyhow::Ok(())
        };
        interrupting
            .await
            .context("starting again the trials a stop interrupted")
    }

    /// Records that the benchmark run `id` ended at `at`, if it is open and
    /// none of its trials is left to end.
    pub async fn end(&self, id: BenchmarkRunId, at: Timestamp) -> Result<()> {
        let mut tx = self.db.pool().begin_with("BEGIN IMMEDIATE").await?;
        end_if_done(&mut tx, id, at).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Records `change` of the trial `trial` at `at`, and that its
    /// benchmark run ended then once it is open and none of its trials is left
    /// to end.
    ///
    /// # Errors
    ///
    /// When there is no such trial, `change` is not one of its state, or the
    /// rows cannot be written.
    pub async fn step(&self, trial: &TrialRef, change: TrialChange, at: Timestamp) -> Result<()> {
        let TrialRef { benchmark_run, key } = trial;
        let stepping = format!(
            "recording a change of the trial {}/{}/{} of benchmark run {benchmark_run}",
            key.repetition, key.task, key.configuration
        );
        let stepped = async {
            let mut tx = self.db.pool().begin_with("BEGIN IMMEDIATE").await?;
            let row = sqlx::query(
                "SELECT * FROM trials
                 WHERE benchmark_run = ? AND repetition = ? AND task_seq = ? AND configuration_seq = ?",
            )
            .bind(benchmark_run.0)
            .bind(key.repetition.get())
            .bind(seq(key.task))
            .bind(seq(key.configuration))
            .fetch_optional(&mut *tx)
            .await?
            .context("there is no such trial")?;
            let mut sessions = sessions_of(&mut tx, *benchmark_run, Some(key)).await?;
            let (_, state) = decode(&row, &mut sessions)?;
            write_trial(&mut tx, *benchmark_run, key, &state.changed(change)?).await?;
            end_if_done(&mut tx, *benchmark_run, at).await?;
            tx.commit().await?;
            anyhow::Ok(())
        };
        stepped.await.context(stepping)
    }
}

/// Writes `state` as the state of the trial `key` of `benchmark_run`.
async fn write_trial(
    conn: &mut SqliteConnection,
    benchmark_run: BenchmarkRunId,
    key: &TrialKey,
    state: &TrialState,
) -> Result<()> {
    let columns = Columns::of(state);
    sqlx::query(
        "UPDATE trials SET state = ?, outcome = ?, money = ?, seconds = ?,
             correctness = ?, leak = ?, scorer_money = ?, unscored = ?, reason = ?, stages = ?
         WHERE benchmark_run = ? AND repetition = ? AND task_seq = ? AND configuration_seq = ?",
    )
    .bind(columns.state)
    .bind(columns.outcome)
    .bind(columns.money)
    .bind(columns.seconds)
    .bind(columns.correctness)
    .bind(columns.leak)
    .bind(columns.scorer_money)
    .bind(columns.unscored)
    .bind(columns.reason)
    .bind(columns.stages)
    .bind(benchmark_run.0)
    .bind(key.repetition.get())
    .bind(seq(key.task))
    .bind(seq(key.configuration))
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "DELETE FROM trial_sessions
         WHERE benchmark_run = ? AND repetition = ? AND task_seq = ? AND configuration_seq = ?",
    )
    .bind(benchmark_run.0)
    .bind(key.repetition.get())
    .bind(seq(key.task))
    .bind(seq(key.configuration))
    .execute(&mut *conn)
    .await?;
    for KeptSession { of, number, spent } in columns.sessions {
        sqlx::query(
            "INSERT INTO trial_sessions (benchmark_run, repetition, task_seq, configuration_seq,
                 of, seq, started_at, money)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(benchmark_run.0)
        .bind(key.repetition.get())
        .bind(seq(key.task))
        .bind(seq(key.configuration))
        .bind(of.name())
        .bind(seq(number))
        .bind(database::time_text(spent.started_at))
        .bind(spent.money.map(f64::from))
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Whose session a row of `trial_sessions` keeps: the trial's run's, or
/// its scorer's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SessionOf {
    Run,
    Scorer,
}

impl SessionOf {
    const ALL: [SessionOf; 2] = [SessionOf::Run, SessionOf::Scorer];

    fn name(self) -> &'static str {
        match self {
            SessionOf::Run => "run",
            SessionOf::Scorer => "scorer",
        }
    }

    /// The one whose [`SessionOf::name`] is `name`.
    fn parse(name: &str) -> Result<SessionOf> {
        SessionOf::ALL
            .into_iter()
            .find(|of| of.name() == name)
            .with_context(|| format!("{name:?} is not whose a trial's session is"))
    }
}

/// A session of a trial as a row of `trial_sessions` keeps it: whose it
/// is, its place among those, from 1, and what it spent.
#[derive(Clone, Copy, Debug)]
struct KeptSession {
    of: SessionOf,
    number: usize,
    spent: SessionSpent,
}

/// The sessions of a trial, as `trial_sessions` keeps them.
#[derive(Clone, Debug, Default)]
struct TrialSessions {
    /// In the order its run started them.
    run: Vec<SessionSpent>,
    scorer: Option<SessionSpent>,
}

/// The sessions of each trial of the benchmark run `id` that has any, or
/// only of the trial `only` where it is given.
async fn sessions_of(
    conn: &mut SqliteConnection,
    id: BenchmarkRunId,
    only: Option<&TrialKey>,
) -> Result<BTreeMap<TrialKey, TrialSessions>> {
    let rows = sqlx::query(
        "SELECT repetition, task_seq, configuration_seq, of, started_at, money
         FROM trial_sessions
         WHERE benchmark_run = ?1 AND (?2 IS NULL
             OR (repetition = ?2 AND task_seq = ?3 AND configuration_seq = ?4))
         ORDER BY seq",
    )
    .bind(id.0)
    .bind(only.map(|key| key.repetition.get()))
    .bind(only.map(|key| seq(key.task)))
    .bind(only.map(|key| seq(key.configuration)))
    .fetch_all(&mut *conn)
    .await?;
    let mut sessions: BTreeMap<TrialKey, TrialSessions> = BTreeMap::new();
    for row in &rows {
        let session = SessionSpent {
            started_at: database::parse_time(&row.try_get::<String, _>("started_at")?)?,
            money: money(row.try_get("money")?)?,
        };
        let of_trial = sessions.entry(key_of(row)?).or_default();
        match SessionOf::parse(&row.try_get::<String, _>("of")?)? {
            SessionOf::Run => of_trial.run.push(session),
            SessionOf::Scorer => of_trial.scorer = Some(session),
        }
    }
    Ok(sessions)
}

/// The state of the benchmark run `id`, if there is one.
async fn read_state(
    conn: &mut SqliteConnection,
    id: BenchmarkRunId,
) -> Result<Option<BenchmarkRunState>> {
    let row: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT state, ended_at FROM benchmark_runs WHERE id = ?")
            .bind(id.0)
            .fetch_optional(&mut *conn)
            .await?;
    row.map(|(state, ended_at)| BenchmarkRunState::parse(&state, ended_at.as_deref()))
        .transpose()
}

/// Records that the benchmark run `id` ended at `at`, if it is open and none of
/// its trials is left to end.
async fn end_if_done(conn: &mut SqliteConnection, id: BenchmarkRunId, at: Timestamp) -> Result<()> {
    sqlx::query(
        "UPDATE benchmark_runs SET state = 'ended', ended_at = ?
         WHERE id = ? AND state = 'open' AND NOT EXISTS (
             SELECT 1 FROM trials
             WHERE benchmark_run = ? AND state NOT IN ('scored', 'unscored'))",
    )
    .bind(database::time_text(at))
    .bind(id.0)
    .bind(id.0)
    .execute(&mut *conn)
    .await
    .with_context(|| format!("recording that benchmark run {id} ended"))?;
    Ok(())
}

/// The copy of the task `task` in the benchmark run's directory `dir`.
fn kept_task(dir: &Path, task: TaskId) -> PathBuf {
    dir.join(KEPT).join(task::TASKS).join(task.to_string())
}

/// The copy of the configuration `configuration` in the benchmark run's
/// directory `dir`.
fn kept_configuration(dir: &Path, configuration: ConfigurationId) -> PathBuf {
    dir.join(KEPT)
        .join(CONFIGURATIONS)
        .join(configuration.to_string())
}

/// The benchmark `benchmark` with its tasks, in its order, or `None` when
/// there is no such benchmark.
async fn benchmark_tasks(
    conn: &mut SqliteConnection,
    benchmark: BenchmarkId,
) -> Result<Option<(Benchmark, Vec<TaskId>)>> {
    let Some(found) = super::find_benchmark(&mut *conn, benchmark).await? else {
        return Ok(None);
    };
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM tasks WHERE benchmark = ? ORDER BY seq")
        .bind(benchmark.row())
        .fetch_all(&mut *conn)
        .await
        .context(READING)?;
    let ids = ids
        .into_iter()
        .map(TaskId::from_row)
        .collect::<Result<_>>()?;
    Ok(Some((found, ids)))
}

/// The ID of the next benchmark run: past every benchmark run's, and past every
/// directory in `benchmark_runs_dir` named as one, such as one a launch left
/// there as it stopped.
async fn next_id(conn: &mut SqliteConnection, benchmark_runs_dir: &Path) -> Result<i64> {
    let kept: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(id), 0) FROM benchmark_runs")
        .fetch_one(&mut *conn)
        .await?;
    let mut last = kept;
    for entry in std::fs::read_dir(benchmark_runs_dir)
        .with_context(|| format!("reading {}", benchmark_runs_dir.display()))?
    {
        let name = entry?.file_name();
        if let Some(id) = name
            .to_str()
            .and_then(|name| name.parse::<BenchmarkRunId>().ok())
        {
            last = last.max(id.0);
        }
    }
    last.checked_add(1)
        .context("there is no ID left for a benchmark run")
}

/// Inserts the rows of the benchmark run `id` on `tasks` of the benchmark
/// `benchmark` under `configurations`, launched at `at`, with every trial
/// pending, and gives how many trials it makes.
async fn insert_benchmark_run(
    conn: &mut SqliteConnection,
    id: BenchmarkRunId,
    benchmark: BenchmarkId,
    tasks: &[TaskId],
    configurations: &[Name],
    repetitions: Repetitions,
    at: Timestamp,
) -> Result<usize> {
    sqlx::query(
        "INSERT INTO benchmark_runs (id, benchmark, launched_at, repetitions, state)
         VALUES (?, ?, ?, ?, 'open')",
    )
    .bind(id.0)
    .bind(benchmark.row())
    .bind(database::time_text(at))
    .bind(repetitions.get())
    .execute(&mut *conn)
    .await?;
    for (i, task) in tasks.iter().enumerate() {
        sqlx::query("INSERT INTO benchmark_run_tasks (benchmark_run, seq, task) VALUES (?, ?, ?)")
            .bind(id.0)
            .bind(seq(i))
            .bind(task.row())
            .execute(&mut *conn)
            .await?;
    }
    for (i, configuration) in configurations.iter().enumerate() {
        sqlx::query(
            "INSERT INTO benchmark_run_configurations (benchmark_run, seq, name) VALUES (?, ?, ?)",
        )
        .bind(id.0)
        .bind(seq(i))
        .bind(configuration.as_str())
        .execute(&mut *conn)
        .await?;
    }
    let mut trials = 0;
    for repetition in 1..=repetitions.get() {
        for task in 0..tasks.len() {
            for configuration in 0..configurations.len() {
                sqlx::query(
                    "INSERT INTO trials (benchmark_run, repetition, task_seq, configuration_seq, state)
                     VALUES (?, ?, ?, ?, 'pending')",
                )
                .bind(id.0)
                .bind(repetition)
                .bind(seq(task))
                .bind(seq(configuration))
                .execute(&mut *conn)
                .await?;
                trials += 1;
            }
        }
    }
    Ok(trials)
}

/// A place in a list, as a row keeps it.
fn seq(place: usize) -> i64 {
    i64::try_from(place).expect("a place in a list fits a row")
}

/// A place in a list a row keeps.
fn place(seq: i64) -> Result<usize> {
    usize::try_from(seq).with_context(|| format!("{seq} is not a place in a list"))
}

/// A benchmark run's row with its benchmark's: the benchmark's ID, name and
/// stage, then the benchmark run's launch, repetitions, state and end.
type BenchmarkRunRow = (
    i64,
    String,
    Option<String>,
    String,
    i64,
    String,
    Option<String>,
);

/// The benchmark run `id` as its rows hold it, if there is one.
async fn read_record(
    conn: &mut SqliteConnection,
    id: BenchmarkRunId,
) -> Result<Option<BenchmarkRunRecord>> {
    let row: Option<BenchmarkRunRow> = sqlx::query_as(
        "SELECT benchmarks.id, benchmarks.name, benchmarks.stage, benchmark_runs.launched_at,
                benchmark_runs.repetitions, benchmark_runs.state, benchmark_runs.ended_at
         FROM benchmark_runs JOIN benchmarks ON benchmarks.id = benchmark_runs.benchmark
         WHERE benchmark_runs.id = ?",
    )
    .bind(id.0)
    .fetch_optional(&mut *conn)
    .await
    .context(READING)?;
    let Some((benchmark, benchmark_name, stage, launched_at, repetitions, state, ended_at)) = row
    else {
        return Ok(None);
    };
    let reading = || format!("reading benchmark run {id}");
    let tasks: Vec<(i64, Option<String>)> = sqlx::query_as(
        "SELECT benchmark_run_tasks.task, COALESCE(tasks.name, removed_tasks.name)
         FROM benchmark_run_tasks
         LEFT JOIN tasks ON tasks.id = benchmark_run_tasks.task
         LEFT JOIN removed_tasks ON removed_tasks.id = benchmark_run_tasks.task
         WHERE benchmark_run_tasks.benchmark_run = ? ORDER BY benchmark_run_tasks.seq",
    )
    .bind(id.0)
    .fetch_all(&mut *conn)
    .await
    .with_context(reading)?;
    let configurations: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM benchmark_run_configurations WHERE benchmark_run = ? ORDER BY seq",
    )
    .bind(id.0)
    .fetch_all(&mut *conn)
    .await
    .with_context(reading)?;
    let trials = sqlx::query("SELECT * FROM trials WHERE benchmark_run = ?")
        .bind(id.0)
        .fetch_all(&mut *conn)
        .await
        .with_context(reading)?;
    let mut sessions = sessions_of(&mut *conn, id, None)
        .await
        .with_context(reading)?;
    let record = (|| {
        let tasks: Vec<RunTask> = tasks
            .into_iter()
            .map(|(task, task_name)| {
                let task = TaskId::from_row(task)?;
                Ok(RunTask {
                    id: task,
                    name: Name::parse(
                        &task_name.with_context(|| format!("the task {task} has no name"))?,
                    )?,
                })
            })
            .collect::<Result<_>>()?;
        let configurations: Vec<Name> = configurations
            .iter()
            .map(|name| Ok(Name::parse(name)?))
            .collect::<Result<_>>()?;
        let trials: BTreeMap<TrialKey, TrialState> = trials
            .iter()
            .map(|trial| decode(trial, &mut sessions))
            .collect::<Result<_>>()?;
        if let Some(key) = trials
            .keys()
            .find(|key| key.task >= tasks.len() || key.configuration >= configurations.len())
        {
            anyhow::bail!("a trial is of a task or a configuration it lacks: {key:?}");
        }
        Ok::<_, anyhow::Error>(BenchmarkRunRecord {
            id,
            benchmark: super::benchmark_of(benchmark, &benchmark_name, stage.as_deref())?,
            launched_at: database::parse_time(&launched_at)?,
            repetitions: u32::try_from(repetitions)
                .ok()
                .and_then(Repetitions::new)
                .with_context(|| format!("{repetitions} is not a number of repetitions"))?,
            state: BenchmarkRunState::parse(&state, ended_at.as_deref())?,
            tasks,
            configurations,
            trials,
        })
    })()
    .with_context(reading)?;
    Ok(Some(record))
}

/// A trial's state as its row holds it.
struct Columns {
    state: &'static str,
    outcome: Option<String>,
    money: Option<f64>,
    seconds: Option<f64>,
    correctness: Option<&'static str>,
    leak: Option<bool>,
    scorer_money: Option<f64>,
    unscored: Option<&'static str>,
    reason: Option<String>,
    /// [`TrialFigures::stages`] as JSON, where it has a run.
    stages: Option<String>,
    /// Its sessions, each with whose it is and its place among those, from
    /// 1, as `trial_sessions` keeps them.
    sessions: Vec<KeptSession>,
}

/// The key of the trial a row names.
fn key_of(row: &SqliteRow) -> Result<TrialKey> {
    let repetition: i64 = row.try_get("repetition")?;
    Ok(TrialKey {
        repetition: u32::try_from(repetition)
            .ok()
            .and_then(NonZeroU32::new)
            .with_context(|| format!("{repetition} is not a repetition"))?,
        task: place(row.try_get("task_seq")?)?,
        configuration: place(row.try_get("configuration_seq")?)?,
    })
}

/// The trial a row of `trials` holds, with its sessions, which it takes
/// from `sessions`.
fn decode(
    row: &SqliteRow,
    sessions: &mut BTreeMap<TrialKey, TrialSessions>,
) -> Result<(TrialKey, TrialState)> {
    let key = key_of(row)?;
    let TrialSessions {
        run: run_sessions,
        scorer,
    } = sessions.remove(&key).unwrap_or_default();
    let state: String = row.try_get("state")?;
    let outcome: Option<String> = row.try_get("outcome")?;
    let seconds: Option<f64> = row.try_get("seconds")?;
    let trial = match (outcome, seconds) {
        (Some(outcome), Some(seconds)) => Some(TrialFigures {
            outcome: serde_json::from_value(serde_json::Value::String(outcome))?,
            money: money(row.try_get("money")?)?,
            time: Duration::try_from_secs_f64(seconds)?,
            stages: serde_json::from_str(
                &row.try_get::<Option<String>, _>("stages")?
                    .context("a trial with a run has no stages")?,
            )?,
            sessions: run_sessions,
        }),
        _ => None,
    };
    let with_trial = |figures: Option<TrialFigures>| {
        figures.with_context(|| format!("a trial {state} has no run"))
    };
    let unscored: Option<String> = row.try_get("unscored")?;
    let reason: Option<String> = row.try_get("reason")?;
    let trial = match state.as_str() {
        "pending" => TrialState::Pending,
        "running" => TrialState::Running,
        "ran" => TrialState::Ran {
            run: with_trial(trial)?,
        },
        "scoring" => TrialState::Scoring {
            run: with_trial(trial)?,
        },
        "scored" => {
            let correctness: Option<String> = row.try_get("correctness")?;
            TrialState::Ended(TrialEnd::Scored {
                run: with_trial(trial)?,
                score: ScoreFigures {
                    correctness: [Verdict::Pass, Verdict::Fail]
                        .into_iter()
                        .find(|verdict| Some(verdict.name()) == correctness.as_deref())
                        .with_context(|| format!("{correctness:?} is not a correctness"))?,
                    leak: row
                        .try_get::<Option<bool>, _>("leak")?
                        .context("a scored trial has no leak")?,
                    scorer: scorer.context("a scored trial has no scorer's session")?,
                },
            })
        }
        "unscored" => match (unscored.as_deref(), reason, trial) {
            (Some("cancelled"), None, run) => TrialState::Ended(TrialEnd::Cancelled(
                run.map_or(Cancelled::BeforeRun, Cancelled::of_run),
            )),
            (Some("refused"), Some(why), None) => {
                TrialState::Ended(TrialEnd::Unscored(NoScore::Refused {
                    why,
                    time: Duration::try_from_secs_f64(
                        seconds.context("a trial whose task was refused has no time")?,
                    )?,
                }))
            }
            (Some("build"), None, None) => {
                TrialState::Ended(TrialEnd::Unscored(NoScore::BuildFailed {
                    time: Duration::try_from_secs_f64(
                        seconds.context("a trial whose build failed has no time")?,
                    )?,
                }))
            }
            (Some(cause), reason, Some(run)) => {
                TrialState::Ended(TrialEnd::Unscored(match (cause, reason) {
                    ("outcome", None) => NoScore::Outcome(run),
                    ("scorer", Some(reason)) => NoScore::Scorer {
                        run,
                        why: reason,
                        scorer,
                    },
                    _ => anyhow::bail!("{cause:?} is not why a trial has no score"),
                }))
            }
            (why, ..) => anyhow::bail!("{why:?} is not why a trial has no score"),
        },
        other => anyhow::bail!("{other:?} is not a trial's state"),
    };
    Ok((key, trial))
}

fn money(dollars: Option<f64>) -> Result<Option<Usd>> {
    dollars
        .map(Usd::try_from)
        .transpose()
        .map_err(anyhow::Error::msg)
}

impl Columns {
    fn of(state: &TrialState) -> Columns {
        let mut columns = Columns {
            state: "",
            outcome: None,
            money: None,
            seconds: None,
            correctness: None,
            leak: None,
            scorer_money: None,
            unscored: None,
            reason: None,
            stages: None,
            sessions: vec![],
        };
        let mut scorer_session = None;
        let (name, run) = match state {
            TrialState::Pending => ("pending", None),
            TrialState::Running => ("running", None),
            TrialState::Ran { run } => ("ran", Some(run)),
            TrialState::Scoring { run } => ("scoring", Some(run)),
            TrialState::Ended(TrialEnd::Scored { run, score }) => {
                columns.correctness = Some(score.correctness.name());
                columns.leak = Some(score.leak);
                columns.scorer_money = score.scorer.money.map(f64::from);
                scorer_session = Some(score.scorer);
                ("scored", Some(run))
            }
            TrialState::Ended(TrialEnd::Unscored(no_score)) => {
                columns.unscored = Some(match no_score {
                    NoScore::BuildFailed { time } => {
                        columns.seconds = Some(time.as_secs_f64());
                        "build"
                    }
                    NoScore::Refused { why, time } => {
                        columns.seconds = Some(time.as_secs_f64());
                        columns.reason = Some(why.clone());
                        "refused"
                    }
                    NoScore::Outcome(_) => "outcome",
                    NoScore::Scorer { why, scorer, .. } => {
                        columns.reason = Some(why.clone());
                        columns.scorer_money =
                            scorer.and_then(|scorer| scorer.money).map(f64::from);
                        scorer_session = *scorer;
                        "scorer"
                    }
                });
                ("unscored", no_score.run())
            }
            TrialState::Ended(TrialEnd::Cancelled(cancelled)) => {
                columns.unscored = Some("cancelled");
                ("unscored", cancelled.run())
            }
        };
        columns.state = name;
        if let Some(run) = run {
            columns.outcome = Some(outcome_name(run.outcome));
            columns.money = run.money.map(f64::from);
            columns.seconds = Some(run.time.as_secs_f64());
            columns.stages =
                Some(serde_json::to_string(&run.stages).expect("the stages' costs serialize"));
            columns
                .sessions
                .extend((1..).zip(&run.sessions).map(|(number, spent)| KeptSession {
                    of: SessionOf::Run,
                    number,
                    spent: *spent,
                }));
        }
        columns
            .sessions
            .extend(scorer_session.map(|spent| KeptSession {
                of: SessionOf::Scorer,
                number: 1,
                spent,
            }));
        columns
    }
}

/// `outcome`'s name in JSON.
pub(super) fn outcome_name(outcome: OutcomeName) -> String {
    match serde_json::to_value(outcome) {
        Ok(serde_json::Value::String(name)) => name,
        _ => unreachable!("an outcome's name is a string"),
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use linewright_core::runs::{Ending, Unended};
    use linewright_core::trial::StageSpent;

    /// The benchmark runs of a database in `work_dir` with the design benchmark
    /// `board`, 1, of the tasks `columns`, 1, and `lanes`, 2, and a benchmark
    /// run launched on it with one repetition under `as-is` alone.
    async fn launched(work_dir: &Path) -> (BenchmarkRuns, BenchmarkRunId) {
        let db = Database::upgrade(work_dir, &crate::database::UpgradeSettings::for_tests())
            .await
            .unwrap_or_else(|e| panic!("opening the database: {e:#}"));
        sqlx::query("INSERT INTO benchmarks (id, name, stage) VALUES (1, 'board', 'design')")
            .execute(db.pool())
            .await
            .unwrap_or_else(|e| panic!("keeping the benchmark: {e}"));
        for (id, task, run) in [(1, "columns", "3"), (2, "lanes", "4")] {
            std::fs::create_dir_all(work_dir.join(task::TASKS).join(id.to_string()))
                .unwrap_or_else(|e| panic!("making the task: {e}"));
            sqlx::query(
                "INSERT INTO tasks (id, name, benchmark, run, seq) VALUES (?1, ?2, 1, ?3, ?1)",
            )
            .bind(id)
            .bind(task)
            .bind(run)
            .execute(db.pool())
            .await
            .unwrap_or_else(|e| panic!("keeping the task: {e}"));
        }
        let benchmark_runs = BenchmarkRuns::new(db);
        let launched = launch(&benchmark_runs)
            .await
            .unwrap_or_else(|e| panic!("launching: {e:#}"));
        (benchmark_runs, launched.id)
    }

    async fn launch(benchmark_runs: &BenchmarkRuns) -> Result<Launched> {
        let (benchmark, tasks) = benchmark_runs
            .check_launch("1".parse().expect("a benchmark's ID"), &[])
            .await?;
        let dir = benchmark_runs.database().work_dir().join(BENCHMARK_RUNS);
        std::fs::create_dir_all(&dir)?;
        let staged = tempfile::tempdir_in(&dir)?;
        let configurations = [as_is_name()];
        benchmark_runs
            .keep_launched(
                benchmark.id,
                &tasks,
                &configurations,
                Repetitions::MIN,
                "2026-11-17T12:00:00Z".parse().expect("a time"),
                staged.path(),
                || true,
            )
            .await
    }

    /// The time at which the tests record each change, end and cancel.
    fn later() -> Timestamp {
        "2026-11-17T13:00:00Z".parse().expect("a time")
    }

    fn trial(benchmark_run: BenchmarkRunId, task: usize) -> TrialRef {
        TrialRef {
            benchmark_run,
            key: TrialKey {
                repetition: NonZeroU32::MIN,
                task,
                configuration: 0,
            },
        }
    }

    fn figures(ending: Ending) -> TrialFigures {
        TrialFigures {
            outcome: OutcomeName::Ended(ending),
            money: Usd::new(0.25),
            time: Duration::from_millis(12_500),
            stages: vec![
                StageSpent {
                    stage: "design".into(),
                    money: Usd::new(0.25),
                },
                StageSpent {
                    stage: "implement".into(),
                    money: None,
                },
            ],
            sessions: vec![
                SessionSpent {
                    started_at: at("2026-11-17T12:00:05Z"),
                    money: Usd::new(0.25),
                },
                SessionSpent {
                    started_at: at("2026-11-17T12:00:30Z"),
                    money: None,
                },
            ],
        }
    }

    fn at(time: &str) -> Timestamp {
        time.parse().expect("a time")
    }

    /// A scorer's session that started at `time` and cost `money`.
    fn scorer(time: &str, money: Option<Usd>) -> SessionSpent {
        SessionSpent {
            started_at: at(time),
            money,
        }
    }

    /// The scorer's, once it has started.
    #[test_log::test]
    fn a_trials_scorer_has_begun_once_it_is_scoring_unless_a_cancel_stopped_it() {
        let states = [
            TrialState::Ran {
                run: figures(Ending::Done),
            },
            TrialState::Scoring {
                run: figures(Ending::Done),
            },
            TrialState::Ended(TrialEnd::Scored {
                run: figures(Ending::Done),
                score: ScoreFigures {
                    correctness: Verdict::Pass,
                    leak: false,
                    scorer: scorer("2026-11-17T12:01:00Z", None),
                },
            }),
            TrialState::Ended(TrialEnd::Unscored(NoScore::Scorer {
                run: figures(Ending::Done),
                why: "it gave up".into(),
                scorer: None,
            })),
            TrialState::Ended(TrialEnd::Unscored(NoScore::Outcome(figures(
                Ending::Failed,
            )))),
            TrialState::Ended(TrialEnd::Cancelled(Cancelled::AfterRun(figures(
                Ending::Done,
            )))),
        ];

        let began = states.map(|state| state.scorer_began());

        assert_eq!(began, [false, true, true, true, false, false]);
    }

    /// Records `changes` of `trial` in turn.
    async fn steps(benchmark_runs: &BenchmarkRuns, trial: TrialRef, changes: Vec<TrialChange>) {
        for change in changes {
            benchmark_runs
                .step(&trial, change, later())
                .await
                .unwrap_or_else(|e| panic!("stepping: {e:#}"));
        }
    }

    async fn state_of(
        benchmark_runs: &BenchmarkRuns,
        trial: TrialRef,
    ) -> (BenchmarkRunState, TrialState) {
        let record = benchmark_runs
            .show(trial.benchmark_run)
            .await
            .unwrap_or_else(|e| panic!("reading the benchmark run: {e:#}"))
            .unwrap_or_else(|| panic!("no benchmark run"));
        (record.state, record.trials[&trial.key].clone())
    }

    #[test_log::test(tokio::test)]
    async fn a_trial_steps_through_its_run_and_its_scorer_and_its_benchmark_run_ends_with_its_last()
    {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;
        let score = ScoreFigures {
            correctness: Verdict::Pass,
            leak: true,
            scorer: scorer("2026-11-17T12:01:00Z", None),
        };

        let mut seen = vec![];
        for change in [
            TrialChange::RunStarts,
            TrialChange::RunEnds(figures(Ending::Done)),
            TrialChange::ScorerStarts,
            TrialChange::Scored(score.clone()),
        ] {
            steps(&benchmark_runs, trial(id, 0), vec![change]).await;
            seen.push(state_of(&benchmark_runs, trial(id, 0)).await);
        }
        steps(
            &benchmark_runs,
            trial(id, 1),
            vec![
                TrialChange::RunStarts,
                TrialChange::RunEnds(figures(Ending::Done)),
                TrialChange::ScorerStarts,
                TrialChange::ScorerMakesNone {
                    why: "it gave up".into(),
                    scorer: Some(scorer("2026-11-17T12:02:00Z", Usd::new(0.5))),
                },
            ],
        )
        .await;

        let open = BenchmarkRunState::Open;
        let done = figures(Ending::Done);
        assert_eq!(
            seen,
            [
                (open, TrialState::Running),
                (open, TrialState::Ran { run: done.clone() }),
                (open, TrialState::Scoring { run: done.clone() }),
                (
                    open,
                    TrialState::Ended(TrialEnd::Scored { run: done, score })
                ),
            ]
        );
        assert_eq!(
            state_of(&benchmark_runs, trial(id, 1)).await,
            (
                BenchmarkRunState::Ended { at: later() },
                TrialState::Ended(TrialEnd::Unscored(NoScore::Scorer {
                    run: figures(Ending::Done),
                    why: "it gave up".into(),
                    scorer: Some(scorer("2026-11-17T12:02:00Z", Usd::new(0.5))),
                }))
            )
        );
    }

    /// Its build failed, kept with its time, read the same after a restart.
    #[test_log::test(tokio::test)]
    async fn a_trial_whose_build_fails_ends_without_a_score_kept_across_a_restart() {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;
        let time = Duration::from_millis(12_500);

        steps(
            &benchmark_runs,
            trial(id, 0),
            vec![TrialChange::RunStarts, TrialChange::BuildFails { time }],
        )
        .await;
        drop(benchmark_runs);
        let restarted = BenchmarkRuns::new(
            Database::upgrade(
                work_dir.path(),
                &crate::database::UpgradeSettings::for_tests(),
            )
            .await
            .unwrap(),
        );

        assert_eq!(
            state_of(&restarted, trial(id, 0)).await.1,
            TrialState::Ended(TrialEnd::Unscored(NoScore::BuildFailed { time }))
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_trial_whose_task_is_refused_ends_without_a_score_kept_across_a_restart() {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;
        let time = Duration::from_millis(40);
        let why = "it has no event".to_string();

        steps(
            &benchmark_runs,
            trial(id, 0),
            vec![
                TrialChange::RunStarts,
                TrialChange::TaskRefused {
                    why: why.clone(),
                    time,
                },
            ],
        )
        .await;
        drop(benchmark_runs);
        let restarted = BenchmarkRuns::new(
            Database::upgrade(
                work_dir.path(),
                &crate::database::UpgradeSettings::for_tests(),
            )
            .await
            .unwrap(),
        );

        let (_, state) = state_of(&restarted, trial(id, 0)).await;
        assert_eq!(
            state,
            TrialState::Ended(TrialEnd::Unscored(NoScore::Refused { why, time }))
        );
        let TrialState::Ended(TrialEnd::Unscored(no_score)) = state else {
            unreachable!()
        };
        assert_eq!(
            no_score.reason(),
            "No score. Linewright cannot run the task: it has no event"
        );
    }

    /// A trial whose run never started is kept cancelled.
    #[test_log::test(tokio::test)]
    async fn a_trial_cancelled_before_its_run_is_kept_cancelled() {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;

        steps(
            &benchmark_runs,
            trial(id, 0),
            vec![TrialChange::RunStarts, TrialChange::CancelledBeforeRun],
        )
        .await;

        assert_eq!(
            state_of(&benchmark_runs, trial(id, 0)).await.1,
            TrialState::Ended(TrialEnd::Cancelled(Cancelled::BeforeRun))
        );
    }

    /// A kept cancelled row is `unscored = 'cancelled'`, with its run's
    /// figures when it has them, whose outcome tells a run that ended from one
    /// the cancel stopped.
    #[test_log::test(tokio::test)]
    async fn kept_cancelled_trials_read_as_cancelled_before_their_run_after_it_or_stopping_it() {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;
        let without_stages = |ending| TrialFigures {
            stages: vec![],
            sessions: vec![],
            ..figures(ending)
        };
        let cases = [
            (
                Some(("done", 0.25, 12.5)),
                Cancelled::AfterRun(without_stages(Ending::Done)),
            ),
            (
                Some(("cancelled", 0.25, 12.5)),
                Cancelled::RunStopped(without_stages(Ending::Cancelled)),
            ),
            (None, Cancelled::BeforeRun),
        ];

        for (run, cancelled) in cases {
            sqlx::query(
                "UPDATE trials SET state = 'unscored', unscored = 'cancelled',
                     outcome = ?, money = ?, seconds = ?, stages = ?
                 WHERE benchmark_run = ? AND task_seq = 0",
            )
            .bind(run.map(|(outcome, ..)| outcome))
            .bind(run.map(|(_, money, _)| money))
            .bind(run.map(|(.., seconds)| seconds))
            .bind(run.map(|_| "[]"))
            .bind(id.0)
            .execute(benchmark_runs.db.pool())
            .await
            .unwrap();

            assert_eq!(
                state_of(&benchmark_runs, trial(id, 0)).await.1,
                TrialState::Ended(TrialEnd::Cancelled(cancelled)),
                "{run:?}"
            );
        }
    }

    #[test_log::test(tokio::test)]
    async fn a_change_that_is_not_of_a_trials_state_is_refused() {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;

        let scored = benchmark_runs
            .step(&trial(id, 0), TrialChange::ScorerStarts, later())
            .await;
        let missing = benchmark_runs
            .step(&trial(id, 2), TrialChange::RunStarts, later())
            .await;

        assert!(
            format!("{:#}", scored.unwrap_err()).contains("a trial pending cannot change"),
            "refused for another reason"
        );
        assert!(
            format!("{:#}", missing.unwrap_err()).contains("there is no such trial"),
            "refused for another reason"
        );
        assert_eq!(
            state_of(&benchmark_runs, trial(id, 0)).await,
            (BenchmarkRunState::Open, TrialState::Pending)
        );
    }

    #[test_log::test(tokio::test)]
    async fn the_trials_a_stop_interrupted_start_again() {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;
        steps(&benchmark_runs, trial(id, 0), vec![TrialChange::RunStarts]).await;
        steps(
            &benchmark_runs,
            trial(id, 1),
            vec![
                TrialChange::RunStarts,
                TrialChange::RunEnds(figures(Ending::Done)),
                TrialChange::ScorerStarts,
            ],
        )
        .await;

        benchmark_runs.interrupted_with(|_| None).await.unwrap();

        assert_eq!(
            state_of(&benchmark_runs, trial(id, 0)).await.1,
            TrialState::Pending
        );
        assert_eq!(
            state_of(&benchmark_runs, trial(id, 1)).await.1,
            TrialState::Ran {
                run: figures(Ending::Done)
            }
        );
    }

    /// A run that a stop left in flight, of a benchmark run cancelled while
    /// `serve` was down, stopped and keeps what its output says it cost.
    #[test_log::test(tokio::test)]
    async fn the_trials_a_stop_interrupted_of_a_cancelled_benchmark_run_end_cancelled() {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;
        steps(&benchmark_runs, trial(id, 0), vec![TrialChange::RunStarts]).await;
        steps(
            &benchmark_runs,
            trial(id, 1),
            vec![
                TrialChange::RunStarts,
                TrialChange::RunEnds(figures(Ending::Done)),
                TrialChange::ScorerStarts,
            ],
        )
        .await;
        let output = benchmark_runs.output_dir(
            id,
            ConfigurationId::AS_IS,
            "1".parse().unwrap(),
            NonZeroU32::MIN,
        );
        std::fs::create_dir_all(&output).unwrap();
        std::fs::write(
            output.join("cost.json"),
            r#"{"seconds": 12.5, "run": {"seconds": 10, "models": {}, "all": {"usd": 0.25}},
                "stages": [{"stage": "design", "all": {"usd": 0.25}}],
                "target_stages": ["design"]}"#,
        )
        .unwrap();
        std::fs::create_dir_all(output.join("runs")).unwrap();
        std::fs::write(
            output.join("runs/1.json"),
            serde_json::json!({
                "id": 1, "started_at": "2026-11-17T12:00:00Z",
                "started_by": {"event": {}, "entry": 1}, "item": null, "pull": null,
                "outcome": "cancelled", "discarded": false, "ended_at": "2026-11-17T12:00:40Z",
                "stages": [
                    {"stage": "design", "round": 1, "kind": "agent", "outputs": [],
                        "cost": null, "outcome": "done",
                        "started_at": "2026-11-17T12:00:05.500Z",
                        "ended_at": "2026-11-17T12:00:20Z"},
                    {"stage": "review", "round": 1, "kind": "agent", "outputs": [],
                        "cost": null, "outcome": null,
                        "started_at": "2026-11-17T12:00:30Z", "ended_at": null},
                ],
                "sessions": [
                    {"dir": "sessions/stage-design/20261117T120005Z-stage-design",
                        "worker": "designer", "model": "claude-opus-5-5", "effort": "medium",
                        "layers": {"settings": {}, "briefs": {}},
                        "cost": {"models": {"claude-opus-5-5": {"usd": 0.25}}}},
                    {"dir": "sessions/stage-review/20261117T120031Z-stage-review",
                        "worker": "reviewer", "model": "claude-opus-5-5", "effort": "medium",
                        "layers": {"settings": {}, "briefs": {}}, "cost": {}},
                ],
            })
            .to_string(),
        )
        .unwrap();
        benchmark_runs.cancel(id, later()).await.unwrap();

        benchmark_runs
            .interrupted_with(|dir| {
                dir.join("cost.json").exists().then(|| trial::Spent {
                    money: Usd::new(0.25),
                    time: Duration::from_millis(12_500),
                    stages: vec![StageSpent {
                        stage: "design".into(),
                        money: Usd::new(0.25),
                    }],
                    sessions: vec![
                        SessionSpent {
                            started_at: at("2026-11-17T12:00:05.500Z"),
                            money: Usd::new(0.25),
                        },
                        SessionSpent {
                            started_at: at("2026-11-17T12:00:30Z"),
                            money: None,
                        },
                    ],
                })
            })
            .await
            .unwrap();

        assert_eq!(
            state_of(&benchmark_runs, trial(id, 0)).await,
            (
                BenchmarkRunState::Cancelled { at: later() },
                TrialState::Ended(TrialEnd::Cancelled(Cancelled::RunStopped(TrialFigures {
                    outcome: OutcomeName::Unended(Unended::Interrupted),
                    money: Usd::new(0.25),
                    time: Duration::from_millis(12_500),
                    stages: vec![StageSpent {
                        stage: "design".into(),
                        money: Usd::new(0.25),
                    }],
                    sessions: vec![
                        SessionSpent {
                            started_at: at("2026-11-17T12:00:05.500Z"),
                            money: Usd::new(0.25),
                        },
                        SessionSpent {
                            started_at: at("2026-11-17T12:00:30Z"),
                            money: None,
                        },
                    ],
                })))
            )
        );
        assert_eq!(
            state_of(&benchmark_runs, trial(id, 1)).await.1,
            TrialState::Ended(TrialEnd::Cancelled(Cancelled::AfterRun(figures(
                Ending::Done
            ))))
        );
    }

    /// Without a cost its output kept, a stopped run has no money and no time.
    #[test_log::test(tokio::test)]
    async fn a_trial_a_stop_interrupted_of_a_cancelled_benchmark_run_with_no_kept_cost_has_none() {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;
        steps(&benchmark_runs, trial(id, 0), vec![TrialChange::RunStarts]).await;
        benchmark_runs.cancel(id, later()).await.unwrap();

        benchmark_runs.interrupted_with(|_| None).await.unwrap();

        assert_eq!(
            state_of(&benchmark_runs, trial(id, 0)).await.1,
            TrialState::Ended(TrialEnd::Cancelled(Cancelled::RunStopped(TrialFigures {
                outcome: OutcomeName::Unended(Unended::Interrupted),
                money: None,
                time: Duration::ZERO,
                stages: vec![],
                sessions: vec![],
            })))
        );
    }

    #[test_log::test(tokio::test)]
    async fn the_open_benchmark_runs_are_those_not_ended_or_cancelled_oldest_first() {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, first) = launched(work_dir.path()).await;
        let cancelled = launch(&benchmark_runs).await.unwrap().id;
        let last = launch(&benchmark_runs).await.unwrap().id;
        benchmark_runs.cancel(cancelled, later()).await.unwrap();

        let open: Vec<BenchmarkRunId> = benchmark_runs
            .open()
            .await
            .unwrap()
            .into_iter()
            .map(|record| record.id)
            .collect();

        assert_eq!(open, [first, last]);
    }

    #[test_log::test(tokio::test)]
    async fn an_open_benchmark_run_is_not_kept_with_an_end() {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;

        let ended = sqlx::query("UPDATE benchmark_runs SET ended_at = ? WHERE id = ?")
            .bind(database::time_text(later()))
            .bind(id.0)
            .execute(benchmark_runs.db.pool())
            .await;

        assert!(ended.is_err(), "an open benchmark run was kept with an end");
        assert_eq!(
            state_of(&benchmark_runs, trial(id, 0)).await.0,
            BenchmarkRunState::Open
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_benchmark_runs_duration_runs_from_its_launch_to_its_end_or_to_now_while_it_is_open()
    {
        let work_dir = tempfile::tempdir().unwrap();
        let (benchmark_runs, id) = launched(work_dir.path()).await;
        let mut record = benchmark_runs.show(id).await.unwrap().unwrap();
        let now: Timestamp = "2026-11-17T12:30:00Z".parse().unwrap();

        let open = record.duration(now);
        record.state = BenchmarkRunState::Ended { at: later() };
        let ended = record.duration(now);

        assert_eq!(open, Duration::from_mins(30));
        assert_eq!(ended, Duration::from_hours(1));
    }
}
