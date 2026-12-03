use std::collections::BTreeMap;

use super::*;
use crate::runs::Closing;

/// A working run on issue #7 that opened pull request #8.
fn on_7_with_8(id_n: u64) -> RunState {
    RunState {
        id: id(id_n),
        entry: entry(2),
        item: Some(Number(7)),
        pull: Some(Number(8)),
        at: At::Working(position("implement", 1)),
        failed: false,
    }
}

fn open() -> HeldRead {
    HeldRead {
        closing: Closing::Open,
        closed_by_the_run: false,
        assigned: true,
        was_assigned: true,
    }
}

fn closed() -> HeldRead {
    HeldRead {
        closing: Closing::SinceStart,
        ..open()
    }
}

fn read(items: &[(u64, HeldRead)]) -> BTreeMap<Number, HeldRead> {
    items.iter().map(|(n, read)| (Number(*n), *read)).collect()
}

#[test_log::test]
fn each_act_of_stopping_a_run_on_its_item_or_its_pull_request_stops_it() {
    let closed = closed();
    let unassigned = HeldRead {
        assigned: false,
        ..open()
    };
    let acts = [
        ("the item closed", read(&[(7, closed)])),
        ("the pull request merged or closed", read(&[(8, closed)])),
        ("unassigned from the item", read(&[(7, unassigned)])),
        ("unassigned from the pull request", read(&[(8, unassigned)])),
    ];
    for (act, read) in acts {
        assert_eq!(stopped(&[on_7_with_8(1)], &read), [id(1)], "{act}");
    }
}

#[test_log::test]
fn a_run_whose_items_are_open_and_assigned_or_unread_goes_on() {
    assert_eq!(stopped(&[on_7_with_8(1)], &read(&[(7, open())])), []);
    assert_eq!(stopped(&[on_7_with_8(1)], &read(&[(9, closed())])), []);
}

#[test_log::test]
fn linewright_never_shown_assigned_is_not_unassigned() {
    let never_shown = HeldRead {
        assigned: false,
        was_assigned: false,
        ..open()
    };

    assert_eq!(stopped(&[on_7_with_8(1)], &read(&[(8, never_shown)])), []);
}

#[test_log::test]
fn an_item_closed_before_the_run_took_it_stops_nothing() {
    let closed_all_along = HeldRead {
        closing: Closing::BeforeStart,
        ..open()
    };

    assert_eq!(
        stopped(&[on_7_with_8(1)], &read(&[(7, closed_all_along)])),
        []
    );
}

#[test_log::test]
fn what_the_runs_own_actions_closed_or_merged_stops_nothing() {
    let merged_by_the_run = HeldRead {
        closed_by_the_run: true,
        ..closed()
    };

    assert_eq!(
        stopped(&[on_7_with_8(1)], &read(&[(8, merged_by_the_run)])),
        []
    );
}

#[test_log::test]
fn a_failed_run_is_stopped_by_no_one_and_a_waiting_one_is() {
    let failed = RunState {
        failed: true,
        ..on_7_with_8(1)
    };
    let waiting = RunState {
        at: At::Waiting {
            position: position("ci", 1),
            deadline: at(18, 0),
        },
        ..on_7_with_8(2)
    };
    let closed = read(&[(7, closed())]);

    assert_eq!(stopped(&[failed, waiting], &closed), [id(2)]);
}
