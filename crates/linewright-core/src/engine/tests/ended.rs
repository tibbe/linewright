use super::*;

/// A working run on issue #7 that opened pull request #8.
fn on_7_with_8(id_n: u64) -> RunState {
    RunState {
        id: id(id_n),
        entry: entry(1),
        item: Some(Number(7)),
        pull: Some(Number(8)),
        root: Root::Pipeline,
        at: At::Working(position("implement", 1)),
        failed: false,
    }
}

/// A working run on pull request #8 alone.
fn on_8(id_n: u64) -> RunState {
    RunState {
        item: Some(Number(8)),
        ..on_7_with_8(id_n)
    }
}

#[test_log::test]
fn a_run_that_ends_alone_lets_go_of_its_item_and_its_pull_request() {
    let ended = on_7_with_8(1);

    assert_eq!(
        let_go(std::slice::from_ref(&ended), ended.id, ended.on()),
        [Number(7), Number(8)]
    );
}

#[test_log::test]
fn a_run_that_ends_while_another_run_in_flight_is_on_its_item_lets_go_of_only_the_rest() {
    let ended = on_7_with_8(1);
    let runs = [ended.clone(), on_8(2)];

    assert_eq!(let_go(&runs, ended.id, ended.on()), [Number(7)]);
}

#[test_log::test]
fn a_queued_resume_on_the_item_keeps_it_too() {
    let ended = on_7_with_8(1);
    let resume = RunState {
        failed: true,
        ..on_7_with_8(2)
    };

    assert_eq!(let_go(&[ended.clone(), resume], ended.id, ended.on()), []);
}
