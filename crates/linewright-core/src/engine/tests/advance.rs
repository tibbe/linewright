use super::*;
use std::collections::BTreeSet;
use std::time::Duration;

use crate::domain::{Check, CheckState, ChecksRead, Mergeability, Required, Requirement};

use crate::runs::UnexpectedEnd;
use crate::store::json::NonEmpty;

/// A run on issue #7, started by the entry of `on` that leads to design,
/// at `at`, with the pull request #8 where `pull`.
fn run(at: At, pull: bool) -> RunState {
    RunState {
        id: id(1),
        entry: entry(2),
        item: Some(Number(7)),
        pull: pull.then_some(Number(8)),
        root: Root::Pipeline,
        at,
        failed: false,
    }
}

fn failed(at: At) -> RunState {
    RunState {
        failed: true,
        ..run(at, true)
    }
}

fn next(state: &RunState, happened: Happened) -> Advance {
    advance(state, &pipeline(), happened, at(12, 0)).unwrap()
}

fn after(name: &str, n: u32, outcome_name: &str) -> After {
    After::Outcome {
        position: position(name, n),
        outcome: outcome(outcome_name),
    }
}

fn acting(name: &str, n: u32, outcome_name: &str) -> At {
    At::Acting(after(name, n, outcome_name))
}

fn waiting(name: &str, n: u32) -> At {
    At::Waiting {
        position: position(name, n),
        deadline: at(18, 0),
        commit: commit(),
    }
}

/// The checks on the pull request #8 at its head when its run came to its
/// wait: `checks`, with nothing required and every workflow run finished.
fn checks_on(checks: &[(&str, CheckState)]) -> ChecksRead {
    ChecksRead {
        head: commit(),
        checks: checks
            .iter()
            .map(|(name, state)| Check {
                name: (*name).to_string(),
                state: *state,
            })
            .collect(),
        required: Required::Read(BTreeSet::new()),
        unfinished: vec![],
    }
}

fn checks_read(checks: &[(&str, CheckState)]) -> WaitRead {
    WaitRead::Checks(checks_on(checks))
}

/// The pull request #8 at its head when its run came to its wait, as
/// mergeable as `mergeability`.
fn merge_read(mergeability: Mergeability) -> WaitRead {
    WaitRead::Merge {
        head: commit(),
        mergeability,
    }
}

#[test_log::test]
fn a_started_run_does_no_actions_then_works_at_its_entrys_stage() {
    let started = run(At::Acting(After::Entry), false);

    assert_eq!(
        next(&started, Happened::Started),
        Advance::Make {
            after: After::Entry,
        }
    );
    assert_eq!(
        next(&started, Happened::OutputsMade),
        Advance::Work {
            position: position("design", 1),
            moved: Moved::default(),
        }
    );
}

#[test_log::test]
fn a_stage_that_ends_does_its_outcomes_actions_then_the_agent_stage_that_follows() {
    let designing = run(At::Working(position("design", 1)), false);

    let acts = next(&designing, Happened::StageEnded(outcome("designed")));

    assert_eq!(
        acts,
        Advance::Make {
            after: after("design", 1, "designed"),
        }
    );
    assert_eq!(
        next(
            &run(acting("design", 1, "designed"), false),
            Happened::OutputsMade
        ),
        Advance::Work {
            position: position("implement", 1),
            moved: Moved::default(),
        }
    );
}

#[test_log::test]
fn a_stage_that_ends_with_a_wait_following_waits_until_its_deadline() {
    let implemented = run(acting("implement", 1, "done"), true);

    assert_eq!(
        next(&implemented, Happened::OutputsMade),
        Advance::Wait {
            position: position("ci", 1),
            deadline: at(18, 0),
            moved: Moved {
                ends: 0,
                enters: vec![Frame {
                    group: stage("checks"),
                    round: round(1),
                }],
            },
        }
    );
}

#[test_log::test]
fn a_stage_that_ends_with_no_stage_following_is_done() {
    let designing = run(At::Working(position("design", 1)), false);

    assert_eq!(
        next(&designing, Happened::StageEnded(outcome("nothing"))),
        Advance::Make {
            after: after("design", 1, "nothing"),
        }
    );
    assert_eq!(
        next(
            &run(acting("design", 1, "nothing"), false),
            Happened::OutputsMade
        ),
        Advance::Done {
            moved: Moved::default(),
        }
    );
}

