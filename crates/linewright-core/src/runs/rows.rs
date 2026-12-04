//! The rows that keep the work directory's runs in its database: a run in
//! `runs`, the stages it came to in `run_stages` with what their outputs
//! made in `run_outputs`, the journal of its writes in `run_writes`, its
//! sessions in `sessions`, the files it started from in `run_files` and its
//! input in `run_inputs`; beside them, the events that wait in
//! `waiting_events` and each schedule's last time in `schedules`.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row as _, Sqlite, SqliteExecutor, SqlitePool};

use super::{
    AtStart, Begin, Beside, CameToWait, EarlierRun, End, Files, FilesId, InFlight, Journalled,
    Next, NotFailed, NumberedSession, Outcome, Output, OutputKey, Position, Query, Ran, Recorded,
    RunId, SessionEntry, SessionKept, SessionNumber, StageSession, StageVisit, Standing, StartedBy,
    State, Visit, WaitingEvent, WaitingEventId, WorkerSession, WriteKey,
};
use crate::cost::{Figures, SessionCost};
use crate::database::made::{self, Made};
use crate::database::{parse_time, time_text};
use crate::domain::{Number, Timestamp};
use crate::git::CommitId;
use crate::input::Input;

/// How a transaction that reads and then writes begins: holding the write
/// lock from its start, so that another's write between its read and its
/// write waits rather than failing it.
const WRITING: &str = "BEGIN IMMEDIATE";

fn number_row(number: Number) -> Result<i64> {
    i64::try_from(number.0).with_context(|| format!("{number} is beyond what the database keeps"))
}

fn number_of(row: Option<i64>) -> Result<Option<Number>> {
    row.map(|n| u64::try_from(n).map(Number))
        .transpose()
        .context("an item's number is below 1")
}

fn json<T: serde::Serialize + ?Sized>(value: &T) -> Result<String> {
    serde_json::to_string(value).context("writing JSON for the database")
}

pub(super) async fn keep_files(pool: &SqlitePool, files: &Files) -> Result<FilesId> {
    let text = json(files)?;
    let hash = hex::encode(Sha256::digest(text.as_bytes()));
    let mut tx = pool
        .begin_with(WRITING)
        .await
        .context("keeping a run's files")?;
    sqlx::query("INSERT INTO run_files (hash, files) VALUES (?, ?) ON CONFLICT (hash) DO NOTHING")
        .bind(&hash)
        .bind(&text)
        .execute(&mut *tx)
        .await
        .context("keeping a run's files")?;
    let id: i64 = sqlx::query_scalar("SELECT id FROM run_files WHERE hash = ?")
        .bind(&hash)
        .fetch_one(&mut *tx)
        .await
        .context("keeping a run's files")?;
    tx.commit().await.context("keeping a run's files")?;
    Ok(FilesId(id))
}

pub(super) async fn files(pool: &SqlitePool, id: FilesId) -> Result<Option<Files>> {
    let text: Option<String> = sqlx::query_scalar("SELECT files FROM run_files WHERE id = ?")
        .bind(id.0)
        .fetch_optional(pool)
        .await
        .context("reading a run's files")?;
    text.map(|text| serde_json::from_str(&text))
        .transpose()
        .context("reading a run's files")
}

/// How `item_at_start` keeps how a run's item stood at its start: `open`,
/// `closed` at an unknown time, or the time it closed.
fn at_start_text(at_start: AtStart) -> String {
    match at_start {
        AtStart::Open => "open".to_owned(),
        AtStart::Closed { at: None } => "closed".to_owned(),
        AtStart::Closed { at: Some(at) } => time_text(at),
    }
}

fn at_start_of(text: &str) -> Result<AtStart> {
    Ok(match text {
        "open" => AtStart::Open,
        "closed" => AtStart::Closed { at: None },
        at => AtStart::Closed {
            at: Some(parse_time(at).context("reading how a run's item stood at its start")?),
        },
    })
}

pub(super) async fn begin(pool: &SqlitePool, begin: &Begin) -> Result<RunId> {
    let recording = || "recording a run that begins".to_owned();
    let mut tx = pool.begin_with(WRITING).await.with_context(recording)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO runs (started_at, event, entry, item, item_at_start, pull, branch, files,
                outcome)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'working')
            RETURNING id",
    )
    .bind(time_text(begin.at))
    .bind(json(&begin.started_by.event)?)
    .bind(i64::from(begin.started_by.entry.get()))
    .bind(begin.item.map(|item| number_row(item.number)).transpose()?)
    .bind(begin.item.map(|item| at_start_text(item.at_start)))
    .bind(begin.pull.map(number_row).transpose()?)
    .bind(&begin.branch)
    .bind(begin.files.0)
    .fetch_one(&mut *tx)
    .await
    .with_context(recording)?;
    let env = keep_operator_env(&mut tx, &begin.operator_env)
        .await
        .with_context(recording)?;
    sqlx::query("INSERT INTO run_operator_envs (run, env) VALUES (?, ?)")
        .bind(id)
        .bind(env)
        .execute(&mut *tx)
        .await
        .with_context(recording)?;
    tx.commit().await.with_context(recording)?;
    RunId::of_row(id)
}

/// Keeps `env` in `tx`, once whatever how many runs start with it, and
/// gives where.
async fn keep_operator_env(
    tx: &mut sqlx::SqliteConnection,
    env: &crate::session_env::SessionEnv,
) -> Result<i64> {
    let text = json(env)?;
    let hash = hex::encode(Sha256::digest(text.as_bytes()));
    sqlx::query(
        "INSERT INTO operator_envs (hash, env) VALUES (?, ?) ON CONFLICT (hash) DO NOTHING",
    )
    .bind(&hash)
    .bind(&text)
    .execute(&mut *tx)
    .await?;
    Ok(
        sqlx::query_scalar("SELECT id FROM operator_envs WHERE hash = ?")
            .bind(&hash)
            .fetch_one(&mut *tx)
            .await?,
    )
}

