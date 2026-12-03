//! What a release makes once, as it starts, of what earlier releases did not
//! keep: the record of the issues that their runs filed.

mod earlier_results;
mod making;

use std::collections::BTreeMap;
use std::num::NonZeroU32;

use linewright_core::domain::Number;
use linewright_core::runs::{EarlierRun, Recorded, RunId, StageVisit, StartedBy, State};
use linewright_core::store::OpenedIssue;
use linewright_core::testing::at;
use linewright_core::upgrades::filed::{Asked, EarlierResult, Filed, Kept, Unmade, Why, filed};

/// The run `id` on #`item`, that an earlier release kept, through `stage`
/// from 12:00 to 12:10.
fn earlier(id: u64, item: u64, stage: &str) -> Recorded {
    let mut run = Recorded::new(
        RunId::new(id).unwrap(),
        at("2026-10-01T12:00:00.400Z"),
        State::Done {
            at: at("2026-10-01T12:10:00Z"),
        },
    );
    run.item = Some(Number(item));
    run.stages = vec![StageVisit {
        stage: stage.to_owned(),
        round: NonZeroU32::MIN,
        wait: false,
        outcome: None,
        outputs: vec![],
        started_at: run.started_at,
        ended_at: run.state.ended_at(),
        cost: None,
    }];
    run
}

/// An earlier automation's run `id`, from 12:00 to 12:10.
fn earlier_automation(id: u64) -> Recorded {
    let mut run = earlier(id, 1, "design");
    run.item = None;
    run.stages = vec![];
    run
}

fn opened(number: u64, title: &str, created_at: &str) -> OpenedIssue {
    OpenedIssue {
        number: Number(number),
        title: title.to_owned(),
        created_at: at(created_at),
    }
}

fn issue(title: &str) -> Asked {
    Asked::Issue {
        title: title.to_owned(),
    }
}

fn gap(title: &str) -> Asked {
    Asked::SpecGap {
        title: title.to_owned(),
    }
}

fn asked(asked: Vec<Asked>) -> Kept {
    Kept::Asked(vec![EarlierResult { asked }])
}

fn made(run: u64, numbers: &[u64]) -> (EarlierRun, Vec<Number>) {
    let recorded = earlier(run, 1, "design");
    (
        EarlierRun::of(&recorded).unwrap(),
        numbers.iter().copied().map(Number).collect(),
    )
}

fn unmade(run: u64, item: Option<u64>, why: Why) -> Unmade {
    Unmade {
        run: RunId::new(run).unwrap(),
        item: item.map(Number),
        why,
    }
}

#[test_log::test]
fn a_design_run_files_its_tickets_and_spec_gaps_opened_while_it_ran_in_the_order_opened() {
    let runs = [(
        earlier(3, 7, "design"),
        asked(vec![
            issue("Add gadgets"),
            issue("Show gadgets"),
            gap("Gadget colour"),
        ]),
    )];
    let opened = [
        opened(20, "Add gadgets", "2026-10-01T11:59:00Z"),
        opened(21, "Show gadgets", "2026-10-01T12:00:00Z"),
        opened(22, "Add gadgets", "2026-10-01T12:05:00Z"),
        opened(23, "Gadget colour", "2026-10-01T12:06:00Z"),
        opened(24, "Gadget colour", "2026-10-01T12:10:01Z"),
    ];

    let filed = filed(&runs, &opened);

    assert_eq!(
        filed,
        Filed {
            made: BTreeMap::from([made(3, &[21, 22, 23])]),
            unmade: vec![],
        }
    );
}

#[test_log::test]
fn an_issue_not_opened_while_the_run_ran_leaves_the_run_unmade() {
    let runs = [
        (
            earlier(3, 7, "design"),
            asked(vec![issue("Add gadgets"), issue("Show gadgets")]),
        ),
        (
            earlier(4, 8, "implement"),
            asked(vec![gap("Gadget colour")]),
        ),
    ];
    let opened = [
        opened(20, "Add gadgets", "2026-10-01T12:01:00Z"),
        opened(21, "Gadget colour", "2026-10-01T12:11:00Z"),
    ];

    let filed = filed(&runs, &opened);

    assert_eq!(
        filed,
        Filed {
            made: BTreeMap::new(),
            unmade: vec![
                unmade(
                    3,
                    Some(7),
                    Why::NotFound {
                        title: "Show gadgets".into()
                    }
                ),
                unmade(
                    4,
                    Some(8),
                    Why::NotFound {
                        title: "Gadget colour".into()
                    }
                ),
            ],
        }
    );
}

#[test_log::test]
fn an_issue_opened_twice_while_the_run_ran_leaves_the_run_unmade() {
    let runs = [(
        earlier(3, 7, "design"),
        asked(vec![issue("Add gadgets"), issue("Show gadgets")]),
    )];
    let opened = [
        opened(20, "Add gadgets", "2026-10-01T12:01:00Z"),
        opened(21, "Show gadgets", "2026-10-01T12:02:00Z"),
        opened(22, "Show gadgets", "2026-10-01T12:03:00Z"),
    ];

    let filed = filed(&runs, &opened);

    assert_eq!(
        filed.unmade,
        [unmade(
            3,
            Some(7),
            Why::Matched {
                title: "Show gadgets".into(),
                times: 2
            }
        )]
    );
    assert_eq!(filed.made, BTreeMap::new());
}

