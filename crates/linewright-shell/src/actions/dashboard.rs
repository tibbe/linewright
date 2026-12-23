//! The Dashboard's read.

use anyhow::Result;
use chrono::NaiveTime;
use schemars::JsonSchema;
use serde::Serialize;

use crate::access::{Permit, Read};
use crate::api::Sources;
use linewright_core::dashboard::{CostByStage, Window, cost_by_stage};
use linewright_db::dashboard::cost_records;

/// What Dashboard shows.
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct DashboardScreen {
    pub cost_by_stage: CostByStage,
}

/// The Dashboard over `window`, ending with today in UTC.
///
/// # Errors
///
/// When the database fails, or keeps a time or a cost that does not read.
pub async fn get_dashboard(
    _: &Permit<Read>,
    sources: &Sources,
    window: Window,
) -> Result<DashboardScreen> {
    let today = sources.clock.now().date_naive();
    let since = window.first_day(today).and_time(NaiveTime::MIN).and_utc();
    let records = cost_records(sources.runs.database(), since).await?;
    Ok(DashboardScreen {
        cost_by_stage: cost_by_stage(window, today, records),
    })
}