pub(super) async fn give_operator_env(
    pool: &SqlitePool,
    env: &crate::session_env::SessionEnv,
) -> Result<u64> {
    let giving = || "giving the runs of an earlier release the operator's settings".to_owned();
    let mut tx = pool.begin_with(WRITING).await.with_context(giving)?;
    let lacking: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM runs WHERE id NOT IN (SELECT run FROM run_operator_envs)",
    )
    .fetch_one(&mut *tx)
    .await
    .with_context(giving)?;
    if lacking == 0 {
        return Ok(0);
    }
    let env = keep_operator_env(&mut tx, env).await.with_context(giving)?;
    let given = sqlx::query(
        "INSERT INTO run_operator_envs (run, env)
            SELECT id, ? FROM runs WHERE id NOT IN (SELECT run FROM run_operator_envs)",
    )
    .bind(env)
    .execute(&mut *tx)
    .await
    .with_context(giving)?
    .rows_affected();
    tx.commit().await.with_context(giving)?;
    Ok(given)
}

/// Fails unless run `run` is in flight, as the writes that move it on need.
async fn in_flight_or_fail(conn: impl SqliteExecutor<'_>, run: RunId) -> Result<()> {
    let outcome: Option<String> = sqlx::query_scalar("SELECT outcome FROM runs WHERE id = ?")
        .bind(run.row()?)
        .fetch_optional(conn)
        .await?;
    match outcome.as_deref().map(Outcome::parse).transpose()? {
        Some(outcome) if outcome.in_flight() => Ok(()),
        Some(outcome) => anyhow::bail!("the run {run} is not in flight: it is {outcome}"),
        None => anyhow::bail!("there is no run {run}"),
    }
}

pub(super) async fn at(
    pool: &SqlitePool,
    run: RunId,
    position: &Position,
    at: Timestamp,
) -> Result<Visit> {
    let recording = || format!("recording the stage of the run {run}");
    let mut tx = pool.begin_with(WRITING).await.with_context(recording)?;
    let visit = come_to(&mut tx, run, position, at)
        .await
        .with_context(recording)?;
    tx.commit().await.with_context(recording)?;
    Ok(visit)
}

pub(super) async fn come_to_wait(
    pool: &SqlitePool,
    run: RunId,
    position: &Position,
    at: Timestamp,
) -> Result<CameToWait> {
    let recording = || format!("recording that the run {run} comes to a wait");
    let mut tx = pool.begin_with(WRITING).await.with_context(recording)?;
    let cancelled = cancel_waiting_beside(&mut tx, run, at)
        .await
        .with_context(recording)?;
    let visit = come_to(&mut tx, run, position, at)
        .await
        .with_context(recording)?;
    tx.commit().await.with_context(recording)?;
    Ok(CameToWait { visit, cancelled })
}

/// Records, in `tx`, that run `run`, in flight, came to `position` at `at`,
/// and gives the visit.
async fn come_to(
    tx: &mut sqlx::SqliteConnection,
    run: RunId,
    position: &Position,
    at: Timestamp,
) -> Result<Visit> {
    in_flight_or_fail(&mut *tx, run).await?;
    let (outcome, wait, wait_commit) = match &position.standing {
        Standing::Working => (Outcome::Working, false, None),
        Standing::Waiting(commit) => (Outcome::Waiting, true, Some(commit.as_str())),
    };
    let visit: i64 = sqlx::query_scalar(
        "INSERT INTO run_stages (run, visit, stage, round, wait, wait_commit, started_at)
            SELECT ?1, COALESCE(MAX(visit), 0) + 1, ?2, ?3, ?4, ?5, ?6
            FROM run_stages WHERE run = ?1
            RETURNING visit",
    )
    .bind(run.row()?)
    .bind(&position.stage)
    .bind(i64::from(position.round.get()))
    .bind(wait)
    .bind(wait_commit)
    .bind(time_text(at))
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("UPDATE runs SET outcome = ? WHERE id = ?")
        .bind(outcome.name())
        .bind(run.row()?)
        .execute(&mut *tx)
        .await?;
    u32::try_from(visit)
        .ok()
        .and_then(Visit::new)
        .with_context(|| format!("{visit} is no stage's visit"))
}

