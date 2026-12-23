use std::pin::pin;
use std::time::Duration;

use futures_util::FutureExt;
use linewright_core::clock::Clock as _;
use linewright_core::steps::{Step, timed};
use linewright_core::testing::FakeClock;
use linewright_shell::testing::Log;

async fn takes<T>(clock: &FakeClock, by: Duration, out: T) -> T {
    clock.sleep_until_instant(clock.instant() + by).await;
    out
}

fn seconds(seconds: i64) -> chrono::TimeDelta {
    chrono::TimeDelta::seconds(seconds)
}

#[derive(Debug, PartialEq)]
struct Items(usize);

impl linewright_core::steps::Amount for Items {
    fn items(&self) -> Option<usize> {
        Some(self.0)
    }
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
