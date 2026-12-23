//! The rows that keep the work directory's runs in its database: a run in
//! `runs`, the stages it came to in `run_stages` with what their outputs
//! made in `run_outputs`, the journal of its writes in `run_writes`, its
//! sessions in `sessions`, the files it started from in `run_files` and its
//! input in `run_inputs`; beside them, the events that wait in
//! `waiting_events` and each schedule's last time in `schedules`.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row as _, Sqlite, SqliteExecutor, SqlitePool};

use super::{
    AfterFailing, Arrived, AtStart, Begin, Beside, CameToWait, End, Files, FilesId, InFlight,
    Journalled, Next, NotFailed, NotResuming, NumberedSession, Outcome, Output, OutputKey, Query,
    Ran, Recorded, RunId, SessionEntry, SessionNumber, StageSession, StageVisit, StageVisits,
    Standing, StartedBy, StartedItem, State, Visit, VisitKind, WaitingEvent, WaitingEventId,
    WorkerSession, WriteKey,
};
use crate::cost::{Figures, Money, SessionCost};
use crate::database::{parse_time, time_text};
use crate::domain::{Number, Timestamp};
use crate::engine::{self, LimitCounts, Limits, Moved};
use crate::git::CommitId;
use crate::harness::HarnessKind;
use crate::input::Input;
use crate::pipeline::{EntryKey, StageName};
use crate::session::{Earlier, EarlierFrom, FreshReason, SessionOrigin};
use crate::work_settings::Model;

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
/// or the time it closed.
fn at_start_text(at_start: AtStart) -> String {
    match at_start {
        AtStart::Open => "open".to_owned(),
        AtStart::Closed { at } => time_text(at),
    }
}

fn at_start_of(text: &str) -> Result<AtStart> {
    Ok(match text {
        "open" => AtStart::Open,
        at => AtStart::Closed {
            at: parse_time(at).context("reading how a run's item stood at its start")?,
        },
    })
}

pub(super) async fn begin(pool: &SqlitePool, begin: &Begin) -> Result<RunId> {
    let recording = || "recording a run that begins".to_owned();
    let mut tx = pool.begin_with(WRITING).await.with_context(recording)?;
    let env = keep_operator_env(&mut tx, &begin.operator_env)
        .await
        .with_context(recording)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO runs (started_at, event, entry, entry_key, item, item_at_start, pull,
                branch, files, operator_env, outcome)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'working')
            RETURNING id",
    )
    .bind(time_text(begin.at))
    .bind(json(&begin.started_by.event)?)
    .bind(i64::from(begin.started_by.entry.get()))
    .bind(begin.entry_key.as_ref().map(EntryKey::as_str))
    .bind(begin.item.map(|item| number_row(item.number)).transpose()?)
    .bind(begin.item.map(|item| at_start_text(item.at_start)))
    .bind(begin.pull.map(number_row).transpose()?)
    .bind(&begin.branch)
    .bind(begin.files.0)
    .bind(env)
    .fetch_one(&mut *tx)
    .await
    .with_context(recording)?;
    tx.commit().await.with_context(recording)?;
    RunId::of_row(id)
}

/// Keeps `env` in `operator_envs` through `conn`, once whatever how many
/// runs start with it, and gives its ID, which a run's row refers to; fails
/// where the database does.
pub(crate) async fn keep_operator_env(
    conn: &mut sqlx::SqliteConnection,
    env: &crate::session_env::OperatorEnv,
) -> Result<i64> {
    let text = json(env)?;
    let hash = hex::encode(Sha256::digest(text.as_bytes()));
    sqlx::query(
        "INSERT INTO operator_envs (hash, env) VALUES (?, ?) ON CONFLICT (hash) DO NOTHING",
    )
    .bind(&hash)
    .bind(&text)
    .execute(&mut *conn)
    .await?;
    Ok(
        sqlx::query_scalar("SELECT id FROM operator_envs WHERE hash = ?")
            .bind(&hash)
            .fetch_one(&mut *conn)
            .await?,
    )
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

pub(super) async fn arrive(
    pool: &SqlitePool,
    run: RunId,
    moved: &Moved,
    to: &engine::Position,
    at: Timestamp,
) -> Result<Arrived> {
    let recording = || format!("recording the stage of the run {run}");
    let mut tx = pool.begin_with(WRITING).await.with_context(recording)?;
    let arrived = come_to(&mut tx, run, moved, to, &Standing::Working, at)
        .await
        .with_context(recording)?;
    tx.commit().await.with_context(recording)?;
    Ok(arrived)
}

pub(super) async fn come_to_wait(
    pool: &SqlitePool,
    run: RunId,
    moved: &Moved,
    to: &engine::Position,
    commit: &CommitId,
    at: Timestamp,
) -> Result<CameToWait> {
    let recording = || format!("recording that the run {run} comes to a wait");
    let mut tx = pool.begin_with(WRITING).await.with_context(recording)?;
    let cancelled = cancel_waiting_beside(&mut tx, run, at)
        .await
        .with_context(recording)?;
    let arrived = come_to(
        &mut tx,
        run,
        moved,
        to,
        &Standing::Waiting(commit.clone()),
        at,
    )
    .await
    .with_context(recording)?;
    tx.commit().await.with_context(recording)?;
    Ok(CameToWait { arrived, cancelled })
}

/// The kind of a visit, as the column `kind` of `run_stages` keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Agent,
    Wait,
    Group,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Agent => "agent",
            Kind::Wait => "wait",
            Kind::Group => "group",
        }
    }

    fn parse(name: &str) -> Result<Kind> {
        [Kind::Agent, Kind::Wait, Kind::Group]
            .into_iter()
            .find(|kind| kind.name() == name)
            .with_context(|| format!("{name:?} is no kind of stage"))
    }
}

