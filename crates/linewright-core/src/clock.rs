use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
pub use tokio::time::Instant;

use crate::domain::Timestamp;

/// The time, on the wall and on a clock that never goes back, and sleeps on
/// either, so that a test's clock decides when each sleep on it ends.
#[async_trait]
pub trait Clock: Send + Sync {
    fn now(&self) -> Timestamp;
    /// Returns once [`Clock::now`] is at or past `at`.
    async fn sleep_until(&self, at: Timestamp);
    /// Now, on a clock that never goes back.
    fn instant(&self) -> Instant;
    /// Returns once [`Clock::instant`] is at or past `at`.
    async fn sleep_until_instant(&self, at: Instant);
}

impl dyn Clock + '_ {
    /// Returns once [`Clock::instant`] is `wait` past what it was when this
    /// was called; never, where that is past what an instant holds.
    pub fn sleep(&self, wait: Duration) -> impl Future<Output = ()> + Send + '_ {
        let at = self.instant().checked_add(wait);
        async move {
            match at {
                Some(at) => self.sleep_until_instant(at).await,
                None => std::future::pending().await,
            }
        }
    }
}

impl std::fmt::Debug for dyn Clock + '_ {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Clock")
    }
}

pub struct SystemClock;

#[async_trait]
impl Clock for SystemClock {
    #[expect(
        clippy::disallowed_methods,
        reason = "the system's clocks, which `Clock` stands for"
    )]
    fn now(&self) -> Timestamp {
        chrono::Utc::now()
    }

    async fn sleep_until(&self, at: Timestamp) {
        sleep_until(self, at).await;
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the system's clocks, which `Clock` stands for"
    )]
    fn instant(&self) -> Instant {
        Instant::now()
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "the system's clocks, which `Clock` stands for"
    )]
    async fn sleep_until_instant(&self, at: Instant) {
        tokio::time::sleep_until(at).await;
    }
}

/// A clock that keeps `base`'s pace, its wall's time running from `from` as
/// `base`'s instant runs from when it was made.
pub struct RunningFrom {
    base: Arc<dyn Clock>,
    from: Timestamp,
    made: Instant,
}

impl RunningFrom {
    pub fn new(base: Arc<dyn Clock>, from: Timestamp) -> RunningFrom {
        let made = base.instant();
        RunningFrom { base, from, made }
    }
}

#[async_trait]
impl Clock for RunningFrom {
    fn now(&self) -> Timestamp {
        let elapsed = chrono::TimeDelta::from_std(self.base.instant() - self.made)
            .expect("a running clock is younger than chrono's limit");
        self.from + elapsed
    }

    async fn sleep_until(&self, at: Timestamp) {
        if let Ok(since) = (at - self.from).to_std() {
            self.base.sleep_until_instant(self.made + since).await;
        }
    }

    fn instant(&self) -> Instant {
        self.base.instant()
    }

    async fn sleep_until_instant(&self, at: Instant) {
        self.base.sleep_until_instant(at).await;
    }
}

/// Returns once `clock` is at or past `at`, for a clock that keeps the
/// system's pace.
#[expect(
    clippy::disallowed_methods,
    reason = "the system's clocks, which `Clock` stands for"
)]
async fn sleep_until(clock: &dyn Clock, at: Timestamp) {
    loop {
        let Ok(left) = (at - clock.now()).to_std() else {
            return;
        };
        if left.is_zero() {
            return;
        }
        tokio::time::sleep(left).await;
    }
}
