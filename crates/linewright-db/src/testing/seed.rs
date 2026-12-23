use std::path::Path;

use anyhow::Result;
use sqlx::SqlitePool;
use sqlx::sqlite::SqliteConnectOptions;

use super::records::keep_no_operator_settings;

/// A direct connection to a work directory's SQLite database for seeding
/// fake runs.
pub struct SeedDb {
    pool: SqlitePool,
}

/// A row to insert into `runs`.
pub struct SeedRunRow<'a> {
    pub id: i64,
    pub started_at: &'a str,
    pub event_json: &'a str,
    pub entry: i64,
    pub item: Option<i64>,
    pub item_at_start: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub files: i64,
    pub outcome: &'a str,
    pub ended_at: Option<&'a str>,
    pub reason: Option<&'a str>,
    pub discarded: bool,
}

/// A row to insert into `sessions`.
pub struct SeedSessionRow<'a> {
    pub run: i64,
    pub seq: i64,
    pub dir: &'a str,
    pub worker: &'a str,
    pub harness: &'a str,
    pub ran_json: &'a str,
    pub goes_on: bool,
}

/// A row to insert into `run_stages`.
pub struct SeedStageRow<'a> {
    pub run: i64,
    pub visit: i64,
    pub parent: Option<i64>,
    pub stage: &'a str,
    pub round: i64,
    pub kind: &'a str,
    pub session: Option<i64>,
    pub outcome: Option<&'a str>,
    pub started_at: &'a str,
    pub ended_at: Option<&'a str>,
    pub cost_json: Option<&'a str>,
}

impl SeedDb {
    /// Opens `work_dir/linewright.db` with foreign keys enabled.
    ///
    /// # Errors
    ///
    /// When the database cannot be opened.
    pub async fn open(work_dir: &Path) -> Result<SeedDb> {
        let options = SqliteConnectOptions::new()
            .filename(work_dir.join("linewright.db"))
            .foreign_keys(true);
        Ok(SeedDb {
            pool: SqlitePool::connect_with(options).await?,
        })
    }

    pub async fn close(self) {
        self.pool.close().await;
    }

    /// Inserts `files_json` into `run_files` under `name` if absent and
    /// returns its row ID.
    ///
    /// # Errors
    ///
    /// When the database query fails.
    pub async fn keep_files(&self, name: &str, files_json: &str) -> Result<i64> {
        sqlx::query(
            "INSERT INTO run_files (hash, files) VALUES (?, ?) ON CONFLICT (hash) DO NOTHING",
        )
        .bind(name)
        .bind(files_json)
        .execute(&self.pool)
        .await?;
        Ok(
            sqlx::query_scalar("SELECT id FROM run_files WHERE hash = ?")
                .bind(name)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    /// Inserts a run row with empty operator environment settings.
    ///
    /// # Errors
    ///
    /// When the database insert fails.
    pub async fn insert_run(&self, row: &SeedRunRow<'_>) -> Result<()> {
        let operator_env = keep_no_operator_settings(&mut *self.pool.acquire().await?).await;
        sqlx::query(
            "INSERT INTO runs (id, started_at, event, entry, item, item_at_start, branch, files,
                    operator_env, outcome, ended_at, reason, discarded)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(row.id)
        .bind(row.started_at)
        .bind(row.event_json)
        .bind(row.entry)
        .bind(row.item)
        .bind(row.item_at_start)
        .bind(row.branch)
        .bind(row.files)
        .bind(operator_env)
        .bind(row.outcome)
        .bind(row.ended_at)
        .bind(row.reason)
        .bind(row.discarded)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Inserts a session row with empty recorded cost and `counted = 0`.
    ///
    /// # Errors
    ///
    /// When the database insert fails.
    pub async fn insert_session(&self, row: &SeedSessionRow<'_>) -> Result<()> {
        sqlx::query(
            "INSERT INTO sessions (run, seq, dir, worker, harness, ran, cost, counted, goes_on)
             VALUES (?, ?, ?, ?, ?, ?, '{}', 0, ?)",
        )
        .bind(row.run)
        .bind(row.seq)
        .bind(row.dir)
        .bind(row.worker)
        .bind(row.harness)
        .bind(row.ran_json)
        .bind(row.goes_on)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Inserts a run stage row.
    ///
    /// # Errors
    ///
    /// When the database insert fails.
    pub async fn insert_stage(&self, row: &SeedStageRow<'_>) -> Result<()> {
        sqlx::query(
            "INSERT INTO run_stages
                (run, visit, parent, stage, round, kind, session, outcome, started_at, ended_at,
                 cost)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(row.run)
        .bind(row.visit)
        .bind(row.parent)
        .bind(row.stage)
        .bind(row.round)
        .bind(row.kind)
        .bind(row.session)
        .bind(row.outcome)
        .bind(row.started_at)
        .bind(row.ended_at)
        .bind(row.cost_json)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Inserts a run input row.
    ///
    /// # Errors
    ///
    /// When the database insert fails.
    pub async fn insert_run_input(&self, run: i64, input: &str) -> Result<()> {
        sqlx::query("INSERT INTO run_inputs (run, input) VALUES (?, ?)")
            .bind(run)
            .bind(input)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Inserts a run stage input row.
    ///
    /// # Errors
    ///
    /// When the database insert fails.
    pub async fn insert_run_stage_input(&self, run: i64, visit: i64, input: &str) -> Result<()> {
        sqlx::query("INSERT INTO run_stage_inputs (run, visit, input) VALUES (?, ?, ?)")
            .bind(run)
            .bind(visit)
            .bind(input)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Returns the earliest recorded run input JSON, if any.
    ///
    /// # Errors
    ///
    /// When the database query fails.
    pub async fn first_run_input(&self) -> Result<Option<String>> {
        Ok(
            sqlx::query_scalar("SELECT input FROM run_inputs ORDER BY run LIMIT 1")
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    /// Marks `run`'s sessions as continuing `continues_run` at `continues_seq`.
    ///
    /// # Errors
    ///
    /// When the database update fails.
    pub async fn set_session_continues(
        &self,
        run: i64,
        continues_run: i64,
        continues_seq: i64,
    ) -> Result<()> {
        sqlx::query("UPDATE sessions SET continues_run = ?, continues_seq = ? WHERE run = ?")
            .bind(continues_run)
            .bind(continues_seq)
            .bind(run)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Sets `fresh_reason` on `run`'s sessions.
    ///
    /// # Errors
    ///
    /// When the database update fails.
    pub async fn set_session_fresh_reason(&self, run: i64, reason_json: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET fresh_reason = ? WHERE run = ?")
            .bind(reason_json)
            .bind(run)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Sets `ran` on `run`'s sessions.
    ///
    /// # Errors
    ///
    /// When the database update fails.
    pub async fn set_session_ran(&self, run: i64, ran_json: &str) -> Result<()> {
        sqlx::query("UPDATE sessions SET ran = ? WHERE run = ?")
            .bind(ran_json)
            .bind(run)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Inserts a row into `turn_costs`.
    ///
    /// # Errors
    ///
    /// When the database insert fails.
    pub async fn insert_turn_cost(
        &self,
        run: i64,
        session: i64,
        ended_at: &str,
        micro_usd: i64,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO turn_costs (run, session, ended_at, micro_usd) VALUES (?, ?, ?, ?)",
        )
        .bind(run)
        .bind(session)
        .bind(ended_at)
        .bind(micro_usd)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
