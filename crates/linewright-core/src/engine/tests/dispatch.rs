use std::collections::BTreeMap;

use super::*;
use crate::domain::{ItemKind, Openness};
use crate::harness::HarnessKind;
use crate::pipeline::check_pipeline;
use crate::store::events::{Actor, EventFacts, ItemState};
use crate::store::json::{ReviewState, WorkflowRunJson};
use crate::workflow_run::{AttemptConclusion, Conclusion};

fn issue(labels: &[&str]) -> ItemObserved {
    ItemObserved {
        kind: ItemKind::Issue,
        openness: Openness::Open,
        labels: labels.iter().map(ToString::to_string).collect(),
        assignees: Vec::new(),
        open_blockers: Vec::new(),
        author: Login::new("alice"),
    }
}

/// A pull request that Linewright opened.
fn pull_request() -> ItemObserved {
    ItemObserved {
        kind: ItemKind::PullRequest,
        author: Login::new("linewright"),
        ..issue(&[])
    }
}

fn person(login: &str) -> Actor {
    Actor::of(Login::new(login), &Login::new("linewright"))
}

/// What an event by `actor` on a pull request into `main`, in `state` after
/// it, says.
fn on_main_by(actor: Actor, state: ItemState) -> EventFacts {
    EventFacts {
        actor: Some(actor),
        state: Some(state),
        base: Some("main".into()),
        ..EventFacts::default()
    }
}

fn observed(items: &[(u64, ItemObserved)]) -> Observed {
    items
        .iter()
        .map(|(n, item)| (Number(*n), item.clone()))
        .collect()
}

fn reviewed(item: u64, when: Timestamp) -> Event {
    Event {
        json: EventJson::PullRequestReviewSubmitted {
            actor: Login::new("bob"),
        },
        item: Some(Number(item)),
        schedule: None,
        at: when,
        facts: EventFacts {
            review_state: Some(ReviewState::ChangesRequested),
            new_text: Some("Please rename it.".into()),
            ..on_main_by(person("bob"), ItemState::Open)
        },
    }
}

fn merged(item: u64, when: Timestamp) -> Event {
    Event {
        json: EventJson::PullRequestMerged {
            actor: Login::new("alice"),
        },
        item: Some(Number(item)),
        schedule: None,
        at: when,
        facts: on_main_by(person("alice"), ItemState::Closed),
    }
}

fn merged_changing(item: u64, when: Timestamp, paths: &[&str]) -> Event {
    let mut event = merged(item, when);
    event.facts.paths = paths.iter().map(ToString::to_string).collect();
    event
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
            actor: Login::new("alice"),
        }),
        item: None,
        schedule: None,
        at: when,
        facts: EventFacts {
            actor: Some(person("alice")),
            ..EventFacts::default()
        },
    }
}

/// A run on `item` of the entry `on`, working at `implement`, or waiting
/// at `ci` where `waiting`.
fn in_flight(n: u64, on: u32, item: Option<u64>, pull: Option<u64>, waiting: bool) -> RunState {
    let at = if waiting {
        At::Waiting {
            position: position("ci", 1),
            deadline: super::at(18, 0),
            commit: commit(),
        }
    } else {
        At::Working(position("implement", 1))
    };
    RunState {
        id: id(n),
        entry: entry(on),
        item: item.map(Number),
        pull: pull.map(Number),
        root: Root::Pipeline,
        at,
        failed: false,
    }
}

/// A next step that is a session on Claude Code.
fn on_claude() -> Next {
    Next::Session(HarnessKind::Claude)
}

/// The usage limit of Claude Code, with no reset time.
fn claude_limit() -> Hold {
    Hold::UsageLimit {
        harness: HarnessKind::Claude,
        resets_at: None,
    }
}

