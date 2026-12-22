use std::sync::Arc;
use std::time::Duration;

use chrono::TimeDelta;
use futures_util::FutureExt as _;
use linewright_core::domain::Timestamp;
use linewright_core::harness::HarnessKind;
use linewright_core::testing::FakeClock;
use linewright_core::usage_limit::{
    Deadline, UsageLimitHeld, UsageLimitWaits, UsageLimitsHeld, Waits,
};
use serde_json::{Value, json};

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn minutes(minutes: i64) -> TimeDelta {
    TimeDelta::minutes(minutes)
}

/// Whether `deadline` is reached, as of its clock now.
fn reached(deadline: &Deadline) -> bool {
    deadline.reached().now_or_never().is_some()
}

/// The waits of an hour-long session on Claude Code that starts now on
/// `clock`.
fn an_hours_session(registry: &UsageLimitWaits, clock: &Arc<FakeClock>) -> Waits {
    registry.session(clock.clone(), Duration::from_mins(60), HarnessKind::Claude)
}

/// The waits of an hour-long session on `harness`.
fn on(registry: &UsageLimitWaits, harness: HarnessKind) -> Waits {
    registry.session(Arc::new(FakeClock::new()), Duration::from_mins(60), harness)
}

/// The usage limit of Claude Code alone, held as `held`.
fn claude(held: UsageLimitHeld) -> UsageLimitsHeld {
    UsageLimitsHeld::from([(HarnessKind::Claude, held)])
}

#[test_log::test(tokio::test)]
async fn a_wait_does_not_count_toward_the_session_timeout() {
    let clock = Arc::new(FakeClock::new());
    let waits = an_hours_session(&UsageLimitWaits::default(), &clock);
    let deadline = waits.deadline().clone();
    clock.advance(minutes(20));

    let (waiting, _) = waits.begin(at("2026-10-13T06:20:00Z"), None);
    clock.advance(minutes(120));
    assert!(!reached(&deadline));
    assert_eq!(deadline.counted(), Duration::from_mins(20));
    drop(waiting);

    clock.advance(minutes(39));
    assert!(!reached(&deadline));
    assert_eq!(deadline.counted(), Duration::from_mins(59));
    clock.advance(minutes(1));
    assert!(reached(&deadline));
}

#[test_log::test(tokio::test)]
async fn a_deadline_reached_during_a_wait_holds_off_until_it_ends() {
    let clock = Arc::new(FakeClock::new());
    let waits = an_hours_session(&UsageLimitWaits::default(), &clock);
    let deadline = waits.deadline().clone();
    let mut reaching = std::pin::pin!(deadline.reached());
    assert!((&mut reaching).now_or_never().is_none());
    clock.advance(minutes(30));

    let (waiting, _) = waits.begin(at("2026-10-13T06:30:00Z"), None);
    assert!((&mut reaching).now_or_never().is_none());
    clock.advance(minutes(90));
    assert!((&mut reaching).now_or_never().is_none());
    drop(waiting);
    assert!((&mut reaching).now_or_never().is_none());
    clock.advance(minutes(29));
    assert!((&mut reaching).now_or_never().is_none());
    clock.advance(minutes(1));

    assert!(reaching.now_or_never().is_some());
}

#[test_log::test(tokio::test)]
async fn a_wait_pauses_only_its_own_sessions_deadline() {
    let clock = Arc::new(FakeClock::new());
    let registry = UsageLimitWaits::default();
    let waits = an_hours_session(&registry, &clock);
    let other = an_hours_session(&registry, &clock);

    let _waiting = waits.begin(at("2026-10-13T06:00:00Z"), None);
    clock.advance(minutes(60));

    assert!(reached(other.deadline()));
    assert_eq!(waits.deadline().counted(), Duration::ZERO);
}

#[test_log::test(tokio::test)]
async fn a_wait_with_no_reset_time_holds_with_none() {
    let registry = UsageLimitWaits::default();
    let waits = on(&registry, HarnessKind::Claude);

    let _waiting = waits.begin(at("2026-10-13T06:00:00Z"), None);

    assert_eq!(
        *registry.held().borrow(),
        claude(UsageLimitHeld { resets_at: None })
    );
}

