//! The change of the schema, and of the work directory, that numbers runs and
//! keeps the stages that they went through. Each earlier run keeps its row's
//! number as its ID and gets a stage row for its stage, with no outcome. `done`
//! stays `done`; `handed-back` and `failed` become failed and discarded, with
//! the reason [`ENDED_BEFORE_RESUMING`]; `cancelled`, and a run that never
//! ended, become `cancelled`. The tasks, the benchmark runs' copies of them and
//! the trials' outputs name a run by its earlier ID, as `7/implement-2`: they
//! name it by its number.
//!
//! [`ENDED_BEFORE_RESUMING`]: crate::runs::ENDED_BEFORE_RESUMING

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde_json::Value;

use super::Migration;

/// The tables of the record of runs, made from the earlier `runs`, and the
/// earlier ID of each run, which the work directory's change reads. `runs` is
/// made again, as its CHECK constraints hold the values that change.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
pub(super) const TABLES: Migration = Migration::Sql(
    "CREATE TABLE run_ids_before (
        before TEXT PRIMARY KEY,
        run INTEGER NOT NULL
    ) STRICT;
    INSERT OR IGNORE INTO run_ids_before (before, run)
        SELECT CASE kind
            WHEN 'item' THEN item || '/' || (CASE stage WHEN 'tickets' THEN 'design' ELSE stage END)
                || '-' || n
            ELSE automation || '/' || n END,
            id
        FROM runs;
    CREATE TABLE run_files (
        id INTEGER PRIMARY KEY,
        hash TEXT NOT NULL UNIQUE,
        files TEXT NOT NULL
    ) STRICT;
    CREATE TABLE runs_numbered (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id > 0),
        started_at TEXT NOT NULL,
        event TEXT,
        entry INTEGER CHECK (entry > 0),
        item INTEGER CHECK (item > 0),
        pull INTEGER CHECK (pull > 0),
        branch TEXT,
        files INTEGER REFERENCES run_files (id),
        outcome TEXT NOT NULL
            CHECK (outcome IN ('done', 'failed', 'cancelled', 'working', 'waiting')),
        discarded INTEGER NOT NULL DEFAULT 0 CHECK (discarded IN (0, 1)),
        ended_at TEXT,
        reason TEXT,
        CHECK ((event IS NULL) = (entry IS NULL)),
        CHECK ((reason IS NOT NULL) = (outcome = 'failed')),
        CHECK (discarded = 0 OR outcome = 'failed'),
        CHECK (outcome NOT IN ('working', 'waiting') OR ended_at IS NULL),
        CHECK (outcome NOT IN ('done', 'failed') OR ended_at IS NOT NULL)
    ) STRICT;
    INSERT INTO runs_numbered (id, started_at, item, pull, outcome, discarded, ended_at, reason)
        SELECT id, started_at, item,
            CASE WHEN stage IN ('rework', 'fix-ci', 'update') THEN item END,
            CASE WHEN ending = 'done' THEN 'done'
                WHEN ending IN ('handed-back', 'failed') THEN 'failed'
                ELSE 'cancelled' END,
            ending IS NOT NULL AND ending IN ('handed-back', 'failed'),
            ended_at,
            CASE WHEN ending IN ('handed-back', 'failed')
                THEN 'it ended before runs could be resumed' END
        FROM runs;
    CREATE TABLE run_stages (
        run INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        visit INTEGER NOT NULL CHECK (visit > 0),
        stage TEXT NOT NULL,
        round INTEGER NOT NULL CHECK (round > 0),
        wait INTEGER NOT NULL CHECK (wait IN (0, 1)),
        outcome TEXT,
        started_at TEXT NOT NULL,
        ended_at TEXT,
        cost TEXT,
        PRIMARY KEY (run, visit),
        CHECK (outcome IS NULL OR ended_at IS NOT NULL)
    ) STRICT;
    INSERT INTO run_stages (run, visit, stage, round, wait, started_at, ended_at)
        SELECT id, 1, CASE stage WHEN 'tickets' THEN 'design' ELSE stage END, 1, 0, started_at,
            ended_at
        FROM runs WHERE kind = 'item';
    CREATE INDEX run_stages_by_stage ON run_stages (stage, run);
    CREATE TABLE run_outputs (
        run INTEGER NOT NULL,
        visit INTEGER NOT NULL,
        seq INTEGER NOT NULL CHECK (seq >= 0),
        kind TEXT NOT NULL CHECK (kind IN ('issue', 'pull-request')),
        number INTEGER NOT NULL CHECK (number > 0),
        PRIMARY KEY (run, visit, seq),
        FOREIGN KEY (run, visit) REFERENCES run_stages (run, visit) ON DELETE CASCADE
    ) STRICT;
    CREATE TABLE run_actions (
        run INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        visit INTEGER NOT NULL CHECK (visit >= 0),
        action INTEGER NOT NULL CHECK (action >= 0),
        entry INTEGER NOT NULL CHECK (entry >= 0),
        intent TEXT NOT NULL,
        begun_at TEXT NOT NULL,
        written TEXT,
        done_at TEXT,
        PRIMARY KEY (run, visit, action, entry),
        CHECK ((written IS NULL) = (done_at IS NULL))
    ) STRICT;
    CREATE TABLE waiting_events (
        id INTEGER PRIMARY KEY,
        item INTEGER CHECK (item > 0),
        at TEXT NOT NULL,
        event TEXT NOT NULL
    ) STRICT;
    CREATE TABLE schedules (
        schedule TEXT PRIMARY KEY,
        last TEXT NOT NULL
    ) STRICT;
    DROP TABLE runs;
    ALTER TABLE runs_numbered RENAME TO runs;
    CREATE INDEX runs_by_item ON runs (item);
    CREATE INDEX runs_by_pull ON runs (pull);
    CREATE INDEX runs_by_start ON runs (started_at, id);
    CREATE INDEX runs_in_flight ON runs (outcome) WHERE outcome IN ('working', 'waiting');
    ALTER TABLE sessions ADD COLUMN worker TEXT;
    ALTER TABLE sessions ADD COLUMN harness TEXT;
    ALTER TABLE sessions ADD COLUMN counted REAL CHECK (counted >= 0);
    CREATE UNIQUE INDEX sessions_of_workers ON sessions (run, worker) WHERE worker IS NOT NULL;
    UPDATE tasks SET run = (SELECT CAST(run_ids_before.run AS TEXT) FROM run_ids_before
            WHERE run_ids_before.before = tasks.run)
        WHERE run IN (SELECT before FROM run_ids_before);",
);

