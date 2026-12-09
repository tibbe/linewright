use super::*;
use crate::pipeline::check_nested;

/// A loop in a loop: each round of `outer` builds, then fixes the checks
/// in up to two rounds of `checks`, then is reviewed, which asks for
/// changes, starting the next round of `outer`, or approves, which ends
/// `outer` and the run.
const NESTED: &str = r"
workers:
  w: {}
on:
  - event: issue_labeled
    then: outer
stages:
  outer:
    loop: 2
    start: build
    stages:
      build:
        worker: w
        prompt: p.md
        result: r.json
        next:
          done:
            then: checks
      checks:
        loop: 2
        start: ci
        stages:
          ci:
            wait: checks
            deadline: 6h
            next:
              passed:
                then: end
              failed:
                then: fix
          fix:
            worker: w
            prompt: p.md
            result: r.json
            next:
              done:
                then: ci
        then: review
      review:
        worker: w
        prompt: p.md
        result: r.json
        next:
          approved:
            then: end
          changes:
            then: build
    then: end
";

fn nested() -> Pipeline {
    check_nested(NESTED)
}

fn frame(group: &str, n: u32) -> Frame {
    Frame {
        group: stage(group),
        round: round(n),
    }
}

/// The stage `name` in the groups `frames`, outermost first.
fn at_stage(name: &str, frames: &[(&str, u32)]) -> Position {
    Position {
        stage: stage(name),
        frames: Frames::new(frames.iter().map(|(group, n)| frame(group, *n)).collect()),
    }
}

fn run(at: At, root: Root) -> RunState {
    RunState {
        id: id(1),
        entry: entry(1),
        item: Some(Number(7)),
        pull: Some(Number(8)),
        root,
        at,
        failed: false,
    }
}

/// What follows the outputs of the outcome `outcome` of the stage at
/// `position`, in a run of the whole pipeline.
fn after(position: Position, outcome_name: &str) -> Advance {
    after_in(position, outcome_name, Root::Pipeline)
}

fn after_in(position: Position, outcome_name: &str, root: Root) -> Advance {
    let acting = At::Acting(After::Outcome {
        position,
        outcome: outcome(outcome_name),
    });
    advance(
        &run(acting, root),
        &nested(),
        Happened::OutputsMade,
        at(12, 0),
    )
    .unwrap()
}

#[test_log::test]
fn a_run_that_starts_at_a_group_enters_each_group_down_to_its_first_stage() {
    assert_eq!(
        advance(
            &run(At::Acting(After::Entry), Root::Pipeline),
            &nested(),
            Happened::OutputsMade,
            at(12, 0)
        ),
        Ok(Advance::Work {
            position: at_stage("build", &[("outer", 1)]),
            moved: Moved {
                ends: 0,
                enters: vec![frame("outer", 1)],
            },
        })
    );
}

#[test_log::test]
fn a_loops_rounds_start_again_from_the_first_when_the_run_enters_it_again() {
    assert_eq!(
        after(at_stage("ci", &[("outer", 1), ("checks", 2)]), "passed"),
        Advance::Work {
            position: at_stage("review", &[("outer", 1)]),
            moved: Moved {
                ends: 1,
                enters: vec![],
            },
        },
        "`checks` ends in its second round"
    );
    assert_eq!(
        after(at_stage("review", &[("outer", 1)]), "changes"),
        Advance::Work {
            position: at_stage("build", &[("outer", 2)]),
            moved: Moved::default(),
        }
    );
    assert_eq!(
        after(at_stage("build", &[("outer", 2)]), "done"),
        Advance::Wait {
            position: at_stage("ci", &[("outer", 2), ("checks", 1)]),
            deadline: at(18, 0),
            moved: Moved {
                ends: 0,
                enters: vec![frame("checks", 1)],
            },
        },
        "`checks` is entered again in its first round"
    );
}

