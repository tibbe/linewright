//! What the board last read of each item, as the database keeps it across
//! restarts.

use anyhow::{Context, Result};
use sqlx::Row as _;
use tracing::warn;

use crate::database::Database;
use linewright_core::board::{BoardItems, ReadItem};
use linewright_core::domain::Number;

/// The database's record of what the board last read of each item: a cache
/// that the store can refill.
#[derive(Clone, Debug)]
pub struct BoardRecord {
    db: Database,
}

impl BoardRecord {
    pub fn new(db: Database) -> BoardRecord {
        BoardRecord { db }
    }

    /// What the board last read of each item: nothing, before it first read
    /// one. An item whose row does not decode, such as one an earlier release
    /// kept in another shape, is left out, so that the board reads it again.
    pub async fn load(&self) -> Result<BoardItems> {
        let rows = sqlx::query("SELECT number, seen, stale FROM board_items")
            .fetch_all(self.db.pool())
            .await
            .context("reading what the board last read of each item")?;
        let mut items = Vec::with_capacity(rows.len());
        for row in rows {
            let seen: &str = row.try_get("seen")?;
            match serde_json::from_str(seen) {
                Ok(seen) => items.push(ReadItem {
                    seen,
                    stale: row.try_get::<i64, _>("stale")? != 0,
                }),
                Err(error) => {
                    let number: i64 = row.try_get("number")?;
                    warn!(item = number, %error, "what the board last read of an item does not decode; it is read again");
                }
            }
        }
        Ok(BoardItems::kept(items))
    }

    /// Keeps `after` as what the board last read, in place of `before`, which
    /// [`BoardRecord::load`] gave or the last keep kept: writing what changed
    /// between them, all at once.
    pub async fn keep(&self, before: &BoardItems, after: &BoardItems) -> Result<()> {
        let keeping = || "keeping what the board last read of each item";
        let (before, after) = (before.read_items(), after.read_items());
        let mut tx = self.db.pool().begin().await.with_context(keeping)?;
        for number in before.keys() {
            if !after.contains_key(number) {
                sqlx::query("DELETE FROM board_items WHERE number = ?")
                    .bind(number_value(*number)?)
                    .execute(&mut *tx)
                    .await
                    .with_context(keeping)?;
            }
        }
        for (number, item) in after {
            if before.get(number) == Some(item) {
                continue;
            }
            sqlx::query(
                "INSERT INTO board_items (number, seen, stale) VALUES (?, ?, ?)
                    ON CONFLICT (number) DO UPDATE SET seen = excluded.seen,
                        stale = excluded.stale",
            )
            .bind(number_value(*number)?)
            .bind(serde_json::to_string(&item.seen).context("writing JSON for the database")?)
            .bind(i64::from(item.stale))
            .execute(&mut *tx)
            .await
            .with_context(keeping)?;
        }
        tx.commit().await.with_context(keeping)
    }
}

fn number_value(number: Number) -> Result<i64> {
    i64::try_from(number.0).context("an item's number is beyond the database")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use chrono::TimeZone as _;

    use super::*;
    use linewright_core::board::{IssueSeen, ItemSeen, PullSeen};
    use linewright_core::domain::{Login, Mergeability, PullState, UndoneCloses};

    fn at(hour: u32) -> linewright_core::domain::Timestamp {
        chrono::Utc
            .with_ymd_and_hms(2026, 12, 1, hour, 0, 0)
            .unwrap()
    }

    fn issue(n: u64, title: &str) -> ItemSeen {
        ItemSeen::Issue(IssueSeen {
            number: Number(n),
            title: title.into(),
            author: Login::new("alice"),
            created_at: at(9),
            updated_at: at(10),
            labels: vec!["ready-for-agent".into()],
            assignees: vec![],
            ready_for_human_since: None,
            open_blockers: vec![],
            parent: Some(Number(1)),
            sub_issues: vec![],
            closed_by: vec![],
            closed: None,
        })
    }

    fn pull(n: u64) -> ItemSeen {
        ItemSeen::Pull(PullSeen {
            number: Number(n),
            title: "Stream the report".into(),
            author: Login::new("factory"),
            created_at: at(9),
            updated_at: at(11),
            labels: vec![],
            assignees: vec![],
            ready_for_human_since: None,
            state: PullState::Merged { at: at(11) },
            undone_closes: UndoneCloses::default(),
            closes: vec![Number(2)],
            checks: vec![],
            mergeability: Mergeability::Clean,
            review_decision: None,
            review_required: false,
            reviewers: vec![Login::new("bob")],
        })
    }

    fn board_items(items: impl IntoIterator<Item = (ItemSeen, bool)>) -> BoardItems {
        BoardItems::kept(
            items
                .into_iter()
                .map(|(seen, stale)| ReadItem { seen, stale }),
        )
    }

    #[test_log::test(tokio::test)]
    async fn what_the_board_read_is_read_back_after_the_database_is_opened_again() {
        let dir = tempfile::tempdir().unwrap();
        let record = BoardRecord::new(
            Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        );
        let nothing = record.load().await.unwrap();
        let first = board_items([
            (issue(1, "Report"), false),
            (issue(2, "Stream it"), false),
            (pull(3), false),
        ]);
        let second = board_items([
            (issue(1, "Report"), true),
            (issue(2, "Stream the report"), false),
        ]);

        record.keep(&nothing, &first).await.unwrap();
        record.keep(&first, &second).await.unwrap();
        drop(record);
        let reopened = BoardRecord::new(
            Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        );

        assert_eq!(nothing, BoardItems::default());
        assert_eq!(reopened.load().await.unwrap(), second);
    }

    #[test_log::test(tokio::test)]
    async fn an_item_whose_row_does_not_decode_is_left_out_and_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
            .await
            .unwrap();
        let record = BoardRecord::new(db.clone());
        let kept = board_items([(issue(1, "Report"), false), (issue(2, "Stream it"), false)]);
        record.keep(&BoardItems::default(), &kept).await.unwrap();
        sqlx::query("UPDATE board_items SET seen = ? WHERE number = 2")
            .bind(r#"{"Issue":{"number":2,"headline":"Stream it"}}"#)
            .execute(db.pool())
            .await
            .unwrap();

        let loaded = record.load().await.unwrap();

        assert_eq!(loaded, board_items([(issue(1, "Report"), false)]));
        let work: BTreeSet<Number> = [1, 2].map(Number).into();
        assert_eq!(loaded.to_read(&work), [Number(2)]);
    }
}
