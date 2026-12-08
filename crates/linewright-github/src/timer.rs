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
    #[expect(
        clippy::disallowed_methods,
        reason = "tokio's clock, which `Timer` stands for"
    )]
    fn now(&self) -> Instant {
        Instant::now()
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "tokio's clock, which `Timer` stands for"
    )]
    async fn sleep_until(&self, at: Instant) {
        tokio::time::sleep_until(at).await;
    }
}

/// A timer whose sleeps end at once, each moving its time on to where it
/// ends, so only sleeps on it move it: never I/O, however long that takes.
/// It refuses to sleep past `horizon` from where it started, failing the
/// test that waits on it with a message saying the wait never stopped.
#[cfg(test)]
pub(crate) struct Skipping {
    start: Instant,
    now: std::sync::Mutex<Instant>,
    horizon: std::time::Duration,
}

#[cfg(test)]
impl Skipping {
    /// A timer starting now, refusing to sleep past `horizon` from it.
    #[expect(
        clippy::disallowed_methods,
        reason = "tokio's clock, which `Timer` stands for"
    )]
    pub(crate) fn new(horizon: std::time::Duration) -> Self {
        let start = Instant::now();
        Self {
            start,
            now: std::sync::Mutex::new(start),
            horizon,
        }
    }
}

#[cfg(test)]
#[async_trait]
impl Timer for Skipping {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap()
    }

    async fn sleep_until(&self, at: Instant) {
        assert!(
            at <= self.start + self.horizon,
            "still waiting {:?} after the timer started, past its horizon of {:?}: the wait never stops",
            at - self.start,
            self.horizon
        );
        let mut now = self.now.lock().unwrap();
        *now = (*now).max(at);
    }
}