/// Records, in `tx`, each run other than `run` that waits on `run`'s pull
/// request as cancelled at `at`, and gives them.
async fn cancel_waiting_beside(
    tx: &mut sqlx::SqliteConnection,
    run: RunId,
    at: Timestamp,
) -> Result<Vec<RunId>> {
    let cancelled: Vec<i64> = sqlx::query_scalar(
        "UPDATE runs SET outcome = ?1, ended_at = ?2
            WHERE outcome = ?3 AND id != ?4
                AND pull = (SELECT pull FROM runs WHERE id = ?4)
            RETURNING id",
    )
    .bind(Outcome::Cancelled.name())
    .bind(time_text(at))
    .bind(Outcome::Waiting.name())
    .bind(run.row()?)
    .fetch_all(&mut *tx)
    .await?;
    for id in &cancelled {
        sqlx::query("UPDATE run_stages SET ended_at = ? WHERE run = ? AND ended_at IS NULL")
            .bind(time_text(at))
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    cancelled.into_iter().map(RunId::of_row).collect()
}

pub(super) async fn pin_wait(
    pool: &SqlitePool,
    run: RunId,
    visit: Visit,
    commit: &CommitId,
) -> Result<()> {
    let pinned = sqlx::query(
        "UPDATE run_stages SET wait_commit = COALESCE(wait_commit, ?)
            WHERE run = ? AND visit = ? AND wait = 1",
    )
    .bind(commit.as_str())
    .bind(run.row()?)
    .bind(i64::from(visit.get()))
    .execute(pool)
    .await
    .with_context(|| format!("recording the commit of the wait of the run {run}"))?;
    anyhow::ensure!(
        pinned.rows_affected() == 1,
        "the run {run} came to no wait at its visit {}",
        visit.get()
    );
    Ok(())
}

pub(super) async fn stage_ended(
    pool: &SqlitePool,
    run: RunId,
    visit: Visit,
    outcome: &str,
    outputs: &[Output],
    cost: Option<&Figures>,
    at: Timestamp,
) -> Result<()> {
    let recording = || format!("recording the end of a stage of the run {run}");
    let mut tx = pool.begin_with(WRITING).await.with_context(recording)?;
    let updated = sqlx::query(
        "UPDATE run_stages SET outcome = ?, ended_at = ?, cost = COALESCE(?, cost)
            WHERE run = ? AND visit = ? AND outcome IS NULL",
    )
    .bind(outcome)
    .bind(time_text(at))
    .bind(cost.map(json).transpose()?)
    .bind(run.row()?)
    .bind(i64::from(visit.get()))
    .execute(&mut *tx)
    .await
    .with_context(recording)?;
    if updated.rows_affected() != 1 {
        anyhow::bail!(
            "the run {run} has no stage {} that has not ended",
            visit.get()
        );
    }
    for (seq, output) in outputs.iter().enumerate() {
        let (kind, number) = output_columns(*output);
        sqlx::query(
            "INSERT INTO run_outputs (run, visit, seq, kind, number) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(run.row()?)
        .bind(i64::from(visit.get()))
        .bind(i64::try_from(seq)?)
        .bind(kind)
        .bind(number_row(number)?)
        .execute(&mut *tx)
        .await
        .with_context(recording)?;
    }
    tx.commit().await.with_context(recording)
}

pub(super) async fn make_filed(
    pool: &SqlitePool,
    filed: &BTreeMap<EarlierRun, Vec<Number>>,
) -> Result<bool> {
    let making = "making the record of the issues that earlier runs filed";
    let mut tx = pool.begin_with(WRITING).await.context(making)?;
    if made::is_made(&mut *tx, Made::Filed).await? {
        return Ok(false);
    }
    let visit = 1_i64;
    for (run, numbers) in filed {
        for (seq, number) in numbers.iter().enumerate() {
            sqlx::query(
                "INSERT INTO run_outputs (run, visit, seq, kind, number) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(run.id().row()?)
            .bind(visit)
            .bind(i64::try_from(seq)?)
            .bind(ISSUE)
            .bind(number_row(*number)?)
            .execute(&mut *tx)
            .await
            .with_context(|| format!("recording what the run {} filed", run.id()))?;
        }
    }
    made::mark(&mut tx, Made::Filed).await?;
    tx.commit().await.context(making)?;
    Ok(true)
}

const ISSUE: &str = "issue";
const PULL_REQUEST: &str = "pull-request";

/// `output` as the columns `kind` and `number` of `run_outputs` keep it.
fn output_columns(output: Output) -> (&'static str, Number) {
    match output {
        Output::Issue(n) => (ISSUE, Number(n)),
        Output::PullRequest(n) => (PULL_REQUEST, Number(n)),
    }
}

/// The output that the columns `kind` and `number` of `run_outputs` keep.
fn output_of_columns(kind: &str, number: u64) -> Result<Output> {
    match kind {
        ISSUE => Ok(Output::Issue(number)),
        PULL_REQUEST => Ok(Output::PullRequest(number)),
        other => anyhow::bail!("{other:?} is not what a stage makes"),
    }
}

pub(super) async fn hold_pull(pool: &SqlitePool, run: RunId, pull: Number) -> Result<()> {
    sqlx::query("UPDATE runs SET pull = ? WHERE id = ?")
        .bind(number_row(pull)?)
        .bind(run.row()?)
        .execute(pool)
        .await
        .with_context(|| format!("recording the pull request of the run {run}"))?;
    Ok(())
}

/// The columns of `run_writes` that make `key`, in its order.
fn key_columns(key: &WriteKey) -> Result<[i64; 4]> {
    Ok([
        key.run.row()?,
        i64::from(key.visit.get()),
        i64::from(key.output),
        i64::from(key.write),
    ])
}

pub(super) async fn write_begun(
    pool: &SqlitePool,
    key: &WriteKey,
    intent: &serde_json::Value,
    at: Timestamp,
) -> Result<()> {
    let [run, visit, output, write] = key_columns(key)?;
    sqlx::query(
        "INSERT INTO run_writes (run, visit, output, write, intent, begun_at)
            VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(run)
    .bind(visit)
    .bind(output)
    .bind(write)
    .bind(json(intent)?)
    .bind(time_text(at))
    .execute(pool)
    .await
    .with_context(|| format!("recording a write of the run {} that begins", key.run))?;
    Ok(())
}

pub(super) async fn forget_writes(pool: &SqlitePool, run: RunId, visit: Visit) -> Result<()> {
    let forgetting = || format!("forgetting the writes of a stage of the run {run}");
    let mut tx = pool.begin_with(WRITING).await.with_context(forgetting)?;
    for forget in [
        "DELETE FROM run_writes WHERE run = ? AND visit = ?",
        "DELETE FROM run_output_ends WHERE run = ? AND visit = ?",
    ] {
        sqlx::query(forget)
            .bind(run.row()?)
            .bind(i64::from(visit.get()))
            .execute(&mut *tx)
            .await
            .with_context(forgetting)?;
    }
    sqlx::query("UPDATE run_stages SET result = NULL WHERE run = ? AND visit = ?")
        .bind(run.row()?)
        .bind(i64::from(visit.get()))
        .execute(&mut *tx)
        .await
        .with_context(forgetting)?;
    tx.commit().await.with_context(forgetting)
}

pub(super) async fn stage_cost(
    pool: &SqlitePool,
    run: RunId,
    visit: Visit,
    cost: Option<&Figures>,
) -> Result<()> {
    sqlx::query("UPDATE run_stages SET cost = ? WHERE run = ? AND visit = ?")
        .bind(cost.map(json).transpose()?)
        .bind(run.row()?)
        .bind(i64::from(visit.get()))
        .execute(pool)
        .await
        .with_context(|| format!("recording what a stage of the run {run} cost"))?;
    Ok(())
}

pub(super) async fn accepted(
    pool: &SqlitePool,
    run: RunId,
    visit: Visit,
    result: &serde_json::Value,
    cost: Option<&Figures>,
) -> Result<()> {
    let updated = sqlx::query(
        "UPDATE run_stages SET result = ?, cost = ?
            WHERE run = ? AND visit = ? AND outcome IS NULL",
    )
    .bind(json(result)?)
    .bind(cost.map(json).transpose()?)
    .bind(run.row()?)
    .bind(i64::from(visit.get()))
    .execute(pool)
    .await
    .with_context(|| format!("recording the result of a stage of the run {run}"))?;
    if updated.rows_affected() != 1 {
        anyhow::bail!(
            "the run {run} has no stage {} that has not ended",
            visit.get()
        );
    }
    Ok(())
}

pub(super) async fn keep_clone(pool: &SqlitePool, run: RunId, clone: Option<&str>) -> Result<()> {
    sqlx::query("UPDATE runs SET clone = ? WHERE id = ?")
        .bind(clone)
        .bind(run.row()?)
        .execute(pool)
        .await
        .with_context(|| format!("recording the clone of the run {run}"))?;
    Ok(())
}

pub(super) async fn clone_of(pool: &SqlitePool, run: RunId) -> Result<Option<String>> {
    let clone: Option<Option<String>> = sqlx::query_scalar("SELECT clone FROM runs WHERE id = ?")
        .bind(run.row()?)
        .fetch_optional(pool)
        .await
        .with_context(|| format!("reading the clone of the run {run}"))?;
    Ok(clone.flatten())
}

pub(super) async fn took(pool: &SqlitePool, run: RunId, head: &CommitId) -> Result<()> {
    sqlx::query("UPDATE runs SET taken = ? WHERE id = ?")
        .bind(head.as_str())
        .bind(run.row()?)
        .execute(pool)
        .await
        .with_context(|| format!("recording the head that the run {run} took"))?;
    Ok(())
}

pub(super) async fn clones(pool: &SqlitePool) -> Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT clone FROM runs WHERE clone IS NOT NULL
            AND (outcome IN ('working', 'waiting') OR (outcome = 'failed' AND discarded = 0))
            ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .context("reading the clones of the runs")
}

pub(super) async fn write_done(
    pool: &SqlitePool,
    key: &WriteKey,
    written: &serde_json::Value,
    at: Timestamp,
) -> Result<()> {
    let [run, visit, output, write] = key_columns(key)?;
    let updated = sqlx::query(
        "UPDATE run_writes SET written = ?, done_at = ?
            WHERE run = ? AND visit = ? AND output = ? AND write = ? AND done_at IS NULL",
    )
    .bind(json(written)?)
    .bind(time_text(at))
    .bind(run)
    .bind(visit)
    .bind(output)
    .bind(write)
    .execute(pool)
    .await
    .with_context(|| format!("recording a write of the run {} done", key.run))?;
    if updated.rows_affected() != 1 {
        anyhow::bail!("the run {} has no such write begun and not done", key.run);
    }
    Ok(())
}

pub(super) async fn writes(pool: &SqlitePool, run: RunId) -> Result<Vec<Journalled>> {
    sqlx::query(
        "SELECT visit, output, write, intent, begun_at, written, done_at FROM run_writes
            WHERE run = ? ORDER BY visit, output, write",
    )
    .bind(run.row()?)
    .fetch_all(pool)
    .await
    .with_context(|| format!("reading the writes of the run {run}"))?
    .iter()
    .map(|row| {
        let visit = u32::try_from(row.try_get::<i64, _>("visit")?)?;
        let written = match (
            row.try_get::<Option<&str>, _>("written")?,
            row.try_get::<Option<&str>, _>("done_at")?,
        ) {
            (Some(written), Some(at)) => Some((serde_json::from_str(written)?, parse_time(at)?)),
            _ => None,
        };
        Ok(Journalled {
            key: WriteKey {
                run,
                visit: Visit::new(visit).context("a write of no visit")?,
                output: u32::try_from(row.try_get::<i64, _>("output")?)?,
                write: u32::try_from(row.try_get::<i64, _>("write")?)?,
            },
            intent: serde_json::from_str(row.try_get("intent")?)?,
            begun_at: parse_time(row.try_get("begun_at")?)?,
            written,
        })
    })
    .collect()
}

/// `path` as the database keeps it: relative to `work_dir` where it is
/// under it.
fn relative(work_dir: &Path, path: &Path) -> Result<String> {
    let path = path.strip_prefix(work_dir).unwrap_or(path);
    path.to_str()
        .map(str::to_owned)
        .with_context(|| format!("{} is not UTF-8", path.display()))
}

pub(super) async fn keep_session(
    pool: &SqlitePool,
    work_dir: &Path,
    run: RunId,
    NumberedSession {
        number: SessionNumber(seq),
        session,
    }: &NumberedSession,
    next: Next,
) -> Result<()> {
    let keeping = || format!("keeping the session of {} in the run {run}", session.worker);
    let kept = sqlx::query(
        "UPDATE sessions SET dir = ?, ran = ?, cost = ?, worker = ?, harness = ?, counted = ?,
                goes_on = MAX(goes_on, ?)
            WHERE run = ? AND seq = ?",
    )
    .bind(relative(work_dir, &session.record)?)
    .bind(json(&session.ran)?)
    .bind(session.cost.as_ref().map(json).transpose()?)
    .bind(&session.worker)
    .bind(&session.harness)
    .bind(session.counted.as_secs_f64())
    .bind(i64::from(next == Next::GoesOnInIt))
    .bind(run.row()?)
    .bind(seq)
    .execute(pool)
    .await
    .with_context(keeping)?;
    anyhow::ensure!(
        kept.rows_affected() == 1,
        "the run {run} has no session {seq}"
    );
    Ok(())
}

pub(super) async fn stage_session(
    pool: &SqlitePool,
    work_dir: &Path,
    run: RunId,
    visit: Visit,
    session: StageSession<'_>,
) -> Result<SessionNumber> {
    let recording = || format!("recording the session of a stage of the run {run}");
    let mut tx = pool.begin_with(WRITING).await.with_context(recording)?;
    let number = match session {
        StageSession::New(session) => add_session(&mut tx, work_dir, run, session).await,
        StageSession::GoesOn(number) => Ok(number),
    }
    .with_context(recording)?;
    name_stage_session(&mut tx, run, visit, number)
        .await
        .with_context(recording)?;
    tx.commit().await.with_context(recording)?;
    Ok(number)
}

/// Adds `session` after the sessions of run `run`, as one that no later
/// stage goes on in, and gives its number.
async fn add_session(
    conn: &mut sqlx::SqliteConnection,
    work_dir: &Path,
    run: RunId,
    session: &WorkerSession,
) -> Result<SessionNumber> {
    let seq = sqlx::query_scalar(
        "INSERT INTO sessions (run, seq, dir, ran, cost, worker, harness, counted, goes_on)
            SELECT ?1, COALESCE(MAX(seq) + 1, 0), ?2, ?3, ?4, ?5, ?6, ?7, 0
                FROM sessions WHERE run = ?1
            RETURNING seq",
    )
    .bind(run.row()?)
    .bind(relative(work_dir, &session.record)?)
    .bind(json(&session.ran)?)
    .bind(session.cost.as_ref().map(json).transpose()?)
    .bind(&session.worker)
    .bind(&session.harness)
    .bind(session.counted.as_secs_f64())
    .fetch_one(conn)
    .await?;
    Ok(SessionNumber(seq))
}

/// Names the session `number` of run `run` as the one its stage's `visit`
/// works in.
async fn name_stage_session(
    conn: &mut sqlx::SqliteConnection,
    run: RunId,
    visit: Visit,
    SessionNumber(seq): SessionNumber,
) -> Result<()> {
    let named = sqlx::query(
        "UPDATE run_stages SET session = ?1 WHERE run = ?2 AND visit = ?3
            AND EXISTS (SELECT 1 FROM sessions WHERE run = ?2 AND seq = ?1)",
    )
    .bind(seq)
    .bind(run.row()?)
    .bind(i64::from(visit.get()))
    .execute(conn)
    .await?;
    anyhow::ensure!(
        named.rows_affected() == 1,
        "the run {run} has no visit {} or no session {seq}",
        visit.get()
    );
    Ok(())
}

pub(super) async fn session(
    pool: &SqlitePool,
    work_dir: &Path,
    run: RunId,
    worker: &str,
) -> Result<Option<NumberedSession>> {
    let Some(row) = sqlx::query(
        "SELECT seq, dir, ran, cost, worker, harness, counted FROM sessions
            WHERE run = ? AND worker = ? AND goes_on ORDER BY seq DESC LIMIT 1",
    )
    .bind(run.row()?)
    .bind(worker)
    .fetch_optional(pool)
    .await
    .with_context(|| format!("reading the session of {worker} in the run {run}"))?
    else {
        return Ok(None);
    };
    let entry = session_entry(&row, work_dir)?;
    let kept = entry
        .kept
        .with_context(|| format!("the session of {worker} in the run {run} keeps no settings"))?;
    let session = WorkerSession {
        worker: worker.to_owned(),
        harness: row
            .try_get::<Option<String>, _>("harness")?
            .with_context(|| format!("the session of {worker} in the run {run} has no ID"))?,
        record: entry.dir,
        counted: Duration::try_from_secs_f64(
            row.try_get::<Option<f64>, _>("counted")?.unwrap_or(0.0),
        )?,
        ran: kept.ran,
        cost: kept.cost,
    };
    Ok(Some(NumberedSession {
        number: SessionNumber(row.try_get("seq")?),
        session,
    }))
}

pub(super) async fn end(
    pool: &SqlitePool,
    run: RunId,
    outcome: Outcome,
    reason: Option<&str>,
    at: Timestamp,
) -> Result<()> {
    let recording = || format!("recording that the run {run} ended {outcome}");
    let mut tx = pool.begin_with(WRITING).await.with_context(recording)?;
    in_flight_or_fail(&mut *tx, run)
        .await
        .with_context(recording)?;
    sqlx::query("UPDATE runs SET outcome = ?, reason = ?, ended_at = ? WHERE id = ?")
        .bind(outcome.name())
        .bind(reason)
        .bind(time_text(at))
        .bind(run.row()?)
        .execute(&mut *tx)
        .await
        .with_context(recording)?;
    sqlx::query("UPDATE run_stages SET ended_at = ? WHERE run = ? AND ended_at IS NULL")
        .bind(time_text(at))
        .bind(run.row()?)
        .execute(&mut *tx)
        .await
        .with_context(recording)?;
    tx.commit().await.with_context(recording)
}

/// Whether run `run` is failed and not discarded, as resuming and
/// discarding need.
async fn failed(conn: impl SqliteExecutor<'_>, run: RunId) -> Result<Result<(), NotFailed>> {
    let row: Option<(String, bool)> =
        sqlx::query_as("SELECT outcome, discarded FROM runs WHERE id = ?")
            .bind(run.row()?)
            .fetch_optional(conn)
            .await?;
    Ok(match row {
        None => Err(NotFailed::NoSuchRun),
        Some((_, true)) => Err(NotFailed::Discarded),
        Some((outcome, false)) if Outcome::parse(&outcome)? != Outcome::Failed => {
            Err(NotFailed::NotFailed)
        }
        Some(_) => Ok(()),
    })
}

pub(super) async fn resume(
    pool: &SqlitePool,
    run: RunId,
    at: Timestamp,
) -> Result<Result<Vec<RunId>, NotFailed>> {
    let resuming = || format!("resuming the run {run}");
    let mut tx = pool.begin_with(WRITING).await.with_context(resuming)?;
    if let Err(not) = failed(&mut *tx, run).await.with_context(resuming)? {
        return Ok(Err(not));
    }
    let at_a_wait: bool = sqlx::query_scalar(
        "SELECT COALESCE((SELECT wait FROM run_stages
            WHERE run = ? ORDER BY visit DESC LIMIT 1), 0)",
    )
    .bind(run.row()?)
    .fetch_one(&mut *tx)
    .await
    .with_context(resuming)?;
    let (outcome, cancelled) = if at_a_wait {
        (
            Outcome::Waiting,
            cancel_waiting_beside(&mut tx, run, at)
                .await
                .with_context(resuming)?,
        )
    } else {
        (Outcome::Working, Vec::new())
    };
    sqlx::query("UPDATE runs SET reason = NULL, ended_at = NULL, outcome = ? WHERE id = ?")
        .bind(outcome.name())
        .bind(run.row()?)
        .execute(&mut *tx)
        .await
        .with_context(resuming)?;
    tx.commit().await.with_context(resuming)?;
    Ok(Ok(cancelled))
}

pub(super) async fn discard(pool: &SqlitePool, run: RunId) -> Result<Result<(), NotFailed>> {
    let discarding = || format!("discarding the run {run}");
    let mut tx = pool.begin_with(WRITING).await.with_context(discarding)?;
    if let Err(not) = failed(&mut *tx, run).await.with_context(discarding)? {
        return Ok(Err(not));
    }
    sqlx::query("UPDATE runs SET discarded = 1 WHERE id = ?")
        .bind(run.row()?)
        .execute(&mut *tx)
        .await
        .with_context(discarding)?;
    tx.commit().await.with_context(discarding)?;
    Ok(Ok(()))
}

pub(super) async fn working(pool: &SqlitePool) -> Result<usize> {
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE outcome = 'working'")
        .fetch_one(pool)
        .await
        .context("counting the working runs")?;
    Ok(usize::try_from(count)?)
}

pub(super) async fn in_flight(pool: &SqlitePool, work_dir: &Path) -> Result<Vec<InFlight>> {
    let reading = || "reading the runs in flight".to_owned();
    let mut tx = pool.begin().await.with_context(reading)?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{SELECT_RUNS} WHERE outcome IN ('working', 'waiting') ORDER BY id"
    )))
    .fetch_all(&mut *tx)
    .await
    .with_context(reading)?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        runs.push(going_on(&mut tx, work_dir, row).await?);
    }
    Ok(runs)
}