#[test_log::test]
fn two_tickets_of_one_title_match_the_two_issues_so_titled() {
    let runs = [(
        earlier(3, 7, "design"),
        asked(vec![issue("Add gadgets"), issue("Add gadgets")]),
    )];
    let opened = [
        opened(20, "Add gadgets", "2026-10-01T12:01:00Z"),
        opened(21, "Add gadgets", "2026-10-01T12:02:00Z"),
    ];

    assert_eq!(
        filed(&runs, &opened).made,
        BTreeMap::from([made(3, &[20, 21])])
    );
}

/// The earlier release did not file a spec gap where one so titled, its
/// case aside, was filed already.
#[test_log::test]
fn a_spec_gap_filed_before_the_run_was_not_filed_by_it() {
    let runs = [(
        earlier(3, 7, "implement"),
        asked(vec![gap("Gadget colour"), gap("Gadget size")]),
    )];
    let opened = [
        opened(20, "gadget COLOUR ", "2026-10-01T11:00:00Z"),
        opened(21, "Gadget size", "2026-10-01T12:01:00Z"),
    ];

    assert_eq!(
        filed(&runs, &opened),
        Filed {
            made: BTreeMap::from([made(3, &[21])]),
            unmade: vec![],
        }
    );
}

#[test_log::test]
fn a_spec_changes_design_filed_its_tracking_issue_first() {
    let runs = [(
        earlier(3, 40, "design"),
        asked(vec![Asked::Tracking, issue("Add gadgets")]),
    )];
    let opened = [
        opened(41, "Spec change: Gadgets", "2026-10-01T12:01:00Z"),
        opened(42, "Add gadgets", "2026-10-01T12:02:00Z"),
    ];

    assert_eq!(
        filed(&runs, &opened).made,
        BTreeMap::from([made(3, &[41, 42])])
    );
}

#[test_log::test]
fn a_run_without_its_result_or_its_files_or_a_stage_is_unmade() {
    let runs = [
        (earlier(3, 7, "design"), Kept::Gone),
        (earlier(4, 8, "design"), Kept::NoResult),
        (earlier_automation(5), asked(vec![issue("Flaky test")])),
    ];
    let opened = [opened(20, "Flaky test", "2026-10-01T12:01:00Z")];

    assert_eq!(
        filed(&runs, &opened),
        Filed {
            made: BTreeMap::new(),
            unmade: vec![
                unmade(3, Some(7), Why::NoSessionFiles),
                unmade(4, Some(8), Why::NoResult),
                unmade(5, None, Why::NoStage),
            ],
        }
    );
}

/// Where one run asked for an issue it did not file, the other's falls in
/// its time.
#[test_log::test]
fn runs_that_matched_one_issue_are_unmade() {
    let mut other = earlier(4, 8, "design");
    other.started_at = at("2026-10-01T12:05:00Z");
    let runs = [
        (earlier(3, 7, "design"), asked(vec![issue("Add gadgets")])),
        (other, asked(vec![issue("Add gadgets")])),
        (
            earlier(5, 9, "implement"),
            asked(vec![gap("Gadget colour")]),
        ),
    ];
    let opened = [
        opened(20, "Add gadgets", "2026-10-01T12:06:00Z"),
        opened(21, "Gadget colour", "2026-10-01T12:07:00Z"),
    ];

    assert_eq!(
        filed(&runs, &opened),
        Filed {
            made: BTreeMap::from([made(5, &[21])]),
            unmade: vec![
                unmade(3, Some(7), Why::Shared { number: Number(20) }),
                unmade(4, Some(8), Why::Shared { number: Number(20) }),
            ],
        }
    );
}

/// The issues that later runs filed would fall in its time.
#[test_log::test]
fn a_run_that_never_ended_is_unmade() {
    let mut run = earlier(3, 7, "design");
    run.state = State::Cancelled { at: None };
    let runs = [(run, asked(vec![issue("Add gadgets")]))];
    let opened = [opened(20, "Add gadgets", "2026-10-02T09:00:00Z")];

    assert_eq!(
        filed(&runs, &opened),
        Filed {
            made: BTreeMap::new(),
            unmade: vec![unmade(3, Some(7), Why::NoEnd)],
        }
    );
}

#[test_log::test]
fn a_run_that_filed_nothing_is_neither_made_nor_unmade() {
    let runs = [
        (earlier(3, 7, "implement"), asked(vec![])),
        (earlier_automation(4), asked(vec![])),
        (earlier(5, 7, "triage"), Kept::Gone),
    ];

    assert_eq!(filed(&runs, &[]), Filed::default());
}

#[test_log::test]
fn a_run_a_later_release_kept_is_left_out() {
    let mut later = earlier(3, 7, "design");
    later.started_by = Some(StartedBy {
        event: serde_json::json!({ "event": "issue_labeled" }),
        entry: NonZeroU32::MIN,
    });
    let runs = [(later, Kept::Gone)];

    assert_eq!(filed(&runs, &[]), Filed::default());
}