/// Records, in `tx`, that run `run`, in flight, came by `moved` to `to` at
/// `at`, standing there as `standing`. It gives the visits of the stage and
/// of the groups it entered.
async fn come_to(
    tx: &mut sqlx::SqliteConnection,
    run: RunId,
    moved: &Moved,
    to: &engine::Position,
    standing: &Standing,
    at: Timestamp,
) -> Result<Arrived> {
    in_flight_or_fail(&mut *tx, run).await?;
    let mut open: Vec<(i64, String)> = sqlx::query_as(
        "SELECT visit, stage FROM run_stages
            WHERE run = ? AND kind = 'group' AND ended_at IS NULL ORDER BY visit",
    )
    .bind(run.row()?)
    .fetch_all(&mut *tx)
    .await?;
    let left = open.len().checked_sub(moved.ends).with_context(|| {
        format!(
            "the run ends {} groups and is in {}",
            moved.ends,
            open.len()
        )
    })?;
    let ended: Vec<i64> = open
        .split_off(left)
        .into_iter()
        .map(|(visit, _)| visit)
        .collect();
    if !ended.is_empty() {
        end_groups(&mut *tx, run, &ended, at).await?;
    }
    let frames = to.frames.as_slice();
    let names = open
        .iter()
        .map(|(_, stage)| stage.as_str())
        .chain(moved.enters.iter().map(|frame| frame.group.as_str()));
    anyhow::ensure!(
        names.eq(frames.iter().map(|frame| frame.group.as_str())),
        "the groups open around `{}` are not {:?}",
        to.stage,
        frames
    );
    let round_at = |depth: usize| {
        depth
            .checked_sub(1)
            .and_then(|outer| frames.get(outer))
            .map_or(NonZeroU32::MIN, |frame| frame.round)
    };
    let mut entered = Vec::with_capacity(moved.enters.len());
    for frame in &moved.enters {
        let row = VisitRow {
            parent: open.last().map(|(visit, _)| *visit),
            stage: frame.group.as_str(),
            round: round_at(open.len()),
            kind: Kind::Group,
            wait_commit: None,
        };
        let visit = insert_visit(&mut *tx, run, &row, at).await?;
        open.push((visit, frame.group.to_string()));
        entered.push(visit_of(visit)?);
    }
    let (outcome, kind, wait_commit) = match standing {
        Standing::Working => (Outcome::Working, Kind::Agent, None),
        Standing::Waiting(commit) => (Outcome::Waiting, Kind::Wait, Some(commit.as_str())),
    };
    let row = VisitRow {
        parent: open.last().map(|(visit, _)| *visit),
        stage: to.stage.as_str(),
        round: round_at(open.len()),
        kind,
        wait_commit,
    };
    let visit = insert_visit(&mut *tx, run, &row, at).await?;
    sqlx::query("UPDATE runs SET outcome = ? WHERE id = ?")
        .bind(outcome.name())
        .bind(run.row()?)
        .execute(&mut *tx)
        .await?;
    Ok(Arrived {
        visit: visit_of(visit)?,
        entered,
    })
}

/// A visit as a row of `run_stages` begins it.
struct VisitRow<'a> {
    /// The visit of the group around it.
    parent: Option<i64>,
    stage: &'a str,
    round: NonZeroU32,
    kind: Kind,
    wait_commit: Option<&'a str>,
}

/// Inserts, through `conn`, `row` as run `run`'s next visit, begun at `at`,
/// and gives its number.
async fn insert_visit(
    conn: &mut sqlx::SqliteConnection,
    run: RunId,
    row: &VisitRow<'_>,
    at: Timestamp,
) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "INSERT INTO run_stages (run, visit, parent, stage, round, kind, wait_commit, started_at)
            SELECT ?1, COALESCE(MAX(visit), 0) + 1, ?2, ?3, ?4, ?5, ?6, ?7
            FROM run_stages WHERE run = ?1
            RETURNING visit",
    )
    .bind(run.row()?)
    .bind(row.parent)
    .bind(row.stage)
    .bind(i64::from(row.round.get()))
    .bind(row.kind.name())
    .bind(row.wait_commit)
    .bind(time_text(at))
    .fetch_one(conn)
    .await?)
}

fn visit_of(visit: i64) -> Result<Visit> {
    u32::try_from(visit)
        .ok()
        .and_then(Visit::new)
        .with_context(|| format!("{visit} is no stage's visit"))
}