/// The inputs of a dispatch at 12:00, with no event, run or hold, the
/// weekly schedule last at 06:00, a `max-runs` of 4, no required label, and
/// every entry's run starting with a session on Claude Code.
struct Given {
    pipeline: Pipeline,
    /// Whether the repository has never had files that Linewright could
    /// use, so that the dispatch has no pipeline.
    no_files: bool,
    new: Vec<Event>,
    waiting: Vec<Event>,
    runs: Vec<RunState>,
    ready: Vec<Ready>,
    observed: Observed,
    holds: Vec<Hold>,
    first_steps: BTreeMap<NonZeroU32, Next>,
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
            no_files: false,
            new: Vec::new(),
            waiting: Vec::new(),
            runs: Vec::new(),
            ready: Vec::new(),
            observed: Observed::new(),
            holds: Vec::new(),
            first_steps: (1..=6).map(|n| (entry(n), on_claude())).collect(),
            require_label: None,
            max_runs: 4,
            schedules,
            now: at(12, 0),
        }
    }

    fn dispatch(&self) -> Dispatched {
        dispatch(&Dispatching {
            pipeline: (!self.no_files).then_some(&self.pipeline),
            new: &self.new,
            waiting: &self.waiting,
            runs: &self.runs,
            ready: &self.ready,
            observed: &self.observed,
            holds: &self.holds,
            first_steps: &self.first_steps,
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
        (1, issue(&["ready-for-agent"])),
        (2, issue(&["ready-for-agent", "needs-design"])),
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
    given.new = vec![
        labeled(1, "bug", at(10, 0)),
        merged_changing(5, at(10, 1), &["src/main.rs"]),
    ];
    given.observed = observed(&[
        (1, issue(&["bug", "ready-for-agent"])),
        (
            5,
            ItemObserved {
                openness: Openness::Closed { at: at(10, 0) },
                ..pull_request()
            },
        ),
    ]);

    assert_eq!(given.dispatch(), Dispatched::default());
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

    assert_eq!(started(&given.dispatch()), [(Some(2), 1), (None, 5)]);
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
    given.observed = observed(&[(1, issue(&["ready-for-agent"]))]);

    let unblocked = given.dispatch();

    assert_eq!(started(&unblocked), [(Some(1), 1)]);
    assert_eq!(unblocked.wait, []);
}

#[test_log::test]
fn an_event_on_the_pull_request_of_a_waiting_run_starts_its_run_and_leaves_the_waiting_run_alone() {
    for overlap in ["queue", "skip"] {
        let mut given = Given::new();
        given.pipeline = check_pipeline(Some(&PIPELINE.replace(
            "    overlap: queue\n    then: rework",
            &format!("    overlap: {overlap}\n    then: rework"),
        )))
        .unwrap();
        given.new = vec![reviewed(8, at(10, 0)), reviewed(8, at(10, 5))];
        given.observed = observed(&[(8, pull_request())]);
        given.runs = vec![in_flight(1, 2, Some(7), Some(8), true)];

        let dispatched = given.dispatch();

        assert_eq!(started(&dispatched), [(Some(8), 3)], "{overlap}");
        assert_eq!(dispatched.start[0].event.at, at(10, 0), "{overlap}");
        assert_eq!(dispatched.start[0].pull, Some(Number(8)), "{overlap}");
        let next = match overlap {
            "skip" => vec![],
            _ => vec![(at(10, 5), Why::Held(Holder::Started(0)))],
        };
        assert_eq!(
            whys(&dispatched),
            next,
            "{overlap}: the next follows the overlap with the run just started"
        );
    }
}

#[test_log::test]
fn queue_has_events_on_what_a_working_run_holds_wait_in_order_and_start_once_it_ends() {
    let mut given = Given::new();
    given.new = vec![reviewed(8, at(10, 5)), reviewed(8, at(10, 0))];
    given.observed = observed(&[(8, pull_request())]);
    given.runs = vec![in_flight(1, 2, Some(7), Some(8), false)];

    let working = given.dispatch();

    assert_eq!(working.start, []);
    assert_eq!(
        whys(&working),
        [
            (at(10, 0), Why::Held(Holder::Run(id(1)))),
            (at(10, 5), Why::Held(Holder::Run(id(1)))),
        ]
    );

    given.waiting = working.wait.into_iter().map(|w| w.event).collect();
    given.new = vec![];
    given.runs = vec![];

    let ended = given.dispatch();

    assert_eq!(started(&ended), [(Some(8), 3)]);
    assert_eq!(ended.start[0].event.at, at(10, 0));
    assert_eq!(whys(&ended), [(at(10, 5), Why::Held(Holder::Started(0)))]);
}

#[test_log::test]
fn skip_drops_an_event_on_an_item_that_a_working_run_holds() {
    let mut given = Given::new();
    given.pipeline = check_pipeline(Some(&PIPELINE.replace(
        "    overlap: queue\n    then: rework",
        "    overlap: skip\n    then: rework",
    )))
    .unwrap();
    given.new = vec![reviewed(8, at(10, 0))];
    given.observed = observed(&[(8, pull_request())]);
    given.runs = vec![in_flight(1, 2, Some(7), Some(8), false)];

    assert_eq!(given.dispatch(), Dispatched::default());
}

#[test_log::test]
fn an_entrys_runs_without_an_item_follow_its_overlap() {
    let mut given = Given::new();
    given.new = vec![workflow_failed(2, at(10, 5)), workflow_failed(1, at(10, 0))];

    let skipped = given.dispatch();

    assert_eq!(started(&skipped), [(None, 5)]);
    assert_eq!(skipped.start[0].event.at, at(10, 0));
    assert_eq!(skipped.wait, [], "skip drops the second");

    given.new = vec![workflow_failed(2, at(10, 5))];
    given.runs = vec![in_flight(1, 5, None, None, false)];

    assert_eq!(given.dispatch(), Dispatched::default());

    given.runs = vec![in_flight(1, 6, None, None, false)];

    assert_eq!(
        started(&given.dispatch()),
        [(None, 5)],
        "a run of another entry holds nothing of this one"
    );

    given.pipeline = check_pipeline(Some(
        &PIPELINE.replace("    overlap: skip\n", "    overlap: queue\n"),
    ))
    .unwrap();
    given.runs = vec![in_flight(1, 5, None, None, false)];

    assert_eq!(
        whys(&given.dispatch()),
        [(at(10, 5), Why::Turn(Holder::Run(id(1))))]
    );
}

#[test_log::test]
fn a_waiting_run_without_an_item_holds_nothing_of_its_entry() {
    for overlap in ["queue", "skip"] {
        let mut given = Given::new();
        given.pipeline = check_pipeline(Some(
            &PIPELINE.replace("    overlap: skip\n", &format!("    overlap: {overlap}\n")),
        ))
        .unwrap();
        given.new = vec![workflow_failed(2, at(10, 5))];
        given.runs = vec![in_flight(1, 5, None, None, true)];

        let dispatched = given.dispatch();

        assert_eq!(started(&dispatched), [(None, 5)], "{overlap}");
    }
}

#[test_log::test]
fn a_workflow_run_with_a_pull_request_starts_a_run_on_it() {
    let mut given = Given::new();
    let mut linked = workflow_failed(1, at(10, 0));
    linked.item = Some(Number(8));
    given.new = vec![linked];
    given.observed = observed(&[(8, pull_request())]);

    let dispatched = given.dispatch();

    assert_eq!(started(&dispatched), [(Some(8), 5)]);
    assert_eq!(dispatched.start[0].pull, Some(Number(8)));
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
        EventJson::CronFired {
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
    given.holds = vec![Hold::Environment, Hold::Files, claude_limit()];

    let dispatched = given.dispatch();

    assert_eq!(dispatched.start, []);
    assert_eq!(whys(&dispatched), [(at(10, 0), Why::Hold(claude_limit()))]);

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
            next: on_claude(),
        },
        Ready {
            run: id(2),
            at: at(11, 5),
            next: on_claude(),
        },
    ];

    for hold in [
        Hold::Drain,
        Hold::UsageLimit {
            harness: HarnessKind::Claude,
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

/// Two runs at waits that ended, the first on 7 and the second on 9, ready
/// to go on to `first` and `second`.
fn ready_to(first: Next, second: Next) -> Given {
    let mut given = Given::new();
    given.runs = vec![
        in_flight(1, 2, Some(7), Some(8), true),
        in_flight(2, 2, Some(9), Some(10), true),
    ];
    given.ready = vec![
        Ready {
            run: id(1),
            at: at(11, 0),
            next: first,
        },
        Ready {
            run: id(2),
            at: at(11, 5),
            next: second,
        },
    ];
    given
}

#[test_log::test]
fn a_usage_limit_keeps_back_the_runs_whose_next_session_is_on_its_harness() {
    let mut given = ready_to(on_claude(), on_claude());
    given.holds = vec![claude_limit()];

    assert_eq!(given.dispatch().go_on, []);
}

#[test_log::test]
fn a_usage_limit_keeps_back_no_run_whose_next_step_starts_no_session() {
    let mut given = ready_to(on_claude(), Next::NoSession);
    given.holds = vec![claude_limit()];

    assert_eq!(given.dispatch().go_on, [id(2)]);
}

#[test_log::test]
fn a_usage_limit_keeps_back_no_run_whose_next_session_is_on_another_harness() {
    for held in HarnessKind::ALL {
        for other in HarnessKind::ALL.into_iter().filter(|other| *other != held) {
            let mut given = ready_to(Next::Session(held), Next::Session(other));
            given.holds = vec![Hold::UsageLimit {
                harness: held,
                resets_at: None,
            }];

            assert_eq!(given.dispatch().go_on, [id(2)], "{held} held, {other} not");
        }
    }
}

#[test_log::test]
fn a_usage_limit_keeps_events_waiting_only_where_their_run_starts_with_a_session_on_its_harness() {
    let mut given = Given::new();
    given.new = vec![
        labeled(1, "ready-for-agent", at(10, 0)),
        labeled(2, "ready-for-agent", at(10, 5)),
    ];
    given.observed = observed(&[
        (1, issue(&["ready-for-agent"])),
        (2, issue(&["ready-for-agent", "needs-design"])),
    ]);
    given.first_steps.insert(entry(2), Next::NoSession);
    given.holds = vec![claude_limit()];

    let dispatched = given.dispatch();

    assert_eq!(started(&dispatched), [(Some(2), 2)]);
    assert_eq!(
        dispatched.wait,
        [Waits {
            event: labeled(1, "ready-for-agent", at(10, 0)),
            why: Why::Hold(claude_limit()),
            next: on_claude(),
        }]
    );
}

#[test_log::test]
fn of_two_holds_a_run_is_kept_back_by_the_first_by_rank_that_holds_it() {
    let mut given = ready_to(on_claude(), Next::NoSession);
    for run in &mut given.runs {
        run.failed = true;
    }
    given.holds = vec![Hold::Environment, claude_limit()];

    assert_eq!(
        given.dispatch().held_back,
        [
            (id(1), HeldBack::Hold(claude_limit())),
            (id(2), HeldBack::Hold(Hold::Environment)),
        ]
    );
}

#[test_log::test]
fn without_files_every_event_waits_for_them_and_ready_runs_go_on() {
    let mut given = Given::new();
    given.no_files = true;
    given.holds = vec![Hold::Files];
    given.waiting = vec![labeled(2, "ready-for-agent", at(10, 5))];
    given.new = vec![labeled(1, "ready-for-agent", at(10, 0))];
    given.observed = observed(&[
        (1, issue(&["ready-for-agent"])),
        (2, issue(&["ready-for-agent"])),
    ]);
    given.runs = vec![in_flight(3, 2, Some(7), Some(8), true)];
    given.ready = vec![Ready {
        run: id(3),
        at: at(11, 0),
        next: on_claude(),
    }];
    given.now = at(6, 0) + chrono::TimeDelta::days(7);

    let dispatched = given.dispatch();

    assert_eq!(dispatched.start, []);
    assert_eq!(
        whys(&dispatched),
        [
            (at(10, 0), Why::Hold(Hold::Files)),
            (at(10, 5), Why::Hold(Hold::Files))
        ]
    );
    assert_eq!(dispatched.go_on, [id(3)]);
    assert_eq!(dispatched.schedules, LastTimes::new(), "no schedule is due");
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

    assert_eq!(started(&dispatched), [(Some(1), 1)]);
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

    assert_eq!(started(&given.dispatch()), [(Some(1), 1)]);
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
            next: on_claude(),
        },
        Ready {
            run: id(2),
            at: at(11, 0),
            next: on_claude(),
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
    let schedule =
        "  - event: cron_fired\n    schedule:\n      cron: \"0 6 * * 1\"\n    then: scout\n";
    given.pipeline = check_pipeline(Some(
        &PIPELINE.replace(schedule, &format!("{schedule}{schedule}")),
    ))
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
fn a_failed_run_does_not_go_on_while_another_run_works_on_its_item_but_does_beside_a_wait() {
    let mut given = Given::new();
    let mut resumed = in_flight(1, 2, Some(7), Some(8), false);
    resumed.failed = true;
    given.ready = vec![Ready {
        run: id(1),
        at: at(11, 0),
        next: on_claude(),
    }];
    given.runs = vec![resumed.clone(), in_flight(2, 3, Some(8), Some(8), false)];

    assert_eq!(given.dispatch().go_on, []);

    given.runs = vec![resumed, in_flight(2, 3, Some(8), Some(8), true)];

    assert_eq!(given.dispatch().go_on, [id(1)]);
}

#[test_log::test]
fn a_wait_that_ended_beside_a_working_run_goes_on_once_that_run_ends_before_the_events_behind_it() {
    let waiter = in_flight(1, 2, Some(7), Some(8), true);
    let working = in_flight(2, 1, Some(7), Some(9), false);
    let mut given = Given::new();
    given.runs = vec![waiter.clone(), working];
    given.ready = vec![Ready {
        run: id(1),
        at: at(11, 0),
        next: on_claude(),
    }];
    given.new = vec![labeled(7, "ready-for-agent", at(10, 30))];
    given.observed = observed(&[(7, issue(&["ready-for-agent"]))]);

    let held = given.dispatch();

    assert_eq!(held.go_on, [], "the working run holds the issue");
    assert_eq!(whys(&held), [(at(10, 30), Why::Held(Holder::Run(id(2))))]);

    given.new = vec![];
    given.waiting = held.wait.into_iter().map(|w| w.event).collect();
    for (holder, ending) in [
        (None, "ends"),
        (
            Some(in_flight(2, 1, Some(7), Some(9), true)),
            "comes to a wait",
        ),
    ] {
        given.runs = [waiter.clone()].into_iter().chain(holder).collect();

        let freed = given.dispatch();

        assert_eq!(freed.go_on, [id(1)], "the holder {ending}");
        assert_eq!(freed.start, [], "the holder {ending}");
        assert_eq!(
            whys(&freed),
            [(at(10, 30), Why::Held(Holder::Run(id(1))))],
            "the holder {ending}: the event waits for the run that went on"
        );
    }
}

#[test_log::test]
fn a_resumed_run_queued_under_max_runs_holds_its_item() {
    let mut given = Given::new();
    given.max_runs = 1;
    let mut resumed = in_flight(1, 2, Some(8), Some(8), false);
    resumed.failed = true;
    given.runs = vec![resumed, in_flight(2, 2, Some(9), None, false)];
    given.ready = vec![Ready {
        run: id(1),
        at: at(11, 0),
        next: on_claude(),
    }];
    given.new = vec![reviewed(8, at(11, 30))];
    given.observed = observed(&[(8, pull_request())]);

    let dispatched = given.dispatch();

    assert_eq!(dispatched.go_on, []);
    assert_eq!(dispatched.start, []);
    assert_eq!(
        whys(&dispatched),
        [(at(11, 30), Why::Held(Holder::Run(id(1))))]
    );
}

#[test_log::test]
fn a_failed_run_is_held_by_another_run_that_holds_its_item_or_its_pull_request_not_by_itself() {
    let mut failed = in_flight(1, 2, Some(7), Some(8), false);
    failed.failed = true;
    let held = [Number(7), Number(8)];
    let on_the_pull = in_flight(2, 3, Some(8), Some(8), false);
    let waiting_on_the_pull = in_flight(4, 3, Some(8), Some(8), true);
    let elsewhere = in_flight(3, 2, Some(9), None, false);
    let mut queued_at_a_wait = in_flight(5, 3, Some(8), Some(8), true);
    queued_at_a_wait.failed = true;

    assert_eq!(
        holder(
            &[failed.clone(), elsewhere.clone(), waiting_on_the_pull],
            id(1),
            &held
        ),
        None,
        "a waiting run holds nothing"
    );
    assert_eq!(
        holder(
            &[failed.clone(), elsewhere.clone(), on_the_pull],
            id(1),
            &held
        ),
        Some((id(2), Number(8)))
    );
    assert_eq!(
        holder(&[failed, elsewhere, queued_at_a_wait], id(1), &held),
        Some((id(5), Number(8))),
        "a failed run about to be resumed at a wait holds what it is on"
    );
}

#[test_log::test]
fn a_resumed_run_that_does_not_go_on_is_held_back_by_the_hold_or_max_runs() {
    let mut given = Given::new();
    let resumed = |n, item| {
        let mut run = in_flight(n, 2, Some(item), None, false);
        run.failed = true;
        run
    };
    given.runs = vec![
        resumed(1, 7),
        resumed(2, 9),
        in_flight(3, 2, Some(11), Some(12), true),
        in_flight(4, 2, Some(13), None, false),
    ];
    given.ready = vec![
        Ready {
            run: id(1),
            at: at(11, 0),
            next: on_claude(),
        },
        Ready {
            run: id(2),
            at: at(11, 5),
            next: on_claude(),
        },
        Ready {
            run: id(3),
            at: at(11, 10),
            next: on_claude(),
        },
    ];
    given.holds = vec![Hold::Environment, Hold::Drain];

    let held = given.dispatch();

    assert_eq!(held.go_on, []);
    assert_eq!(
        held.held_back,
        [
            (id(1), HeldBack::Hold(Hold::Drain)),
            (id(2), HeldBack::Hold(Hold::Drain))
        ],
        "run 3 goes on after a wait, and no person resumed it"
    );

    given.holds = vec![];
    given.max_runs = 2;

    let queued = given.dispatch();

    assert_eq!(queued.go_on, [id(1)]);
    assert_eq!(queued.held_back, [(id(2), HeldBack::Queued)]);
}
