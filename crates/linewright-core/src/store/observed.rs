//! What Linewright last saw of the store, as the database keeps it across
//! restarts.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use anyhow::{Context, Result};
use sqlx::Row as _;

use crate::database::{Database, parse_time, time_text};
use crate::domain::Number;
use crate::store::changes::Cursor;
use crate::store::events::{ItemObserved, Observed, Sight};
use crate::workflow_run::{AttemptId, WorkflowRunId};

/// The database's record of what Linewright last saw of the store.
#[derive(Clone, Debug)]
pub struct ObservedRecord {
    db: Database,
}

impl ObservedRecord {
    pub fn new(db: Database) -> ObservedRecord {
        ObservedRecord { db }
    }

    /// What Linewright last saw: nothing, before it first saw the store.
    pub async fn load(&self) -> Result<Observed> {
        let pool = self.db.pool();
        let reading = || "reading what Linewright last saw of the store";
        let Some(kept) = sqlx::query("SELECT first_sight, cursor FROM observed WHERE id = 1")
            .fetch_optional(pool)
            .await
            .with_context(reading)?
        else {
            return Ok(Observed::default());
        };
        let mut observed = Observed {
            sight: Some(Sight {
                first_sight: parse_time(kept.try_get("first_sight")?)?,
                cursor: Cursor(parse_time(kept.try_get("cursor")?)?),
            }),
            items: BTreeMap::new(),
            attempts: BTreeMap::new(),
        };
        for row in sqlx::query("SELECT number, through, at_through, conflicts FROM observed_items")
            .fetch_all(pool)
            .await
            .with_context(reading)?
        {
            let number: i64 = row.try_get("number")?;
            observed.items.insert(
                Number(u64::try_from(number).context("an item's number is below 1")?),
                ItemObserved {
                    through: parse_time(row.try_get("through")?)?,
                    at_through: serde_json::from_str(row.try_get("at_through")?)
                        .context("reading the changes seen at an item's latest")?,
                    conflicts: serde_json::from_str(row.try_get("conflicts")?)
                        .context("reading the conflicts seen of a pull request")?,
                },
            );
        }
        for row in sqlx::query("SELECT run, attempt, completed_at FROM observed_attempts")
            .fetch_all(pool)
            .await
            .with_context(reading)?
        {
            let run: i64 = row.try_get("run")?;
            let attempt: i64 = row.try_get("attempt")?;
            observed.attempts.insert(
                AttemptId {
                    run: WorkflowRunId(
                        u64::try_from(run).context("a workflow run's id is below 0")?,
                    ),
                    attempt: u32::try_from(attempt)
                        .ok()
                        .and_then(NonZeroU32::new)
                        .context("an attempt's number is below 1")?,
                },
                parse_time(row.try_get("completed_at")?)?,
            );
        }
        Ok(observed)
    }

