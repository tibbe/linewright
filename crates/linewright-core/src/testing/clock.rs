use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};

use crate::clock::{Clock, Instant};
use crate::domain::Timestamp;

/// The time the functional core is asked at.
pub const NOW: &str = "2026-10-01T12:00:30Z";

/// The time a [`FakeClock`] starts at.
pub const STARTED: &str = "2026-10-01T12:00:00Z";

/// The `Timestamp` the RFC 3339 `time` names.
pub fn at(time: &str) -> Timestamp {
    DateTime::parse_from_rfc3339(time)
        .unwrap()
        .with_timezone(&Utc)
}

/// A clock that moves only when advanced, and whose every reading of the
/// wall moves that on a second; its sleeps on either clock end only once
/// it is advanced past them, and it records each as it begins.
pub struct FakeClock {
    now: Mutex<Hands>,
    advanced: tokio::sync::Notify,
    sleeps: tokio::sync::mpsc::UnboundedSender<Timestamp>,
    slept: tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Timestamp>>,
    waits: tokio::sync::mpsc::UnboundedSender<Duration>,
    waited: tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Duration>>,
}

/// Where a fake clock's two clocks have got to: the wall's time, and how far
/// it has been advanced since it started.
struct Hands {
    wall: Timestamp,
    advanced: Duration,
}

/// Where every fake clock's [`Clock::instant`] starts: one instant for all of
/// them, so that each moves only as it is advanced.
#[expect(
    clippy::disallowed_methods,
    reason = "where every fake clock starts, which any one instant will do for"
)]
fn epoch() -> Instant {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *EPOCH.get_or_init(Instant::now)
}

/// Returns once `reached` holds, looking again each time `advanced` wakes
/// its waiters.
async fn until_advanced_to(advanced: &tokio::sync::Notify, reached: impl Fn() -> bool) {
    loop {
        let woken = advanced.notified();
        if reached() {
            return;
        }
        woken.await;
    }
}

impl FakeClock {
    pub fn new() -> FakeClock {
        let (sleeps, slept) = tokio::sync::mpsc::unbounded_channel();
        let (waits, waited) = tokio::sync::mpsc::unbounded_channel();
        FakeClock {
            now: Mutex::new(Hands {
                wall: at(STARTED),
                advanced: Duration::ZERO,
            }),
            advanced: tokio::sync::Notify::new(),
            sleeps,
            slept: tokio::sync::Mutex::new(slept),
            waits,
            waited: tokio::sync::Mutex::new(waited),
        }
    }

    /// Moves both of its clocks on by `by`, ending the sleeps that are due.
    ///
    /// # Panics
    ///
    /// Where `by` is negative: neither of its clocks goes back.
    pub fn advance(&self, by: TimeDelta) {
        let mut now = self.now.lock().unwrap();
        now.wall += by;
        now.advanced += by.to_std().expect("a fake clock moves forward");
        drop(now);
        self.advanced.notify_waiters();
    }

    /// The time the next sleep on the wall's clock to begin sleeps until,
    /// waiting for one to begin.
    pub async fn next_sleep(&self) -> Timestamp {
        // A timeout here would fire while git runs: paused time auto-advances
        // (<https://docs.rs/tokio/latest/tokio/time/fn.pause.html>).
        self.slept.lock().await.recv().await.unwrap()
    }

    /// How far past where the clock started the next sleep on
    /// [`Clock::instant`] to begin ends, waiting for one to begin.
    pub async fn next_wait(&self) -> Duration {
        self.waited.lock().await.recv().await.unwrap()
    }

    /// How far it has been advanced since it started.
    pub fn advanced(&self) -> Duration {
        self.now.lock().unwrap().advanced
    }
}

impl Default for FakeClock {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Clock for FakeClock {
    fn now(&self) -> Timestamp {
        let mut now = self.now.lock().unwrap();
        now.wall += TimeDelta::seconds(1);
        now.wall
    }

    async fn sleep_until(&self, at: Timestamp) {
        let _ = self.sleeps.send(at);
        until_advanced_to(&self.advanced, || self.now.lock().unwrap().wall >= at).await;
    }

    fn instant(&self) -> Instant {
        epoch() + self.advanced()
    }

    async fn sleep_until_instant(&self, at: Instant) {
        let _ = self.waits.send(at.saturating_duration_since(epoch()));
        until_advanced_to(&self.advanced, || self.instant() >= at).await;
    }
}

/// A clock that holds still at [`STARTED`] until it is advanced, unlike a
/// [`FakeClock`], whose every reading moves it on a second.
pub struct StillClock {
    now: Mutex<Timestamp>,
    advanced: tokio::sync::Notify,
}

impl Default for StillClock {
    fn default() -> Self {
        Self::new()
    }
}

impl StillClock {
    pub fn new() -> StillClock {
        StillClock {
            now: Mutex::new(at(STARTED)),
            advanced: tokio::sync::Notify::new(),
        }
    }

    pub fn advance(&self, by: TimeDelta) {
        *self.now.lock().unwrap() += by;
        self.advanced.notify_waiters();
    }
}

#[async_trait]
impl Clock for StillClock {
    fn now(&self) -> Timestamp {
        *self.now.lock().unwrap()
    }

    async fn sleep_until(&self, at: Timestamp) {
        until_advanced_to(&self.advanced, || *self.now.lock().unwrap() >= at).await;
    }

    fn instant(&self) -> Instant {
        let since = (*self.now.lock().unwrap() - at(STARTED))
            .to_std()
            .expect("a still clock moves forward");
        epoch() + since
    }

    async fn sleep_until_instant(&self, at: Instant) {
        until_advanced_to(&self.advanced, || self.instant() >= at).await;
    }
}
