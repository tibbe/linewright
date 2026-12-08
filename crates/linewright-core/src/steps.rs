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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeClock, Log};
    use futures_util::FutureExt;

    /// A step whose work ends once `clock` has been advanced `by`, read
    /// `out`.
    async fn takes<T>(clock: &FakeClock, by: Duration, out: T) -> T {
        clock.sleep_until_instant(clock.instant() + by).await;
        out
    }

    fn seconds(seconds: i64) -> chrono::TimeDelta {
        chrono::TimeDelta::seconds(seconds)
    }

    #[test_log::test(tokio::test)]
    async fn a_step_that_takes_long_logs_as_the_threshold_passes_and_at_its_end() {
        let (log, _guard) = Log::capture();
        let clock = FakeClock::new();
        let work = takes(&clock, Duration::from_secs(25), Ok::<_, ()>(Items(140)));
        let mut timing = pin!(timed(&clock, Step::ReadingBoardItems, work));
        assert!((&mut timing).now_or_never().is_none());

        clock.advance(seconds(11));
        assert!((&mut timing).now_or_never().is_none());
        let going = log.lines("WARN");
        assert_eq!(going.len(), 1, "{going:?}");
        assert!(
            going[0].contains("a step of a poll or a refresh is taking long")
                && going[0].contains("step=reading the board's items"),
            "{going:?}"
        );

        clock.advance(seconds(14));
        assert_eq!(timing.now_or_never(), Some(Ok(Items(140))));
        let ended = log.lines("WARN");
        assert_eq!(ended.len(), 2, "{ended:?}");
        assert!(
            ended[1].contains("a step of a poll or a refresh took long")
                && ended[1].contains("step=reading the board's items")
                && ended[1].contains("seconds=25.0 items=140"),
            "{ended:?}"
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_step_that_does_not_count_logs_how_long_it_took() {
        let (log, _guard) = Log::capture();
        let clock = FakeClock::new();
        let work = takes(&clock, Duration::from_secs(12), ());
        let mut timing = pin!(timed(&clock, Step::Dispatching, work));
        assert!((&mut timing).now_or_never().is_none());

        clock.advance(seconds(10));
        assert!((&mut timing).now_or_never().is_none());
        clock.advance(seconds(2));
        timing.await;

        let lines = log.lines("WARN");
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[1].contains("step=ending waits and starting runs")
                && lines[1].contains("seconds=12.0")
                && !lines[1].contains("items="),
            "{lines:?}"
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_step_under_the_threshold_logs_nothing() {
        let (log, _guard) = Log::capture();
        let clock = FakeClock::new();
        let work = takes(&clock, Duration::from_secs(9), ());
        let mut timing = pin!(timed(&clock, Step::ReadingChanges, work));
        assert!((&mut timing).now_or_never().is_none());

        clock.advance(seconds(9));
        timing.await;

        assert_eq!(log.lines("WARN"), Vec::<String>::new());
    }
}