#[test_log::test]
fn a_working_run_that_cannot_go_on_fails_with_the_reason() {
    let reason = FailReason::Session(UnexpectedEnd::NoResult);

    assert_eq!(
        next(
            &run(At::Working(position("design", 1)), false),
            Happened::Failed(reason.clone())
        ),
        Advance::Fail(reason.clone())
    );
    assert_eq!(
        next(
            &run(acting("implement", 1, "done"), true),
            Happened::Failed(reason.clone())
        ),
        Advance::Fail(reason)
    );
}

#[test_log::test]
fn a_run_that_a_person_stops_is_cancelled_whether_it_works_or_waits() {
    for at in [At::Working(position("design", 1)), waiting("ci", 1)] {
        assert_eq!(next(&run(at, true), Happened::Stopped), Advance::Cancelled);
    }
}

#[test_log::test]
fn the_record_gives_where_a_restarted_run_was() {
    let kept = |name: &str, stood: Stood| Kept {
        position: position(name, 2),
        since: at(12, 0),
        stood,
    };
    let restarted = |last: Option<&Kept>| at_restart(id(1), last, &pipeline());

    assert_eq!(
        restarted(None),
        Ok(At::Acting(After::Entry)),
        "before its first stage"
    );
    assert_eq!(
        restarted(Some(&kept("fix", Stood::Working))),
        Ok(At::Working(position("fix", 2)))
    );
    assert_eq!(
        restarted(Some(&kept("fix", Stood::Accepted(outcome("done"))))),
        Ok(acting("fix", 2, "done")),
        "a result accepted: its outcome's actions"
    );
    assert_eq!(
        restarted(Some(&kept("ci", Stood::Waiting(commit())))),
        Ok(At::Waiting {
            position: position("ci", 2),
            deadline: at(18, 0),
            commit: commit(),
        }),
        "a wait's deadline counts from when the run came to it, and its commit is kept"
    );
    assert_eq!(
        restarted(Some(&kept("ci", Stood::WaitEnded(outcome("failed"))))),
        Ok(acting("ci", 2, "failed")),
        "a wait that ended: its outcome's actions"
    );
    assert!(restarted(Some(&kept("gone", Stood::Working))).is_err());
    assert!(restarted(Some(&kept("ci", Stood::Working))).is_err());
    assert!(restarted(Some(&kept("fix", Stood::Waiting(commit())))).is_err());
    assert!(restarted(Some(&kept("ci", Stood::Accepted(outcome("failed"))))).is_err());
}

#[test_log::test]
fn a_restarted_run_goes_on_where_it_was() {
    assert_eq!(
        next(
            &run(At::Working(position("fix", 2)), true),
            Happened::Restarted
        ),
        Advance::Work {
            position: position("fix", 2),
            moved: Moved::default(),
        },
        "an agent stage starts again, in the same round"
    );
    assert_eq!(
        next(
            &run(acting("implement", 1, "done"), false),
            Happened::Restarted
        ),
        Advance::Make {
            after: after("implement", 1, "done"),
        },
        "the outcome's actions are done again, which does those not done"
    );
    assert_eq!(
        next(&run(waiting("ci", 1), true), Happened::Restarted),
        Advance::Wait {
            position: position("ci", 1),
            deadline: at(18, 0),
            moved: Moved::default(),
        },
        "a wait goes on to the same deadline"
    );
}

#[test_log::test]
fn a_wait_that_ends_does_its_outcomes_actions_then_the_agent_stage_that_follows() {
    let at_ci = run(waiting("ci", 1), true);

    assert_eq!(
        next(&at_ci, Happened::WaitEnded(outcome("failed"))),
        Advance::Make {
            after: after("ci", 1, "failed"),
        }
    );
    assert_eq!(
        next(&run(acting("ci", 1, "failed"), true), Happened::OutputsMade),
        Advance::Work {
            position: position("fix", 1),
            moved: Moved::default(),
        }
    );
}

