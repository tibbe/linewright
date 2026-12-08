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

/// The time as the system's clock would tell it had it read `from` when this
/// was made: it runs on from there at the system's pace.
pub struct RunningFrom {
    from: Timestamp,
    made: Instant,
}

impl RunningFrom {
    #[expect(
        clippy::disallowed_methods,
        reason = "the system's clocks, which `Clock` stands for"
    )]
    pub fn new(from: Timestamp) -> RunningFrom {
        RunningFrom {
            from,
            made: Instant::now(),
        }
    }
}

#[async_trait]
impl Clock for RunningFrom {
    fn now(&self) -> Timestamp {
        let elapsed = chrono::TimeDelta::from_std(self.made.elapsed())
            .expect("a running clock is younger than chrono's limit");
        self.from + elapsed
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
