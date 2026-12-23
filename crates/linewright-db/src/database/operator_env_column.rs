//! The change of the schema that keeps the operator's settings that each
//! run started with in the run's row, required. A run kept with none gets
//! the operator's settings as they are at the upgrade.

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use sha2::{Digest as _, Sha256};

use super::{Migration, UpgradeSettings};
use linewright_core::session_env::OperatorEnv;

/// Gives each run without the operator's settings those of the upgrade,
/// then makes `runs` with the required column `operator_env`.
pub(super) const REQUIRED: Migration = Migration::Settings(require);

/// `runs` with the required column `operator_env`, taken from
/// `run_operator_envs`, which goes; a row that lacks one fails the change.
/// `runs` is made again, as a column added to it could not be required;
/// it keeps the last ID it gave.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
const COLUMN: &str = "CREATE TEMP TABLE last_run AS
        SELECT seq FROM sqlite_sequence WHERE name = 'runs';
    CREATE TABLE runs_with_settings (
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
        outcome TEXT NOT NULL
            CHECK (outcome IN ('done', 'failed', 'cancelled', 'working', 'waiting')),
        discarded INTEGER NOT NULL DEFAULT 0 CHECK (discarded IN (0, 1)),
        ended_at TEXT,
        reason TEXT,
        clone TEXT,
        taken TEXT,
        resuming_since TEXT
            CHECK (resuming_since IS NULL OR (outcome = 'failed' AND discarded = 0)),
        CHECK ((item IS NULL) = (item_at_start IS NULL)),
        CHECK ((reason IS NOT NULL) = (outcome = 'failed')),
        CHECK (discarded = 0 OR outcome = 'failed'),
        CHECK ((ended_at IS NULL) = (outcome IN ('working', 'waiting')))
    ) STRICT;
    INSERT INTO runs_with_settings (id, started_at, event, entry, item, item_at_start, pull,
            branch, files, operator_env, outcome, discarded, ended_at, reason, clone, taken,
            resuming_since)
        SELECT runs.id, started_at, event, entry, item, item_at_start, pull, branch, files,
            run_operator_envs.env, outcome, discarded, ended_at, reason, clone, taken,
            resuming_since
        FROM runs LEFT JOIN run_operator_envs ON run_operator_envs.run = runs.id;
    DROP TABLE run_operator_envs;
    DROP TABLE runs;
    ALTER TABLE runs_with_settings RENAME TO runs;
    DELETE FROM sqlite_sequence WHERE name = 'runs';
    INSERT INTO sqlite_sequence (name, seq)
        SELECT 'runs', MAX(seq) FROM (SELECT seq FROM last_run UNION ALL SELECT MAX(id) FROM runs)
        HAVING MAX(seq) IS NOT NULL;
    DROP TABLE last_run;
    CREATE INDEX runs_by_item ON runs (item);
    CREATE INDEX runs_by_pull ON runs (pull);
    CREATE INDEX runs_by_start ON runs (started_at, id);
    CREATE INDEX runs_in_flight ON runs (outcome) WHERE outcome IN ('working', 'waiting');
    CREATE UNIQUE INDEX one_waiting_run_per_pull ON runs (pull) WHERE outcome = 'waiting';";

fn require<'a>(
    conn: &'a mut sqlx::SqliteConnection,
    settings: &'a UpgradeSettings,
) -> BoxFuture<'a, anyhow::Result<()>> {
    Box::pin(async move {
        let giving = || "giving the runs of an earlier release the operator's settings";
        let lacking: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM runs WHERE id NOT IN (SELECT run FROM run_operator_envs)",
        )
        .fetch_one(&mut *conn)
        .await
        .with_context(giving)?;
        if lacking > 0 {
            let env = keep(&mut *conn, &settings.operator_env)
                .await
                .with_context(giving)?;
            sqlx::query(
                "INSERT INTO run_operator_envs (run, env)
                    SELECT id, ? FROM runs WHERE id NOT IN (SELECT run FROM run_operator_envs)",
            )
            .bind(env)
            .execute(&mut *conn)
            .await
            .with_context(giving)?;
        }
        sqlx::raw_sql(COLUMN)
            .execute(&mut *conn)
            .await
            .context("making the operator's settings of each run required")?;
        Ok(())
    })
}

/// Keeps `env` in `operator_envs` as JSON under its SHA-256, once whatever
/// how many runs refer to it, and gives its ID; fails where the database
/// does.
async fn keep(conn: &mut sqlx::SqliteConnection, env: &OperatorEnv) -> anyhow::Result<i64> {
    let text = serde_json::to_string(env).context("writing the operator's settings")?;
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