/// Ends, through `conn`, the visits `groups` of run `run` at `at`, with the
/// outcome of its last visit to an agent stage or a wait, the stage that
/// ended them.
async fn end_groups(
    conn: &mut sqlx::SqliteConnection,
    run: RunId,
    groups: &[i64],
    at: Timestamp,
) -> Result<()> {
    let outcome: Option<String> = sqlx::query_scalar(
        "SELECT outcome FROM run_stages WHERE run = ? AND kind <> 'group'
            ORDER BY visit DESC LIMIT 1",
    )
    .bind(run.row()?)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    for group in groups {
        sqlx::query("UPDATE run_stages SET outcome = ?, ended_at = ? WHERE run = ? AND visit = ?")
            .bind(&outcome)
            .bind(time_text(at))
            .bind(run.row()?)
            .bind(group)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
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
        sqlx::query(
            "UPDATE run_stages SET ended_at = ?
                WHERE run = ? AND ended_at IS NULL AND kind <> 'group'",
        )
        .bind(time_text(at))
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    cancelled.into_iter().map(RunId::of_row).collect()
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
    let origin = OriginColumns::of(&session.origin)?;
    let kept = sqlx::query(
        "UPDATE sessions SET dir = ?, ran = ?, cost = ?, worker = ?, harness = ?, counted = ?,
                goes_on = MAX(goes_on, ?), continues_run = ?, continues_seq = ?,
                fresh_reason = ?
            WHERE run = ? AND seq = ?",
    )
    .bind(relative(work_dir, &session.record)?)
    .bind(json(&session.ran)?)
    .bind(json(&session.cost)?)
    .bind(&session.worker)
    .bind(&session.harness)
    .bind(session.counted.as_secs_f64())
    .bind(i64::from(next == Next::GoesOnInIt))
    .bind(origin.continues_run)
    .bind(origin.continues_seq)
    .bind(origin.fresh_reason)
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
    let origin = OriginColumns::of(&session.origin)?;
    let seq = sqlx::query_scalar(
        "INSERT INTO sessions (run, seq, dir, ran, cost, worker, harness, counted, goes_on,
                continues_run, continues_seq, fresh_reason)
            SELECT ?1, COALESCE(MAX(seq) + 1, 0), ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10
                FROM sessions WHERE run = ?1
            RETURNING seq",
    )
    .bind(run.row()?)
    .bind(relative(work_dir, &session.record)?)
    .bind(json(&session.ran)?)
    .bind(json(&session.cost)?)
    .bind(&session.worker)
    .bind(&session.harness)
    .bind(session.counted.as_secs_f64())
    .bind(origin.continues_run)
    .bind(origin.continues_seq)
    .bind(origin.fresh_reason)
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

/// A query of each session's columns, as `sessions` holds them, with
/// those of the session it continues as `continued_dir`, `continued_ran`
/// and `continued_last_worked_at`, narrowed by the clauses `$rest`.
macro_rules! with_origins {
    ($rest:literal) => {
        concat!(
            "SELECT sessions.seq, sessions.dir, sessions.ran, sessions.cost,
                sessions.worker, sessions.harness, sessions.counted, sessions.continues_run,
                sessions.continues_seq, sessions.fresh_reason,
                continued.dir AS continued_dir, continued.ran AS continued_ran,
                continued.last_worked_at AS continued_last_worked_at
            FROM sessions
                LEFT JOIN sessions AS continued ON continued.run = sessions.continues_run
                    AND continued.seq = sessions.continues_seq ",
            $rest
        )
    };
}

pub(super) async fn session(
    pool: &SqlitePool,
    work_dir: &Path,
    run: RunId,
    worker: &str,
) -> Result<Option<NumberedSession>> {
    let Some(row) = sqlx::query(with_origins!(
        "WHERE sessions.run = ? AND sessions.worker = ? AND sessions.goes_on
            ORDER BY sessions.seq DESC LIMIT 1"
    ))
    .bind(run.row()?)
    .bind(worker)
    .fetch_optional(pool)
    .await
    .with_context(|| format!("reading the session of {worker} in the run {run}"))?
    else {
        return Ok(None);
    };
    let entry = session_entry(&row, work_dir)?;
    let session = WorkerSession {
        worker: entry.worker,
        harness: row.try_get("harness")?,
        record: entry.dir,
        counted: Duration::try_from_secs_f64(row.try_get("counted")?)?,
        ran: entry.ran,
        cost: entry.cost,
        origin: origin_of(&row, work_dir)?,
    };
    Ok(Some(NumberedSession {
        number: SessionNumber(row.try_get("seq")?),
        session,
    }))
}

/// Where a session starts from, as the columns of `sessions` keep it.
struct OriginColumns {
    continues_run: Option<i64>,
    continues_seq: Option<i64>,
    fresh_reason: Option<String>,
}

impl OriginColumns {
    /// The columns of `origin`.
    ///
    /// # Errors
    ///
    /// When `origin` names a run beyond what the database keeps.
    fn of(origin: &SessionOrigin) -> Result<OriginColumns> {
        Ok(match origin {
            SessionOrigin::Continues(Earlier {
                from: EarlierFrom::Run { session, .. },
                ..
            }) => OriginColumns {
                continues_run: Some(session.run.row()?),
                continues_seq: Some(session.number.0),
                fresh_reason: None,
            },
            SessionOrigin::Continues(Earlier {
                from: EarlierFrom::Task,
                ..
            })
            | SessionOrigin::Fresh(None) => OriginColumns {
                continues_run: None,
                continues_seq: None,
                fresh_reason: None,
            },
            SessionOrigin::Fresh(Some(reason)) => OriginColumns {
                continues_run: None,
                continues_seq: None,
                fresh_reason: Some(json(&ReasonRow::of(reason))?),
            },
        })
    }
}

/// Why a session started fresh, as `sessions.fresh_reason` keeps it.
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "reason")]
enum ReasonRow {
    OtherHarness { run: RunId, harness: HarnessKind },
    Stale { run: RunId, days: i64 },
    CannotContinue { run: RunId, error: String },
}

