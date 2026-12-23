//! Says in the log which step of a poll or a refresh takes long.

use std::fmt;
use std::future::Future;
use std::pin::pin;
use std::time::Duration;

use tracing::warn;

use crate::clock::Clock;

/// How long a step takes before the log says that it takes long.
pub const LONG: Duration = Duration::from_secs(10);

/// A step that a poll or a refresh takes.
#[derive(Clone, Copy, Debug)]
pub enum Step {
    ReadingFiles,
    ReadingChanges,
    ReadingDelivered,
    ReadingEventItems,
    Dispatching,
    ReadingBoardItems,
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Step::ReadingFiles => "reading Linewright's files",
            Step::ReadingChanges => "reading what changed",
            Step::ReadingDelivered => "reading what deliveries name",
            Step::ReadingEventItems => "reading the items of events",
            Step::Dispatching => "ending waits and starting runs",
            Step::ReadingBoardItems => "reading the board's items",
        })
    }
}

/// The number of items a step read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Items(pub usize);

/// What a step's outcome says of how much it read.
pub trait Amount {
    /// The number of items read, where the step counts them.
    fn items(&self) -> Option<usize>;
}

impl Amount for () {
    fn items(&self) -> Option<usize> {
        None
    }
}

impl Amount for Items {
    fn items(&self) -> Option<usize> {
        Some(self.0)
    }
}

impl<T: Amount, E> Amount for Result<T, E> {
    fn items(&self) -> Option<usize> {
        self.as_ref().ok().and_then(Amount::items)
    }
}

/// Runs `work`, the step `step`, timed on `clock`. Where it is still going
/// once [`LONG`] has passed, logs a warning with the step; where it took
/// longer than that, logs a warning at its end with the step, the seconds it
/// took and the items it read where it counts them. A step that ends sooner
/// logs nothing.
pub async fn timed<T: Amount>(clock: &dyn Clock, step: Step, work: impl Future<Output = T>) -> T {
    let started = clock.instant();
    let mut work = pin!(work);
    tokio::select! {
        biased;
        out = &mut work => return out,
        () = clock.sleep_until_instant(started + LONG) => {}
    }
    warn!(step = %step, "a step of a poll or a refresh is taking long");
    let out = work.await;
    let seconds = (clock.instant() - started).as_secs_f64();
    let items = out.items();
    warn!(step = %step, seconds, items, "a step of a poll or a refresh took long");
    out
}
