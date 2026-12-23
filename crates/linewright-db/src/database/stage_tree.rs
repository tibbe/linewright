//! The changes that keep a run's stage visits as a tree: each visit names
//! the visit of the group around it, and a visit is to an agent stage, a
//! wait or a group. The runs that earlier releases kept, in the database
//! and in the trials' outputs, get a visit of each loop that they went
//! through, found by reading the pipeline file that they ran with in the
//! format of those releases. And each input that a run recorded gives the
//! sessions as it started as a list.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use serde_json::{Map, Value};
use sqlx::{Row as _, SqliteConnection};

use super::Migration;

/// The change of the database.
pub(super) const VISITS: Migration = Migration::Rows(visits);

/// The change of the records of the trials' runs in the work directory.
pub(super) const TRIAL_RUNS: Migration = Migration::WorkDir(trial_runs);

/// `run_stages` with the visit of the group around each visit, `parent`,
/// none at the top, and the kind of each, `kind`, in place of `wait`. A
/// group has no session, cost, result or commit, and a visit's group comes
/// before it. Every visit kept so far is at the top, to an agent stage or a
/// wait. `run_stages` is made again, as its columns and CHECK constraints
/// change.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
const TABLE: &str = "CREATE TABLE run_stages_tree (
        run INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        visit INTEGER NOT NULL CHECK (visit > 0),
        parent INTEGER CHECK (parent < visit),
        stage TEXT NOT NULL,
        round INTEGER NOT NULL CHECK (round > 0),
        kind TEXT NOT NULL CHECK (kind IN ('agent', 'wait', 'group')),
        wait_commit TEXT,
        session INTEGER,
        outcome TEXT,
        started_at TEXT NOT NULL,
        ended_at TEXT,
        cost TEXT,
        result TEXT,
        PRIMARY KEY (run, visit),
        FOREIGN KEY (run, parent) REFERENCES run_stages (run, visit) ON DELETE CASCADE,
        CHECK ((kind = 'wait') = (wait_commit IS NOT NULL)),
        CHECK (kind = 'agent' OR session IS NULL),
        CHECK (kind <> 'group' OR (cost IS NULL AND result IS NULL)),
        CHECK (outcome IS NULL OR ended_at IS NOT NULL)
    ) STRICT;
    INSERT INTO run_stages_tree (run, visit, parent, stage, round, kind, wait_commit, session,
            outcome, started_at, ended_at, cost, result)
        SELECT run, visit, NULL, stage, round, CASE wait WHEN 1 THEN 'wait' ELSE 'agent' END,
            wait_commit, session, outcome, started_at, ended_at, cost, result
        FROM run_stages;
    DROP TABLE run_stages;
    ALTER TABLE run_stages_tree RENAME TO run_stages;
    CREATE INDEX run_stages_by_stage ON run_stages (stage, run);
    CREATE INDEX run_stages_of_groups ON run_stages (run, parent);";

/// The tables that name a run's visit beside `run_stages`.
pub(super) const BY_VISIT: [&str; 4] = [
    "run_outputs",
    "run_writes",
    "run_output_ends",
    "run_stage_inputs",
];

/// The file of the pipeline among a run's files.
pub(super) const PIPELINE_FILE: &str = "pipeline.yaml";

fn visits(conn: &mut SqliteConnection) -> BoxFuture<'_, anyhow::Result<()>> {
    Box::pin(async move {
        sqlx::raw_sql(TABLE)
            .execute(&mut *conn)
            .await
            .context("keeping the runs' stage visits as a tree")?;
        let runs: Vec<(i64, String, String, Option<String>)> = sqlx::query_as(
            "SELECT runs.id, run_files.files, runs.outcome, runs.ended_at
                FROM runs JOIN run_files ON run_files.id = runs.files ORDER BY runs.id",
        )
        .fetch_all(&mut *conn)
        .await?;
        for (run, files, outcome, ended_at) in runs {
            nest_run(&mut *conn, run, &files, outcome == "done", ended_at)
                .await
                .with_context(|| format!("giving the run {run} the visits of its loops"))?;
        }
        for table in ["run_inputs", "run_stage_inputs"] {
            sessions_as_lists(&mut *conn, table)
                .await
                .with_context(|| format!("listing the sessions of the inputs in {table}"))?;
        }
        Ok(())
    })
}

