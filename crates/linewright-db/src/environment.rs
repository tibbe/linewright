//! SQLite persistence for the `environments` table.

use anyhow::{Context, Result};
use sqlx::Row as _;

use crate::database::{Database, parse_time, time_text};
use linewright_core::domain::Timestamp;
use linewright_core::environment::BuildId;

/// A build stored in the `environments` table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredBuild {
    pub id: BuildId,
    pub commit: String,
    pub at: Timestamp,
    pub fingerprint: String,
}

/// Whether the latest poll gave a setup command, `None` before the first.
pub async fn setup_given(db: &Database, key: &str) -> Result<Option<bool>> {
    let given: Option<Option<bool>> =
        sqlx::query_scalar("SELECT setup_command FROM environments WHERE dir = ?")
            .bind(key)
            .fetch_optional(db.pool())
            .await
            .context("reading whether there is a setup command")?;
    Ok(given.flatten())
}

/// Keeps whether the latest poll gave a setup command.
pub async fn keep_setup_given(db: &Database, key: &str, setup_command: bool) -> Result<()> {
    sqlx::query(
        "INSERT INTO environments (dir, setup_command) VALUES (?, ?)
            ON CONFLICT (dir) DO UPDATE SET setup_command = excluded.setup_command",
    )
    .bind(key)
    .bind(setup_command)
    .execute(db.pool())
    .await
    .context("keeping whether there is a setup command")?;
    Ok(())
}

/// Forgets the build that is the environment, and whether there is a setup
/// command.
pub async fn forget(db: &Database, key: &str) -> Result<()> {
    sqlx::query("DELETE FROM environments WHERE dir = ?")
        .bind(key)
        .execute(db.pool())
        .await
        .context("forgetting the environment")?;
    Ok(())
}

/// The build number named as the environment, if any.
pub async fn named_id(db: &Database, key: &str) -> Result<Option<BuildId>> {
    let named: Option<Option<i64>> =
        sqlx::query_scalar("SELECT build FROM environments WHERE dir = ?")
            .bind(key)
            .fetch_optional(db.pool())
            .await
            .context("reading the environment's state")?;
    named
        .flatten()
        .map(|id| u64::try_from(id).map(BuildId).map_err(anyhow::Error::from))
        .transpose()
}

/// The build named as the environment, if any.
pub async fn named(db: &Database, key: &str) -> Result<Option<StoredBuild>> {
    let row = sqlx::query(
        "SELECT build, built_from, built_at, fingerprint FROM environments
            WHERE dir = ? AND build IS NOT NULL",
    )
    .bind(key)
    .fetch_optional(db.pool())
    .await
    .context("reading the environment's state")?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(StoredBuild {
        id: BuildId(u64::try_from(row.try_get::<i64, _>("build")?)?),
        commit: row.try_get("built_from")?,
        at: parse_time(row.try_get("built_at")?)?,
        fingerprint: row.try_get("fingerprint")?,
    }))
}

/// Names `built` as the environment.
pub async fn write_state(db: &Database, key: &str, built: &StoredBuild) -> Result<()> {
    sqlx::query(
        "INSERT INTO environments (dir, build, built_from, built_at, fingerprint)
            VALUES (?, ?, ?, ?, ?)
            ON CONFLICT (dir) DO UPDATE SET build = excluded.build,
                built_from = excluded.built_from, built_at = excluded.built_at,
                fingerprint = excluded.fingerprint",
    )
    .bind(key)
    .bind(i64::try_from(built.id.0).context("a build number is beyond the database")?)
    .bind(&built.commit)
    .bind(time_text(built.at))
    .bind(&built.fingerprint)
    .execute(db.pool())
    .await
    .context("naming the environment's build")?;
    Ok(())
}
