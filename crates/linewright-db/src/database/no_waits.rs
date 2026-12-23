//! The changes that take waits out of the records that releases with waits
//! kept. Each run in flight whose pipeline file has a wait is cancelled, and
//! each failed one discarded, as this release cannot go on with either; no
//! run lists a visit to a wait among its stages; and a trial whose run came
//! to a wait is kept as one whose run ended done, in the database and in its
//! output.
//!
//! The pipeline files are read in the format of those releases, by a reader
//! of the change's own: a stage with `wait` is a wait, and a group's stages
//! are those of its own `stages`.

use std::path::Path;

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use serde_json::{Map, Value};
use sqlx::SqliteConnection;

use super::Migration;
use super::removal::{EndedRun, Removal, RunEnd};
use super::stage_tree::{
    BENCHMARK_RUNS, BY_VISIT, PIPELINE_FILE, records_in, subdirs, trial_outputs,
};
use linewright_core::domain::Number;

/// The change of the database.
pub(super) const RECORDS: Migration = Migration::Removes(take_out_waits);

/// The change of the trials' outputs in the work directory.
pub(super) const TRIAL_OUTPUTS: Migration = Migration::WorkDir(trial_outputs_without_waits);

/// `runs` with no outcome `waiting`, `run_stages` with no kind `wait` and no
/// commit of one, and `trials` with no outcome `waiting`; a row that has
/// one fails the change. Each is made again, as its CHECK constraints
/// change; `runs` keeps the last ID it gave.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
const TABLES: &str = "CREATE TEMP TABLE last_run AS
        SELECT seq FROM sqlite_sequence WHERE name = 'runs';
    CREATE TABLE runs_no_waits (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id > 0),
        started_at TEXT NOT NULL,
        event TEXT NOT NULL,
        entry INTEGER NOT NULL CHECK (entry > 0),
        item INTEGER CHECK (item > 0),
        item_at_start TEXT CHECK (item_at_start <> 'closed'),
        pull INTEGER CHECK (pull > 0),
        branch TEXT,
        files INTEGER NOT NULL REFERENCES run_files (id),
        operator_env INTEGER NOT NULL REFERENCES operator_envs (id),
        outcome TEXT NOT NULL CHECK (outcome IN ('done', 'failed', 'cancelled', 'working')),
        discarded INTEGER NOT NULL DEFAULT 0 CHECK (discarded IN (0, 1)),
        ended_at TEXT,
        reason TEXT,
        clone TEXT,
        taken TEXT,
        resuming_since TEXT
            CHECK (resuming_since IS NULL OR (outcome = 'failed' AND discarded = 0)),
        entry_key TEXT,
        CHECK ((item IS NULL) = (item_at_start IS NULL)),
        CHECK ((reason IS NOT NULL) = (outcome = 'failed')),
        CHECK (discarded = 0 OR outcome = 'failed'),
        CHECK ((ended_at IS NULL) = (outcome = 'working'))
    ) STRICT;
    INSERT INTO runs_no_waits (id, started_at, event, entry, item, item_at_start, pull, branch,
            files, operator_env, outcome, discarded, ended_at, reason, clone, taken,
            resuming_since, entry_key)
        SELECT id, started_at, event, entry, item, item_at_start, pull, branch, files,
            operator_env, outcome, discarded, ended_at, reason, clone, taken, resuming_since,
            entry_key
        FROM runs;
    DROP TABLE runs;
    ALTER TABLE runs_no_waits RENAME TO runs;
    DELETE FROM sqlite_sequence WHERE name = 'runs';
    INSERT INTO sqlite_sequence (name, seq)
        SELECT 'runs', MAX(seq) FROM (SELECT seq FROM last_run UNION ALL SELECT MAX(id) FROM runs)
        HAVING MAX(seq) IS NOT NULL;
    DROP TABLE last_run;
    CREATE INDEX runs_by_item ON runs (item);
    CREATE INDEX runs_by_pull ON runs (pull);
    CREATE INDEX runs_by_start ON runs (started_at, id);
    CREATE INDEX runs_in_flight ON runs (outcome) WHERE outcome = 'working';
    CREATE TABLE run_stages_no_waits (
        run INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        visit INTEGER NOT NULL CHECK (visit > 0),
        parent INTEGER CHECK (parent < visit),
        stage TEXT NOT NULL,
        round INTEGER NOT NULL CHECK (round > 0),
        kind TEXT NOT NULL CHECK (kind IN ('agent', 'group')),
        session INTEGER,
        outcome TEXT,
        started_at TEXT NOT NULL,
        ended_at TEXT,
        cost TEXT,
        result TEXT,
        PRIMARY KEY (run, visit),
        FOREIGN KEY (run, parent) REFERENCES run_stages (run, visit) ON DELETE CASCADE,
        CHECK (kind = 'agent' OR session IS NULL),
        CHECK (kind <> 'group' OR (cost IS NULL AND result IS NULL)),
        CHECK (outcome IS NULL OR ended_at IS NOT NULL)
    ) STRICT;
    INSERT INTO run_stages_no_waits (run, visit, parent, stage, round, kind, session, outcome,
            started_at, ended_at, cost, result)
        SELECT run, visit, parent, stage, round, kind, session, outcome, started_at, ended_at,
            cost, result
        FROM run_stages;
    DROP TABLE run_stages;
    ALTER TABLE run_stages_no_waits RENAME TO run_stages;
    CREATE INDEX run_stages_by_stage ON run_stages (stage, run);
    CREATE INDEX run_stages_of_groups ON run_stages (run, parent);
    CREATE INDEX run_stages_by_start ON run_stages (started_at);
    CREATE TABLE trials_no_waits (
        benchmark_run INTEGER NOT NULL REFERENCES benchmark_runs (id),
        repetition INTEGER NOT NULL CHECK (repetition > 0),
        task_seq INTEGER NOT NULL,
        configuration_seq INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN
            ('pending', 'running', 'ran', 'scoring', 'scored', 'unscored')),
        outcome TEXT CHECK (outcome IN ('done', 'cancelled', 'failed', 'interrupted')),
        money REAL CHECK (money >= 0),
        seconds REAL CHECK (seconds >= 0),
        correctness TEXT CHECK (correctness IN ('pass', 'fail')),
        leak INTEGER CHECK (leak IN (0, 1)),
        scorer_money REAL CHECK (scorer_money >= 0),
        unscored TEXT CHECK (unscored IN ('build', 'refused', 'outcome', 'scorer', 'cancelled')),
        reason TEXT,
        stages TEXT,
        PRIMARY KEY (benchmark_run, repetition, task_seq, configuration_seq),
        FOREIGN KEY (benchmark_run, task_seq) REFERENCES benchmark_run_tasks (benchmark_run, seq),
        FOREIGN KEY (benchmark_run, configuration_seq)
            REFERENCES benchmark_run_configurations (benchmark_run, seq),
        CHECK (unscored IN ('build', 'refused') OR (outcome IS NULL) = (seconds IS NULL)),
        CHECK (unscored NOT IN ('build', 'refused') OR outcome IS NULL AND seconds IS NOT NULL),
        CHECK (money IS NULL OR outcome IS NOT NULL),
        CHECK ((stages IS NULL) = (outcome IS NULL)),
        CHECK (state NOT IN ('pending', 'running') OR outcome IS NULL),
        CHECK (state NOT IN ('ran', 'scoring', 'scored') OR outcome IS NOT NULL),
        CHECK ((correctness IS NOT NULL) = (state = 'scored')),
        CHECK ((leak IS NOT NULL) = (state = 'scored')),
        CHECK (scorer_money IS NULL OR state = 'scored' OR unscored IS 'scorer'),
        CHECK ((unscored IS NOT NULL) = (state = 'unscored')),
        CHECK (unscored IS NOT 'outcome' AND unscored IS NOT 'scorer' OR outcome IS NOT NULL),
        CHECK ((reason IS NOT NULL) = (unscored IN ('scorer', 'refused')))
    ) STRICT;
    INSERT INTO trials_no_waits SELECT * FROM trials;
    DROP TABLE trials;
    ALTER TABLE trials_no_waits RENAME TO trials;";

