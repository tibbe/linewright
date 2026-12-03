//! The records that a release made once, from what earlier releases stored
//! and what the store shows.

use anyhow::Context as _;

use super::Database;

/// The table of the records made, and the migration that makes it. A
/// database with no run that an earlier release kept has nothing to make
/// them from, so it has them all.
pub(super) const TABLE: &str = "CREATE TABLE made (
        record TEXT PRIMARY KEY CHECK (record IN ('filed'))
    ) STRICT;
    INSERT INTO made (record)
        SELECT 'filed' WHERE NOT EXISTS (SELECT 1 FROM runs WHERE event IS NULL);";

/// A record that a release makes once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Made {
    /// The issues that each run an earlier release kept filed.
    Filed,
}

impl Made {
    fn name(self) -> &'static str {
        match self {
            Made::Filed => "filed",
        }
    }
}

/// Whether the database lacks the record `made`.
pub async fn lacks(db: &Database, made: Made) -> anyhow::Result<bool> {
    let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM made WHERE record = ?")
        .bind(made.name())
        .fetch_optional(db.pool())
        .await
        .with_context(|| format!("reading whether the record {} is made", made.name()))?;
    Ok(found.is_none())
}
