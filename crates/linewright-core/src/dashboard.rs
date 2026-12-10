//! What the Dashboard shows: the token cost of every session Linewright
//! ran, by stage, over a window of UTC days.

mod records;

pub use records::cost_records;

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt;

use chrono::{Datelike as _, Days, NaiveDate};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::cost::Usd;
use crate::domain::Timestamp;

/// A window of whole UTC days, ending with today. It serializes as, and
/// parses from, its [`Window::value`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum Window {
    #[default]
    #[serde(rename = "7d")]
    Last7Days,
    #[serde(rename = "30d")]
    Last30Days,
    #[serde(rename = "90d")]
    Last90Days,
}

impl Window {
    pub const ALL: [Window; 3] = [Window::Last7Days, Window::Last30Days, Window::Last90Days];

    /// The window whose [`Window::value`] is `value`, `None` for any other.
    pub fn parse(value: &str) -> Option<Window> {
        Window::ALL
            .into_iter()
            .find(|window| window.value() == value)
    }

    /// Its value, such as `"7d"`.
    pub fn value(self) -> &'static str {
        match self {
            Window::Last7Days => "7d",
            Window::Last30Days => "30d",
            Window::Last90Days => "90d",
        }
    }

    /// Its name, such as `"Last 7 days"`.
    pub fn label(self) -> &'static str {
        match self {
            Window::Last7Days => "Last 7 days",
            Window::Last30Days => "Last 30 days",
            Window::Last90Days => "Last 90 days",
        }
    }

    /// The first day of the window that ends with `today`.
    pub fn first_day(self, today: NaiveDate) -> NaiveDate {
        today - Days::new(self.days() - 1)
    }

    fn days(self) -> u64 {
        match self {
            Window::Last7Days => 7,
            Window::Last30Days => 30,
            Window::Last90Days => 90,
        }
    }

    /// The buckets of the window that ends with `today`, oldest first: one
    /// for each day, or for the last 90 days one for each ISO week, the
    /// first and last cut to the window.
    fn buckets(self, today: NaiveDate) -> Vec<Bucket> {
        let mut buckets = Vec::new();
        let mut first = self.first_day(today);
        while first <= today {
            let last = match self {
                Window::Last7Days | Window::Last30Days => first,
                Window::Last90Days => {
                    let to_sunday = 6 - first.weekday().num_days_from_monday();
                    (first + Days::new(u64::from(to_sunday))).min(today)
                }
            };
            buckets.push(Bucket { first, last });
            first = last + Days::new(1);
        }
        buckets
    }
}

/// An amount in whole micro-dollars, so that sums of it are exact in any
/// order. It shows in dollars to the nearest cent, such as `"$42.18"`, and
/// serializes as a number of dollars.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, JsonSchema,
)]
#[serde(into = "f64")]
pub struct Money(u64);

impl Money {
    pub const ZERO: Money = Money(0);

    const MICROS_PER_DOLLAR: f64 = 1_000_000.0;

    const MICROS_PER_CENT: u64 = 10_000;
}

impl From<Usd> for Money {
    /// Rounds to the nearest micro-dollar.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a `Usd` is finite and not negative, and the cast saturates past `u64`"
    )]
    fn from(usd: Usd) -> Money {
        Money((usd.dollars() * Money::MICROS_PER_DOLLAR).round() as u64)
    }
}

impl From<Money> for f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "amounts below 2^53 micro-dollars, $9 billion, are exact"
    )]
    fn from(money: Money) -> f64 {
        money.0 as f64 / Money::MICROS_PER_DOLLAR
    }
}

impl std::ops::Add for Money {
    type Output = Money;

    /// Saturates at the most a `u64` of micro-dollars holds.
    fn add(self, other: Money) -> Money {
        Money(self.0.saturating_add(other.0))
    }
}

impl std::ops::AddAssign for Money {
    fn add_assign(&mut self, other: Money) {
        *self = *self + other;
    }
}

impl std::iter::Sum for Money {
    fn sum<I: Iterator<Item = Money>>(iter: I) -> Money {
        iter.fold(Money::ZERO, |sum, money| sum + money)
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cents = self.0.saturating_add(Money::MICROS_PER_CENT / 2) / Money::MICROS_PER_CENT;
        write!(f, "${}.{:02}", cents / 100, cents % 100)
    }
}

/// What a cost record is the cost of.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// A stage visit of a pipeline run, by the name of the stage of its
    /// outermost visit as the run recorded it.
    Stage(String),
    /// A benchmark trial's session or scorer session.
    Benchmarks,
}

/// What a cost record cost.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RecordCost {
    Recorded(Usd),
    /// Ended without a cost.
    Missing,
    /// In flight, with no cost yet.
    Pending,
}