/// Gives the run `run`, which ran with `files`, a visit of each loop that
/// it went through, numbering its visits again so that each group's comes
/// before its own, as the other tables that name them do. Where it is
/// `done`, at `ended_at`, a loop that it ended in ends with it.
async fn nest_run(
    conn: &mut SqliteConnection,
    run: i64,
    files: &str,
    done: bool,
    ended_at: Option<String>,
) -> anyhow::Result<()> {
    let files: BTreeMap<String, String> = serde_json::from_str(files)?;
    let loops = files
        .get(PIPELINE_FILE)
        .map(|text| loops_of(text))
        .unwrap_or_default();
    if loops.is_empty() {
        return Ok(());
    }
    let visits = sqlx::query(
        "SELECT visit, stage, outcome, started_at, ended_at FROM run_stages
            WHERE run = ? ORDER BY visit",
    )
    .bind(run)
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|row| {
        Ok(KeptVisit {
            visit: row.try_get("visit")?,
            stage: row.try_get("stage")?,
            outcome: row.try_get("outcome")?,
            started_at: row.try_get("started_at")?,
            ended_at: row.try_get("ended_at")?,
        })
    })
    .collect::<Result<Vec<_>, sqlx::Error>>()?;
    let stages: Vec<&str> = visits.iter().map(|kept| kept.stage.as_str()).collect();
    let segments = segments(&stages, &loops);
    if segments.iter().all(|segment| segment.group.is_none()) {
        return Ok(());
    }
    let mut placed: Vec<(i64, i64, Option<i64>)> = Vec::with_capacity(visits.len());
    let mut groups = vec![];
    let mut next = 0;
    for (i, segment) in segments.iter().enumerate() {
        let parent = segment.group.map(|group| {
            next += 1;
            groups.push((next, group, i));
            next
        });
        for kept in &visits[segment.visits.clone()] {
            next += 1;
            placed.push((kept.visit, next, parent));
        }
    }
    for (old, new, parent) in placed.into_iter().rev() {
        sqlx::query("UPDATE run_stages SET visit = ?, parent = ? WHERE run = ? AND visit = ?")
            .bind(new)
            .bind(parent)
            .bind(run)
            .bind(old)
            .execute(&mut *conn)
            .await?;
        for table in BY_VISIT {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET visit = ? WHERE run = ? AND visit = ?"
            )))
            .bind(new)
            .bind(run)
            .bind(old)
            .execute(&mut *conn)
            .await?;
        }
    }
    for (visit, group, i) in groups {
        let segment = &segments[i];
        let first = &visits[segment.visits.start];
        let last = &visits[segment.visits.end - 1];
        let (outcome, ended) = loop_end(
            last.outcome.as_ref(),
            last.ended_at.as_ref(),
            segments
                .get(i + 1)
                .map(|later| &visits[later.visits.start].started_at),
            done.then_some(ended_at.as_ref()).flatten(),
        );
        sqlx::query(
            "INSERT INTO run_stages (run, visit, parent, stage, round, kind, outcome, started_at,
                    ended_at)
                VALUES (?, ?, NULL, ?, 1, 'group', ?, ?, ?)",
        )
        .bind(run)
        .bind(visit)
        .bind(group)
        .bind(outcome)
        .bind(&first.started_at)
        .bind(ended)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// How the visit of a loop ends whose last visit inside it ended with
/// `outcome` at `last_ended`: where `next` started after it, the loop ended
/// as that visit ended, or as `next` started; where the run ended done at
/// `run_done`, the loop ended then if that visit had not; and else the run
/// is still in it, with no outcome and no end. It gives the loop's outcome
/// and its end.
fn loop_end<O, T>(
    outcome: Option<O>,
    last_ended: Option<T>,
    next: Option<T>,
    run_done: Option<T>,
) -> (Option<O>, Option<T>) {
    let ended = match next {
        Some(next) => Some(last_ended.unwrap_or(next)),
        None => run_done.map(|done| last_ended.unwrap_or(done)),
    };
    (outcome.filter(|_| ended.is_some()), ended)
}

