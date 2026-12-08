use std::sync::Arc;
use std::time::Duration;

use crate::clock::{Clock, Instant};
use crate::domain::Timestamp;

/// When polls start: each one interval after the previous poll started, and
/// at once after a poll that took longer than the interval, never alongside
/// it.
pub struct Cadence {
    clock: Arc<dyn Clock>,
    interval: Duration,
    due: Instant,
}

impl Cadence {
    /// A cadence on `clock` whose first poll is due at once.
    pub fn new(clock: Arc<dyn Clock>, interval: Duration) -> Cadence {
        let due = clock.instant();
        Cadence {
            clock,
            interval,
            due,
        }
    }

    /// Starts a poll at `now`, and returns the time the next poll is due at:
    /// one interval later.
    pub fn start(&mut self, now: Timestamp) -> Timestamp {
        self.due = self.clock.instant() + self.interval;
        now + self.interval
    }

    /// Returns once the next poll is due, at once when it is overdue.
    pub async fn due(&self) {
        self.clock.sleep_until_instant(self.due).await;
    }
}

#[cfg(test)]
mod tests {
    use std::pin::pin;

    use futures_util::FutureExt;

    use super::*;
    use crate::testing::FakeClock;

    fn millis(offsets: &[u64]) -> Vec<Duration> {
        offsets.iter().copied().map(Duration::from_millis).collect()
    }

    fn at(time: &str) -> Timestamp {
        time.parse().unwrap()
    }

    /// When each poll started, as offsets from the first, for polls that take
    /// `durations` and a wait for the next poll woken every `wake_every`
    /// between them, as a select's other branches wake it.
    async fn starts(durations: &[Duration], wake_every: Duration) -> Vec<Duration> {
        let clock = Arc::new(FakeClock::new());
        let mut cadence = Cadence::new(clock.clone(), Duration::from_millis(100));
        let mut starts = vec![];
        for duration in durations {
            loop {
                let woken = clock.advanced() + wake_every;
                let due = pin!(cadence.due()).now_or_never();
                let ends = clock.next_wait().await;
                if due.is_some() {
                    break;
                }
                let by = ends.min(woken).saturating_sub(clock.advanced());
                clock.advance(chrono::TimeDelta::from_std(by).unwrap());
            }
            starts.push(clock.advanced());
            cadence.start(at("2026-10-01T12:00:00Z"));
            clock.advance(chrono::TimeDelta::from_std(*duration).unwrap());
        }
        starts
    }

    #[test_log::test(tokio::test)]
    async fn a_poll_starts_one_interval_after_the_previous_poll_started() {
        let polls = millis(&[10, 250, 30, 30, 180, 10]);

        let starts = starts(&polls, Duration::from_hours(1)).await;

        assert_eq!(starts, millis(&[0, 100, 350, 450, 550, 730]));
    }

    #[test_log::test(tokio::test)]
    async fn wakes_between_polls_do_not_move_the_next_poll() {
        let polls = millis(&[10, 250, 30, 30, 180, 10]);

        let starts = starts(&polls, Duration::from_millis(30)).await;

        assert_eq!(starts, millis(&[0, 100, 350, 450, 550, 730]));
    }
}