pub(super) async fn as_it_goes_on(
    pool: &SqlitePool,
    work_dir: &Path,
    run: RunId,
) -> Result<Option<InFlight>> {
    let reading = || format!("reading the run {run}");
    let mut tx = pool.begin().await.with_context(reading)?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{SELECT_RUNS} WHERE id = ?")))
        .bind(run.row()?)
        .fetch_optional(&mut *tx)
        .await
        .with_context(reading)?;
    match row {
        Some(row) => Ok(Some(going_on(&mut tx, work_dir, &row).await?)),
        None => Ok(None),
    }
}

/// The run of `row`, with what the record keeps beside it for it to go on.
async fn going_on(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    work_dir: &Path,
    row: &SqliteRow,
) -> Result<InFlight> {
    let reading = || "reading what a run goes on from".to_owned();
    let run = recorded(tx, work_dir, row).await?;
    let (clone, taken): (Option<String>, Option<String>) =
        sqlx::query_as("SELECT clone, taken FROM runs WHERE id = ?")
            .bind(run.id.row()?)
            .fetch_one(&mut **tx)
            .await
            .with_context(reading)?;
    let (result, wait_commit): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT result, wait_commit FROM run_stages WHERE run = ? ORDER BY visit DESC LIMIT 1",
    )
    .bind(run.id.row()?)
    .fetch_optional(&mut **tx)
    .await
    .with_context(reading)?
    .unwrap_or_default();
    let result = result
        .map(|text| serde_json::from_str(&text))
        .transpose()
        .context("reading the result of a stage")?;
    let operator_env: String = sqlx::query_scalar(
        "SELECT operator_envs.env FROM run_operator_envs
            JOIN operator_envs ON operator_envs.id = run_operator_envs.env
            WHERE run_operator_envs.run = ?",
    )
    .bind(run.id.row()?)
    .fetch_optional(&mut **tx)
    .await
    .with_context(reading)?
    .with_context(|| {
        format!(
            "the record keeps no operator's settings of the run {}",
            run.id
        )
    })?;
    let operator_env = serde_json::from_str(&operator_env)
        .with_context(|| format!("reading the operator's settings of the run {}", run.id))?;
    InFlight::of(
        run,
        Beside {
            result,
            wait_commit: wait_commit.as_deref().map(CommitId::from),
            clone,
            taken: taken.as_deref().map(CommitId::from),
            operator_env,
        },
    )
}

