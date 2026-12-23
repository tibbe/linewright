//! The change that keeps, for each session of a run, when its first turn
//! started and when it last worked, and where it started from: the session
//! of an earlier run that it continues, or the reason it started fresh.
//!
//! Every session that an earlier release kept started fresh with no
//! reason. Its times are those of the stage visits that worked in it: its
//! first turn started as the first of them started, and it last worked as
//! the last of them ended, or as its run ended where that visit did not.
//! A session that no visit worked in has neither. A session whose
//! continued session is removed with its run started fresh with no reason.

use super::Migration;

/// `sessions` is made again, as its CHECK constraints change.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
pub(super) const TIMES_AND_ORIGINS: Migration = Migration::Sql(
    "CREATE TABLE sessions_with_origins (
        run INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        dir TEXT NOT NULL,
        worker TEXT NOT NULL,
        harness TEXT NOT NULL,
        ran TEXT NOT NULL,
        cost TEXT NOT NULL,
        counted REAL NOT NULL CHECK (counted >= 0),
        goes_on INTEGER NOT NULL CHECK (goes_on IN (0, 1)),
        first_turn_at TEXT,
        last_worked_at TEXT,
        continues_run INTEGER CHECK (continues_run > 0),
        continues_seq INTEGER,
        fresh_reason TEXT,
        PRIMARY KEY (run, seq),
        FOREIGN KEY (continues_run, continues_seq) REFERENCES sessions (run, seq)
            ON DELETE SET NULL,
        CHECK ((first_turn_at IS NULL) = (last_worked_at IS NULL)),
        CHECK ((continues_run IS NULL) = (continues_seq IS NULL)),
        CHECK (continues_run IS NULL OR fresh_reason IS NULL)
    ) STRICT;
    INSERT INTO sessions_with_origins (run, seq, dir, worker, harness, ran, cost, counted,
            goes_on, first_turn_at, last_worked_at)
        SELECT sessions.run, sessions.seq, sessions.dir, sessions.worker, sessions.harness,
            sessions.ran, sessions.cost, sessions.counted, sessions.goes_on,
            MIN(run_stages.started_at),
            MAX(CASE WHEN run_stages.run IS NOT NULL
                THEN COALESCE(run_stages.ended_at, runs.ended_at, run_stages.started_at) END)
        FROM sessions
            JOIN runs ON runs.id = sessions.run
            LEFT JOIN run_stages ON run_stages.run = sessions.run
                AND run_stages.session = sessions.seq
        GROUP BY sessions.run, sessions.seq;
    DROP TABLE sessions;
    ALTER TABLE sessions_with_origins RENAME TO sessions;
    CREATE INDEX sessions_of_workers ON sessions (run, worker, seq);
    CREATE INDEX sessions_by_first_turn ON sessions (worker, first_turn_at)
        WHERE first_turn_at IS NOT NULL;",
);