#[test_log::test]
fn an_inner_loops_return_to_its_start_is_a_round_of_it_alone() {
    assert_eq!(
        after(at_stage("fix", &[("outer", 2), ("checks", 1)]), "done"),
        Advance::Wait {
            position: at_stage("ci", &[("outer", 2), ("checks", 2)]),
            deadline: at(18, 0),
            moved: Moved::default(),
        }
    );
}

#[test_log::test]
fn an_inner_loop_that_ends_goes_on_in_the_round_of_the_outer_loop() {
    assert_eq!(
        after(at_stage("ci", &[("outer", 2), ("checks", 2)]), "passed"),
        Advance::Work {
            position: at_stage("review", &[("outer", 2)]),
            moved: Moved {
                ends: 1,
                enters: vec![],
            },
        }
    );
}

#[test_log::test]
fn an_end_that_ends_the_outer_loop_too_ends_the_run() {
    assert_eq!(
        after(at_stage("review", &[("outer", 1)]), "approved"),
        Advance::Done {
            moved: Moved {
                ends: 1,
                enters: vec![],
            },
        }
    );
}

#[test_log::test]
fn running_out_of_rounds_fails_at_the_outputs_of_the_stage_that_led_back() {
    assert_eq!(
        after(at_stage("review", &[("outer", 1)]), "changes"),
        Advance::Work {
            position: at_stage("build", &[("outer", 2)]),
            moved: Moved::default(),
        }
    );
    assert_eq!(
        after(at_stage("review", &[("outer", 2)]), "changes"),
        Advance::Fail(FailReason::OutOfRounds {
            name: stage("outer"),
            rounds: round(2),
        })
    );
}

#[test_log::test]
fn a_resumed_run_counts_the_rounds_of_each_loop_that_it_is_in_from_the_first() {
    let failed = RunState {
        failed: true,
        ..run(
            At::Working(at_stage("fix", &[("outer", 2), ("checks", 2)])),
            Root::Pipeline,
        )
    };

    assert_eq!(
        advance(&failed, &nested(), Happened::Resumed, at(12, 0)),
        Ok(Advance::Work {
            position: at_stage("fix", &[("outer", 1), ("checks", 1)]),
            moved: Moved::default(),
        })
    );
}

#[test_log::test]
fn a_run_of_a_group_is_done_once_the_group_ends() {
    assert_eq!(
        after_in(
            at_stage("ci", &[("outer", 1), ("checks", 1)]),
            "passed",
            Root::Group(stage("checks"))
        ),
        Advance::Done {
            moved: Moved {
                ends: 1,
                enters: vec![],
            },
        }
    );
    assert_eq!(
        after_in(
            at_stage("fix", &[("outer", 1), ("checks", 1)]),
            "done",
            Root::Group(stage("checks"))
        ),
        Advance::Wait {
            position: at_stage("ci", &[("outer", 1), ("checks", 2)]),
            deadline: at(18, 0),
            moved: Moved::default(),
        },
        "within the group, it goes on as a run of the pipeline would"
    );
}

#[test_log::test]
fn a_position_in_groups_other_than_those_around_its_stage_is_a_mismatch() {
    let elsewhere = At::Acting(After::Outcome {
        position: at_stage("fix", &[("outer", 1)]),
        outcome: outcome("done"),
    });

    let not_in_its_groups = |error: Mismatch| {
        assert!(
            error.to_string().contains("`fix` is not in the groups"),
            "{error}"
        );
    };

    not_in_its_groups(
        advance(
            &run(elsewhere, Root::Pipeline),
            &nested(),
            Happened::OutputsMade,
            at(12, 0),
        )
        .unwrap_err(),
    );
    not_in_its_groups(
        at_restart(
            id(1),
            Some(&Kept {
                position: at_stage("fix", &[("checks", 1)]),
                since: at(12, 0),
                stood: Stood::Working,
            }),
            &nested(),
        )
        .unwrap_err(),
    );
}
