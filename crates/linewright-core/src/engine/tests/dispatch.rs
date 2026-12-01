use std::collections::BTreeMap;

use super::*;
use crate::domain::ItemKind;
use crate::pipeline::check_pipeline;
use crate::store::json::WorkflowRunJson;
use crate::workflow_run::{AttemptConclusion, Conclusion};

fn issue(labels: &[&str]) -> ItemObserved {
    ItemObserved {
        kind: ItemKind::Issue,
        open: true,
        labels: labels.iter().map(ToString::to_string).collect(),
        open_blockers: Vec::new(),
        changed: Vec::new(),
    }
}

fn pull_request() -> ItemObserved {
    ItemObserved {
        kind: ItemKind::PullRequest,
        ..issue(&[])
    }
}

fn observed(items: &[(u64, ItemObserved)]) -> Observed {
    items
        .iter()
        .map(|(n, item)| (Number(*n), item.clone()))
        .collect()
}

fn feedback(item: u64, when: Timestamp) -> Event {
    Event {
        json: EventJson::PrFeedback {
            comments: Vec::new(),
            reviews: Vec::new(),
            threads: Vec::new(),
        },
        item: Some(Number(item)),
        schedule: None,
        at: when,
    }
}

fn merged(item: u64, when: Timestamp) -> Event {
    Event {
        json: EventJson::PrMerged {
            actor: Login::new("alice"),
        },
        item: Some(Number(item)),
        schedule: None,
        at: when,
    }
}

fn workflow_failed(attempt: u32, when: Timestamp) -> Event {
    Event {
        json: EventJson::WorkflowRunCompleted(WorkflowRunJson {
            workflow: "CI".into(),
            attempt: NonZeroU32::new(attempt).unwrap(),
            conclusion: AttemptConclusion::Known(Conclusion::Failure),
            commit: "abc123".into(),
            url: "https://github.com/o/r/actions/runs/1".into(),
            branch: Some("main".into()),
        }),
        item: None,
        schedule: None,
        at: when,
    }
}

/// A run on `item` of the entry `on`, working at `implement`, or waiting
/// at `ci` where `waiting`.
fn in_flight(n: u64, on: u32, item: Option<u64>, pull: Option<u64>, waiting: bool) -> RunState {
    let at = if waiting {
        At::Waiting {
            position: position("ci", 1),
            deadline: super::at(18, 0),
        }
    } else {
        At::Working(position("implement", 1))
    };
    RunState {
        id: id(n),
        entry: entry(on),
        item: item.map(Number),
        pull: pull.map(Number),
        at,
        failed: false,
    }
}

/// The inputs of a dispatch at 12:00, with no event, run or hold, the
/// weekly schedule last at 06:00, a `max-runs` of 4 and no required label.
struct Given {
    pipeline: Pipeline,
    new: Vec<Event>,
    waiting: Vec<Event>,
    runs: Vec<RunState>,
    ready: Vec<Ready>,
    observed: Observed,
    holds: Vec<Hold>,
    require_label: Option<&'static str>,
    max_runs: usize,
    schedules: LastTimes,
    now: Timestamp,
}

impl Given {
    fn new() -> Given {
        let pipeline = pipeline();
        let schedules = BTreeMap::from([(weekly(), at(6, 0))]);
        Given {
            pipeline,
            new: Vec::new(),
            waiting: Vec::new(),
            runs: Vec::new(),
            ready: Vec::new(),
            observed: Observed::new(),
            holds: Vec::new(),
            require_label: None,
            max_runs: 4,
            schedules,
            now: at(12, 0),
        }
    }

    fn dispatch(&self) -> Dispatched {
        dispatch(&Dispatching {
            pipeline: &self.pipeline,
            new: &self.new,
            waiting: &self.waiting,
            runs: &self.runs,
            ready: &self.ready,
            observed: &self.observed,
            holds: &self.holds,
            require_label: self.require_label,
            max_runs: self.max_runs,
            schedules: &self.schedules,
            now: self.now,
        })
    }
}

/// The weekly schedule of the pipeline, its 6th entry.
fn weekly() -> ScheduleKey {
    ScheduleKey {
        entry: entry(6),
        schedule: "0 6 * * 1".into(),
    }
}

fn started(dispatched: &Dispatched) -> Vec<(Option<u64>, u32)> {
    dispatched
        .start
        .iter()
        .map(|start| (start.item.map(|n| n.0), start.entry.get()))
        .collect()
}