/// The cost of one stage visit or benchmark session, and when it started.
#[derive(Clone, Debug, PartialEq)]
pub struct CostRecord {
    pub started_at: Timestamp,
    pub source: Source,
    pub cost: RecordCost,
}

/// The Cost by stage figures of a window.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct CostByStage {
    window: Window,
    total: Money,
    without_cost: u32,
    buckets: Vec<Bucket>,
    series: Vec<Series>,
}

impl CostByStage {
    pub fn window(&self) -> Window {
        self.window
    }

    /// The sum of every series across every bucket.
    pub fn total(&self) -> Money {
        self.total
    }

    /// The count of the ended records in the window without a cost.
    pub fn without_cost(&self) -> u32 {
        self.without_cost
    }

    /// Oldest first.
    pub fn buckets(&self) -> &[Bucket] {
        &self.buckets
    }

    /// In stack order, bottom first, with Other last; none when nothing in
    /// the window has cost.
    pub fn series(&self) -> &[Series] {
        &self.series
    }
}

/// A span of whole UTC days, from `first` to `last` inclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Bucket {
    first: NaiveDate,
    last: NaiveDate,
}

impl Bucket {
    pub fn first(&self) -> NaiveDate {
        self.first
    }

    pub fn last(&self) -> NaiveDate {
        self.last
    }
}

/// A series of costs, one for each bucket of its window.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct Series {
    name: SeriesName,
    costs: Vec<Money>,
}

impl Series {
    pub fn name(&self) -> &SeriesName {
        &self.name
    }

    /// One for each bucket, in the order of the buckets.
    pub fn costs(&self) -> &[Money] {
        &self.costs
    }

    fn total(&self) -> Money {
        self.costs.iter().copied().sum()
    }
}

/// The name of a series, which it shows and serializes as: a stage's name,
/// `"Benchmarks"` or `"Other"`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(into = "String")]
pub enum SeriesName {
    Stage(String),
    Benchmarks,
    Other,
}

impl fmt::Display for SeriesName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SeriesName::Stage(stage) => f.write_str(stage),
            SeriesName::Benchmarks => f.write_str("Benchmarks"),
            SeriesName::Other => f.write_str("Other"),
        }
    }
}

impl From<SeriesName> for String {
    fn from(name: SeriesName) -> String {
        name.to_string()
    }
}

/// How many series show by name; the rest combine into Other.
const NAMED_SERIES: usize = 7;

/// The Cost by stage figures of `window`, ending with `today`, of
/// `records`. A record counts in the bucket of the UTC day it started, and
/// not at all where that day is outside the window.
pub fn cost_by_stage(
    window: Window,
    today: NaiveDate,
    records: impl IntoIterator<Item = CostRecord>,
) -> CostByStage {
    let buckets = window.buckets(today);
    let first_day = window.first_day(today);
    let mut without_cost = 0_u32;
    let mut by_source: BTreeMap<Source, Vec<Money>> = BTreeMap::new();
    for record in records {
        let day = record.started_at.date_naive();
        if day < first_day || day > today {
            continue;
        }
        match record.cost {
            RecordCost::Recorded(usd) => {
                let bucket = buckets.partition_point(|bucket| bucket.last < day);
                by_source
                    .entry(record.source)
                    .or_insert_with(|| vec![Money::ZERO; buckets.len()])[bucket] +=
                    Money::from(usd);
            }
            RecordCost::Missing => without_cost = without_cost.saturating_add(1),
            RecordCost::Pending => {}
        }
    }
    let mut benchmarks = None;
    let mut stages = Vec::new();
    for (source, costs) in by_source {
        if costs.iter().all(|&cost| cost == Money::ZERO) {
            continue;
        }
        match source {
            Source::Stage(stage) => stages.push(Series {
                name: SeriesName::Stage(stage),
                costs,
            }),
            Source::Benchmarks => {
                benchmarks = Some(Series {
                    name: SeriesName::Benchmarks,
                    costs,
                });
            }
        }
    }
    stages.sort_by_cached_key(stack_key);
    let slots = NAMED_SERIES - usize::from(benchmarks.is_some());
    let others = stages.split_off(slots.min(stages.len()));
    let mut series = stages;
    series.extend(benchmarks);
    series.sort_by_cached_key(stack_key);
    if !others.is_empty() {
        series.push(Series {
            name: SeriesName::Other,
            costs: (0..buckets.len())
                .map(|bucket| others.iter().map(|other| other.costs[bucket]).sum())
                .collect(),
        });
    }
    CostByStage {
        window,
        total: series.iter().map(Series::total).sum(),
        without_cost,
        buckets,
        series,
    }
}

/// Where `series` goes among named series: the highest total first, ties
/// alphabetically by name.
fn stack_key(series: &Series) -> (Reverse<Money>, String, String) {
    let name = series.name.to_string();
    (Reverse(series.total()), name.to_lowercase(), name)
}

#[cfg(test)]
mod tests;