    /// Keeps `after` as what Linewright last saw, in place of `before`, which
    /// [`ObservedRecord::load`] gave or the last keep kept: writing what
    /// changed between them, all at once.
    pub async fn keep(&self, before: &Observed, after: &Observed) -> Result<()> {
        let keeping = || "keeping what Linewright last saw of the store";
        let Some(Sight {
            first_sight,
            cursor,
        }) = after.sight
        else {
            return Ok(());
        };
        let mut tx = self.db.pool().begin().await.with_context(keeping)?;
        sqlx::query(
            "INSERT INTO observed (id, first_sight, cursor) VALUES (1, ?, ?)
                ON CONFLICT (id) DO UPDATE SET first_sight = excluded.first_sight,
                    cursor = excluded.cursor",
        )
        .bind(time_text(first_sight))
        .bind(time_text(cursor.0))
        .execute(&mut *tx)
        .await
        .with_context(keeping)?;
        for (number, item) in &after.items {
            if before.items.get(number) == Some(item) {
                continue;
            }
            sqlx::query(
                "INSERT INTO observed_items (number, through, at_through, conflicts)
                    VALUES (?, ?, ?, ?)
                    ON CONFLICT (number) DO UPDATE SET through = excluded.through,
                        at_through = excluded.at_through, conflicts = excluded.conflicts",
            )
            .bind(i64::try_from(number.0).context("an item's number is beyond the database")?)
            .bind(time_text(item.through))
            .bind(serde_json::to_string(&item.at_through).context("writing JSON for the database")?)
            .bind(serde_json::to_string(&item.conflicts).context("writing JSON for the database")?)
            .execute(&mut *tx)
            .await
            .with_context(keeping)?;
        }
        for id in before.attempts.keys() {
            if !after.attempts.contains_key(id) {
                sqlx::query("DELETE FROM observed_attempts WHERE run = ? AND attempt = ?")
                    .bind(attempt_run(*id)?)
                    .bind(i64::from(id.attempt.get()))
                    .execute(&mut *tx)
                    .await
                    .with_context(keeping)?;
            }
        }
        for (id, completed_at) in &after.attempts {
            if before.attempts.contains_key(id) {
                continue;
            }
            sqlx::query(
                "INSERT OR REPLACE INTO observed_attempts (run, attempt, completed_at)
                    VALUES (?, ?, ?)",
            )
            .bind(attempt_run(*id)?)
            .bind(i64::from(id.attempt.get()))
            .bind(time_text(*completed_at))
            .execute(&mut *tx)
            .await
            .with_context(keeping)?;
        }
        tx.commit().await.with_context(keeping)
    }
}

fn attempt_run(id: AttemptId) -> Result<i64> {
    i64::try_from(id.run.0).context("a workflow run's id is beyond the database")
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone as _;

    use super::*;
    use crate::store::events::Conflict;

    fn at(hour: u32, minute: u32) -> crate::domain::Timestamp {
        chrono::Utc
            .with_ymd_and_hms(2026, 12, 1, hour, minute, 0)
            .unwrap()
    }

    fn attempt(run: u64, attempt: u32) -> AttemptId {
        AttemptId {
            run: WorkflowRunId(run),
            attempt: NonZeroU32::new(attempt).unwrap(),
        }
    }

    #[test_log::test(tokio::test)]
    async fn what_was_seen_is_read_back_after_the_database_is_opened_again() {
        let dir = tempfile::tempdir().unwrap();
        let record = ObservedRecord::new(Database::open(dir.path()).await.unwrap());
        let nothing = record.load().await.unwrap();
        let first = Observed {
            sight: Some(Sight {
                first_sight: at(10, 0),
                cursor: Cursor(at(9, 58)),
            }),
            items: [
                (
                    Number(42),
                    ItemObserved {
                        through: at(9, 30),
                        at_through: ["comment IC_1".to_string()].into(),
                        conflicts: [].into(),
                    },
                ),
                (
                    Number(50),
                    ItemObserved {
                        through: at(9, 0),
                        at_through: [].into(),
                        conflicts: [].into(),
                    },
                ),
            ]
            .into(),
            attempts: [(attempt(7, 1), at(9, 0))].into(),
        };
        let mut second = first.clone();
        second.sight = Some(Sight {
            first_sight: at(10, 0),
            cursor: Cursor(at(10, 3)),
        });
        second.items.insert(
            Number(50),
            ItemObserved {
                through: at(10, 2),
                at_through: ["merged".to_string(), "review R1".to_string()].into(),
                conflicts: [Conflict {
                    head: "5ff00348cb5a392276a772be09ca518186fc4e3e".into(),
                    base: "0123456789abcdef0123456789abcdef01234567".into(),
                }]
                .into(),
            },
        );
        second.attempts = [(attempt(7, 2), at(10, 1))].into();

        record.keep(&nothing, &first).await.unwrap();
        record.keep(&first, &second).await.unwrap();
        drop(record);
        let reopened = ObservedRecord::new(Database::open(dir.path()).await.unwrap());

        assert_eq!(nothing, Observed::default());
        assert_eq!(reopened.load().await.unwrap(), second);
    }
}
