use super::*;

/// A run on issue #7 and its pull request #8, of the entry of `on` that
/// leads to design, at `at`.
fn run(at: At, failed: bool) -> RunState {
    RunState {
        id: id(1),
        entry: entry(2),
        item: Some(Number(7)),
        pull: Some(Number(8)),
        root: Root::Pipeline,
        at,
        failed,
    }
}

fn waiting_at_ci() -> At {
    At::Waiting {
        position: position("ci", 1),
        deadline: at(18, 0),
        commit: commit(),
    }
}

fn next(state: &RunState, happened: Happened) -> Option<StageName> {
    next_stage(state, &pipeline(), happened, at(12, 0))
}

#[test_log::test]
fn a_run_whose_wait_ends_into_an_agent_stage_next_works_there() {
    assert_eq!(
        next(
            &run(waiting_at_ci(), false),
            Happened::WaitEnded(outcome("failed"))
        ),
        Some(stage("fix"))
    );
}

#[test_log::test]
fn a_run_whose_wait_ends_into_another_wait_has_no_session_next() {
    assert_eq!(
        next(
            &run(waiting_at_ci(), false),
            Happened::WaitEnded(outcome("passed"))
        ),
        None
    );
}

#[test_log::test]
fn a_resumed_run_that_failed_at_an_agent_stage_next_works_there() {
    assert_eq!(
        next(
            &run(At::Working(position("implement", 1)), true),
            Happened::Resumed
        ),
        Some(stage("implement"))
    );
}

#[test_log::test]
fn a_resumed_run_that_failed_making_outputs_has_no_session_next() {
    let making = At::Acting(After::Outcome {
        position: position("implement", 1),
        outcome: outcome("done"),
    });

    assert_eq!(next(&run(making, true), Happened::Resumed), None);
}

#[test_log::test]
fn a_run_of_an_entry_first_works_at_the_agent_stage_it_leads_to() {
    assert_eq!(entry_stage(&pipeline(), entry(2)), Some(stage("design")));
    assert_eq!(entry_stage(&pipeline(), entry(3)), Some(stage("rework")));
    assert_eq!(entry_stage(&pipeline(), entry(7)), None, "no such entry");
}