fn round(row: &SqliteRow) -> Result<NonZeroU32> {
    NonZeroU32::new(u32::try_from(row.try_get::<i64, _>("round")?)?).context("a round is 0")
}

fn started_by(row: &SqliteRow) -> Result<Option<StartedBy>> {
    let event = row.try_get::<Option<&str>, _>("event")?;
    let entry = row.try_get::<Option<i64>, _>("entry")?;
    Ok(match (event, entry) {
        (Some(event), Some(entry)) => Some(StartedBy {
            event: serde_json::from_str(event).context("reading what started a run")?,
            entry: NonZeroU32::new(u32::try_from(entry)?).context("an entry of `on` is 0")?,
        }),
        _ => None,
    })
}

pub(super) async fn wait_event(
    pool: &SqlitePool,
    item: Option<Number>,
    at: Timestamp,
    event: &serde_json::Value,
) -> Result<WaitingEventId> {
    sqlx::query_scalar("INSERT INTO waiting_events (item, at, event) VALUES (?, ?, ?) RETURNING id")
        .bind(item.map(number_row).transpose()?)
        .bind(time_text(at))
        .bind(json(event)?)
        .fetch_one(pool)
        .await
        .map(WaitingEventId)
        .context("keeping an event that waits")
}

pub(super) async fn waiting_events(pool: &SqlitePool) -> Result<Vec<WaitingEvent>> {
    sqlx::query("SELECT id, item, at, event FROM waiting_events ORDER BY at, id")
        .fetch_all(pool)
        .await
        .context("reading the events that wait")?
        .iter()
        .map(|row| {
            Ok(WaitingEvent {
                id: WaitingEventId(row.try_get("id")?),
                item: number_of(row.try_get("item")?)?,
                at: parse_time(row.try_get("at")?)?,
                event: serde_json::from_str(row.try_get("event")?)?,
            })
        })
        .collect()
}

