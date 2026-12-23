//! What Linewright last saw of the store, as the database keeps it across
//! restarts.

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use anyhow::{Context, Result};
use sqlx::Row as _;

use crate::database::{Database, parse_time, time_text};
use linewright_core::domain::Number;
use linewright_core::git::CommitId;
use linewright_core::store::changes::Cursor;
use linewright_core::store::events::{ItemObserved, Mark, Observed, OptionalEvent, Sight};
use linewright_core::store::json::ChecksConclusion;
use linewright_core::workflow_run::{AttemptId, WorkflowRunId};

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
            marks: BTreeMap::new(),
            heeded: BTreeMap::new(),
            settled: BTreeMap::new(),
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
        for row in sqlx::query("SELECT mark, at FROM observed_marks")
            .fetch_all(pool)
            .await
            .with_context(reading)?
        {
            observed.marks.insert(
                serde_json::from_str(row.try_get("mark")?)
                    .context("reading a push, a check suite or a status seen")?,
                parse_time(row.try_get("at")?)?,
            );
        }
        for row in sqlx::query("SELECT event, since FROM observed_heeded")
            .fetch_all(pool)
            .await
            .with_context(reading)?
        {
            observed.heeded.insert(
                OptionalEvent::from_name(row.try_get("event")?)
                    .context("reading an event that an `on` entry uses")?,
                parse_time(row.try_get("since")?)?,
            );
        }
        for row in sqlx::query("SELECT number, commit_id, conclusion FROM observed_settled")
            .fetch_all(pool)
            .await
            .with_context(reading)?
        {
            let number: i64 = row.try_get("number")?;
            let conclusion: &str = row.try_get("conclusion")?;
            observed
                .settled
                .entry(Number(
                    u64::try_from(number).context("a pull request's number is below 1")?,
                ))
                .or_default()
                .insert(
                    CommitId::from(row.try_get::<&str, _>("commit_id")?),
                    ChecksConclusion::from_name(conclusion).with_context(|| {
                        format!("reading the checks' conclusion `{conclusion}`")
                    })?,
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
        for mark in before.marks.keys() {
            if !after.marks.contains_key(mark) {
                sqlx::query("DELETE FROM observed_marks WHERE mark = ?")
                    .bind(mark_text(mark)?)
                    .execute(&mut *tx)
                    .await
                    .with_context(keeping)?;
            }
        }
        for (mark, at) in &after.marks {
            if before.marks.get(mark) == Some(at) {
                continue;
            }
            sqlx::query("INSERT OR REPLACE INTO observed_marks (mark, at) VALUES (?, ?)")
                .bind(mark_text(mark)?)
                .bind(time_text(*at))
                .execute(&mut *tx)
                .await
                .with_context(keeping)?;
        }
        for event in before.heeded.keys() {
            if !after.heeded.contains_key(event) {
                sqlx::query("DELETE FROM observed_heeded WHERE event = ?")
                    .bind(event.event().name())
                    .execute(&mut *tx)
                    .await
                    .with_context(keeping)?;
            }
        }
        for (event, since) in &after.heeded {
            if before.heeded.get(event) == Some(since) {
                continue;
            }
            sqlx::query("INSERT OR REPLACE INTO observed_heeded (event, since) VALUES (?, ?)")
                .bind(event.event().name())
                .bind(time_text(*since))
                .execute(&mut *tx)
                .await
                .with_context(keeping)?;
        }
        for (number, commits) in &after.settled {
            if before.settled.get(number) == Some(commits) {
                continue;
            }
            let number =
                i64::try_from(number.0).context("an item's number is beyond the database")?;
            for (commit, conclusion) in commits {
                sqlx::query(
                    "INSERT OR REPLACE INTO observed_settled (number, commit_id, conclusion)
                        VALUES (?, ?, ?)",
                )
                .bind(number)
                .bind(commit.as_str())
                .bind(conclusion.name())
                .execute(&mut *tx)
                .await
                .with_context(keeping)?;
            }
        }
        tx.commit().await.with_context(keeping)
    }
}

fn mark_text(mark: &Mark) -> Result<String> {
    serde_json::to_string(mark).context("writing JSON for the database")
}