#[test_log::test(tokio::test)]
async fn a_wait_holds_only_its_sessions_harness_with_its_own_reset_time() {
    for held in HarnessKind::ALL {
        for other in HarnessKind::ALL.into_iter().filter(|other| *other != held) {
            let registry = UsageLimitWaits::default();
            let (_held_wait, _) = on(&registry, held)
                .begin(at("2026-10-13T06:00:00Z"), Some(at("2026-10-13T08:00:00Z")));
            let (other_wait, _) = on(&registry, other)
                .begin(at("2026-10-13T06:01:00Z"), Some(at("2026-10-13T07:00:00Z")));

            assert_eq!(
                *registry.held().borrow(),
                UsageLimitsHeld::from([
                    (
                        held,
                        UsageLimitHeld {
                            resets_at: Some(at("2026-10-13T08:00:00Z"))
                        }
                    ),
                    (
                        other,
                        UsageLimitHeld {
                            resets_at: Some(at("2026-10-13T07:00:00Z"))
                        }
                    ),
                ])
            );

            drop(other_wait);
            assert_eq!(
                registry.held().borrow().keys().copied().collect::<Vec<_>>(),
                [held]
            );
        }
    }
}

#[test_log::test(tokio::test)]
async fn two_sessions_waiting_hold_until_both_stop_with_the_reset_stated_last() {
    let registry = UsageLimitWaits::default();
    let held = |resets_at: &str| {
        claude(UsageLimitHeld {
            resets_at: Some(at(resets_at)),
        })
    };
    let first = on(&registry, HarnessKind::Claude);
    let second = on(&registry, HarnessKind::Claude);

    let (first_wait, _) = first.begin(at("2026-10-13T06:00:00Z"), Some(at("2026-10-13T08:00:00Z")));
    let (mut second_wait, _) =
        second.begin(at("2026-10-13T06:01:00Z"), Some(at("2026-10-13T07:00:00Z")));
    assert_eq!(*registry.held().borrow(), held("2026-10-13T07:00:00Z"));

    second_wait.restate(at("2026-10-13T06:02:00Z"), at("2026-10-13T07:30:00Z"));
    assert_eq!(*registry.held().borrow(), held("2026-10-13T07:30:00Z"));

    drop(second_wait);
    assert_eq!(*registry.held().borrow(), held("2026-10-13T08:00:00Z"));

    drop(first_wait);
    assert_eq!(*registry.held().borrow(), UsageLimitsHeld::new());
}

#[test_log::test(tokio::test)]
async fn a_change_of_the_hold_wakes_who_watches_it() {
    let registry = UsageLimitWaits::default();
    let mut held = registry.held();
    let waits = on(&registry, HarnessKind::Claude);

    let (waiting, _) = waits.begin(at("2026-10-13T06:00:00Z"), None);
    held.changed().await.unwrap();
    assert!(!held.borrow_and_update().is_empty());

    waiting.end(at("2026-10-13T06:10:00Z"));
    held.changed().await.unwrap();
    assert!(held.borrow_and_update().is_empty());
}

#[test_log::test(tokio::test)]
async fn a_wait_gives_the_transcript_lines_of_its_start_its_restatements_and_its_end() {
    let registry = UsageLimitWaits::default();
    let waits = on(&registry, HarnessKind::Claude);

    let (mut waiting, began) =
        waits.begin(at("2026-10-13T06:00:00Z"), Some(at("2026-10-13T07:00:00Z")));
    let restated = waiting.restate(at("2026-10-13T06:05:00Z"), at("2026-10-13T07:30:00Z"));
    let ended = waiting.end(at("2026-10-13T07:30:00Z"));

    let (_, unstated) = waits.begin(at("2026-10-13T08:00:00Z"), None);

    assert_eq!(
        [began, restated, ended, unstated]
            .map(|line| serde_json::from_str::<Value>(&line).unwrap()),
        [
            json!({"type": "linewright-usage-limit", "at": "2026-10-13T06:00:00Z", "until": "2026-10-13T07:00:00Z"}),
            json!({"type": "linewright-usage-limit", "at": "2026-10-13T06:05:00Z", "until": "2026-10-13T07:30:00Z"}),
            json!({"type": "linewright-usage-limit-ended", "at": "2026-10-13T07:30:00Z"}),
            json!({"type": "linewright-usage-limit", "at": "2026-10-13T08:00:00Z"}),
        ]
    );
}
