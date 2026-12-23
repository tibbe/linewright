use std::path::Path;
use std::sync::Arc;

use crate::session::Cancellation;
use crate::trial::{Configuration, Under};
use linewright_core::testing::{FakeClock, write_files};
use linewright_core::usage_limit::{UsageLimitWaits, UsageLimitsHeld};

/// What the benchmark runner runs a trial or a scorer under: a cancellation
/// that nothing else holds, and sessions whose waits for the usage limit
/// make a hold, each value of which it gives is kept in, in order, as a task
/// spawned on the current tokio runtime sees it change; its clock keeps
/// `clock`'s pace.
pub fn under_reporting(clock: Arc<FakeClock>) -> (Under, Held) {
    let usage_limit = UsageLimitWaits::default();
    let held = Held::default();
    let mut watched = usage_limit.held();
    tokio::spawn({
        let held = held.clone();
        async move {
            while watched.changed().await.is_ok() {
                let now = watched.borrow_and_update().clone();
                held.0.send_modify(|values| values.push(now));
            }
        }
    });
    let under = Under {
        cancel: Cancellation::default(),
        usage_limit,
        clock,
    };
    (under, held)
}

/// The values the usage limits' holds took, in order.
#[derive(Clone, Debug, Default)]
pub struct Held(Arc<tokio::sync::watch::Sender<Vec<UsageLimitsHeld>>>);

impl Held {
    /// The values so far.
    pub fn values(&self) -> Vec<UsageLimitsHeld> {
        self.0.borrow().clone()
    }

    /// Returns once the values so far are `done`.
    pub async fn until(&self, done: impl FnMut(&Vec<UsageLimitsHeld>) -> bool) {
        self.0
            .subscribe()
            .wait_for(done)
            .await
            .expect("the values are kept");
    }
}

/// What the benchmark runner runs a trial or a scorer under, with a hold
/// that nothing watches.
pub fn under_unread() -> Under {
    Under {
        cancel: Cancellation::default(),
        usage_limit: UsageLimitWaits::default(),
        clock: Arc::new(FakeClock::new()),
    }
}

/// The configuration in `dir`, holding `files` by their paths in it.
pub fn configuration(dir: &Path, files: &[(&str, &str)]) -> Configuration {
    std::fs::create_dir_all(dir).unwrap();
    write_files(dir, files);
    Configuration::read(dir).unwrap_or_else(|e| panic!("{e}"))
}

/// The names of the entries in `dir`.
pub fn entries(dir: &Path) -> Vec<String> {
    let mut names = vec![];
    for entry in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("listing {}: {e}", dir.display()))
    {
        let entry = entry.unwrap_or_else(|e| panic!("listing {}: {e}", dir.display()));
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    names
}