/// A visit as an earlier release kept it.
struct KeptVisit {
    visit: i64,
    stage: String,
    outcome: Option<String>,
    started_at: String,
    ended_at: Option<String>,
}

/// Turns, in `table`, the session of each input, where it has one, into
/// the list of its sessions.
async fn sessions_as_lists(conn: &mut SqliteConnection, table: &str) -> anyhow::Result<()> {
    let inputs: Vec<(i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT rowid, input FROM {table}"
    )))
    .fetch_all(&mut *conn)
    .await?;
    for (row, input) in inputs {
        let mut input: Map<String, Value> = serde_json::from_str(&input)?;
        if input.contains_key("sessions") {
            continue;
        }
        let sessions = match input.remove("session") {
            None | Some(Value::Null) => vec![],
            Some(session) => vec![session],
        };
        input.insert("sessions".to_owned(), Value::Array(sessions));
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE {table} SET input = ? WHERE rowid = ?"
        )))
        .bind(serde_json::to_string(&input)?)
        .bind(row)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// A run of consecutive visits: to the stages of one loop, `group`, or to
/// one stage outside every loop.
#[derive(Debug, PartialEq, Eq)]
struct Segment<'a> {
    group: Option<&'a str>,
    visits: std::ops::Range<usize>,
}

/// The visits to `stages`, in order, as segments: consecutive visits to the
/// stages of one loop of `loops`, which maps each stage of a loop to its
/// loop, make one visit of that loop, as a loop cannot follow itself.
fn segments<'a>(stages: &[&str], loops: &'a BTreeMap<String, String>) -> Vec<Segment<'a>> {
    let mut segments: Vec<Segment<'a>> = vec![];
    for (i, stage) in stages.iter().enumerate() {
        let group = loops.get(*stage).map(String::as_str);
        match segments.last_mut() {
            Some(last) if group.is_some() && last.group == group => last.visits.end = i + 1,
            _ => segments.push(Segment {
                group,
                visits: i..i + 1,
            }),
        }
    }
    segments
}

/// Each stage of a loop of the pipeline file `text`, in the format of the
/// earlier releases, with its loop: each entry of `stages` with `loop` is a
/// loop, and the keys of its own `stages` its stages. Anything else in the
/// file is left unread, and a file that does not read has no loops.
fn loops_of(text: &str) -> BTreeMap<String, String> {
    let Ok(pipeline) = serde_saphyr::from_str::<Value>(text) else {
        return BTreeMap::new();
    };
    let Some(stages) = pipeline.get("stages").and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    stages
        .iter()
        .filter(|(_, stage)| stage.get("loop").is_some())
        .filter_map(|(group, stage)| Some((group, stage.get("stages")?.as_object()?)))
        .flat_map(|(group, own)| own.keys().map(move |inner| (inner.clone(), group.clone())))
        .collect()
}

/// The directory of the benchmark runs under the work directory.
pub(super) const BENCHMARK_RUNS: &str = "benchmark-runs";

/// Brings the record of each trial's run, in its output, to the tree: each
/// visit with its kind, and a visit of each loop that it went through, by
/// the trial's pipeline: its configuration's pipeline file, else the
/// benchmark run's. A record already in that form is left as it is.
fn trial_runs(work_dir: &Path) -> anyhow::Result<()> {
    for benchmark_run in subdirs(&work_dir.join(BENCHMARK_RUNS))? {
        let kept = benchmark_run
            .join(".kept")
            .join("pipeline")
            .join(PIPELINE_FILE);
        for output in trial_outputs(&benchmark_run)? {
            let pipeline = [
                output.join("configuration").join(PIPELINE_FILE),
                kept.clone(),
            ]
            .into_iter()
            .find_map(|path| std::fs::read_to_string(path).ok());
            let loops = pipeline.as_deref().map(loops_of).unwrap_or_default();
            for record in records_in(&output.join("runs"))? {
                trial_run(&record, &loops)
                    .with_context(|| format!("bringing {} to a tree", record.display()))?;
            }
        }
    }
    Ok(())
}

