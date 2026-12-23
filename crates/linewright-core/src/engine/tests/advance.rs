use super::*;

use crate::runs::UnexpectedEnd;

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
    advance(state, &pipeline(), happened).unwrap()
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
fn a_stage_that_ends_with_a_group_following_works_at_its_start_in_its_first_round() {
    let implemented = run(acting("implement", 1, "done"), true);

    assert_eq!(
        next(&implemented, Happened::OutputsMade),
        Advance::Work {
            position: position("ci", 1),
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
fn a_run_that_a_person_stops_is_cancelled_whether_it_works_or_acts() {
    for at in [
        At::Working(position("design", 1)),
        acting("ci", 1, "failed"),
    ] {
        assert_eq!(next(&run(at, true), Happened::Stopped), Advance::Cancelled);
    }
}

#[test_log::test]
fn the_record_gives_where_a_restarted_run_was() {
    let kept = |name: &str, stood: Stood| Kept {
        position: position(name, 2),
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
    assert!(restarted(Some(&kept("gone", Stood::Working))).is_err());
    assert!(restarted(Some(&kept("checks", Stood::Working))).is_err());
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
}

#[test_log::test]
fn a_stage_that_ends_the_loop_goes_to_the_stage_that_follows_the_loop() {
    assert_eq!(
        next(&run(acting("ci", 2, "passed"), true), Happened::OutputsMade),
        Advance::Work {
            position: position("ready", 1),
            moved: Moved {
                ends: 1,
                enters: vec![],
            },
        }
    );
}

#[test_log::test]
fn each_return_to_a_loops_start_is_a_round_and_one_round_too_many_fails_the_run() {
    assert_eq!(
        next(&run(acting("fix", 1, "done"), true), Happened::OutputsMade),
        Advance::Work {
            position: position("ci", 2),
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
fn a_resumed_loop_counts_its_rounds_again_from_the_round_in_which_it_failed() {
    let out_of_rounds = failed(acting("fix", 2, "done"));

    let Advance::Make { after, .. } = next(&out_of_rounds, Happened::Resumed) else {
        panic!("the resumed run does not act");
    };
    assert_eq!(after, self::after("fix", 1, "done"));
    assert_eq!(
        next(&run(At::Acting(after), true), Happened::OutputsMade),
        Advance::Work {
            position: position("ci", 2),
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
            run(acting("ci", 1, "failed"), true),
            Happened::StageEnded(outcome("done")),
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
        (
            failed(At::Working(position("ci", 1))),
            Happened::OutputsMade,
        ),
        (failed(At::Working(position("ci", 1))), Happened::Stopped),
        (failed(At::Working(position("ci", 1))), Happened::Restarted),
    ];
    for (state, happened) in cases {
        let decided = advance(&state, &pipeline, happened.clone());
        assert!(
            decided.is_err(),
            "{happened:?} at {:?}: {decided:?}",
            state.at
        );
    }
}