fn whys(dispatched: &Dispatched) -> Vec<(Timestamp, Why)> {
    dispatched
        .wait
        .iter()
        .map(|waits| (waits.event.at, waits.why.clone()))
        .collect()
}

#[test_log::test]
fn an_event_starts_a_run_of_the_first_entry_that_fits_it_and_no_other() {
    let mut given = Given::new();
    given.new = vec![
        labeled(1, "ready-for-agent", at(10, 0)),
        labeled(2, "ready-for-agent", at(10, 1)),
    ];
    given.observed = observed(&[
        (1, issue(&["ready-for-agent", "linewright:designed"])),
        (2, issue(&["ready-for-agent"])),
    ]);

    let dispatched = given.dispatch();

    assert_eq!(started(&dispatched), [(Some(1), 1), (Some(2), 2)]);
    assert_eq!(dispatched.start[0].event, given.new[0]);
    assert_eq!(dispatched.start[0].pull, None);
    assert_eq!(dispatched.wait, []);
}

#[test_log::test]
fn an_event_that_fits_no_entry_starts_nothing_and_does_not_wait() {
    let mut given = Given::new();
    given.new = vec![labeled(1, "bug", at(10, 0)), merged(5, at(10, 1))];
    given.observed = observed(&[
        (1, issue(&["bug", "ready-for-agent"])),
        (
            5,
            ItemObserved {
                changed: vec!["src/main.rs".into()],
                open: false,
                ..pull_request()
            },
        ),
    ]);

    assert_eq!(given.dispatch(), Dispatched::default());
}

#[test_log::test]
fn an_event_on_a_closed_item_starts_nothing_but_a_merge() {
    let mut given = Given::new();
    given.new = vec![
        labeled(1, "ready-for-agent", at(10, 0)),
        merged(5, at(10, 1)),
    ];
    given.observed = observed(&[
        (
            1,
            ItemObserved {
                open: false,
                ..issue(&["ready-for-agent"])
            },
        ),
        (
            5,
            ItemObserved {
                changed: vec!["docs/guide.md".into()],
                open: false,
                ..pull_request()
            },
        ),
    ]);

    let dispatched = given.dispatch();

    assert_eq!(started(&dispatched), [(Some(5), 4)]);
    assert_eq!(dispatched.start[0].pull, Some(Number(5)));
}

#[test_log::test]
fn with_a_required_label_a_run_on_an_item_starts_only_where_the_item_has_it() {
    let mut given = Given::new();
    given.require_label = Some("linewright");
    given.new = vec![
        labeled(1, "ready-for-agent", at(10, 0)),
        labeled(2, "ready-for-agent", at(10, 1)),
        workflow_failed(1, at(10, 2)),
    ];
    given.observed = observed(&[
        (1, issue(&["ready-for-agent"])),
        (2, issue(&["ready-for-agent", "Linewright"])),
    ]);

    assert_eq!(started(&given.dispatch()), [(Some(2), 2), (None, 5)]);
}

#[test_log::test]
fn an_event_on_a_blocked_issue_waits_and_starts_once_its_last_blocker_closes() {
    let mut given = Given::new();
    given.new = vec![labeled(1, "ready-for-agent", at(10, 0))];
    given.observed = observed(&[(
        1,
        ItemObserved {
            open_blockers: vec![Number(3), Number(4)],
            ..issue(&["ready-for-agent"])
        },
    )]);

    let dispatched = given.dispatch();

    assert_eq!(dispatched.start, []);
    assert_eq!(
        whys(&dispatched),
        [(at(10, 0), Why::Blocked(vec![Number(3), Number(4)]))]
    );

    given.new = Vec::new();
    given.waiting = vec![labeled(1, "ready-for-agent", at(10, 0))];
    given.observed = observed(&[(1, issue(&["ready-for-agent", "linewright:designed"]))]);

    let unblocked = given.dispatch();

    assert_eq!(started(&unblocked), [(Some(1), 1)]);
    assert_eq!(unblocked.wait, []);
}

#[test_log::test]
fn an_event_on_an_item_that_a_working_run_holds_waits_in_the_order_of_events() {
    let mut given = Given::new();
    given.runs = vec![in_flight(1, 2, Some(7), Some(8), false)];
    given.new = vec![
        feedback(8, at(10, 5)),
        labeled(7, "ready-for-agent", at(10, 0)),
    ];
    given.observed = observed(&[(7, issue(&["ready-for-agent"])), (8, pull_request())]);

    let dispatched = given.dispatch();

    assert_eq!(dispatched.start, []);
    assert_eq!(
        whys(&dispatched),
        [
            (at(10, 0), Why::Held(Holder::Run(id(1)))),
            (at(10, 5), Why::Held(Holder::Run(id(1)))),
        ]
    );
}