/// The time of the change, as the records keep times.
const NOW: &str = "strftime('%Y-%m-%dT%H:%M:%fZ', 'now')";

fn take_out_waits(conn: &mut SqliteConnection) -> BoxFuture<'_, anyhow::Result<Removal>> {
    Box::pin(async move {
        let mut removal = Removal::default();
        end_runs_of_waits(&mut *conn, &mut removal)
            .await
            .context("ending the runs whose pipelines have waits")?;
        let through_waits: Vec<i64> =
            sqlx::query_scalar("SELECT DISTINCT run FROM run_stages WHERE kind = 'wait'")
                .fetch_all(&mut *conn)
                .await?;
        for table in BY_VISIT {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {table} WHERE (run, visit) IN
                    (SELECT run, visit FROM run_stages WHERE kind = 'wait')"
            )))
            .execute(&mut *conn)
            .await?;
        }
        sqlx::query("DELETE FROM run_stages WHERE kind = 'wait'")
            .execute(&mut *conn)
            .await
            .context("taking the waits out of the runs' stages")?;
        for run in through_waits {
            number_again(&mut *conn, run)
                .await
                .with_context(|| format!("numbering the visits of the run {run} again"))?;
        }
        sqlx::query("UPDATE trials SET outcome = 'done' WHERE outcome = 'waiting'")
            .execute(&mut *conn)
            .await
            .context("keeping the trials that came to a wait as done")?;
        sqlx::raw_sql(TABLES)
            .execute(&mut *conn)
            .await
            .context("making the records with no wait")?;
        Ok(removal)
    })
}

