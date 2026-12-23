//! The waits for the harnesses' usage limits under way: which sessions wait,
//! the hold each harness's waits make, and the pause of each waiting
//! session's timeout.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::clock::{Clock, Instant};

use crate::domain::Timestamp;
use crate::harness::HarnessKind;
/// Locks `mutex`, recovering the inner value if a thread panicked while holding it.
pub fn lock_set_whole<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
use crate::transcript;

/// The waits for the harnesses' usage limits under way in one process,
/// `serve`'s or `lw`'s: its clones share them.
#[derive(Clone)]
pub struct UsageLimitWaits(Arc<Registry>);

struct Registry {
    live: Mutex<Live>,
    held: watch::Sender<UsageLimitsHeld>,
}

/// The usage limits in force: one for each harness that a session waits
/// for.
pub type UsageLimitsHeld = BTreeMap<HarnessKind, UsageLimitHeld>;

/// The waits that live, each with its harness and the reset time it stated
/// last, if any.
#[derive(Default)]
struct Live {
    /// How many begins and statements of waits there have been.
    events: u64,
    waits: BTreeMap<WaitId, (HarnessKind, Option<Stated>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct WaitId(u64);

/// A reset time a wait stated, and when, among the begins and statements of
/// waits.
#[derive(Clone, Copy)]
struct Stated {
    event: u64,
    resets_at: Timestamp,
}

impl Live {
    fn event(&mut self) -> u64 {
        let event = self.events;
        self.events += 1;
        event
    }

    fn stated(&mut self, resets_at: Timestamp) -> Stated {
        Stated {
            event: self.event(),
            resets_at,
        }
    }

    fn held(&self) -> UsageLimitsHeld {
        let mut held = UsageLimitsHeld::new();
        for (harness, _) in self.waits.values() {
            held.entry(*harness).or_insert_with(|| UsageLimitHeld {
                resets_at: self
                    .waits
                    .values()
                    .filter(|(waiting, _)| waiting == harness)
                    .filter_map(|(_, stated)| *stated)
                    .max_by_key(|stated| stated.event)
                    .map(|stated| stated.resets_at),
            });
        }
        held
    }
}

/// A harness's usage limit's hold, in force while a session on the harness
/// waits for its usage limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UsageLimitHeld {
    /// The reset time stated last by a session on the harness that waits
    /// now, if any of them stated one.
    pub resets_at: Option<Timestamp>,
}

impl Default for UsageLimitWaits {
    fn default() -> UsageLimitWaits {
        UsageLimitWaits(Arc::new(Registry {
            live: Mutex::default(),
            held: watch::Sender::new(UsageLimitsHeld::new()),
        }))
    }
}

impl std::fmt::Debug for UsageLimitWaits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("UsageLimitWaits")
            .field(&*self.0.held.borrow())
            .finish()
    }
}

impl UsageLimitWaits {
    /// The waits of a session on `harness` that starts now on `clock`, with
    /// the session timeout `timeout` counted on it.
    pub fn session(&self, clock: Arc<dyn Clock>, timeout: Duration, harness: HarnessKind) -> Waits {
        Waits {
            registry: self.clone(),
            deadline: Deadline::after(clock, timeout),
            harness,
        }
    }

    /// The holds, one for each harness that a session waits for, changing
    /// as waits begin, restate their reset time and end.
    pub fn held(&self) -> watch::Receiver<UsageLimitsHeld> {
        self.0.held.subscribe()
    }

    /// Changes the waits with `change`, and the hold with them.
    fn change<T>(&self, change: impl FnOnce(&mut Live) -> T) -> T {
        let mut live = lock_set_whole(&self.0.live);
        let changed = change(&mut live);
        let held = live.held();
        self.0.held.send_if_modified(|was| {
            let differs = *was != held;
            *was = held;
            differs
        });
        changed
    }
}

/// A session's waits for the usage limit, and its deadline, which they
/// pause.
#[derive(Clone, Debug)]
pub struct Waits {
    registry: UsageLimitWaits,
    deadline: Deadline,
    harness: HarnessKind,
}

impl Waits {
    /// When the session times out.
    pub fn deadline(&self) -> &Deadline {
        &self.deadline
    }

    /// Begins a wait `at`, with the reset time `stated`, if one was: until the
    /// [`Waiting`] is dropped, the session's deadline is paused and its
    /// harness's hold is in force. Gives the line to append to the session's
    /// transcript.
    pub fn begin(&self, at: Timestamp, stated: Option<Timestamp>) -> (Waiting, String) {
        self.deadline.pause();
        let id = self.registry.change(|live| {
            let id = WaitId(live.event());
            let stated = stated.map(|resets_at| live.stated(resets_at));
            live.waits.insert(id, (self.harness, stated));
            id
        });
        let waiting = Waiting {
            id,
            waits: self.clone(),
        };
        (waiting, transcript::usage_limit_waiting(at, stated))
    }
}