#[test_log::test]
fn when_the_run_comes_to_a_wait_the_first_event_cancels_it_and_the_next_waits_for_the_new_run() {
    let mut given = Given::new();
    given.runs = vec![in_flight(1, 2, Some(7), Some(8), true)];
    given.waiting = vec![feedback(8, at(10, 0)), feedback(8, at(10, 5))];
    given.observed = observed(&[(7, issue(&[])), (8, pull_request())]);

    let dispatched = given.dispatch();

    assert_eq!(started(&dispatched), [(Some(8), 3)]);
    assert_eq!(dispatched.start[0].event.at, at(10, 0));
    assert_eq!(dispatched.cancel, [id(1)]);
    assert_eq!(
        whys(&dispatched),
        [(at(10, 5), Why::Held(Holder::Started(0)))]
    );
}

#[test_log::test]
fn an_event_that_would_start_a_run_on_an_item_that_a_waiting_run_holds_cancels_that_run() {
    let mut given = Given::new();
    given.runs = vec![in_flight(1, 2, Some(7), Some(8), true)];
    given.new = vec![feedback(8, at(10, 0))];
    given.observed = observed(&[(8, pull_request())]);

    let dispatched = given.dispatch();

    assert_eq!(dispatched.cancel, [id(1)]);
    assert_eq!(started(&dispatched), [(Some(8), 3)]);
    assert_eq!(dispatched.start[0].pull, Some(Number(8)));
}

#[test_log::test]
fn an_event_that_starts_nothing_leaves_a_waiting_run_on_its_item_alone() {
    let mut given = Given::new();
    given.runs = vec![in_flight(1, 2, Some(7), Some(8), true)];
    given.new = vec![labeled(7, "bug", at(10, 0))];
    given.observed = observed(&[(7, issue(&["bug"]))]);

    assert_eq!(given.dispatch(), Dispatched::default());
}

#[test_log::test]
fn the_runs_that_one_entry_starts_without_an_item_go_one_at_a_time_in_the_order_of_events() {
    let mut given = Given::new();
    given.new = vec![workflow_failed(2, at(10, 5)), workflow_failed(1, at(10, 0))];

    let dispatched = given.dispatch();

    assert_eq!(started(&dispatched), [(None, 5)]);
    assert_eq!(dispatched.start[0].event.at, at(10, 0));
    assert_eq!(
        whys(&dispatched),
        [(at(10, 5), Why::Turn(Holder::Started(0)))]
    );

    given.new = Vec::new();
    given.waiting = vec![workflow_failed(2, at(10, 5))];
    given.runs = vec![in_flight(1, 5, None, None, true)];

    assert_eq!(
        whys(&given.dispatch()),
        [(at(10, 5), Why::Turn(Holder::Run(id(1))))]
    );

    given.runs = vec![in_flight(1, 6, None, None, false)];

    assert_eq!(started(&given.dispatch()), [(None, 5)]);
}

#[test_log::test]
fn a_schedule_starts_one_run_however_many_of_its_times_passed() {
    let mut given = Given::new();
    given.schedules = BTreeMap::from([(weekly(), at(6, 0) - chrono::TimeDelta::days(22))]);

    let dispatched = given.dispatch();

    assert_eq!(started(&dispatched), [(None, 6)]);
    let monday = at(6, 0) - chrono::TimeDelta::days(1);
    assert_eq!(
        dispatched.start[0].event.json,
        EventJson::Schedule {
            schedule: "0 6 * * 1".into(),
            time: monday,
        }
    );
    assert_eq!(dispatched.schedules, BTreeMap::from([(weekly(), monday)]));

    given.schedules = dispatched.schedules;

    assert_eq!(given.dispatch(), Dispatched::default());
}

#[test_log::test]
fn a_schedule_that_linewright_first_sees_starts_at_its_first_time_after_that() {
    let mut given = Given::new();
    given.schedules = LastTimes::new();

    let dispatched = given.dispatch();

    assert_eq!(dispatched.start, []);
    assert_eq!(
        dispatched.schedules,
        BTreeMap::from([(weekly(), at(12, 0))])
    );

    given.schedules = dispatched.schedules;
    given.now = at(12, 0) + chrono::TimeDelta::days(5);

    assert_eq!(given.dispatch().start, []);

    given.now = at(6, 0) + chrono::TimeDelta::days(6);

    assert_eq!(started(&given.dispatch()), [(None, 6)]);
}