/// Cancels each run in flight whose pipeline file has a wait, as every run
/// at a wait has, and discards each failed one not discarded, letting each's
/// clone go and naming it in `removal`.
async fn end_runs_of_waits(
    conn: &mut SqliteConnection,
    removal: &mut Removal,
) -> anyhow::Result<()> {
    let runs: Vec<(i64, Option<i64>, String, String)> = sqlx::query_as(
        "SELECT runs.id, runs.item, runs.outcome, run_files.files
            FROM runs JOIN run_files ON run_files.id = runs.files
            WHERE runs.outcome IN ('working', 'waiting')
                OR (runs.outcome = 'failed' AND runs.discarded = 0)
            ORDER BY runs.id",
    )
    .fetch_all(&mut *conn)
    .await?;
    for (run, item, outcome, files) in runs {
        if outcome != "waiting" && !files_have_wait(&files) {
            continue;
        }
        let end = if outcome == "failed" {
            sqlx::query(
                "UPDATE runs SET discarded = 1, resuming_since = NULL, clone = NULL WHERE id = ?",
            )
            .bind(run)
            .execute(&mut *conn)
            .await?;
            RunEnd::Discarded
        } else {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE run_stages SET ended_at = {NOW}
                    WHERE run = ? AND ended_at IS NULL AND kind <> 'group'"
            )))
            .bind(run)
            .execute(&mut *conn)
            .await?;
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE runs SET outcome = 'cancelled', ended_at = {NOW}, clone = NULL
                    WHERE id = ?"
            )))
            .bind(run)
            .execute(&mut *conn)
            .await?;
            RunEnd::Cancelled
        };
        removal.ended(EndedRun {
            run: run.try_into()?,
            item: item.map(u64::try_from).transpose()?.map(Number),
            end,
        });
    }
    Ok(())
}

