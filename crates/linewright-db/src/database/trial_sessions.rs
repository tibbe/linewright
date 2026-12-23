//! The change that keeps each session of a trial's run, and its scorer's
//! session, with when it started and what it cost: `trial_sessions`, which
//! goes with its trial.
//!
//! Each trial that earlier releases kept gets its sessions from its output.
//! A session of its run starts as the record of the run tells
//! ([`linewright_core::trial::kept_session_start`]), and its scorer's as the record
//! that its score names. A trial whose run cost nothing known and whose
//! output keeps no record of it had no session that can be told. A trial
//! cannot be made whole, and is removed with its output, where its run's
//! record does not read, where its run cost money and its output keeps no
//! record of it, or where its scorer cost money and its output keeps no
//! record of that scorer, as of one that made no score.

use std::path::{Path, PathBuf};

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use serde_json::Value;
use sqlx::{Row as _, SqliteConnection};

use super::removal::{RecordKind, Removal, WorkDirPath};
use super::stage_tree::BENCHMARK_RUNS;
use super::{Migration, parse_time, time_text};
use linewright_core::cost::SessionCost;
use linewright_core::domain::Timestamp;

/// `trial_sessions`, made empty.
pub(super) const TRIAL_SESSIONS_TABLE: &str = "CREATE TABLE trial_sessions (
        benchmark_run INTEGER NOT NULL,
        repetition INTEGER NOT NULL,
        task_seq INTEGER NOT NULL,
        configuration_seq INTEGER NOT NULL,
        of TEXT NOT NULL CHECK (of IN ('run', 'scorer')),
        seq INTEGER NOT NULL CHECK (seq > 0),
        started_at TEXT NOT NULL,
        money REAL CHECK (money >= 0),
        PRIMARY KEY (benchmark_run, repetition, task_seq, configuration_seq, of, seq),
        FOREIGN KEY (benchmark_run, repetition, task_seq, configuration_seq)
            REFERENCES trials (benchmark_run, repetition, task_seq, configuration_seq)
            ON DELETE CASCADE,
        CHECK (of = 'run' OR seq = 1)
    ) STRICT;
    CREATE INDEX trial_sessions_by_start ON trial_sessions (started_at);";

/// The rows of `trial_sessions` of the trials that earlier releases kept,
/// from their outputs.
pub(super) const FROM_OUTPUTS: Migration = Migration::WorkDirRemoves(from_outputs);

/// The directory of a trial's output that keeps its run's record.
const RUNS: &str = "runs";

/// The part of a trial's output that keeps its score.
const SCORE: &str = "score.json";

fn from_outputs<'a>(
    conn: &'a mut SqliteConnection,
    work_dir: &'a Path,
) -> BoxFuture<'a, anyhow::Result<Removal>> {
    Box::pin(async move {
        let trials = sqlx::query(
            "SELECT trials.benchmark_run, trials.repetition, trials.task_seq,
                    trials.configuration_seq, trials.state, trials.outcome, trials.money,
                    trials.unscored, trials.scorer_money, benchmark_run_tasks.task
                FROM trials
                JOIN benchmark_run_tasks ON benchmark_run_tasks.benchmark_run = trials.benchmark_run
                    AND benchmark_run_tasks.seq = trials.task_seq",
        )
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(KeptTrial::of)
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
        let mut removal = Removal::default();
        for trial in trials {
            let output = trial.output();
            let sessions = trial
                .sessions(&work_dir.join(&output))
                .with_context(|| format!("reading the sessions of {}", output.display()))?;
            let Some(sessions) = sessions else {
                sqlx::query(
                    "DELETE FROM trials WHERE benchmark_run = ? AND repetition = ?
                        AND task_seq = ? AND configuration_seq = ?",
                )
                .bind(trial.benchmark_run)
                .bind(trial.repetition)
                .bind(trial.task_seq)
                .bind(trial.configuration_seq)
                .execute(&mut *conn)
                .await?;
                removal.removed(RecordKind::Trial, 1);
                removal.path(WorkDirPath::of(output)?);
                continue;
            };
            for (of, seq, started_at, money) in sessions {
                sqlx::query(
                    "INSERT INTO trial_sessions (benchmark_run, repetition, task_seq,
                            configuration_seq, of, seq, started_at, money)
                        VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                )
                .bind(trial.benchmark_run)
                .bind(trial.repetition)
                .bind(trial.task_seq)
                .bind(trial.configuration_seq)
                .bind(of)
                .bind(seq)
                .bind(time_text(started_at))
                .bind(money)
                .execute(&mut *conn)
                .await?;
            }
        }
        Ok(removal)
    })
}

/// A trial as an earlier release kept it, with its task.
struct KeptTrial {
    benchmark_run: i64,
    repetition: i64,
    task_seq: i64,
    configuration_seq: i64,
    state: String,
    outcome: Option<String>,
    money: Option<f64>,
    unscored: Option<String>,
    scorer_money: Option<f64>,
    task: i64,
}