#[test_log::test]
fn a_wait_that_ends_the_loop_goes_to_the_wait_that_follows_the_loop() {
    assert_eq!(
        next(&run(acting("ci", 2, "passed"), true), Happened::OutputsMade),
        Advance::Wait {
            position: position("ready", 1),
            deadline: at(13, 30),
            moved: Moved {
                ends: 1,
                enters: vec![],
            },
        }
    );
}

#[test_log::test]
fn a_wait_that_ends_with_no_stage_following_is_done_after_its_actions() {
    let ready = run(waiting("ready", 1), true);

    assert_eq!(
        next(&ready, Happened::WaitEnded(outcome("allowed"))),
        Advance::Make {
            after: after("ready", 1, "allowed"),
        }
    );
    assert_eq!(
        next(
            &run(acting("ready", 1, "allowed"), true),
            Happened::OutputsMade
        ),
        Advance::Done {
            moved: Moved::default(),
        }
    );
}

#[test_log::test]
fn a_wait_whose_deadline_passes_fails_naming_what_it_lacked() {
    let running = checks_read(&[
        ("build", CheckState::Pending),
        ("lint", CheckState::Passed),
        ("test", CheckState::Pending),
    ]);
    let six_hours = Duration::from_hours(6);
    let cases = [
        (
            waiting("ci", 1),
            running,
            FailReason::ChecksDeadline {
                deadline: six_hours,
                lack: ChecksLack::Running(NonEmpty::new("build".into(), vec!["test".into()])),
            },
        ),
        (
            waiting("ci", 1),
            checks_read(&[]),
            FailReason::ChecksDeadline {
                deadline: six_hours,
                lack: ChecksLack::NoneAppeared,
            },
        ),
        (
            waiting("ready", 1),
            merge_read(Mergeability::Conflicting),
            FailReason::MergeDeadline {
                deadline: Duration::from_mins(90),
                lack: MergeLack::Conflicts,
            },
        ),
        (
            waiting("ready", 1),
            merge_read(Mergeability::Blocked {
                requires: vec![Requirement::Approval],
            }),
            FailReason::MergeDeadline {
                deadline: Duration::from_mins(90),
                lack: MergeLack::Requires(NonEmpty::new(Requirement::Approval, Vec::new())),
            },
        ),
        (
            waiting("ready", 1),
            merge_read(Mergeability::Unknown),
            FailReason::MergeDeadline {
                deadline: Duration::from_mins(90),
                lack: MergeLack::NotSaid,
            },
        ),
    ];
    for (at, observed, reason) in cases {
        assert_eq!(
            next(&run(at, true), Happened::DeadlinePassed(observed)),
            Advance::Fail(reason)
        );
    }
}

#[test_log::test]
fn a_wait_whose_store_shows_what_it_waited_for_at_its_deadline_ends_as_it_would_have() {
    assert_eq!(
        next(
            &run(waiting("ci", 1), true),
            Happened::DeadlinePassed(checks_read(&[("build", CheckState::Failed)]))
        ),
        Advance::Make {
            after: after("ci", 1, "failed"),
        }
    );
}

#[test_log::test]
fn a_run_without_a_pull_request_fails_at_a_wait() {
    assert_eq!(
        next(
            &run(acting("implement", 1, "done"), false),
            Happened::OutputsMade
        ),
        Advance::Fail(FailReason::NoPull {
            name: "ci".to_string()
        })
    );
}

#[test_log::test]
fn each_return_to_a_loops_start_is_a_round_and_one_round_too_many_fails_the_run() {
    assert_eq!(
        next(&run(acting("fix", 1, "done"), true), Happened::OutputsMade),
        Advance::Wait {
            position: position("ci", 2),
            deadline: at(18, 0),
            moved: Moved::default(),
        }
    );
    assert_eq!(
        next(&run(acting("ci", 2, "failed"), true), Happened::OutputsMade),
        Advance::Work {
            position: position("fix", 2),
            moved: Moved::default(),
        }
    );
    assert_eq!(
        next(&run(acting("fix", 2, "done"), true), Happened::OutputsMade),
        Advance::Fail(FailReason::OutOfRounds {
            name: stage("checks"),
            rounds: round(2),
        })
    );
}