/// Brings the record of a run at `path` to the tree, with `loops`, as
/// [`trial_runs`] says.
fn trial_run(path: &Path, loops: &BTreeMap<String, String>) -> anyhow::Result<()> {
    let mut record: Map<String, Value> = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let Some(Value::Array(visits)) = record.get_mut("stages") else {
        return Ok(());
    };
    if visits.iter().all(|visit| visit.get("kind").is_some()) {
        return Ok(());
    }
    let visits: Vec<Value> = std::mem::take(visits)
        .into_iter()
        .map(with_kind)
        .collect::<anyhow::Result<_>>()?;
    let stages: Vec<&str> = visits
        .iter()
        .map(|visit| visit["stage"].as_str().unwrap_or_default())
        .collect();
    let segments = segments(&stages, loops);
    let done = record.get("outcome").and_then(Value::as_str) == Some("done");
    let run_ended = record.get("ended_at").cloned().unwrap_or(Value::Null);
    let mut tree = vec![];
    for (i, segment) in segments.iter().enumerate() {
        let own = &visits[segment.visits.clone()];
        let Some(group) = segment.group else {
            tree.extend_from_slice(own);
            continue;
        };
        let last = &own[own.len() - 1];
        let given =
            |visit: &'_ Value, key: &str| visit.get(key).filter(|value| !value.is_null()).cloned();
        let (outcome, ended) = loop_end(
            given(last, "outcome"),
            given(last, "ended_at"),
            segments
                .get(i + 1)
                .and_then(|later| given(&visits[later.visits.start], "started_at")),
            done.then(|| run_ended.clone()).filter(|at| !at.is_null()),
        );
        tree.push(serde_json::json!({
            "stage": group,
            "round": 1,
            "kind": "group",
            "stages": own,
            "outcome": outcome,
            "started_at": given(&own[0], "started_at"),
            "ended_at": ended,
        }));
    }
    record.insert("stages".to_owned(), Value::Array(tree));
    linewright_core::records::save(path, &record, "a run's record")
}

/// `visit`, of the earlier form, with its kind in place of `wait`: a wait
/// with nothing of its outputs or cost.
fn with_kind(visit: Value) -> anyhow::Result<Value> {
    let Value::Object(mut visit) = visit else {
        anyhow::bail!("a stage's visit is no object");
    };
    if visit.contains_key("kind") {
        return Ok(Value::Object(visit));
    }
    let wait = visit.remove("wait").and_then(|wait| wait.as_bool()) == Some(true);
    if wait {
        visit.remove("outputs");
        visit.remove("cost");
    }
    visit.insert(
        "kind".to_owned(),
        Value::from(if wait { "wait" } else { "agent" }),
    );
    Ok(Value::Object(visit))
}

/// The output of each trial of the benchmark run whose directory is
/// `benchmark_run`: a directory of each task of each configuration.
pub(super) fn trial_outputs(benchmark_run: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut outputs = vec![];
    for configuration in subdirs(benchmark_run)? {
        for task in subdirs(&configuration)? {
            outputs.extend(subdirs(&task)?);
        }
    }
    Ok(outputs)
}

/// The directories in `dir` whose names start with no `.`, none where
/// there is no `dir`.
pub(super) fn subdirs(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    entries(dir, |path, is_dir| {
        is_dir
            && !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with('.'))
    })
}

/// The JSON files in `dir`, none where there is no `dir`.
pub(super) fn records_in(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    entries(dir, |path, is_dir| {
        !is_dir
            && path
                .extension()
                .is_some_and(|extension| extension == "json")
    })
}

/// The entries of `dir` that `keep` keeps, in the order of their names,
/// none where there is no `dir`.
fn entries(dir: &Path, keep: impl Fn(&Path, bool) -> bool) -> anyhow::Result<Vec<PathBuf>> {
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut kept = vec![];
    for entry in read {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        let path = entry.path();
        if keep(&path, entry.file_type()?.is_dir()) {
            kept.push(path);
        }
    }
    kept.sort();
    Ok(kept)
}
