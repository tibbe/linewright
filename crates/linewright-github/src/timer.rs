use async_trait::async_trait;
use tokio::time::Instant;

/// A monotonic clock, and sleeps on it.
#[async_trait]
pub(crate) trait Timer: Send + Sync {
    /// Now, on a clock that never goes back.
    fn now(&self) -> Instant;

    /// Returns once [`Timer::now`] is at or past `at`.
    async fn sleep_until(&self, at: Instant);
}

impl dyn Timer + '_ {
    /// Returns once [`Timer::now`] is `wait` past what it was when called.
    pub(crate) async fn sleep(&self, wait: std::time::Duration) {
        self.sleep_until(self.now() + wait).await;
    }
}

/// Tokio's clock.
pub(crate) struct Tokio;

#[async_trait]
impl Timer for Tokio {
    fn now(&self) -> Instant {
        Instant::now()
    }

    async fn sleep_until(&self, at: Instant) {
        tokio::time::sleep_until(at).await;
    }
}
