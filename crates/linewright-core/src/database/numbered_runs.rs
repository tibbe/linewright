//! The change of the schema that numbers runs and keeps the stages that they
//! went through. Each earlier run keeps its row's number as its ID and gets a
//! stage row for its stage, with no outcome. `done` stays `done`;
//! `handed-back` and `failed` become failed and discarded, with the reason
//! [`ENDED_BEFORE_RESUMING`]; `cancelled`, and a run that never ended, become
//! `cancelled`. A task names a run by its earlier ID, as `7/implement-2`: it
//! names it by its number.
//!
//! [`ENDED_BEFORE_RESUMING`]: crate::runs::ENDED_BEFORE_RESUMING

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

/// A change that changes nothing, which keeps the place in the list of
/// migrations, and so the schema's version, of each that follows it.
pub(super) const IDS_BEFORE: Migration = Migration::Sql("SELECT 1 FROM run_ids_before");

/// The earlier ID of each run, which no change reads after [`TABLES`].
pub(super) const DROP_IDS_BEFORE: Migration = Migration::Sql("DROP TABLE run_ids_before");