/// A wait for the usage limit under way, which ends when it is dropped.
#[derive(Debug)]
pub struct Waiting {
    id: WaitId,
    waits: Waits,
}

impl Waiting {
    /// The wait states `at` that the limit resets at `resets_at`. Gives the
    /// line to append to the session's transcript.
    pub fn restate(&mut self, at: Timestamp, resets_at: Timestamp) -> String {
        let id = self.id;
        let harness = self.waits.harness;
        self.waits.registry.change(|live| {
            let stated = live.stated(resets_at);
            live.waits.insert(id, (harness, Some(stated)));
        });
        transcript::usage_limit_waiting(at, Some(resets_at))
    }

    /// Ends the wait `at`. Gives the line to append to the session's
    /// transcript.
    pub fn end(self, at: Timestamp) -> String {
        transcript::usage_limit_waited(at)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let id = self.id;
        self.waits.registry.change(|live| live.waits.remove(&id));
        self.waits.deadline.resume();
    }
}

/// A pause of a [`Deadline`], which ends when dropped.
#[derive(Debug)]
pub struct Paused(Deadline);

impl Drop for Paused {
    fn drop(&mut self) {
        self.0.resume();
    }
}

/// When a session times out: its session timeout counts from its start,
/// less its waits for the usage limit, on its clock. Its clones share it.
#[derive(Clone)]
pub struct Deadline {
    clock: Arc<dyn Clock>,
    counting: Arc<watch::Sender<Counting>>,
}

impl std::fmt::Debug for Deadline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Deadline")
            .field(&*self.counting.borrow())
            .finish()
    }
}

#[derive(Clone, Copy, Debug)]
struct Counting {
    start: Instant,
    timeout: Duration,
    /// How long the waits that ended paused it.
    paused: Duration,
    pause: Option<Pause>,
}

/// A pause of a deadline, while any of its session's waits lives.
#[derive(Clone, Copy, Debug)]
struct Pause {
    since: Instant,
    waits: usize,
}

impl Counting {
    fn counted(&self, now: Instant) -> Duration {
        let pausing = self.pause.map_or(Duration::ZERO, |pause| {
            now.saturating_duration_since(pause.since)
        });
        now.saturating_duration_since(self.start)
            .saturating_sub(self.paused.saturating_add(pausing))
    }

    /// When it is reached, unless it is paused or beyond what an instant
    /// holds.
    fn due(&self) -> Option<Instant> {
        match self.pause {
            Some(_) => None,
            None => self
                .start
                .checked_add(self.timeout.saturating_add(self.paused)),
        }
    }
}

impl Deadline {
    fn after(clock: Arc<dyn Clock>, timeout: Duration) -> Deadline {
        let start = clock.instant();
        Deadline {
            clock,
            counting: Arc::new(watch::Sender::new(Counting {
                start,
                timeout,
                paused: Duration::ZERO,
                pause: None,
            })),
        }
    }

    /// Ends once the session timeout has counted the whole timeout.
    pub async fn reached(&self) {
        let mut changes = self.counting.subscribe();
        loop {
            let due = changes.borrow_and_update().due();
            let paused_or_resumed = async {
                let _ = changes.changed().await;
            };
            match due {
                Some(due) => tokio::select! {
                    () = self.clock.sleep_until_instant(due) => return,
                    () = paused_or_resumed => {},
                },
                None => paused_or_resumed.await,
            }
        }
    }

    /// What the session timeout has counted by now.
    pub fn counted(&self) -> Duration {
        self.counting.borrow().counted(self.clock.instant())
    }

    /// Pauses it from now until the returned guard is dropped, as for
    /// time that the session does not work, such as while Linewright writes
    /// what its result asks for.
    pub fn paused(&self) -> Paused {
        self.pause();
        Paused(self.clone())
    }

    fn pause(&self) {
        let now = self.clock.instant();
        self.counting.send_modify(|counting| {
            counting.pause = Some(match counting.pause {
                Some(pause) => Pause {
                    waits: pause.waits + 1,
                    ..pause
                },
                None => Pause {
                    since: now,
                    waits: 1,
                },
            });
        });
    }

    fn resume(&self) {
        let now = self.clock.instant();
        self.counting.send_modify(|counting| match counting.pause {
            Some(Pause { since, waits: 1 }) => {
                counting.paused = counting
                    .paused
                    .saturating_add(now.saturating_duration_since(since));
                counting.pause = None;
            }
            Some(pause) => {
                counting.pause = Some(Pause {
                    waits: pause.waits - 1,
                    ..pause
                });
            }
            None => {}
        });
    }
}