impl ReasonRow {
    fn of(reason: &FreshReason) -> ReasonRow {
        match reason {
            FreshReason::OtherHarness { run, harness } => ReasonRow::OtherHarness {
                run: *run,
                harness: *harness,
            },
            FreshReason::Stale { run, after } => ReasonRow::Stale {
                run: *run,
                days: after.num_days(),
            },
            FreshReason::CannotContinue { run, error } => ReasonRow::CannotContinue {
                run: *run,
                error: error.clone(),
            },
        }
    }

    fn reason(self) -> FreshReason {
        match self {
            ReasonRow::OtherHarness { run, harness } => FreshReason::OtherHarness { run, harness },
            ReasonRow::Stale { run, days } => FreshReason::Stale {
                run,
                after: chrono::TimeDelta::days(days),
            },
            ReasonRow::CannotContinue { run, error } => FreshReason::CannotContinue { run, error },
        }
    }
}

/// Where the session of `row`, as [`with_origins`] reads it, started from.
fn origin_of(row: &SqliteRow, work_dir: &Path) -> Result<SessionOrigin> {
    if let Some(run) = row.try_get::<Option<i64>, _>("continues_run")? {
        return Ok(SessionOrigin::Continues(continued(row, run, work_dir)?));
    }
    let reason = row
        .try_get::<Option<&str>, _>("fresh_reason")?
        .map(serde_json::from_str::<ReasonRow>)
        .transpose()
        .context("reading why a session started fresh")?;
    Ok(SessionOrigin::Fresh(reason.map(ReasonRow::reason)))
}

/// The session that the session of `row`, as [`with_origins`] reads it,
/// continues: the session of the run `run` that `continues_run` names.
fn continued(row: &SqliteRow, run: i64, work_dir: &Path) -> Result<Earlier> {
    earlier_of(
        RunId::of_row(run)?,
        SessionNumber(row.try_get("continues_seq")?),
        row.try_get("continued_dir")?,
        row.try_get("continued_ran")?,
        row.try_get("continued_last_worked_at")?,
        work_dir,
    )
}

/// The session `number` of `run`, kept in `dir` and run with `ran`, which
/// last worked at `last_worked`, as a later session continues it.
fn earlier_of(
    run: RunId,
    number: SessionNumber,
    dir: &str,
    ran: &str,
    last_worked: Option<&str>,
    work_dir: &Path,
) -> Result<Earlier> {
    let reading = || format!("reading the session {} of the run {run}", number.0);
    let ran = serde_json::from_str::<Ran>(ran).with_context(reading)?;
    let harness = Model::new(&ran.model)
        .map_err(anyhow::Error::msg)
        .with_context(reading)?
        .harness();
    let last_worked = last_worked
        .map(parse_time)
        .transpose()
        .with_context(reading)?
        .with_context(|| format!("the session {} of the run {run} never worked", number.0))?;
    Ok(Earlier {
        from: EarlierFrom::Run {
            session: super::SessionOf { run, number },
            harness,
            last_worked,
        },
        record: work_dir
            .join(PathBuf::from(dir))
            .join(crate::task::TRANSCRIPT),
    })
}

pub(super) async fn earlier_session(
    pool: &SqlitePool,
    work_dir: &Path,
    item: Number,
    worker: &str,
    before: RunId,
) -> Result<Option<Earlier>> {
    let reading = || format!("reading the earlier session of {worker} on #{}", item.0);
    let Some(row) = sqlx::query(
        "SELECT sessions.run, sessions.seq, sessions.dir, sessions.ran, sessions.last_worked_at
            FROM sessions JOIN runs ON runs.id = sessions.run
            WHERE (runs.item = ?1 OR runs.pull = ?1) AND runs.id < ?2
                AND sessions.worker = ?3 AND sessions.first_turn_at IS NOT NULL
            ORDER BY sessions.first_turn_at DESC, sessions.run DESC, sessions.seq DESC
            LIMIT 1",
    )
    .bind(number_row(item)?)
    .bind(before.row()?)
    .bind(worker)
    .fetch_optional(pool)
    .await
    .with_context(reading)?
    else {
        return Ok(None);
    };
    earlier_of(
        RunId::of_row(row.try_get("run")?)?,
        SessionNumber(row.try_get("seq")?),
        row.try_get("dir")?,
        row.try_get("ran")?,
        row.try_get("last_worked_at")?,
        work_dir,
    )
    .map(Some)
}

