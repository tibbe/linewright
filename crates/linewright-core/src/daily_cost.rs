//! The daily cost limit: the days that runs' costs add up in, and whether
//! the day's cost holds runs about to start.

use chrono::NaiveDate;

use crate::cost::Money;
use crate::domain::Timestamp;

/// `max-daily-cost`: an amount above zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit(Money);

impl Limit {
    /// The least limit there is: a micro-dollar.
    pub const LEAST: Limit = Limit(Money::MICRO);

    /// `None` where `amount` is zero.
    pub fn new(amount: Money) -> Option<Limit> {
        (amount != Money::ZERO).then_some(Limit(amount))
    }

    pub fn amount(self) -> Money {
        self.0
    }
}

/// The UTC day that `at` falls in.
pub fn day_of(at: Timestamp) -> NaiveDate {
    at.date_naive()
}

/// When `day` begins: 00:00 UTC on it.
pub fn start_of(day: NaiveDate) -> Timestamp {
    day.and_time(chrono::NaiveTime::MIN).and_utc()
}

/// When the UTC day after the one `at` falls in begins, or the last time
/// there is where no day follows it.
pub fn start_of_next_day(at: Timestamp) -> Timestamp {
    day_of(at).succ_opt().map_or(Timestamp::MAX_UTC, start_of)
}

/// When the daily cost limit ends, where `spent`, the day's cost as of
/// `now`, has reached `limit`; `None` where it does not hold runs.
pub fn held_until(spent: Money, limit: Limit, now: Timestamp) -> Option<Timestamp> {
    (spent >= limit.amount()).then(|| start_of_next_day(now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{at, daily_limit, dollars};

    #[test_log::test]
    fn the_limit_holds_runs_until_the_next_utc_day_once_the_days_cost_reaches_it() {
        let now = at("2026-12-31T23:20:00-02:00");
        let next_day = Some(at("2027-01-02T00:00:00Z"));

        assert_eq!(held_until(dollars(49.99), daily_limit(50.0), now), None);
        assert_eq!(held_until(dollars(50.0), daily_limit(50.0), now), next_day);
        assert_eq!(held_until(dollars(73.1), daily_limit(50.0), now), next_day);
    }

    #[test_log::test]
    fn a_limit_is_above_zero() {
        assert_eq!(Limit::new(Money::ZERO), None);
        assert_eq!(
            Limit::new(dollars(0.01)).map(Limit::amount),
            Some(dollars(0.01))
        );
    }
}