pub(super) async fn event_handled(pool: &SqlitePool, id: WaitingEventId) -> Result<()> {
    sqlx::query("DELETE FROM waiting_events WHERE id = ?")
        .bind(id.0)
        .execute(pool)
        .await
        .context("forgetting an event that waited")?;
    Ok(())
}

pub(super) async fn schedule_ran(pool: &SqlitePool, schedule: &str, at: Timestamp) -> Result<()> {
    sqlx::query(
        "INSERT INTO schedules (schedule, last) VALUES (?, ?)
            ON CONFLICT (schedule) DO UPDATE SET last = excluded.last",
    )
    .bind(schedule)
    .bind(time_text(at))
    .execute(pool)
    .await
    .context("recording a schedule's last time")?;
    Ok(())
}

pub(super) async fn schedules(pool: &SqlitePool) -> Result<BTreeMap<String, Timestamp>> {
    sqlx::query_as::<_, (String, String)>("SELECT schedule, last FROM schedules")
        .fetch_all(pool)
        .await
        .context("reading the schedules' last times")?
        .into_iter()
        .map(|(schedule, last)| Ok((schedule, parse_time(&last)?)))
        .collect()
}

pub(super) async fn stages(pool: &SqlitePool) -> Result<Vec<String>> {
    sqlx::query_scalar("SELECT DISTINCT stage FROM run_stages ORDER BY stage")
        .fetch_all(pool)
        .await
        .context("reading the stages that runs went through")
}