pub(super) async fn run_files(pool: &SqlitePool, run: RunId) -> Result<Option<Files>> {
    let id: Option<i64> = sqlx::query_scalar("SELECT files FROM runs WHERE id = ?")
        .bind(run.row()?)
        .fetch_optional(pool)
        .await
        .with_context(|| format!("reading the files of the run {run}"))?;
    match id {
        Some(id) => files(pool, FilesId(id)).await,
        None => Ok(None),
    }
}

pub(super) async fn workers_within(
    pool: &SqlitePool,
    run: RunId,
    stage: &StageName,
) -> Result<Vec<String>> {
    sqlx::query_scalar(
        "WITH RECURSIVE inside (visit) AS (
            SELECT visit FROM run_stages WHERE run = ?1 AND stage = ?2
            UNION
            SELECT run_stages.visit FROM run_stages
                JOIN inside ON run_stages.parent = inside.visit
                WHERE run_stages.run = ?1
        )
        SELECT DISTINCT sessions.worker FROM run_stages
            JOIN inside ON inside.visit = run_stages.visit
            JOIN sessions ON sessions.run = ?1 AND sessions.seq = run_stages.session
            WHERE run_stages.run = ?1
            ORDER BY sessions.worker",
    )
    .bind(run.row()?)
    .bind(stage.as_str())
    .fetch_all(pool)
    .await
    .with_context(|| format!("reading the workers within {stage} in the run {run}"))
}

pub(super) async fn continued_sessions(
    pool: &SqlitePool,
    work_dir: &Path,
    run: RunId,
    from: Visit,
) -> Result<Vec<(String, Earlier)>> {
    let rows = sqlx::query(with_origins!(
        "WHERE sessions.run = ?1 AND sessions.continues_run IS NOT NULL
            AND sessions.seq = (SELECT MAX(run_stages.session) FROM run_stages
                JOIN sessions AS worked ON worked.run = ?1 AND worked.seq = run_stages.session
                WHERE run_stages.run = ?1 AND run_stages.visit >= ?2
                    AND worked.worker = sessions.worker)
            ORDER BY sessions.seq"
    ))
    .bind(run.row()?)
    .bind(i64::from(from.get()))
    .fetch_all(pool)
    .await
    .with_context(|| format!("reading the sessions that the run {run} continued"))?;
    rows.iter()
        .map(|row| {
            let earlier = continued(row, row.try_get("continues_run")?, work_dir)?;
            Ok((row.try_get("worker")?, earlier))
        })
        .collect()
}

pub(super) async fn interrupted_origin(
    pool: &SqlitePool,
    work_dir: &Path,
    run: RunId,
    worker: &str,
) -> Result<Option<SessionOrigin>> {
    let row = sqlx::query(with_origins!(
        "WHERE sessions.run = ? AND sessions.worker = ?
            ORDER BY sessions.seq DESC LIMIT 1"
    ))
    .bind(run.row()?)
    .bind(worker)
    .fetch_optional(pool)
    .await
    .with_context(|| format!("reading where the session of {worker} in the run {run} started"))?;
    row.map(|row| origin_of(&row, work_dir)).transpose()
}

pub(super) async fn turn_started(
    pool: &SqlitePool,
    run: RunId,
    SessionNumber(seq): SessionNumber,
    at: Timestamp,
) -> Result<()> {
    sqlx::query(
        "UPDATE sessions SET first_turn_at = COALESCE(first_turn_at, ?1),
                last_worked_at = MAX(COALESCE(last_worked_at, ?1), ?1)
            WHERE run = ?2 AND seq = ?3",
    )
    .bind(time_text(at))
    .bind(run.row()?)
    .bind(seq)
    .execute(pool)
    .await
    .with_context(|| {
        format!("recording that a turn of the session {seq} of the run {run} started")
    })?;
    Ok(())
}

pub(super) async fn worked(
    pool: &SqlitePool,
    run: RunId,
    SessionNumber(seq): SessionNumber,
    at: Timestamp,
) -> Result<()> {
    sqlx::query(
        "UPDATE sessions SET last_worked_at = MAX(last_worked_at, ?1)
            WHERE run = ?2 AND seq = ?3 AND last_worked_at IS NOT NULL",
    )
    .bind(time_text(at))
    .bind(run.row()?)
    .bind(seq)
    .execute(pool)
    .await
    .with_context(|| format!("recording that the session {seq} of the run {run} worked"))?;
    Ok(())
}