/// A row of `trial_sessions`: whose session it is, its place among those,
/// when it started and what it cost.
type SessionRow = (&'static str, i64, Timestamp, Option<f64>);

impl KeptTrial {
    fn of(row: &sqlx::sqlite::SqliteRow) -> Result<KeptTrial, sqlx::Error> {
        Ok(KeptTrial {
            benchmark_run: row.try_get("benchmark_run")?,
            repetition: row.try_get("repetition")?,
            task_seq: row.try_get("task_seq")?,
            configuration_seq: row.try_get("configuration_seq")?,
            state: row.try_get("state")?,
            outcome: row.try_get("outcome")?,
            money: row.try_get("money")?,
            unscored: row.try_get("unscored")?,
            scorer_money: row.try_get("scorer_money")?,
            task: row.try_get("task")?,
        })
    }

    /// Its output, relative to the work directory.
    fn output(&self) -> PathBuf {
        Path::new(BENCHMARK_RUNS)
            .join(self.benchmark_run.to_string())
            .join((self.configuration_seq + 1).to_string())
            .join(self.task.to_string())
            .join(self.repetition.to_string())
    }

    /// Its sessions, as its output in `output` keeps them; `None` where it
    /// cannot be made whole.
    fn sessions(&self, output: &Path) -> anyhow::Result<Option<Vec<SessionRow>>> {
        let mut sessions = vec![];
        if self.outcome.is_some() {
            match run_sessions(output)? {
                KeptRun::Sessions(of_run) => sessions.extend(of_run),
                KeptRun::None if self.money.is_none() => {}
                KeptRun::None | KeptRun::Unreadable => return Ok(None),
            }
        }
        let scored = self.state == "scored";
        let scorer_cost = self.unscored.as_deref() == Some("scorer") && self.scorer_money.is_some();
        if scored || scorer_cost {
            let Some(started_at) = scorer_start(output) else {
                return Ok(None);
            };
            sessions.push(("scorer", 1, started_at, self.scorer_money));
        }
        Ok(Some(sessions))
    }
}

/// What a trial's output keeps of its run.
enum KeptRun {
    /// No record of it.
    None,
    /// A record that does not read.
    Unreadable,
    /// Each of its sessions, in order.
    Sessions(Vec<SessionRow>),
}

/// What the trial's output in `output` keeps of its run.
///
/// # Errors
///
/// When the directory of its records cannot be read.
fn run_sessions(output: &Path) -> anyhow::Result<KeptRun> {
    let mut records = match std::fs::read_dir(output.join(RUNS)) {
        Ok(entries) => entries
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(e.into()),
    };
    records.retain(|path| {
        path.extension()
            .is_some_and(|extension| extension == "json")
    });
    records.sort();
    if records.is_empty() {
        return Ok(KeptRun::None);
    }
    let mut sessions = vec![];
    for path in records {
        let Some(of_record) = record_sessions(&path) else {
            return Ok(KeptRun::Unreadable);
        };
        sessions.extend(of_record);
    }
    Ok(KeptRun::Sessions(
        (1..)
            .zip(sessions)
            .map(|(seq, (started_at, money))| ("run", seq, started_at, money))
            .collect(),
    ))
}

/// When each session of the run whose record is at `path` started and what
/// it cost, in order; `None` where the record does not read.
fn record_sessions(path: &Path) -> Option<Vec<(Timestamp, Option<f64>)>> {
    let record: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let run_started = parse_time(record.get("started_at")?.as_str()?).ok()?;
    let mut visits = vec![];
    agent_starts(record.get("stages"), &mut visits)?;
    record
        .get("sessions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|session| {
            let made = session
                .get("dir")
                .and_then(Value::as_str)
                .and_then(|dir| linewright_core::session::record_made(Path::new(dir)));
            let cost: SessionCost = match session.get("cost") {
                Some(cost) => serde_json::from_value(cost.clone()).ok()?,
                None => SessionCost::default(),
            };
            Some((
                linewright_core::trial::kept_session_start(&visits, made, run_started),
                cost.usd().map(f64::from),
            ))
        })
        .collect()
}

/// Adds to `starts` when each agent stage visit of `stages`, at any depth,
/// started; `None` where a visit's start does not read.
fn agent_starts(stages: Option<&Value>, starts: &mut Vec<Timestamp>) -> Option<()> {
    for visit in stages.and_then(Value::as_array).into_iter().flatten() {
        match visit.get("kind").and_then(Value::as_str) {
            Some("agent") => {
                starts.push(parse_time(visit.get("started_at")?.as_str()?).ok()?);
            }
            Some("group") => agent_starts(visit.get("stages"), starts)?,
            _ => {}
        }
    }
    Some(())
}

/// When the scorer whose score the trial's output in `output` keeps
/// started, as the record that the score names gives it; `None` where it
/// keeps no score, or its record names no time.
fn scorer_start(output: &Path) -> Option<Timestamp> {
    let score: Value =
        serde_json::from_str(&std::fs::read_to_string(output.join(SCORE)).ok()?).ok()?;
    let record = score.get("session")?.get("record")?.as_str()?;
    linewright_core::session::record_made(Path::new(record))
}