/// The earlier ID of each run, and its number.
pub(super) const IDS_BEFORE: Migration = Migration::WorkDirRows {
    query: "SELECT before, CAST(run AS TEXT) FROM run_ids_before",
    change: name_runs_by_number,
};

/// What the work directory's change needed no longer.
pub(super) const DROP_IDS_BEFORE: Migration = Migration::Sql("DROP TABLE run_ids_before");

/// The directory of the tasks, under the work directory.
const TASKS: &str = "tasks";

/// The directory of the benchmark runs, under the work directory.
const BENCHMARK_RUNS: &str = "benchmark-runs";

/// The directory, in a benchmark run's, of its copies of tasks and
/// configurations.
const KEPT: &str = ".kept";

/// Names each run by its number where the work directory names it by its
/// earlier ID, which `rows` maps to its number: in each task's `task.json`,
/// those of the benchmark runs' copies of tasks, and each trial's output, its
/// `task` part and its run's record, which moves to where it is kept now.
/// What already names a run by its number is left as it is, so that the change
/// can run again on what a failed run of it left.
fn name_runs_by_number(work_dir: &Path, rows: &[(String, String)]) -> Result<()> {
    let numbers: BTreeMap<&str, u64> = rows
        .iter()
        .map(|(before, run)| Ok((before.as_str(), run.parse()?)))
        .collect::<Result<_>>()?;
    for task in subdirs(&work_dir.join(TASKS))? {
        rewrite_task_file(&task, &numbers)?;
    }
    for benchmark_run in subdirs(&work_dir.join(BENCHMARK_RUNS))? {
        for task in subdirs(&benchmark_run.join(KEPT).join(TASKS))? {
            rewrite_task_file(&task, &numbers)?;
        }
        for configuration in subdirs(&benchmark_run)? {
            if configuration.file_name().is_some_and(|name| name == KEPT) {
                continue;
            }
            for task in subdirs(&configuration)? {
                for output in subdirs(&task)? {
                    rewrite_output(&output, &numbers)?;
                }
            }
        }
    }
    Ok(())
}