pub(super) async fn turn_cost(
    pool: &SqlitePool,
    run: RunId,
    SessionNumber(seq): SessionNumber,
    ended_at: Timestamp,
    cost: Money,
) -> Result<()> {
    sqlx::query("INSERT INTO turn_costs (run, session, ended_at, micro_usd) VALUES (?, ?, ?, ?)")
        .bind(run.row()?)
        .bind(seq)
        .bind(time_text(ended_at))
        .bind(i64::try_from(cost.micros()).context("a turn's cost past the database's range")?)
        .execute(pool)
        .await
        .with_context(|| {
            format!("recording the cost of a turn of the session {seq} of the run {run}")
        })?;
    Ok(())
}

pub(super) async fn session_turn_costs(
    pool: &SqlitePool,
    run: RunId,
    SessionNumber(seq): SessionNumber,
) -> Result<Money> {
    let micros: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(micro_usd), 0) FROM turn_costs WHERE run = ? AND session = ?",
    )
    .bind(run.row()?)
    .bind(seq)
    .fetch_one(pool)
    .await
    .with_context(|| {
        format!("reading what the turns of the session {seq} of the run {run} cost")
    })?;
    Ok(Money::from_micros(
        u64::try_from(micros).context("a negative sum of the turns' costs")?,
    ))
}

pub(super) async fn cost_between(
    pool: &SqlitePool,
    from: Timestamp,
    to: Timestamp,
) -> Result<Money> {
    let micros: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(micro_usd), 0) FROM turn_costs WHERE ended_at >= ? AND ended_at < ?",
    )
    .bind(time_text(from))
    .bind(time_text(to))
    .fetch_one(pool)
    .await
    .context("reading the cost of the turns that ended in a day")?;
    Ok(Money::from_micros(
        u64::try_from(micros).context("a negative sum of the turns' costs")?,
    ))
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
    if outcome == Outcome::Done {
        let open: Vec<i64> = sqlx::query_scalar(
            "SELECT visit FROM run_stages WHERE run = ? AND kind = 'group' AND ended_at IS NULL",
        )
        .bind(run.row()?)
        .fetch_all(&mut *tx)
        .await
        .with_context(recording)?;
        end_groups(&mut tx, run, &open, at)
            .await
            .with_context(recording)?;
    }
    sqlx::query(
        "UPDATE run_stages SET ended_at = ?
            WHERE run = ? AND ended_at IS NULL AND kind <> 'group'",
    )
    .bind(time_text(at))
    .bind(run.row()?)
    .execute(&mut *tx)
    .await
    .with_context(recording)?;
    tx.commit().await.with_context(recording)
}

/// Since when the failed run `run`, not discarded, is resuming, `None`
/// where it is kept, as asking to resume it, resuming it and discarding it
/// need; or why it is no such run.
async fn failed(
    conn: impl SqliteExecutor<'_>,
    run: RunId,
) -> Result<Result<Option<Timestamp>, NotFailed>> {
    let row: Option<(String, bool, Option<String>)> =
        sqlx::query_as("SELECT outcome, discarded, resuming_since FROM runs WHERE id = ?")
            .bind(run.row()?)
            .fetch_optional(conn)
            .await?;
    let Some((outcome, discarded, since)) = row else {
        return Ok(Err(NotFailed::NoSuchRun));
    };
    if Outcome::parse(&outcome)? != Outcome::Failed {
        return Ok(Err(NotFailed::NotFailed));
    }
    let since = since.as_deref().map(parse_time).transpose()?;
    Ok(match AfterFailing::of_parts(discarded, since)? {
        AfterFailing::Discarded => Err(NotFailed::Discarded),
        AfterFailing::Kept => Ok(None),
        AfterFailing::Resuming { since } => Ok(Some(since)),
    })
}

pub(super) async fn ask_resume(
    pool: &SqlitePool,
    run: RunId,
    at: Timestamp,
) -> Result<Result<Timestamp, NotFailed>> {
    let asking = || format!("recording that a person resumed the run {run}");
    let mut tx = pool.begin_with(WRITING).await.with_context(asking)?;
    let since = match failed(&mut *tx, run).await.with_context(asking)? {
        Err(not) => return Ok(Err(not)),
        Ok(Some(since)) => return Ok(Ok(since)),
        Ok(None) => at,
    };
    sqlx::query("UPDATE runs SET resuming_since = ? WHERE id = ?")
        .bind(time_text(since))
        .bind(run.row()?)
        .execute(&mut *tx)
        .await
        .with_context(asking)?;
    tx.commit().await.with_context(asking)?;
    Ok(Ok(since))
}

pub(super) async fn keep_failed(pool: &SqlitePool, run: RunId) -> Result<()> {
    sqlx::query("UPDATE runs SET resuming_since = NULL WHERE id = ?")
        .bind(run.row()?)
        .execute(pool)
        .await
        .with_context(|| format!("recording that the run {run} is no longer resuming"))?;
    Ok(())
}

pub(super) async fn resuming(pool: &SqlitePool) -> Result<Vec<(RunId, Timestamp)>> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, resuming_since FROM runs WHERE resuming_since IS NOT NULL ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .context("reading the runs that are resuming")?;
    rows.into_iter()
        .map(|(id, since)| Ok((RunId::of_row(id)?, parse_time(&since)?)))
        .collect()
}

