//! Where a worker's session starts from: a copy of an earlier session, or
//! fresh.

use std::fmt;
use std::path::PathBuf;

use chrono::TimeDelta;

use crate::domain::Timestamp;
use crate::engine::FailReason;
use crate::harness::HarnessKind;
use crate::pipeline::WorkerName;
use crate::runs::{RunId, SessionOf};
use crate::transcript::StartedFrom;

/// Where a worker's session starts from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionOrigin {
    /// A copy of the earlier session, from where it ended.
    Continues(Earlier),
    /// No earlier context, for the reason where one is recorded.
    Fresh(Option<FreshReason>),
}

/// A worker's earlier session that its new session may continue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Earlier {
    pub from: EarlierFrom,
    /// The record of the session's transcript, as
    /// [`SessionRef::Record`](crate::harness::SessionRef::Record) takes it.
    pub record: PathBuf,
}

/// What holds an earlier session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EarlierFrom {
    /// The session of an earlier run on the item.
    Run {
        session: SessionOf,
        harness: HarnessKind,
        last_worked: Timestamp,
    },
    /// The recorded session of `worker` that a trial's task holds, whose
    /// age the task does not keep.
    Task { worker: WorkerName },
}

/// What becomes of a session whose harness could not continue its earlier
/// session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AfterRefusal {
    /// It starts fresh, for this reason.
    Fresh(FreshReason),
    /// Its run fails, for this reason.
    Fail(FailReason),
}

/// Why a session that had an earlier session started fresh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FreshReason {
    /// The earlier session, of `run`, ran on `harness`, which is not the
    /// new session's.
    OtherHarness { run: RunId, harness: HarnessKind },
    /// The earlier session, of `run`, last worked longer than `after`
    /// before.
    Stale { run: RunId, after: TimeDelta },
    /// The harness could not continue the earlier session, of `run`.
    CannotContinue { run: RunId, error: String },
}

/// The reason, in words, naming the earlier session by its run.
impl fmt::Display for FreshReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FreshReason::OtherHarness { run, harness } => {
                write!(f, "the session of run {run} ran on {harness}")
            }
            FreshReason::Stale { run, after } => write!(
                f,
                "the session of run {run} last worked more than {} days ago",
                after.num_days()
            ),
            FreshReason::CannotContinue { run, error } => {
                write!(
                    f,
                    "the session of run {run} could not be continued: {error}"
                )
            }
        }
    }
}

impl SessionOrigin {
    /// What a session that starts from it says it started from, `None`
    /// where it says nothing: for a fresh session with no reason, and for
    /// one that continues no run's session, such as a trial's copy of its
    /// task's.
    pub fn started_from(&self) -> Option<StartedFrom> {
        match self {
            SessionOrigin::Continues(Earlier {
                from: EarlierFrom::Run { session, .. },
                ..
            }) => Some(StartedFrom::Continued {
                continued_from_run: session.run,
            }),
            SessionOrigin::Fresh(Some(reason)) => Some(StartedFrom::Fresh {
                fresh_reason: reason.to_string(),
            }),
            SessionOrigin::Continues(Earlier {
                from: EarlierFrom::Task { .. },
                ..
            })
            | SessionOrigin::Fresh(None) => None,
        }
    }

    /// What becomes of a session from this origin once its harness could
    /// not continue the earlier session, saying `error`: it starts fresh,
    /// for that reason, where the earlier session is a run's, and its run
    /// fails where it is a task's. `None` where there is no such earlier
    /// session.
    pub fn refused(&self, error: &str) -> Option<AfterRefusal> {
        match self {
            SessionOrigin::Continues(Earlier {
                from: EarlierFrom::Run { session, .. },
                ..
            }) => Some(AfterRefusal::Fresh(FreshReason::CannotContinue {
                run: session.run,
                error: error.to_string(),
            })),
            SessionOrigin::Continues(Earlier {
                from: EarlierFrom::Task { worker },
                ..
            }) => Some(AfterRefusal::Fail(FailReason::RecordedSession {
                worker: worker.clone(),
                error: error.to_string(),
            })),
            SessionOrigin::Fresh(_) => None,
        }
    }
}

/// How long after it last worked an earlier session may still be continued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staleness {
    /// Up to this long, but not beyond.
    After(TimeDelta),
    /// Whatever its age.
    Never,
}

impl Staleness {
    /// How long a run's session continues an earlier one after that one
    /// last worked: 14 days.
    pub fn of_runs() -> Staleness {
        Staleness::After(TimeDelta::days(14))
    }
}