/// The directories in `dir`, none where there is no `dir`.
fn subdirs(dir: &Path) -> Result<Vec<std::path::PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        if entry
            .file_type()
            .with_context(|| format!("reading {}", entry.path().display()))?
            .is_dir()
        {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn read_json(path: &Path) -> Result<Option<Value>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(
            serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))?,
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn write_json(path: &Path, value: &Value) -> Result<()> {
    let text = serde_json::to_string_pretty(value)?;
    std::fs::write(path, format!("{text}\n")).with_context(|| format!("writing {}", path.display()))
}

/// The `run` of the task in `dir`, by its number.
fn rewrite_task_file(dir: &Path, numbers: &BTreeMap<&str, u64>) -> Result<()> {
    let path = dir.join("task.json");
    let Some(mut task) = read_json(&path)? else {
        return Ok(());
    };
    let Some(number) = task["run"].as_str().and_then(|run| numbers.get(run)) else {
        return Ok(());
    };
    task["run"] = Value::from(*number);
    write_json(&path, &task)
}

/// The trial's output in `dir`: its `task` part, and its run's record, which
/// it keeps at `runs/ID.json` now. An earlier release numbered the one run of
/// an output afresh in it, as `ITEM/STAGE-1`, so the run takes the number of
/// the task's run that the `task` part names. An output whose `task` part
/// names a run that the database does not number is left as it is.
fn rewrite_output(dir: &Path, numbers: &BTreeMap<&str, u64>) -> Result<()> {
    let task = dir.join("task");
    let named = match std::fs::read_to_string(&task) {
        Ok(named) => named,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", task.display())),
    };
    let named = named.trim_end();
    let number = match (numbers.get(named), named.parse::<u64>()) {
        (Some(number), _) => {
            std::fs::write(&task, format!("{number}\n"))
                .with_context(|| format!("writing {}", task.display()))?;
            *number
        }
        (None, Ok(number)) => number,
        (None, Err(_)) => return Ok(()),
    };
    let runs = dir.join("runs");
    for kind in ["items", "automations"] {
        for of in subdirs(&runs.join(kind))? {
            let entries =
                std::fs::read_dir(&of).with_context(|| format!("reading {}", of.display()))?;
            for entry in entries {
                let path = entry
                    .with_context(|| format!("reading {}", of.display()))?
                    .path();
                if path.extension().is_none_or(|extension| extension != "json") {
                    continue;
                }
                let Some(before) = read_json(&path)? else {
                    continue;
                };
                write_json(
                    &runs.join(format!("{number}.json")),
                    &record_of(&before, number),
                )?;
                std::fs::remove_file(&path)
                    .with_context(|| format!("removing {}", path.display()))?;
            }
            remove_if_empty(&of)?;
        }
        remove_if_empty(&runs.join(kind))?;
    }
    Ok(())
}

fn remove_if_empty(dir: &Path) -> Result<()> {
    match std::fs::remove_dir(dir) {
        Ok(()) => Ok(()),
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::DirectoryNotEmpty
            ) =>
        {
            Ok(())
        }
        Err(e) => Err(e).with_context(|| format!("removing {}", dir.display())),
    }
}

/// The record of run `number` as it is kept now, from `before`, as it was
/// kept earlier: with its outcome as the database's change maps it, and a
/// stage for its stage.
fn record_of(before: &Value, number: u64) -> Value {
    let ending = before["end"]["ending"].as_str();
    let (outcome, discarded) = match ending {
        Some("done") => ("done", false),
        Some("handed-back" | "failed") => ("failed", true),
        _ => ("cancelled", false),
    };
    let ended_at = before["end"]["at"].clone();
    let stage = before["stage"].as_str().map(|stage| {
        let stage = if stage == "tickets" { "design" } else { stage };
        serde_json::json!({
            "stage": stage,
            "round": 1,
            "wait": false,
            "outcome": null,
            "outputs": [],
            "started_at": before["started_at"],
            "ended_at": ended_at,
            "cost": null,
        })
    });
    let item = before["item"].clone();
    let on_pull = matches!(
        before["stage"].as_str(),
        Some("rework" | "fix-ci" | "update")
    );
    let mut record = serde_json::json!({
        "id": number,
        "started_at": before["started_at"],
        "item": item,
        "pull": if on_pull { item } else { Value::Null },
        "outcome": outcome,
        "discarded": discarded,
        "ended_at": ended_at,
        "stages": stage.into_iter().collect::<Vec<_>>(),
        "sessions": before["sessions"],
    });
    if discarded {
        record["reason"] = Value::from(crate::runs::ENDED_BEFORE_RESUMING);
    }
    record
}