pub(super) async fn resume(
    pool: &SqlitePool,
    run: RunId,
    at: Timestamp,
) -> Result<Result<Vec<RunId>, NotResuming>> {
    let resuming = || format!("resuming the run {run}");
    let mut tx = pool.begin_with(WRITING).await.with_context(resuming)?;
    let Ok(Some(_)) = failed(&mut *tx, run).await.with_context(resuming)? else {
        return Ok(Err(NotResuming));
    };
    let at_a_wait: bool = sqlx::query_scalar(
        "SELECT COALESCE((SELECT kind = 'wait' FROM run_stages
            WHERE run = ? AND kind <> 'group' ORDER BY visit DESC LIMIT 1), 0)",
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
    sqlx::query(
        "UPDATE runs SET reason = NULL, ended_at = NULL, resuming_since = NULL, outcome = ?
            WHERE id = ?",
    )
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
    sqlx::query("UPDATE runs SET discarded = 1, resuming_since = NULL WHERE id = ?")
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
    let (files, clone, taken): (i64, Option<String>, Option<String>) =
        sqlx::query_as("SELECT files, clone, taken FROM runs WHERE id = ?")
            .bind(run.id.row()?)
            .fetch_one(&mut **tx)
            .await
            .with_context(reading)?;
    let (result, wait_commit): (Option<String>, Option<String>) = sqlx::query_as(
        "SELECT result, wait_commit FROM run_stages WHERE run = ? AND kind <> 'group'
            ORDER BY visit DESC LIMIT 1",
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
        "SELECT operator_envs.env FROM runs
            JOIN operator_envs ON operator_envs.id = runs.operator_env
            WHERE runs.id = ?",
    )
    .bind(run.id.row()?)
    .fetch_one(&mut **tx)
    .await
    .with_context(reading)?;
    let operator_env = serde_json::from_str(&operator_env)
        .with_context(|| format!("reading the operator's settings of the run {}", run.id))?;
    InFlight::of(
        run,
        Beside {
            files: FilesId(files),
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

fn started_by(row: &SqliteRow) -> Result<StartedBy> {
    Ok(StartedBy {
        event: serde_json::from_str(row.try_get("event")?).context("reading what started a run")?,
        entry: NonZeroU32::new(u32::try_from(row.try_get::<i64, _>("entry")?)?)
            .context("an entry of `on` is 0")?,
    })
}

/// The run's item, with how it stood at the run's start.
fn started_item(row: &SqliteRow) -> Result<Option<StartedItem>> {
    let Some(number) = number_of(row.try_get("item")?)? else {
        return Ok(None);
    };
    Ok(Some(StartedItem {
        number,
        at_start: at_start_of(row.try_get("item_at_start")?)?,
    }))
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

pub(super) async fn limits(pool: &SqlitePool, items: &BTreeSet<Number>) -> Result<Limits> {
    let reading = || "reading what the entries' limits count".to_owned();
    let mut limits = Limits::new();
    for &item in items {
        let row = number_row(item)?;
        let acted: Option<String> =
            sqlx::query_scalar("SELECT at FROM person_actions WHERE item = ?")
                .bind(row)
                .fetch_optional(pool)
                .await
                .with_context(reading)?;
        let runs: Vec<(String, String)> = sqlx::query_as(
            "SELECT entry_key, started_at FROM runs WHERE item = ? AND entry_key IS NOT NULL",
        )
        .bind(row)
        .fetch_all(pool)
        .await
        .with_context(reading)?;
        let refused: Vec<(String, String)> =
            sqlx::query_as("SELECT entry_key, at FROM limit_refusals WHERE item = ?")
                .bind(row)
                .fetch_all(pool)
                .await
                .with_context(reading)?;
        let counts = LimitCounts {
            acted: acted.as_deref().map(parse_time).transpose()?,
            runs: keyed_times(runs)?,
            refused: keyed_times(refused)?,
        };
        if counts != LimitCounts::default() {
            limits.insert(item, counts);
        }
    }
    Ok(limits)
}

/// `rows` of an entry's key and a time, as the database keeps them.
fn keyed_times<T: FromIterator<(EntryKey, Timestamp)>>(rows: Vec<(String, String)>) -> Result<T> {
    rows.into_iter()
        .map(|(key, at)| Ok((EntryKey::from_text(key), parse_time(&at)?)))
        .collect()
}

pub(super) async fn person_acted(pool: &SqlitePool, item: Number, at: Timestamp) -> Result<()> {
    sqlx::query(
        "INSERT INTO person_actions (item, at) VALUES (?, ?)
            ON CONFLICT (item) DO UPDATE SET at = MAX(at, excluded.at)",
    )
    .bind(number_row(item)?)
    .bind(time_text(at))
    .execute(pool)
    .await
    .context("recording that a person acted on an item")?;
    Ok(())
}

pub(super) async fn limit_refused(
    pool: &SqlitePool,
    entry: &EntryKey,
    item: Number,
    at: Timestamp,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO limit_refusals (entry_key, item, at) VALUES (?, ?, ?)
            ON CONFLICT (entry_key, item) DO UPDATE SET at = MAX(at, excluded.at)",
    )
    .bind(entry.as_str())
    .bind(number_row(item)?)
    .bind(time_text(at))
    .execute(pool)
    .await
    .context("recording that an entry's limit refused an event")?;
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
    outcome, discarded, resuming_since, ended_at, reason FROM runs";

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
            " AND EXISTS (SELECT 1 FROM run_stages
                WHERE run_stages.run = runs.id AND stage = ",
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
        "SELECT visit, parent, stage, round, kind, outcome, started_at, ended_at, cost, session
            FROM run_stages WHERE run = ? ORDER BY visit",
    )
    .bind(id.row()?)
    .fetch_all(&mut *conn)
    .await?;
    let working: Option<i64> = match stage_rows.last() {
        Some(visit) if visit.try_get::<Option<&str>, _>("ended_at")?.is_none() => {
            visit.try_get("session")?
        }
        _ => None,
    };
    let mut children: BTreeMap<Option<i64>, Vec<(i64, StageVisit)>> = BTreeMap::new();
    for stage in &stage_rows {
        let visit: i64 = stage.try_get("visit")?;
        let kind = match Kind::parse(stage.try_get("kind")?)? {
            Kind::Agent => VisitKind::Agent {
                outputs: outputs.remove(&visit).unwrap_or_default(),
                cost: stage
                    .try_get::<Option<&str>, _>("cost")?
                    .map(serde_json::from_str)
                    .transpose()?,
            },
            Kind::Wait => VisitKind::Wait,
            Kind::Group => VisitKind::Group {
                stages: StageVisits::default(),
            },
        };
        children.entry(stage.try_get("parent")?).or_default().push((
            visit,
            StageVisit {
                stage: stage.try_get("stage")?,
                round: round(stage)?,
                kind,
                outcome: stage.try_get("outcome")?,
                started_at: parse_time(stage.try_get("started_at")?)?,
                ended_at: stage
                    .try_get::<Option<&str>, _>("ended_at")?
                    .map(parse_time)
                    .transpose()?,
            },
        ));
    }
    let stages = StageVisits(nested(&mut children, None));
    anyhow::ensure!(
        children.is_empty(),
        "the run {id} has visits in no group that it visited"
    );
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
        item: started_item(row)?,
        pull: number_of(row.try_get("pull")?)?,
        branch: row.try_get("branch")?,
        state: State::of_parts(
            Outcome::parse(row.try_get("outcome")?)?,
            row.try_get::<Option<&str>, _>("ended_at")?
                .map(parse_time)
                .transpose()?,
            row.try_get("reason")?,
            AfterFailing::of_parts(
                row.try_get("discarded")?,
                row.try_get::<Option<&str>, _>("resuming_since")?
                    .map(parse_time)
                    .transpose()?,
            )?,
            working_at,
        )
        .with_context(|| format!("reading the run {id}"))?,
        stages,
        sessions,
    })
}