/// A run's row.
const SELECT_RUNS: &str = "SELECT id, started_at, event, entry, item, item_at_start, pull, branch, files, \
    outcome, discarded, ended_at, reason FROM runs";

/// Adds to `query` the conditions of `wanted`, after a `WHERE`.
fn narrow(query: &mut QueryBuilder<Sqlite>, wanted: &Query) -> Result<()> {
    query.push(" WHERE 1");
    if let Some(item) = wanted.item {
        let item = number_row(item)?;
        query.push(" AND (item = ");
        query.push_bind(item);
        query.push(" OR pull = ");
        query.push_bind(item);
        query.push(")");
    }
    if let Some(stage) = &wanted.stage {
        query.push(
            " AND EXISTS (SELECT 1 FROM run_stages WHERE run_stages.run = runs.id AND stage = ",
        );
        query.push_bind(stage.clone());
        query.push(")");
    }
    if let Some(since) = wanted.since {
        query.push(" AND started_at >= ");
        query.push_bind(time_text(since));
    }
    Ok(())
}

pub(super) async fn list(
    pool: &SqlitePool,
    work_dir: &Path,
    wanted: &Query,
) -> Result<(Vec<Recorded>, usize)> {
    let reading = || "reading the runs".to_owned();
    let mut tx = pool.begin().await.with_context(reading)?;
    let mut counting = QueryBuilder::new("SELECT count(*) FROM runs");
    narrow(&mut counting, wanted)?;
    let all: i64 = counting
        .build_query_scalar()
        .fetch_one(&mut *tx)
        .await
        .with_context(reading)?;
    let mut selecting = QueryBuilder::new(SELECT_RUNS);
    narrow(&mut selecting, wanted)?;
    selecting.push(" ORDER BY started_at DESC, id DESC");
    if let Some(limit) = wanted.limit {
        selecting.push(" LIMIT ");
        selecting.push_bind(i64::try_from(limit).unwrap_or(i64::MAX));
    }
    let rows = selecting
        .build()
        .fetch_all(&mut *tx)
        .await
        .with_context(reading)?;
    let mut runs = Vec::with_capacity(rows.len());
    for row in &rows {
        runs.push(recorded(&mut tx, work_dir, row).await?);
    }
    let left_out = usize::try_from(all)?.saturating_sub(runs.len());
    Ok((runs, left_out))
}

pub(super) async fn get(pool: &SqlitePool, work_dir: &Path, id: RunId) -> Result<Option<Recorded>> {
    let reading = || format!("reading the run {id}");
    let mut tx = pool.begin().await.with_context(reading)?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!("{SELECT_RUNS} WHERE id = ?")))
        .bind(id.row()?)
        .fetch_optional(&mut *tx)
        .await
        .with_context(reading)?;
    match row {
        Some(row) => Ok(Some(
            recorded(&mut tx, work_dir, &row)
                .await
                .with_context(reading)?,
        )),
        None => Ok(None),
    }
}

/// The input run `id` recorded, `None` when it recorded none or is not
/// kept.
pub(super) async fn read_input(pool: &SqlitePool, id: RunId) -> Result<Option<Input>> {
    let input: Option<String> = sqlx::query_scalar("SELECT input FROM run_inputs WHERE run = ?")
        .bind(id.row()?)
        .fetch_optional(pool)
        .await
        .with_context(|| format!("reading the input of {id}"))?;
    input
        .map(|input| serde_json::from_str(&input))
        .transpose()
        .with_context(|| format!("reading the input of {id}"))
}

/// Records `input` as what run `id` was given at its start, or as the
/// stage of `visit` started.
pub(super) async fn record_input(
    pool: &SqlitePool,
    id: RunId,
    visit: Option<Visit>,
    input: &Input,
) -> Result<()> {
    let recording = || format!("recording the input of {id}");
    let text = serde_json::to_string(input).with_context(recording)?;
    let query = match visit {
        None => sqlx::query("INSERT OR REPLACE INTO run_inputs (run, input) VALUES (?, ?)")
            .bind(id.row()?)
            .bind(text),
        Some(visit) => sqlx::query(
            "INSERT OR REPLACE INTO run_stage_inputs (run, visit, input) VALUES (?, ?, ?)",
        )
        .bind(id.row()?)
        .bind(i64::from(visit.get()))
        .bind(text),
    };
    query.execute(pool).await.with_context(recording)?;
    Ok(())
}

/// The input run `id` recorded as the stage of `visit` started, `None` when
/// it recorded none.
pub(super) async fn read_stage_input(
    pool: &SqlitePool,
    id: RunId,
    visit: Visit,
) -> Result<Option<Input>> {
    let reading = || format!("reading the input of {id}'s stage {visit:?}");
    let input: Option<String> =
        sqlx::query_scalar("SELECT input FROM run_stage_inputs WHERE run = ? AND visit = ?")
            .bind(id.row()?)
            .bind(i64::from(visit.get()))
            .fetch_optional(pool)
            .await
            .with_context(reading)?;
    input
        .map(|input| serde_json::from_str(&input))
        .transpose()
        .with_context(reading)
}