/// Numbers the visits of the run `run` again from 1, in order, as the
/// visits to its waits, taken out, leave gaps, in the tables that name them
/// too: a visit's number is its place among them.
async fn number_again(conn: &mut SqliteConnection, run: i64) -> anyhow::Result<()> {
    let visits: Vec<i64> =
        sqlx::query_scalar("SELECT visit FROM run_stages WHERE run = ? ORDER BY visit")
            .bind(run)
            .fetch_all(&mut *conn)
            .await?;
    for (old, new) in visits.into_iter().zip(1..) {
        if old == new {
            continue;
        }
        sqlx::query("UPDATE run_stages SET visit = ? WHERE run = ? AND visit = ?")
            .bind(new)
            .bind(run)
            .bind(old)
            .execute(&mut *conn)
            .await?;
        sqlx::query("UPDATE run_stages SET parent = ? WHERE run = ? AND parent = ?")
            .bind(new)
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
    Ok(())
}

/// Whether the run files `files`, as JSON, have a pipeline file with a wait
/// at any depth; a file that does not read has none.
fn files_have_wait(files: &str) -> bool {
    let Ok(files) = serde_json::from_str::<Map<String, Value>>(files) else {
        return false;
    };
    let Some(Value::String(text)) = files.get(PIPELINE_FILE) else {
        return false;
    };
    serde_saphyr::from_str::<Value>(text)
        .ok()
        .and_then(|pipeline| pipeline.get("stages").cloned())
        .is_some_and(|stages| stages_have_wait(&stages))
}

fn stages_have_wait(stages: &Value) -> bool {
    stages.as_object().is_some_and(|stages| {
        stages.values().any(|stage| {
            stage.get("wait").is_some() || stage.get("stages").is_some_and(stages_have_wait)
        })
    })
}

/// The part of a trial's output that holds its run's outcome.
const OUTCOME: &str = "outcome";

/// The part of a trial's output that holds the stages its run went through.
const STAGES: &str = "stages.json";

/// Keeps the output of each trial whose run came to a wait as that of one
/// whose run ended done, and takes the waits out of the records of the
/// trials' runs and out of the stages that their outputs list. An output
/// already so is left as it is.
fn trial_outputs_without_waits(work_dir: &Path) -> anyhow::Result<()> {
    for benchmark_run in subdirs(&work_dir.join(BENCHMARK_RUNS))? {
        for output in trial_outputs(&benchmark_run)? {
            let outcome = output.join(OUTCOME);
            if read_if_there(&outcome)?.is_some_and(|text| text.trim_end() == "waiting") {
                write_whole(&output, OUTCOME, "done\n")?;
            }
            let mut waits = vec![];
            for record in records_in(&output.join("runs"))? {
                waits
                    .extend(trial_run_without_waits(&record).with_context(|| {
                        format!("taking the waits out of {}", record.display())
                    })?);
            }
            stages_without_waits(&output, &waits)?;
        }
    }
    Ok(())
}

/// The text of the file at `path`, `None` where there is none.
fn read_if_there(path: &Path) -> anyhow::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Writes `text` as the part `name` of the output in `dir`, so that a
/// reader sees the part before or after, whole.
fn write_whole(dir: &Path, name: &str, text: &str) -> anyhow::Result<()> {
    let path = dir.join(name);
    let writing = dir.join(format!(".{name}"));
    std::fs::write(&writing, text)
        .and_then(|()| std::fs::rename(&writing, &path))
        .with_context(|| format!("writing {}", path.display()))
}

/// A visit to a wait that a record of a trial's run lists: its stage and
/// round.
#[derive(PartialEq)]
struct WaitVisit {
    stage: Value,
    round: Value,
}

/// Takes the waits out of the record of a trial's run at `path`, giving
/// them. A run that came to one ends done as the first wait it came to
/// began, and so does each of its visits that had not ended.
fn trial_run_without_waits(path: &Path) -> anyhow::Result<Vec<WaitVisit>> {
    let mut record: Map<String, Value> = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let mut taken = vec![];
    if let Some(visits) = record.get_mut("stages") {
        without_waits(visits, &mut taken);
    }
    let waiting = record.get("outcome").and_then(Value::as_str) == Some("waiting");
    if taken.is_empty() && !waiting {
        return Ok(vec![]);
    }
    if waiting && let Some((_, at)) = taken.first() {
        let at = at.clone();
        record.insert("outcome".to_owned(), Value::from("done"));
        if record.get("ended_at").is_none_or(Value::is_null) {
            record.insert("ended_at".to_owned(), at.clone());
        }
        if let Some(visits) = record.get_mut("stages") {
            end_open(visits, &at);
        }
    }
    linewright_core::records::save(path, &record, "a run's record")?;
    Ok(taken.into_iter().map(|(wait, _)| wait).collect())
}

/// Takes each visit to a wait out of `visits`, and out of those of each
/// group in it, pushing each onto `taken` in order with when it began.
fn without_waits(visits: &mut Value, taken: &mut Vec<(WaitVisit, Value)>) {
    let Value::Array(visits) = visits else {
        return;
    };
    visits.retain_mut(|visit| {
        if visit.get("kind").and_then(Value::as_str) == Some("wait") {
            let part = |key: &str| visit.get(key).cloned().unwrap_or(Value::Null);
            taken.push((
                WaitVisit {
                    stage: part("stage"),
                    round: part("round"),
                },
                part("started_at"),
            ));
            return false;
        }
        if let Some(own) = visit.get_mut("stages") {
            without_waits(own, taken);
        }
        true
    });
}

/// Ends at `at` each of `visits`, and of those of each group in it, that has
/// not ended.
fn end_open(visits: &mut Value, at: &Value) {
    let Value::Array(visits) = visits else {
        return;
    };
    for visit in visits {
        if let Value::Object(fields) = visit {
            if fields.get("ended_at").is_none_or(Value::is_null) {
                fields.insert("ended_at".to_owned(), at.clone());
            }
            if let Some(own) = fields.get_mut("stages") {
                end_open(own, at);
            }
        }
    }
}

/// Takes `waits` out of the stages that the output in `dir` lists, each the
/// first entry of its stage and round left.
fn stages_without_waits(dir: &Path, waits: &[WaitVisit]) -> anyhow::Result<()> {
    if waits.is_empty() {
        return Ok(());
    }
    let Some(text) = read_if_there(&dir.join(STAGES))? else {
        return Ok(());
    };
    let mut stages: Vec<Value> = serde_json::from_str(&text)
        .with_context(|| format!("reading {}", dir.join(STAGES).display()))?;
    for wait in waits {
        let listed = stages.iter().position(|stage| {
            stage.get("stage") == Some(&wait.stage) && stage.get("round") == Some(&wait.round)
        });
        if let Some(listed) = listed {
            stages.remove(listed);
        }
    }
    write_whole(
        dir,
        STAGES,
        &format!("{}\n", serde_json::to_string_pretty(&stages)?),
    )
}