/// The visits of `children` whose group is the visit `parent`, each group's
/// with its own, taken out of `children`.
fn nested(
    children: &mut BTreeMap<Option<i64>, Vec<(i64, StageVisit)>>,
    parent: Option<i64>,
) -> Vec<StageVisit> {
    children
        .remove(&parent)
        .unwrap_or_default()
        .into_iter()
        .map(|(visit, mut stage)| {
            if let VisitKind::Group { stages } = &mut stage.kind {
                *stages = StageVisits(nested(children, Some(visit)));
            }
            stage
        })
        .collect()
}

fn session_entry(row: &SqliteRow, work_dir: &Path) -> Result<SessionEntry> {
    let dir = work_dir.join(PathBuf::from(row.try_get::<&str, _>("dir")?));
    let ran = serde_json::from_str::<Ran>(row.try_get("ran")?)
        .with_context(|| format!("reading what the session in {} ran with", dir.display()))?;
    let cost = serde_json::from_str::<SessionCost>(row.try_get("cost")?)
        .with_context(|| format!("reading what the session in {} cost", dir.display()))?;
    Ok(SessionEntry {
        dir,
        worker: row.try_get("worker")?,
        ran,
        cost,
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

/// When each session of run `id` started, in the order of their numbers:
/// the earliest start of the stage visits that worked in it, `None` for one
/// that none did. The times are compared as [`time_text`] writes them,
/// which orders them as the times are.
pub(super) async fn session_starts(pool: &SqlitePool, id: RunId) -> Result<Vec<Option<Timestamp>>> {
    let rows: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT MIN(run_stages.started_at) FROM sessions
            LEFT JOIN run_stages ON run_stages.run = sessions.run
                AND run_stages.session = sessions.seq
            WHERE sessions.run = ?
            GROUP BY sessions.seq
            ORDER BY sessions.seq",
    )
    .bind(id.row()?)
    .fetch_all(pool)
    .await
    .with_context(|| format!("reading when the sessions of the run {id} started"))?;
    rows.iter()
        .map(|started_at| started_at.as_deref().map(parse_time).transpose())
        .collect()
}