/// The run of `row`, with its stages and sessions, read on `conn`.
async fn recorded(
    conn: &mut sqlx::SqliteConnection,
    work_dir: &Path,
    row: &SqliteRow,
) -> Result<Recorded> {
    let id = RunId::of_row(row.try_get("id")?)?;
    let mut outputs: BTreeMap<i64, Vec<Output>> = BTreeMap::new();
    for output in
        sqlx::query("SELECT visit, kind, number FROM run_outputs WHERE run = ? ORDER BY visit, seq")
            .bind(id.row()?)
            .fetch_all(&mut *conn)
            .await?
    {
        let made = output_of_columns(
            output.try_get("kind")?,
            u64::try_from(output.try_get::<i64, _>("number")?)?,
        )?;
        outputs
            .entry(output.try_get("visit")?)
            .or_default()
            .push(made);
    }
    let stage_rows = sqlx::query(
        "SELECT visit, stage, round, wait, outcome, started_at, ended_at, cost, session
            FROM run_stages WHERE run = ? ORDER BY visit",
    )
    .bind(id.row()?)
    .fetch_all(&mut *conn)
    .await?;
    let latest = stage_rows.last();
    let working: Option<i64> = match latest {
        Some(visit) if visit.try_get::<Option<&str>, _>("ended_at")?.is_none() => {
            visit.try_get("session")?
        }
        _ => None,
    };
    let stages = stage_rows
        .iter()
        .map(|stage| {
            Ok(StageVisit {
                stage: stage.try_get("stage")?,
                round: round(stage)?,
                wait: stage.try_get("wait")?,
                outcome: stage.try_get("outcome")?,
                outputs: outputs
                    .remove(&stage.try_get::<i64, _>("visit")?)
                    .unwrap_or_default(),
                started_at: parse_time(stage.try_get("started_at")?)?,
                ended_at: stage
                    .try_get::<Option<&str>, _>("ended_at")?
                    .map(parse_time)
                    .transpose()?,
                cost: stage
                    .try_get::<Option<&str>, _>("cost")?
                    .map(serde_json::from_str)
                    .transpose()?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let session_rows =
        sqlx::query("SELECT seq, dir, ran, cost, worker FROM sessions WHERE run = ? ORDER BY seq")
            .bind(id.row()?)
            .fetch_all(&mut *conn)
            .await?;
    let seqs = session_rows
        .iter()
        .map(|session| session.try_get::<i64, _>("seq"))
        .collect::<Result<Vec<_>, _>>()?;
    let working_at = working
        .and_then(|seq| seqs.iter().position(|&each| each == seq))
        .map(|i| i + 1);
    let sessions = session_rows
        .iter()
        .map(|session| session_entry(session, work_dir))
        .collect::<Result<Vec<_>>>()?;
    Ok(Recorded {
        id,
        started_at: parse_time(row.try_get("started_at")?)?,
        started_by: started_by(row)?,
        item: number_of(row.try_get("item")?)?,
        at_start: row
            .try_get::<Option<&str>, _>("item_at_start")?
            .map(at_start_of)
            .transpose()?,
        pull: number_of(row.try_get("pull")?)?,
        branch: row.try_get("branch")?,
        files: row.try_get::<Option<i64>, _>("files")?.map(FilesId),
        state: State::of_parts(
            Outcome::parse(row.try_get("outcome")?)?,
            row.try_get::<Option<&str>, _>("ended_at")?
                .map(parse_time)
                .transpose()?,
            row.try_get("reason")?,
            row.try_get("discarded")?,
            working_at,
        )
        .with_context(|| format!("reading the run {id}"))?,
        stages,
        sessions,
    })
}

fn session_entry(row: &SqliteRow, work_dir: &Path) -> Result<SessionEntry> {
    let dir = work_dir.join(PathBuf::from(row.try_get::<&str, _>("dir")?));
    let ran = row
        .try_get::<Option<&str>, _>("ran")?
        .map(serde_json::from_str::<Ran>)
        .transpose()
        .with_context(|| format!("reading what the session in {} ran with", dir.display()))?;
    let cost = row
        .try_get::<Option<&str>, _>("cost")?
        .map(serde_json::from_str::<SessionCost>)
        .transpose()
        .with_context(|| format!("reading what the session in {} cost", dir.display()))?;
    let kept = ran.map(|ran| SessionKept { ran, cost });
    Ok(SessionEntry {
        dir,
        worker: row.try_get("worker")?,
        kept,
    })
}

pub(super) async fn output_ended(pool: &SqlitePool, key: &OutputKey, end: &End) -> Result<()> {
    sqlx::query(
        "INSERT INTO run_output_ends (run, visit, output, end) VALUES (?, ?, ?, ?)
            ON CONFLICT (run, visit, output) DO UPDATE SET end = excluded.end",
    )
    .bind(key.run.row()?)
    .bind(i64::from(key.visit.get()))
    .bind(i64::from(key.output))
    .bind(serde_json::to_string(end)?)
    .execute(pool)
    .await
    .with_context(|| format!("recording the end of an output of the run {}", key.run))?;
    Ok(())
}

pub(super) async fn ends(pool: &SqlitePool, run: RunId) -> Result<BTreeMap<OutputKey, End>> {
    sqlx::query("SELECT visit, output, end FROM run_output_ends WHERE run = ?")
        .bind(run.row()?)
        .fetch_all(pool)
        .await
        .with_context(|| format!("reading the ends of the outputs of the run {run}"))?
        .iter()
        .map(|row| {
            let visit = u32::try_from(row.try_get::<i64, _>("visit")?)?;
            let key = OutputKey {
                run,
                visit: Visit::new(visit).context("an output of no visit")?,
                output: u32::try_from(row.try_get::<i64, _>("output")?)?,
            };
            Ok((key, serde_json::from_str(row.try_get("end")?)?))
        })
        .collect()
}

pub(super) async fn clear_ends(
    pool: &SqlitePool,
    run: RunId,
    visit: Visit,
    outputs: &[u32],
) -> Result<()> {
    for output in outputs {
        sqlx::query("DELETE FROM run_output_ends WHERE run = ? AND visit = ? AND output = ?")
            .bind(run.row()?)
            .bind(i64::from(visit.get()))
            .bind(i64::from(*output))
            .execute(pool)
            .await
            .with_context(|| format!("clearing the ends of outputs of the run {run}"))?;
    }
    Ok(())
}

pub(super) async fn forget_write(pool: &SqlitePool, key: &WriteKey) -> Result<()> {
    let [run, visit, output, write] = key_columns(key)?;
    sqlx::query("DELETE FROM run_writes WHERE run = ? AND visit = ? AND output = ? AND write = ?")
        .bind(run)
        .bind(visit)
        .bind(output)
        .bind(write)
        .execute(pool)
        .await
        .with_context(|| format!("forgetting a write of the run {}", key.run))?;
    Ok(())
}