fn attempt_run(id: AttemptId) -> Result<i64> {
    i64::try_from(id.run.0).context("a workflow run's id is beyond the database")
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone as _;

    use super::*;
    use linewright_core::store::changes::PushId;
    use linewright_core::store::events::Conflict;

    fn at(hour: u32, minute: u32) -> linewright_core::domain::Timestamp {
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
        let record = ObservedRecord::new(
            Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        );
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
            marks: [
                (
                    Mark::Push(PushId {
                        branch: "main".into(),
                        before: None,
                        after: "a883593c5ae1cc5bfde8c850aa168b45646cc7d1".into(),
                    }),
                    at(9, 10),
                ),
                (
                    Mark::CiWatched {
                        commit: "a883593c5ae1cc5bfde8c850aa168b45646cc7d1".into(),
                    },
                    at(9, 10),
                ),
                (Mark::Suite(127_244_669_569), at(9, 20)),
            ]
            .into(),
            heeded: [
                (OptionalEvent::Push, at(10, 0)),
                (OptionalEvent::CheckSuiteCompleted, at(10, 0)),
            ]
            .into(),
            settled: [
                (
                    Number(50),
                    [(
                        CommitId::from("5ff00348cb5a392276a772be09ca518186fc4e3e"),
                        ChecksConclusion::Failure,
                    )]
                    .into(),
                ),
                (
                    Number(51),
                    [(
                        CommitId::from("a883593c5ae1cc5bfde8c850aa168b45646cc7d1"),
                        ChecksConclusion::Success,
                    )]
                    .into(),
                ),
            ]
            .into(),
        };
        let mut second = first.clone();
        second.settled.insert(
            Number(50),
            [
                (
                    CommitId::from("5ff00348cb5a392276a772be09ca518186fc4e3e"),
                    ChecksConclusion::Success,
                ),
                (
                    CommitId::from("1111111111111111111111111111111111111111"),
                    ChecksConclusion::Failure,
                ),
            ]
            .into(),
        );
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
        second.marks.remove(&Mark::Suite(127_244_669_569));
        second.marks.insert(
            Mark::Status {
                commit: "a883593c5ae1cc5bfde8c850aa168b45646cc7d1".into(),
                context: "ci/build".into(),
            },
            at(10, 2),
        );

        second.heeded.remove(&OptionalEvent::Push);
        second
            .heeded
            .insert(OptionalEvent::WorkflowRunCompleted, at(10, 3));

        record.keep(&nothing, &first).await.unwrap();
        record.keep(&first, &second).await.unwrap();
        drop(record);
        let reopened = ObservedRecord::new(
            Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        );

        assert_eq!(nothing, Observed::default());
        assert_eq!(reopened.load().await.unwrap(), second);
    }

    #[test_log::test(tokio::test)]
    async fn an_upgrade_has_each_optional_event_heeded_since_linewright_first_saw_the_repository() {
        let dir = tempfile::tempdir().unwrap();
        let before = Database::before_observed_heeded(dir.path()).await;
        sqlx::raw_sql(
            "INSERT INTO observed (id, first_sight, cursor)
                VALUES (1, '2026-12-01T09:00:00.000Z', '2026-12-02T09:00:00.000Z');",
        )
        .execute(before.pool())
        .await
        .unwrap();
        drop(before);

        let observed = ObservedRecord::new(
            Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        )
        .load()
        .await
        .unwrap();

        assert_eq!(
            observed.heeded,
            [
                (OptionalEvent::Push, at(9, 0)),
                (OptionalEvent::PullRequestSynchronized, at(9, 0)),
                (OptionalEvent::CheckSuiteCompleted, at(9, 0)),
                (OptionalEvent::CommitStatus, at(9, 0)),
                (OptionalEvent::WorkflowRunCompleted, at(9, 0)),
            ]
            .into()
        );
    }

    #[test_log::test(tokio::test)]
    async fn an_upgrade_forgets_the_pushes_seen_by_their_ids_and_heeds_push_only_after_them() {
        let dir = tempfile::tempdir().unwrap();
        let before = Database::before_no_push_id_marks(dir.path()).await;
        sqlx::raw_sql(
            r#"INSERT INTO observed (id, first_sight, cursor)
                VALUES (1, '2026-12-01T09:00:00.000Z', '2026-12-01T10:00:00.000Z');
            INSERT INTO observed_heeded (event, since) VALUES
                ('push', '2026-12-01T09:00:00.000Z'),
                ('commit_status', '2026-12-01T09:00:00.000Z');
            INSERT INTO observed_marks (mark, at) VALUES
                ('{"push":{"id":"52933200130","commit":"1509ff2cfd68e37315d6cc5999d9f5fbc6b4aceb"}}',
                    '2026-12-01T09:05:00.000Z'),
                ('{"push":{"id":"52933200135","commit":"a883593c5ae1cc5bfde8c850aa168b45646cc7d1"}}',
                    '2026-12-01T09:10:00.000Z'),
                ('{"pushed":{"commit":"a883593c5ae1cc5bfde8c850aa168b45646cc7d1"}}',
                    '2026-12-01T09:10:00.000Z'),
                ('{"suite":127244669569}', '2026-12-01T09:20:00.000Z');"#,
        )
        .execute(before.pool())
        .await
        .unwrap();
        drop(before);

        let observed = ObservedRecord::new(
            Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        )
        .load()
        .await
        .unwrap();

        assert_eq!(
            observed.marks,
            [
                (
                    Mark::CiWatched {
                        commit: "a883593c5ae1cc5bfde8c850aa168b45646cc7d1".into(),
                    },
                    at(9, 10),
                ),
                (Mark::Suite(127_244_669_569), at(9, 20)),
            ]
            .into()
        );
        assert_eq!(
            observed.heeded,
            [
                (OptionalEvent::Push, at(9, 10)),
                (OptionalEvent::CommitStatus, at(9, 0)),
            ]
            .into(),
            "a push read again, at or before the latest forgotten, is no event"
        );
    }

    #[test_log::test(tokio::test)]
    async fn an_upgrade_watches_for_ci_only_the_commits_pushed_after_first_sight_while_ci_was_used()
    {
        let dir = tempfile::tempdir().unwrap();
        let before = Database::before_ci_watched_marks(dir.path()).await;
        sqlx::raw_sql(
            r#"INSERT INTO observed (id, first_sight, cursor)
                VALUES (1, '2026-12-01T09:00:00.000Z', '2026-12-01T11:00:00.000Z');
            INSERT INTO observed_heeded (event, since) VALUES
                ('push', '2026-12-01T09:00:00.000Z'),
                ('commit_status', '2026-12-01T10:00:00.000Z'),
                ('check_suite_completed', '2026-12-01T09:30:00.000Z');
            INSERT INTO observed_marks (mark, at) VALUES
                ('{"pushed":{"commit":"1111111111111111111111111111111111111111"}}',
                    '2026-12-01T08:59:00.000Z'),
                ('{"pushed":{"commit":"2222222222222222222222222222222222222222"}}',
                    '2026-12-01T09:20:00.000Z'),
                ('{"pushed":{"commit":"3333333333333333333333333333333333333333"}}',
                    '2026-12-01T09:40:00.000Z'),
                ('{"push":{"branch":"main","before":"3333333333333333333333333333333333333333","after":"4444444444444444444444444444444444444444"}}',
                    '2026-12-01T09:45:00.000Z'),
                ('{"pushed":{"commit":"4444444444444444444444444444444444444444"}}',
                    '2026-12-01T09:45:00.000Z'),
                ('{"push":{"branch":"other","before":null,"after":"4444444444444444444444444444444444444444"}}',
                    '2026-12-01T09:50:00.000Z'),
                ('{"push":{"branch":"next","before":null,"after":"5555555555555555555555555555555555555555"}}',
                    '2026-12-01T09:55:00.000Z'),
                ('{"suite":127244669569}', '2026-12-01T09:56:00.000Z');"#,
        )
        .execute(before.pool())
        .await
        .unwrap();
        drop(before);

        let observed = ObservedRecord::new(
            Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        )
        .load()
        .await
        .unwrap();

        let push = |branch: &str, from: Option<&str>, after: &str| {
            Mark::Push(PushId {
                branch: branch.into(),
                before: from.map(Into::into),
                after: after.into(),
            })
        };
        let watched = |commit: &str| Mark::CiWatched {
            commit: commit.into(),
        };
        assert_eq!(
            observed.marks,
            [
                (
                    push(
                        "main",
                        Some("3333333333333333333333333333333333333333"),
                        "4444444444444444444444444444444444444444",
                    ),
                    at(9, 45),
                ),
                (
                    push("other", None, "4444444444444444444444444444444444444444"),
                    at(9, 50),
                ),
                (
                    push("next", None, "5555555555555555555555555555555555555555"),
                    at(9, 55),
                ),
                (
                    watched("3333333333333333333333333333333333333333"),
                    at(9, 40),
                ),
                (
                    watched("4444444444444444444444444444444444444444"),
                    at(9, 50),
                ),
                (
                    watched("5555555555555555555555555555555555555555"),
                    at(9, 55),
                ),
                (Mark::Suite(127_244_669_569), at(9, 56)),
            ]
            .into(),
            "a commit pushed before first sight, or before a CI event was used, is not watched; \
             one pushed twice is watched from its later push"
        );
    }

    #[test_log::test(tokio::test)]
    async fn an_upgrade_before_linewright_saw_the_repository_heeds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        drop(Database::before_observed_heeded(dir.path()).await);

        let observed = ObservedRecord::new(
            Database::upgrade(dir.path(), &crate::database::UpgradeSettings::for_tests())
                .await
                .unwrap(),
        )
        .load()
        .await
        .unwrap();

        assert_eq!(observed, Observed::default());
    }
}