#[test_log::test]
fn a_hold_keeps_runs_from_starting_naming_the_first_by_rank() {
    let mut given = Given::new();
    given.new = vec![labeled(1, "ready-for-agent", at(10, 0))];
    given.observed = observed(&[(1, issue(&["ready-for-agent"]))]);
    given.holds = vec![
        Hold::Environment,
        Hold::Files,
        Hold::UsageLimit { resets_at: None },
    ];

    let dispatched = given.dispatch();

    assert_eq!(dispatched.start, []);
    assert_eq!(
        whys(&dispatched),
        [(at(10, 0), Why::Hold(Hold::UsageLimit { resets_at: None }))]
    );

    given.holds = vec![Hold::Files, Hold::Drain];

    assert_eq!(
        whys(&given.dispatch()),
        [(at(10, 0), Why::Hold(Hold::Drain))]
    );
}

#[test_log::test]
fn a_hold_keeps_runs_from_going_on_after_a_wait_or_a_resume_but_for_the_files() {
    let mut given = Given::new();
    let mut resumed = in_flight(2, 2, Some(9), None, false);
    resumed.failed = true;
    given.runs = vec![in_flight(1, 2, Some(7), Some(8), true), resumed];
    given.ready = vec![
        Ready {
            run: id(1),
            at: at(11, 0),
        },
        Ready {
            run: id(2),
            at: at(11, 5),
        },
    ];

    for hold in [
        Hold::Drain,
        Hold::UsageLimit {
            resets_at: Some(at(14, 0)),
        },
        Hold::Environment,
    ] {
        given.holds = vec![hold];
        assert_eq!(given.dispatch().go_on, [], "{hold:?}");
    }

    given.holds = vec![Hold::Files];

    assert_eq!(given.dispatch().go_on, [id(1), id(2)]);
}

#[test_log::test]
fn at_most_max_runs_work_and_the_others_are_queued() {
    let mut given = Given::new();
    given.max_runs = 2;
    given.runs = vec![in_flight(1, 2, Some(7), None, false)];
    given.new = vec![
        labeled(1, "ready-for-agent", at(10, 0)),
        labeled(2, "ready-for-agent", at(10, 1)),
    ];
    given.observed = observed(&[
        (1, issue(&["ready-for-agent"])),
        (2, issue(&["ready-for-agent"])),
    ]);

    let dispatched = given.dispatch();

    assert_eq!(started(&dispatched), [(Some(1), 2)]);
    assert_eq!(whys(&dispatched), [(at(10, 1), Why::Queued)]);
}

#[test_log::test]
fn waiting_runs_do_not_count_toward_max_runs() {
    let mut given = Given::new();
    given.max_runs = 1;
    given.runs = vec![
        in_flight(1, 2, Some(7), Some(8), true),
        in_flight(2, 2, Some(9), Some(10), true),
    ];
    given.new = vec![labeled(1, "ready-for-agent", at(10, 0))];
    given.observed = observed(&[(1, issue(&["ready-for-agent"]))]);

    assert_eq!(started(&given.dispatch()), [(Some(1), 2)]);
}

#[test_log::test]
fn runs_that_go_on_after_a_wait_take_their_places_first_in_the_order_they_became_ready() {
    let mut given = Given::new();
    given.max_runs = 2;
    given.runs = vec![
        in_flight(1, 2, Some(7), None, false),
        in_flight(2, 2, Some(9), Some(10), true),
        in_flight(3, 2, Some(11), Some(12), true),
    ];
    given.ready = vec![
        Ready {
            run: id(3),
            at: at(11, 5),
        },
        Ready {
            run: id(2),
            at: at(11, 0),
        },
    ];
    given.new = vec![labeled(1, "ready-for-agent", at(10, 0))];
    given.observed = observed(&[(1, issue(&["ready-for-agent"]))]);

    let dispatched = given.dispatch();

    assert_eq!(dispatched.go_on, [id(2)]);
    assert_eq!(dispatched.start, []);
    assert_eq!(whys(&dispatched), [(at(10, 0), Why::Queued)]);
}

