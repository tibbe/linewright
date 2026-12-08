//! A clock for the tests of waits whose length matters, though not the I/O
//! between them.

use async_trait::async_trait;
use linewright_core::clock::{Clock, Instant};
use linewright_core::domain::Timestamp;

/// Where the wall's time of every skipping clock starts: after every
/// fixture's.
pub(crate) fn wall_start() -> Timestamp {
    "2027-01-01T00:00:00Z".parse().unwrap()
}

/// A clock whose sleeps end at once, each moving its time on to where it
/// ends, so only sleeps on it move it: never I/O, however long that takes.
/// It refuses to sleep past `horizon` from where it started, failing the
/// test that waits on it with a message saying the wait never stopped.
pub(crate) struct Skipping {
    start: Instant,
    now: std::sync::Mutex<Instant>,
    horizon: std::time::Duration,
}

impl Skipping {
    /// A clock refusing to sleep past `horizon` from where it starts.
    pub(crate) fn new(horizon: std::time::Duration) -> Self {
        let start = linewright_core::testing::FakeClock::new().instant();
        Self {
            start,
            now: std::sync::Mutex::new(start),
            horizon,
        }
    }
}

#[async_trait]
impl Clock for Skipping {
    fn now(&self) -> Timestamp {
        let since = self.instant() - self.start;
        wall_start() + chrono::TimeDelta::from_std(since).expect("a test's time fits")
    }

    async fn sleep_until(&self, at: Timestamp) {
        let since = (at - self.now()).to_std().unwrap_or_default();
        self.sleep_until_instant(self.instant() + since).await;
    }

    fn instant(&self) -> Instant {
        *self.now.lock().unwrap()
    }

    async fn sleep_until_instant(&self, at: Instant) {
        assert!(
            at <= self.start + self.horizon,
            "still waiting {:?} after the clock started, past its horizon of {:?}: the wait never stops",
            at - self.start,
            self.horizon
        );
        let mut now = self.now.lock().unwrap();
        *now = (*now).max(at);
    }
}