#[test_log::test]
fn a_resumed_run_works_again_at_the_agent_stage_where_it_failed() {
    assert_eq!(
        next(
            &failed(At::Working(position("design", 1))),
            Happened::Resumed
        ),
        Advance::Work {
            position: position("design", 1),
            moved: Moved::default(),
        }
    );
}

#[test_log::test]
fn a_resumed_run_waits_again_at_the_wait_where_it_failed_with_its_full_deadline() {
    assert_eq!(
        next(&failed(waiting("ready", 1)), Happened::Resumed),
        Advance::Wait {
            position: position("ready", 1),
            deadline: at(13, 30),
            moved: Moved::default(),
        }
    );
}

#[test_log::test]
fn a_resumed_run_that_failed_at_an_action_does_its_actions_not_its_stage() {
    assert_eq!(
        next(&failed(acting("implement", 1, "done")), Happened::Resumed),
        Advance::Make {
            after: after("implement", 1, "done"),
        }
    );
}

#[test_log::test]
fn a_resumed_loop_counts_its_rounds_again_from_the_round_in_which_it_failed() {
    let out_of_rounds = failed(acting("fix", 2, "done"));

    let Advance::Make { after, .. } = next(&out_of_rounds, Happened::Resumed) else {
        panic!("the resumed run does not act");
    };
    assert_eq!(after, self::after("fix", 1, "done"));
    assert_eq!(
        next(&run(At::Acting(after), true), Happened::OutputsMade),
        Advance::Wait {
            position: position("ci", 2),
            deadline: at(18, 0),
            moved: Moved::default(),
        }
    );

    assert_eq!(
        next(&failed(At::Working(position("fix", 2))), Happened::Resumed),
        Advance::Work {
            position: position("fix", 1),
            moved: Moved::default(),
        }
    );
}

#[test_log::test]
fn a_failed_run_that_a_person_discards_or_whose_item_closes_is_discarded() {
    assert_eq!(
        next(
            &failed(At::Working(position("design", 1))),
            Happened::Discarded
        ),
        Advance::Discard
    );
}

#[test_log::test]
fn what_does_not_fit_where_the_run_is_is_a_mismatch() {
    let pipeline = pipeline();
    let cases = [
        (
            run(waiting("ci", 1), true),
            Happened::StageEnded(outcome("done")),
        ),
        (
            run(At::Working(position("design", 1)), false),
            Happened::WaitEnded(outcome("passed")),
        ),
        (
            run(At::Working(position("design", 1)), false),
            Happened::StageEnded(outcome("built")),
        ),
        (
            run(At::Working(position("nowhere", 1)), false),
            Happened::StageEnded(outcome("done")),
        ),
        (
            run(At::Working(position("design", 1)), false),
            Happened::Resumed,
        ),
        (failed(waiting("ci", 1)), Happened::OutputsMade),
        (failed(waiting("ci", 1)), Happened::Stopped),
        (failed(waiting("ci", 1)), Happened::Restarted),
    ];
    for (state, happened) in cases {
        let decided = advance(&state, &pipeline, happened.clone(), at(12, 0));
        assert!(
            decided.is_err(),
            "{happened:?} at {:?}: {decided:?}",
            state.at
        );
    }
}

#[test_log::test]
fn a_waits_end_is_the_outcome_that_the_store_shows_and_past_its_deadline_a_failure() {
    let stands = |checks: &[(&str, CheckState)], now: Timestamp| {
        waited(
            &run(waiting("ci", 1), true),
            &pipeline(),
            Ok(&checks_read(checks)),
            now,
        )
        .unwrap()
    };

    assert_eq!(
        stands(&[("test", CheckState::Failed)], at(12, 0)),
        Waited::Ended(outcome("failed"))
    );
    assert_eq!(
        stands(&[("test", CheckState::Pending)], at(17, 59)),
        Waited::Waits
    );
    assert_eq!(
        stands(&[("test", CheckState::Pending)], at(18, 0)),
        Waited::Failed(FailReason::ChecksDeadline {
            deadline: Duration::from_hours(6),
            lack: ChecksLack::Running(NonEmpty::from_vec(vec!["test".to_string()]).unwrap()),
        }),
        "the wait's deadline, 18:00"
    );
    assert!(
        waited(
            &run(At::Working(position("fix", 1)), true),
            &pipeline(),
            Ok(&checks_read(&[])),
            at(12, 0)
        )
        .is_err()
    );
}