#[test_log::test]
fn a_schedule_starts_a_run_of_its_own_entry_where_another_has_the_same_expression() {
    let mut given = Given::new();
    given.pipeline = check_pipeline(Some(&PIPELINE.replace(
        "  - schedule: \"0 6 * * 1\"\n    then: scout\n",
        "  - schedule: \"0 6 * * 1\"\n    then: scout\n  - schedule: \"0 6 * * 1\"\n    then: scout\n",
    )))
    .unwrap();
    let late = at(6, 0) - chrono::TimeDelta::days(8);
    let seventh = ScheduleKey {
        entry: entry(7),
        ..weekly()
    };
    given.schedules = BTreeMap::from([(weekly(), late), (seventh, late)]);

    let dispatched = given.dispatch();

    assert_eq!(started(&dispatched), [(None, 6), (None, 7)]);
    assert_eq!(dispatched.wait, []);
}

#[test_log::test]
fn a_schedule_whose_event_waits_adds_no_other_however_many_times_pass() {
    let mut given = Given::new();
    given.runs = vec![in_flight(1, 6, None, None, false)];
    let monday = at(6, 0) - chrono::TimeDelta::days(1);
    given.schedules = BTreeMap::from([(weekly(), monday - chrono::TimeDelta::days(7))]);

    let dispatched = given.dispatch();

    assert_eq!(dispatched.start, []);
    assert_eq!(whys(&dispatched), [(monday, Why::Turn(Holder::Run(id(1))))]);

    given.waiting = dispatched
        .wait
        .into_iter()
        .map(|waits| waits.event)
        .collect();
    given.schedules = BTreeMap::from([(weekly(), monday)]);
    given.now = at(12, 0) + chrono::TimeDelta::days(7);

    let later = given.dispatch();

    assert_eq!(whys(&later), [(monday, Why::Turn(Holder::Run(id(1))))]);
    assert_eq!(
        later.schedules,
        BTreeMap::from([(weekly(), monday + chrono::TimeDelta::days(7))])
    );
}

#[test_log::test]
fn a_failed_run_does_not_go_on_while_another_run_holds_its_item() {
    let mut given = Given::new();
    let mut resumed = in_flight(1, 2, Some(7), Some(8), false);
    resumed.failed = true;
    given.runs = vec![resumed, in_flight(2, 3, Some(8), Some(8), true)];
    given.ready = vec![Ready {
        run: id(1),
        at: at(11, 0),
    }];

    assert_eq!(given.dispatch().go_on, []);
}

#[test_log::test]
fn a_resumed_run_queued_under_max_runs_holds_its_item_and_an_event_on_it_waits() {
    let mut given = Given::new();
    given.max_runs = 1;
    let mut resumed = in_flight(1, 2, Some(7), None, false);
    resumed.failed = true;
    given.runs = vec![resumed, in_flight(2, 2, Some(9), None, false)];
    given.ready = vec![Ready {
        run: id(1),
        at: at(11, 0),
    }];
    given.new = vec![labeled(7, "ready-for-agent", at(11, 30))];
    given.observed = observed(&[(7, issue(&["ready-for-agent"]))]);

    let dispatched = given.dispatch();

    assert_eq!(dispatched.go_on, []);
    assert_eq!(dispatched.start, []);
    assert_eq!(dispatched.cancel, []);
    assert_eq!(
        whys(&dispatched),
        [(at(11, 30), Why::Held(Holder::Run(id(1))))]
    );
}

#[test_log::test]
fn an_event_on_a_pull_request_that_a_run_on_an_issue_opened_waits_for_that_run() {
    let mut given = Given::new();
    given.runs = vec![in_flight(1, 2, Some(43), Some(50), false)];
    given.new = vec![feedback(50, at(10, 0))];
    given.observed = observed(&[(50, pull_request())]);

    assert_eq!(
        whys(&given.dispatch()),
        [(at(10, 0), Why::Held(Holder::Run(id(1))))]
    );
}

#[test_log::test]
fn a_failed_run_is_held_by_another_run_that_holds_its_item_or_its_pull_request_not_by_itself() {
    let mut failed = in_flight(1, 2, Some(7), Some(8), false);
    failed.failed = true;
    let held = [Number(7), Number(8)];
    let on_the_pull = in_flight(2, 3, Some(8), Some(8), true);
    let elsewhere = in_flight(3, 2, Some(9), None, false);

    assert_eq!(
        holder(&[failed.clone(), elsewhere.clone()], id(1), &held),
        None
    );
    assert_eq!(
        holder(&[failed, elsewhere, on_the_pull], id(1), &held),
        Some((id(2), Number(8)))
    );
}
