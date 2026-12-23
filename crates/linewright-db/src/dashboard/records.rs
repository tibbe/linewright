//! The cost records that the database keeps.

use anyhow::{Context as _, Result};
use sqlx::Row as _;

use crate::database::{Database, parse_time, time_text};
use linewright_core::cost::{Figures, Usd};
use linewright_core::dashboard::{CostRecord, RecordCost, Source};
use linewright_core::domain::Timestamp;

/// Each agent stage visit of a pipeline run that started at or after `?1`,
/// with the stage of its outermost visit, its start, its end and its cost.
const STAGE_VISITS: &str = "
    WITH RECURSIVE
        started (run) AS (
            SELECT DISTINCT run FROM run_stages WHERE kind = 'agent' AND started_at >= ?1
        ),
        outermost (run, visit, stage) AS (
            SELECT run_stages.run, visit, stage
                FROM run_stages JOIN started ON started.run = run_stages.run
                WHERE parent IS NULL
            UNION ALL
            SELECT inner.run, inner.visit, outermost.stage
                FROM run_stages AS inner
                JOIN outermost ON inner.run = outermost.run AND inner.parent = outermost.visit
        )
    SELECT outermost.stage, visits.started_at, visits.ended_at, visits.cost
        FROM outermost
        JOIN run_stages AS visits ON visits.run = outermost.run AND visits.visit = outermost.visit
        WHERE visits.kind = 'agent' AND visits.started_at >= ?1";

/// The cost record of each agent stage visit of a pipeline run and each
/// benchmark trial's or scorer's session that started at or after `since`.
///
/// # Errors
///
/// When the database fails, or keeps a time or a cost that does not read.
pub async fn cost_records(db: &Database, since: Timestamp) -> Result<Vec<CostRecord>> {
    let reading = || "reading what the sessions cost";
    let since = time_text(since);
    let mut records = Vec::new();
    let visits = sqlx::query(STAGE_VISITS)
        .bind(&since)
        .fetch_all(db.pool())
        .await
        .with_context(reading)?;
    for visit in visits {
        let cost: Option<String> = visit.try_get("cost")?;
        let usd = cost
            .map(|cost| serde_json::from_str::<Figures>(&cost))
            .transpose()
            .with_context(|| "reading a stage's cost")?
            .and_then(|figures| figures.all().usd);
        let ended: Option<String> = visit.try_get("ended_at")?;
        records.push(CostRecord {
            started_at: parse_time(&visit.try_get::<String, _>("started_at")?)?,
            source: Source::Stage(visit.try_get("stage")?),
            cost: match (usd, ended) {
                (Some(usd), _) => RecordCost::Recorded(usd),
                (None, Some(_)) => RecordCost::Missing,
                (None, None) => RecordCost::Pending,
            },
        });
    }
    let sessions =
        sqlx::query("SELECT started_at, money FROM trial_sessions WHERE started_at >= ?")
            .bind(&since)
            .fetch_all(db.pool())
            .await
            .with_context(reading)?;
    for session in sessions {
        let money: Option<f64> = session.try_get("money")?;
        records.push(CostRecord {
            started_at: parse_time(&session.try_get::<String, _>("started_at")?)?,
            source: Source::Benchmarks,
            cost: match money {
                Some(money) => RecordCost::Recorded(
                    Usd::new(money).with_context(|| format!("{money} is not an amount"))?,
                ),
                None => RecordCost::Missing,
            },
        });
    }
    Ok(records)
}

#[cfg(test)]
mod tests;