#[test_log::test]
fn a_wait_for_checks_on_a_commit_with_no_check_never_ends_until_its_deadline_fails_it() {
    let stands = |now: Timestamp| {
        waited(
            &run(waiting("ci", 1), true),
            &pipeline(),
            Ok(&checks_read(&[])),
            now,
        )
        .unwrap()
    };

    for now in [at(12, 0), at(12, 2), at(15, 0), at(17, 59)] {
        assert_eq!(stands(now), Waited::Waits, "at {now}");
    }
    assert_eq!(
        stands(at(18, 0)),
        Waited::Failed(FailReason::ChecksDeadline {
            deadline: Duration::from_hours(6),
            lack: ChecksLack::NoneAppeared,
        })
    );
}

#[test_log::test]
fn a_read_of_the_other_kind_of_wait_is_a_mismatch() {
    assert!(
        waited(
            &run(waiting("ci", 1), true),
            &pipeline(),
            Ok(&merge_read(Mergeability::Clean)),
            at(12, 0)
        )
        .is_err()
    );
    assert!(
        advance(
            &run(waiting("ready", 1), true),
            &pipeline(),
            Happened::DeadlinePassed(checks_read(&[])),
            at(18, 0)
        )
        .is_err()
    );
}

#[test_log::test]
fn what_a_wait_waits_for_says_what_to_read_and_a_run_not_at_a_wait_is_a_mismatch() {
    assert_eq!(
        waits_for(&run(waiting("ready", 1), true), &pipeline()),
        Ok(crate::pipeline::WaitFor::MergeAllowed)
    );
    assert_eq!(
        waits_for(&run(waiting("ci", 1), true), &pipeline()),
        Ok(crate::pipeline::WaitFor::Checks)
    );
    assert!(waits_for(&run(At::Working(position("fix", 1)), true), &pipeline()).is_err());
}

#[test_log::test]
fn a_wait_whose_pull_requests_head_moved_does_not_end_and_fails_at_its_deadline_naming_its_commit()
{
    let moved_checks = |checks: &[(&str, CheckState)]| {
        WaitRead::Checks(ChecksRead {
            head: pushed_later(),
            ..checks_on(checks)
        })
    };
    let moved_merge = |mergeability: Mergeability| WaitRead::Merge {
        head: pushed_later(),
        mergeability,
    };
    let cases = [
        (
            "ci",
            moved_checks(&[("test", CheckState::Passed)]),
            FailReason::ChecksDeadline {
                deadline: Duration::from_hours(6),
                lack: ChecksLack::HeadMoved(commit()),
            },
        ),
        (
            "ci",
            moved_checks(&[]),
            FailReason::ChecksDeadline {
                deadline: Duration::from_hours(6),
                lack: ChecksLack::HeadMoved(commit()),
            },
        ),
        (
            "ready",
            moved_merge(Mergeability::Clean),
            FailReason::MergeDeadline {
                deadline: Duration::from_mins(90),
                lack: MergeLack::HeadMoved(commit()),
            },
        ),
    ];
    for (wait, observed, reason) in cases {
        let state = run(waiting(wait, 1), true);
        let stands = |now: Timestamp| waited(&state, &pipeline(), Ok(&observed), now).unwrap();

        assert_eq!(stands(at(17, 59)), Waited::Waits, "`{wait}` before 18:00");
        assert_eq!(
            stands(at(18, 0)),
            Waited::Failed(reason.clone()),
            "`{wait}` at its deadline, 18:00"
        );
        assert_eq!(
            next(&state, Happened::DeadlinePassed(observed.clone())),
            Advance::Fail(reason),
            "`{wait}` told its deadline passed"
        );
    }
}