/// Where a session on `harness` that starts at `now` starts from, given the
/// worker's `earlier` session, if it has one, and how long that session
/// stays fresh enough to continue.
///
/// Never gives [`FreshReason::CannotContinue`]: only the harness, asked to
/// continue, knows that.
pub fn origin(
    earlier: Option<Earlier>,
    harness: HarnessKind,
    staleness: Staleness,
    now: Timestamp,
) -> SessionOrigin {
    let Some(earlier) = earlier else {
        return SessionOrigin::Fresh(None);
    };
    if let EarlierFrom::Run {
        session: SessionOf { run, .. },
        harness: had,
        last_worked,
    } = earlier.from
    {
        if had != harness {
            return SessionOrigin::Fresh(Some(FreshReason::OtherHarness { run, harness: had }));
        }
        if let Staleness::After(after) = staleness
            && now - last_worked > after
        {
            return SessionOrigin::Fresh(Some(FreshReason::Stale { run, after }));
        }
    }
    SessionOrigin::Continues(earlier)
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone as _, Utc};

    use super::*;
    use crate::runs::SessionNumber;

    fn now() -> Timestamp {
        Utc.with_ymd_and_hms(2026, 12, 22, 12, 0, 0).unwrap()
    }

    fn run(n: u64) -> RunId {
        RunId::new(n).unwrap()
    }

    fn of_run(n: u64, harness: HarnessKind, last_worked: Timestamp) -> Earlier {
        Earlier {
            from: EarlierFrom::Run {
                session: SessionOf {
                    run: run(n),
                    number: SessionNumber(0),
                },
                harness,
                last_worked,
            },
            record: PathBuf::from(format!("/sessions/{n}/implement-1/transcript.jsonl")),
        }
    }

    fn from_task() -> Earlier {
        Earlier {
            from: EarlierFrom::Task {
                worker: WorkerName::new("builder").unwrap(),
            },
            record: PathBuf::from("/trial/session-builder.jsonl"),
        }
    }

    #[test_log::test]
    fn a_worker_without_an_earlier_session_starts_fresh_with_no_reason() {
        assert_eq!(
            origin(None, HarnessKind::Claude, Staleness::of_runs(), now()),
            SessionOrigin::Fresh(None),
        );
    }

    #[test_log::test]
    fn a_session_continues_an_earlier_one_on_its_harness_that_worked_recently() {
        let earlier = of_run(7, HarnessKind::Claude, now() - TimeDelta::days(3));
        assert_eq!(
            origin(
                Some(earlier.clone()),
                HarnessKind::Claude,
                Staleness::of_runs(),
                now()
            ),
            SessionOrigin::Continues(earlier),
        );
    }

    #[test_log::test]
    fn an_earlier_session_on_another_harness_starts_the_session_fresh() {
        let earlier = of_run(7, HarnessKind::Antigravity, now() - TimeDelta::days(3));
        let origin = origin(
            Some(earlier),
            HarnessKind::Claude,
            Staleness::of_runs(),
            now(),
        );
        assert_eq!(
            origin,
            SessionOrigin::Fresh(Some(FreshReason::OtherHarness {
                run: run(7),
                harness: HarnessKind::Antigravity,
            })),
        );
        let SessionOrigin::Fresh(Some(reason)) = origin else {
            unreachable!()
        };
        assert_eq!(
            reason.to_string(),
            "the session of run 7 ran on antigravity"
        );
    }

    #[test_log::test]
    fn another_harness_is_the_reason_even_for_a_stale_session() {
        let earlier = of_run(7, HarnessKind::Antigravity, now() - TimeDelta::days(30));
        assert_eq!(
            origin(
                Some(earlier),
                HarnessKind::Claude,
                Staleness::of_runs(),
                now()
            ),
            SessionOrigin::Fresh(Some(FreshReason::OtherHarness {
                run: run(7),
                harness: HarnessKind::Antigravity,
            })),
        );
    }

    #[test_log::test]
    fn an_earlier_session_that_last_worked_more_than_14_days_ago_starts_the_session_fresh() {
        let earlier = of_run(
            9,
            HarnessKind::Claude,
            now() - TimeDelta::days(14) - TimeDelta::seconds(1),
        );
        let origin = origin(
            Some(earlier),
            HarnessKind::Claude,
            Staleness::of_runs(),
            now(),
        );
        assert_eq!(
            origin,
            SessionOrigin::Fresh(Some(FreshReason::Stale {
                run: run(9),
                after: TimeDelta::days(14),
            })),
        );
        let SessionOrigin::Fresh(Some(reason)) = origin else {
            unreachable!()
        };
        assert_eq!(
            reason.to_string(),
            "the session of run 9 last worked more than 14 days ago"
        );
    }

    #[test_log::test]
    fn an_earlier_session_that_last_worked_14_days_ago_is_continued() {
        let earlier = of_run(9, HarnessKind::Claude, now() - TimeDelta::days(14));
        assert_eq!(
            origin(
                Some(earlier.clone()),
                HarnessKind::Claude,
                Staleness::of_runs(),
                now()
            ),
            SessionOrigin::Continues(earlier),
        );
    }

    #[test_log::test]
    fn a_session_that_never_goes_stale_is_continued_at_any_age() {
        let earlier = of_run(9, HarnessKind::Claude, now() - TimeDelta::days(400));
        assert_eq!(
            origin(
                Some(earlier.clone()),
                HarnessKind::Claude,
                Staleness::Never,
                now()
            ),
            SessionOrigin::Continues(earlier),
        );
    }

    #[test_log::test]
    fn a_task_s_recorded_session_is_continued_on_any_harness() {
        for harness in HarnessKind::ALL {
            assert_eq!(
                origin(Some(from_task()), harness, Staleness::Never, now()),
                SessionOrigin::Continues(from_task()),
                "{harness}",
            );
        }
    }

    #[test_log::test]
    fn a_task_s_recorded_session_is_continued_whatever_staleness_it_is_given() {
        for staleness in [Staleness::of_runs(), Staleness::After(TimeDelta::zero())] {
            assert_eq!(
                origin(Some(from_task()), HarnessKind::Claude, staleness, now()),
                SessionOrigin::Continues(from_task()),
                "{staleness:?}",
            );
        }
    }

    #[test_log::test]
    fn another_harness_starts_the_session_fresh_even_when_it_never_goes_stale() {
        let earlier = of_run(7, HarnessKind::Antigravity, now());
        assert_eq!(
            origin(Some(earlier), HarnessKind::Claude, Staleness::Never, now()),
            SessionOrigin::Fresh(Some(FreshReason::OtherHarness {
                run: run(7),
                harness: HarnessKind::Antigravity,
            })),
        );
    }

    #[test_log::test]
    fn a_session_whose_harness_cannot_continue_a_runs_session_starts_fresh_naming_that_run() {
        let earlier = of_run(12, HarnessKind::Claude, now());

        assert_eq!(
            SessionOrigin::Continues(earlier).refused("No conversation found"),
            Some(AfterRefusal::Fresh(FreshReason::CannotContinue {
                run: run(12),
                error: "No conversation found".to_string(),
            })),
        );
    }

    #[test_log::test]
    fn a_refused_copy_of_a_tasks_session_fails_the_run_naming_its_worker() {
        assert_eq!(
            SessionOrigin::Continues(from_task()).refused("No conversation found"),
            Some(AfterRefusal::Fail(FailReason::RecordedSession {
                worker: WorkerName::new("builder").unwrap(),
                error: "No conversation found".to_string(),
            })),
        );
    }

    #[test_log::test]
    fn a_fresh_session_has_no_earlier_session_to_be_refused() {
        let stale = SessionOrigin::Fresh(Some(FreshReason::Stale {
            run: run(3),
            after: TimeDelta::days(14),
        }));
        for origin in [SessionOrigin::Fresh(None), stale] {
            assert_eq!(origin.refused("No conversation found"), None, "{origin:?}");
        }
    }

    #[test_log::test]
    fn a_reason_that_the_harness_could_not_continue_names_its_error() {
        let reason = FreshReason::CannotContinue {
            run: run(12),
            error: "No conversation found".to_string(),
        };
        assert_eq!(
            reason.to_string(),
            "the session of run 12 could not be continued: No conversation found"
        );
    }

    #[test_log::test]
    fn a_session_says_it_started_from_the_run_it_continues_or_the_reason_it_started_fresh() {
        let earlier = of_run(7, HarnessKind::Claude, now());
        let stale = FreshReason::Stale {
            run: run(7),
            after: TimeDelta::days(14),
        };
        assert_eq!(
            [
                SessionOrigin::Continues(earlier).started_from(),
                SessionOrigin::Fresh(Some(stale)).started_from(),
            ],
            [
                Some(StartedFrom::Continued {
                    continued_from_run: run(7)
                }),
                Some(StartedFrom::Fresh {
                    fresh_reason: "the session of run 7 last worked more than 14 days ago".into()
                }),
            ]
        );
    }

    #[test_log::test]
    fn a_session_fresh_for_no_reason_or_continuing_a_tasks_session_says_nothing_of_it() {
        for origin in [
            SessionOrigin::Fresh(None),
            SessionOrigin::Continues(from_task()),
        ] {
            assert_eq!(origin.started_from(), None, "{origin:?}");
        }
    }
}
