//! The board and the Item screen's facts, through the functional core: from
//! the run record, the events that wait and what Linewright last read.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use linewright_core::actions::{Named, StatusStat, StatusValue, WaitRow, Waited};
use linewright_core::board::{
    self, Board, BoardItems, CardStatus, Column, Held, IssueClosed, IssueSeen, ItemFacts, ItemSeen,
    LaneHead, Placed, PullSeen, Related, StatusFact, SubIssueSeen, WaitFor, Waiting, Work,
    status_detail,
};
use linewright_core::domain::{
    Check, CheckState, IssueCloseReason, Login, Mergeability, Number, OpenChange, PullState,
    Requirement, ReviewDecision, Timestamp, UndoneCloses,
};
use linewright_core::engine::{Hold, Holder, Why};
use linewright_core::runs::{
    AfterFailing, AtStart, Output, Recorded, RunId, StageVisit, StageVisits, StartedItem, State,
    VisitKind,
};
use linewright_core::testing::runs::{labeled, open_item};
use linewright_core::testing::{at, issue_seen as issue, linewright, work};
use rstest::rstest;

const NOW: &str = "2026-10-01T12:00:00Z";

/// Linewright's open pull request #`n`, ready for review, closing `closes`,
/// with nothing that stops it merging.
fn pull(n: u64, closes: &[u64]) -> PullSeen {
    PullSeen {
        number: Number(n),
        title: format!("Pull {n}"),
        author: linewright(),
        created_at: at("2026-10-01T09:30:00Z"),
        updated_at: at("2026-10-01T09:30:00Z"),
        labels: vec![],
        assignees: vec![],
        ready_for_human_since: None,
        state: PullState::Open { draft: false },
        undone_closes: UndoneCloses::default(),
        closes: closes.iter().copied().map(Number).collect(),
        checks: vec![],
        mergeability: Mergeability::Clean,
        review_decision: None,
        review_required: false,
        reviewers: vec![],
    }
}

/// `issue`, with the open pull request `pull` by `author` closing it.
fn closed_by(issue: IssueSeen, pull: u64, author: &str) -> IssueSeen {
    IssueSeen {
        closed_by: vec![board::ClosingSeen {
            number: Number(pull),
            author: Login::new(author),
            state: PullState::Open { draft: false },
        }],
        ..issue
    }
}

/// Run `id` on `item`, started at 10:00, standing as `state`.
fn run(id: u64, item: u64, state: State) -> Recorded {
    Recorded {
        item: Some(open_item(item)),
        ..Recorded::new(
            RunId::new(id).unwrap(),
            labeled("ready-for-agent"),
            at("2026-10-01T10:00:00Z"),
            state,
        )
    }
}

fn failed() -> State {
    State::Failed {
        at: at("2026-10-01T11:00:00Z"),
        reason: "it timed out after 30m".into(),
        then: AfterFailing::Kept,
    }
}

fn done() -> State {
    State::Done {
        at: at("2026-10-01T10:30:00Z"),
    }
}

/// A visit to `stage`, from `started`, ended where `ended` is, with what its
/// actions made.
fn visit(stage: &str, started: &str, ended: Option<&str>, outputs: Vec<Output>) -> StageVisit {
    StageVisit {
        stage: stage.into(),
        round: NonZeroU32::MIN,
        kind: VisitKind::Agent {
            outputs,
            cost: None,
        },
        outcome: ended.map(|_| "done".into()),
        started_at: at(started),
        ended_at: ended.map(at),
    }
}

/// An event on #`item` that has waited since 11:30, for `why`.
fn waits(item: u64, why: Why) -> Waiting {
    Waiting {
        item: Some(Number(item)),
        at: at("2026-10-01T11:30:00Z"),
        why,
    }
}

/// What Linewright knows beside the run record: `items` read, and
/// `waiting`.
fn work_of(items: Vec<ItemSeen>, waiting: Vec<Waiting>) -> Work {
    Work {
        items: items
            .into_iter()
            .map(|item| (item.number(), item))
            .collect(),
        waiting,
        ..work()
    }
}

/// A state of the world: the items read, the runs, the events that wait
/// and the resumed runs that the dispatch held back.
struct Scene {
    items: Vec<ItemSeen>,
    runs: Vec<Recorded>,
    waiting: Vec<Waiting>,
    held_back: BTreeMap<RunId, Held>,
}

impl Scene {
    fn of(items: Vec<ItemSeen>, runs: Vec<Recorded>, waiting: Vec<Waiting>) -> Scene {
        Scene {
            items,
            runs,
            waiting,
            held_back: BTreeMap::new(),
        }
    }

    fn work(&self) -> Work {
        Work {
            held_back: self.held_back.clone(),
            ..work_of(self.items.clone(), self.waiting.clone())
        }
    }

    fn board(&self) -> Board {
        board::board(&self.work(), &self.runs, at(NOW))
    }

    /// #`n`'s card on the board: its column, its line as the board words it
    /// and its card status.
    fn card(&self, n: u64) -> Option<(Column, Option<String>, Option<CardStatus>)> {
        let board = self.board();
        let (column, card) = board.card(Number(n))?;
        Some((
            column,
            status_detail(card).map(|line| line.to_string()),
            card.status(),
        ))
    }

    /// The number of each lane's head, in the board's order.
    fn lane_heads(&self) -> Vec<u64> {
        self.board()
            .lanes
            .iter()
            .map(|lane| lane.head.number().0)
            .collect()
    }

    fn facts(&self, n: u64) -> ItemFacts {
        let read = self
            .items
            .iter()
            .find(|item| item.number() == Number(n))
            .unwrap();
        board::item_facts(&self.work(), &self.runs, read, &[], at(NOW))
    }
}

fn issue_with(f: impl FnOnce(&mut IssueSeen)) -> ItemSeen {
    let mut issue = issue(1);
    f(&mut issue);
    ItemSeen::Issue(issue)
}

/// The time 11:30, when the events of [`waits`] happened, as a line ends
/// with it.
const WAITED: &str = "2026-10-01 11:30:00 UTC";

fn closed_with_a_working_run() -> Scene {
    Scene::of(
        vec![issue_with(|issue| {
            issue.closed = Some(IssueClosed {
                at: Some(at("2026-10-01T11:45:00Z")),
                merged_in: None,
                reason: Some(IssueCloseReason::Completed),
            });
        })],
        vec![run(1, 1, State::Working { session: None })],
        vec![],
    )
}

fn working_with_ready_for_human() -> Scene {
    Scene::of(
        vec![issue_with(|issue| {
            issue.labels = vec!["ready-for-human".into()];
        })],
        vec![run(1, 1, State::Working { session: None })],
        vec![],
    )
}

fn ready_for_human_with_an_open_pull_request() -> Scene {
    Scene::of(
        vec![ItemSeen::Issue(IssueSeen {
            labels: vec!["ready-for-human".into()],
            ..closed_by(issue(1), 42, "factory")
        })],
        vec![run(1, 1, done())],
        vec![],
    )
}

fn last_run_failed_with_an_event_waiting() -> Scene {
    Scene::of(
        vec![issue_with(|_| {})],
        vec![run(1, 1, failed())],
        vec![waits(1, Why::Queued)],
    )
}

/// Issue #1, whose failed run 1 a person resumed at 11:20, and which the
/// dispatch holds back as `held`.
fn resumed_and_held_back(held: Held) -> Scene {
    let mut scene = Scene::of(
        vec![issue_with(|_| {})],
        vec![run(
            1,
            1,
            State::Failed {
                at: at("2026-10-01T11:00:00Z"),
                reason: "it timed out after 30m".into(),
                then: AfterFailing::Resuming {
                    since: at("2026-10-01T11:20:00Z"),
                },
            },
        )],
        vec![],
    );
    scene.held_back = BTreeMap::from([(RunId::new(1).unwrap(), held)]);
    scene
}

fn resumed_and_paused() -> Scene {
    resumed_and_held_back(Held::Paused(Hold::Environment))
}

fn resumed_and_queued() -> Scene {
    resumed_and_held_back(Held::Queued)
}

/// [`resumed_and_queued`], with a later run on #1 that failed too.
fn resumed_and_queued_beside_a_later_failed_run() -> Scene {
    let mut scene = resumed_and_queued();
    scene.runs.push(run(2, 1, failed()));
    scene
}

fn an_open_pull_request_closes_it_with_an_event_waiting() -> Scene {
    Scene::of(
        vec![ItemSeen::Issue(closed_by(issue(1), 42, "bob"))],
        vec![run(1, 1, done())],
        vec![waits(1, Why::Queued)],
    )
}

fn its_run_waits() -> Scene {
    Scene::of(
        vec![issue_with(|_| {})],
        vec![run(1, 1, State::Waiting)],
        vec![],
    )
}

fn an_event_waits() -> Scene {
    Scene::of(
        vec![issue_with(|_| {})],
        vec![],
        vec![waits(1, Why::Queued)],
    )
}

fn its_last_run_ended_done() -> Scene {
    Scene::of(vec![issue_with(|_| {})], vec![run(1, 1, done())], vec![])
}

#[rstest]
#[case::working_on_a_closed_item(closed_with_a_working_run, Some(Column::Working))]
#[case::working_before_needing_a_person(working_with_ready_for_human, Some(Column::Working))]
#[case::needs_a_person_by_its_label(
    ready_for_human_with_an_open_pull_request,
    Some(Column::NeedsAPerson)
)]
#[case::needs_a_person_by_its_failed_run(
    last_run_failed_with_an_event_waiting,
    Some(Column::NeedsAPerson)
)]
#[case::in_review_by_its_pull_request(
    an_open_pull_request_closes_it_with_an_event_waiting,
    Some(Column::InReview)
)]
#[case::in_review_by_its_waiting_run(its_run_waits, Some(Column::InReview))]
#[case::ready(an_event_waits, Some(Column::Ready))]
#[case::no_row_fits(its_last_run_ended_done, None)]
#[test_log::test]
fn an_item_has_the_status_of_the_first_row_that_fits(
    #[case] scene: fn() -> Scene,
    #[case] status: Option<Column>,
) {
    assert_eq!(scene().card(1).map(|(column, ..)| column), status);
}

/// An open pull request of Linewright's run is In review, as its own card.
#[test_log::test]
fn an_open_pull_request_is_in_review() {
    let scene = Scene::of(
        vec![ItemSeen::Pull(pull(42, &[]))],
        vec![Recorded {
            pull: Some(Number(42)),
            ..run(1, 42, done())
        }],
        vec![],
    );

    assert_eq!(scene.card(42), Some((Column::InReview, None, None)));
}

/// An item that no run held or filed and on which no event waits has no
/// card, whatever its labels, and the Item screen leaves it alone, saying so
/// where it lacks the required label.
#[test_log::test]
fn an_item_no_run_held_filed_or_waits_on_has_no_card_and_is_left_alone() {
    let scene = Scene::of(
        vec![issue_with(|issue| {
            issue.labels = vec!["ready-for-human".into()];
        })],
        vec![run(1, 2, State::Working { session: None })],
        vec![waits(3, Why::Queued)],
    );
    let required = Work {
        require_label: Some("linewright".into()),
        ..scene.work()
    };
    let read = &scene.items[0];

    assert_eq!(scene.card(1), None);
    assert_eq!(
        scene.facts(1).status,
        StatusFact::LeftAlone {
            no_required_label: false
        }
    );
    assert_eq!(
        board::item_facts(&required, &scene.runs, read, &[], at(NOW)).status,
        StatusFact::LeftAlone {
            no_required_label: true
        }
    );
}

/// A run that filed an issue makes it Linewright's work.
#[test_log::test]
fn an_issue_a_run_filed_is_linewrights_work() {
    let scene = Scene::of(
        vec![ItemSeen::Issue(issue(1)), ItemSeen::Issue(issue(7))],
        vec![Recorded {
            stages: StageVisits::new(vec![visit(
                "design",
                "2026-10-01T10:00:00Z",
                Some("2026-10-01T10:20:00Z"),
                vec![Output::Issue(7)],
            )]),
            ..run(1, 1, done())
        }],
        vec![waits(7, Why::Blocked(vec![Number(1)]))],
    );

    assert_eq!(
        scene.card(7),
        Some((
            Column::Ready,
            Some(format!("blocked by #1 · {WAITED}")),
            None
        ))
    );
    assert_eq!(scene.facts(7).filed_by, RunId::new(1));
}

fn assigned_to_three() -> Scene {
    Scene::of(
        vec![issue_with(|issue| {
            issue.labels = vec!["ready-for-human".into()];
            issue.ready_for_human_since = Some(at("2026-10-01T10:40:00Z"));
            issue.assignees = vec![
                Login::new("alice"),
                linewright(),
                Login::new("bob"),
                Login::new("carol"),
            ];
        })],
        vec![run(1, 1, done())],
        vec![],
    )
}

fn waiting_for_a_person_alone() -> Scene {
    Scene::of(
        vec![issue_with(|issue| {
            issue.labels = vec!["ready-for-human".into()];
            issue.assignees = vec![linewright()];
        })],
        vec![run(1, 1, done())],
        vec![],
    )
}

fn blocked() -> Scene {
    Scene::of(
        vec![issue_with(|issue| {
            issue.open_blockers = vec![Number(14), Number(12)];
        })],
        vec![],
        vec![waits(1, Why::Blocked(vec![Number(14), Number(12)]))],
    )
}

fn paused() -> Scene {
    Scene::of(
        vec![issue_with(|_| {})],
        vec![],
        vec![waits(1, Why::Hold(Hold::Environment))],
    )
}

fn queued() -> Scene {
    Scene::of(
        vec![issue_with(|_| {})],
        vec![],
        vec![waits(1, Why::Queued)],
    )
}

fn held_by_a_working_run_elsewhere() -> Scene {
    Scene::of(
        vec![issue_with(|_| {})],
        vec![],
        vec![waits(1, Why::Turn(Holder::Run(RunId::new(5).unwrap())))],
    )
}

fn working_at_implement() -> Scene {
    Scene::of(
        vec![issue_with(|_| {})],
        vec![Recorded {
            stages: StageVisits::new(vec![
                visit(
                    "design",
                    "2026-10-01T10:00:00Z",
                    Some("2026-10-01T11:00:00Z"),
                    vec![],
                ),
                visit("implement", "2026-10-01T11:48:00Z", None, vec![]),
            ]),
            ..run(1, 1, State::Working { session: None })
        }],
        vec![],
    )
}

fn in_review_on_linewrights_pull_request() -> Scene {
    Scene::of(
        vec![
            ItemSeen::Issue(closed_by(issue(1), 42, "factory")),
            ItemSeen::Pull(PullSeen {
                checks: vec![Check {
                    name: "test".into(),
                    state: CheckState::Failed,
                }],
                ..pull(42, &[1])
            }),
        ],
        vec![Recorded {
            pull: Some(Number(42)),
            ..run(1, 1, done())
        }],
        vec![],
    )
}

fn in_review_on_someone_elses_pull_request() -> Scene {
    Scene::of(
        vec![ItemSeen::Issue(closed_by(issue(1), 42, "alice"))],
        vec![run(1, 1, done())],
        vec![],
    )
}

fn closed_with(closed: IssueClosed) -> Scene {
    Scene::of(
        vec![issue_with(|issue| issue.closed = Some(closed))],
        vec![run(1, 1, done())],
        vec![],
    )
}

fn closed_in_a_merge() -> Scene {
    closed_with(IssueClosed {
        at: Some(at("2026-10-01T11:45:00Z")),
        merged_in: Some(Number(42)),
        reason: Some(IssueCloseReason::Completed),
    })
}

fn closed_as(reason: Option<IssueCloseReason>) -> Scene {
    closed_with(IssueClosed {
        at: Some(at("2026-10-01T11:45:00Z")),
        merged_in: None,
        reason,
    })
}

fn closed_as_completed() -> Scene {
    closed_as(Some(IssueCloseReason::Completed))
}

fn closed_as_not_planned() -> Scene {
    closed_as(Some(IssueCloseReason::NotPlanned))
}

fn closed_as_a_duplicate() -> Scene {
    closed_as(Some(IssueCloseReason::Duplicate))
}

fn closed_for_no_known_reason() -> Scene {
    closed_as(None)
}

fn pull_ended(state: PullState) -> Scene {
    Scene::of(
        vec![ItemSeen::Pull(PullSeen {
            state,
            ..pull(1, &[])
        })],
        vec![Recorded {
            pull: Some(Number(1)),
            ..run(1, 1, done())
        }],
        vec![],
    )
}

fn merged() -> Scene {
    pull_ended(PullState::Merged {
        at: at("2026-10-01T11:45:00Z"),
    })
}

fn closed_without_merging() -> Scene {
    pull_ended(PullState::Closed {
        at: at("2026-10-01T11:45:00Z"),
    })
}

#[rstest]
#[case::resumed_and_paused(
    resumed_and_paused,
    Column::NeedsAPerson,
    Some("paused until the environment is built · 2026-10-01 11:00:00 UTC"),
    Some(CardStatus::PausedOrQueued)
)]
#[case::resumed_and_queued(
    resumed_and_queued,
    Column::NeedsAPerson,
    Some("queued · 2026-10-01 11:00:00 UTC"),
    Some(CardStatus::PausedOrQueued)
)]
#[case::resumed_and_queued_beside_a_later_failed_run(
    resumed_and_queued_beside_a_later_failed_run,
    Column::NeedsAPerson,
    Some("queued · 2026-10-01 11:00:00 UTC"),
    Some(CardStatus::PausedOrQueued)
)]
#[case::run_failed(
    last_run_failed_with_an_event_waiting,
    Column::NeedsAPerson,
    Some("run failed · 2026-10-01 11:00:00 UTC"),
    Some(CardStatus::Failed)
)]
#[case::assigned_to_people(
    assigned_to_three,
    Column::NeedsAPerson,
    Some("assigned to alice, bob and carol · 2026-10-01 10:40:00 UTC"),
    Some(CardStatus::WaitingForAPerson)
)]
#[case::nothing_but_the_time_in_needs_a_person(
    waiting_for_a_person_alone,
    Column::NeedsAPerson,
    Some("2026-10-01 09:00:00 UTC"),
    Some(CardStatus::WaitingForAPerson)
)]
#[case::blocked_by_its_lowest_blocker(
    blocked,
    Column::Ready,
    Some("blocked by #12 · 2026-10-01 11:30:00 UTC"),
    None
)]
#[case::paused(
    paused,
    Column::Ready,
    Some("paused until the environment is built · 2026-10-01 11:30:00 UTC"),
    Some(CardStatus::PausedOrQueued)
)]
#[case::queued(
    queued,
    Column::Ready,
    Some("queued · 2026-10-01 11:30:00 UTC"),
    Some(CardStatus::PausedOrQueued)
)]
#[case::nothing_but_the_time_in_ready(
    held_by_a_working_run_elsewhere,
    Column::Ready,
    Some("2026-10-01 11:30:00 UTC"),
    None
)]
#[case::working(
    working_at_implement,
    Column::Working,
    Some("implement · 12m"),
    Some(CardStatus::InFlight)
)]
#[case::in_review_with_what_stops_its_pull_request(
    in_review_on_linewrights_pull_request,
    Column::InReview,
    Some("#42 · checks failed"),
    Some(CardStatus::Failed)
)]
#[case::in_review_on_someone_elses_pull_request(
    in_review_on_someone_elses_pull_request,
    Column::InReview,
    Some("#42 by alice"),
    None
)]
#[case::closed_in_a_merge(
    closed_in_a_merge,
    Column::Done,
    Some("closed in #42 · 2026-10-01 11:45:00 UTC"),
    None
)]
#[case::closed_as_completed(
    closed_as_completed,
    Column::Done,
    Some("closed as completed · 2026-10-01 11:45:00 UTC"),
    None
)]
#[case::closed_as_not_planned(
    closed_as_not_planned,
    Column::Done,
    Some("closed as not planned · 2026-10-01 11:45:00 UTC"),
    None
)]
#[case::closed_as_a_duplicate(
    closed_as_a_duplicate,
    Column::Done,
    Some("closed as a duplicate · 2026-10-01 11:45:00 UTC"),
    None
)]
#[case::closed_for_no_known_reason(
    closed_for_no_known_reason,
    Column::Done,
    Some("closed · 2026-10-01 11:45:00 UTC"),
    None
)]
#[case::merged(merged, Column::Done, Some("merged · 2026-10-01 11:45:00 UTC"), None)]
#[case::closed_without_merging(
    closed_without_merging,
    Column::Done,
    Some("closed without merging · 2026-10-01 11:45:00 UTC"),
    None
)]
#[test_log::test]
fn a_cards_line_is_the_first_row_of_its_column_that_holds(
    #[case] scene: fn() -> Scene,
    #[case] column: Column,
    #[case] line: Option<&str>,
    #[case] status: Option<CardStatus>,
) {
    assert_eq!(
        scene().card(1),
        Some((column, line.map(str::to_string), status))
    );
}

/// When the pull request of [`on_merged`] merged.
const MERGED_AT: &str = "2026-10-01T11:45:00Z";

/// The pull request #1, merged at [`MERGED_AT`], with run 1 on it standing
/// as `state`, which found it as `at_start` when it started.
fn on_merged(state: State, at_start: AtStart) -> Scene {
    Scene::of(
        vec![ItemSeen::Pull(PullSeen {
            state: PullState::Merged { at: at(MERGED_AT) },
            ..pull(1, &[])
        })],
        vec![Recorded {
            item: Some(StartedItem {
                number: Number(1),
                at_start,
            }),
            ..run(1, 1, state)
        }],
        vec![],
    )
}

/// As the run that its merge started found the pull request of
/// [`on_merged`].
fn after_the_merge() -> AtStart {
    AtStart::Closed { at: at(MERGED_AT) }
}

fn working_after_the_merge() -> Scene {
    on_merged(State::Working { session: None }, after_the_merge())
}

fn failed_after_the_merge() -> Scene {
    on_merged(failed(), after_the_merge())
}

fn failed_after_the_merge_and_discarded() -> Scene {
    on_merged(
        State::Failed {
            at: at("2026-10-01T11:00:00Z"),
            reason: "it timed out after 30m".into(),
            then: AfterFailing::Discarded,
        },
        after_the_merge(),
    )
}

fn failed_and_started_before_the_merge() -> Scene {
    on_merged(failed(), AtStart::Open)
}

fn waits_after_the_merge() -> Scene {
    on_merged(State::Waiting, after_the_merge())
}

fn ready_for_human_after_the_merge() -> Scene {
    let mut scene = on_merged(done(), after_the_merge());
    let ItemSeen::Pull(pull) = &mut scene.items[0] else {
        panic!("{:?}", scene.items[0]);
    };
    pull.labels = vec!["ready-for-human".into()];
    pull.ready_for_human_since = Some(at("2026-10-01T11:50:00Z"));
    scene
}

#[rstest]
#[case::working(working_after_the_merge, Column::Working, Some("2h"))]
#[case::failed_after_it_closed(
    failed_after_the_merge,
    Column::Done,
    Some("merged · 2026-10-01 11:45:00 UTC")
)]
#[case::failed_after_it_closed_and_discarded(
    failed_after_the_merge_and_discarded,
    Column::Done,
    Some("merged · 2026-10-01 11:45:00 UTC")
)]
#[case::failed_and_started_before_it_closed(
    failed_and_started_before_the_merge,
    Column::Done,
    Some("merged · 2026-10-01 11:45:00 UTC")
)]
#[case::its_run_waits(
    waits_after_the_merge,
    Column::Done,
    Some("merged · 2026-10-01 11:45:00 UTC")
)]
#[case::ready_for_human(
    ready_for_human_after_the_merge,
    Column::Done,
    Some("merged · 2026-10-01 11:45:00 UTC")
)]
#[test_log::test]
fn a_closed_item_is_done_but_while_a_run_works_on_it(
    #[case] scene: fn() -> Scene,
    #[case] column: Column,
    #[case] line: Option<&str>,
) {
    let scene = scene();
    let board = scene.board();

    assert_eq!(
        scene.card(1).map(|(on_board, shown, _)| (on_board, shown)),
        Some((column, line.map(str::to_string)))
    );
    let lane = board
        .lanes
        .iter()
        .find(|lane| lane.head.number() == Number(1))
        .unwrap();
    assert_eq!(
        lane.finished().is_some(),
        column == Column::Done,
        "the lane is finished only with its card in Done"
    );
    assert_eq!(
        board::needing_a_person(&scene.work(), &scene.runs, at(NOW))
            .iter()
            .any(|card| card.number == Number(1)),
        column == Column::NeedsAPerson,
        "the title and the status API count it only in Needs a person"
    );
    match scene.facts(1).status {
        StatusFact::Card(Placed {
            column: on_screen, ..
        }) => assert_eq!(on_screen, column),
        status @ (StatusFact::LaneHead { .. } | StatusFact::LeftAlone { .. }) => {
            panic!("{status:?}")
        }
    }
}

/// An item in Done shows as done where it merged or a merged pull request
/// closed it, and as cancelled where it closed otherwise.
#[test_log::test]
fn an_item_in_done_shows_as_done_or_cancelled_by_how_it_ended() {
    let ended = |scene: Scene| {
        let board = scene.board();
        match board.card(Number(1)).unwrap().1.detail {
            Some(board::StatusDetail::Ended { ended, .. }) => ended.done(),
            ref line => panic!("{line:?}"),
        }
    };

    assert!(ended(closed_in_a_merge()));
    assert!(ended(merged()));
    assert!(!ended(closed_as_completed()));
    assert!(!ended(closed_without_merging()));
}

fn stopped(pull: PullSeen, waiting: Vec<Waiting>) -> Scene {
    Scene::of(
        vec![ItemSeen::Pull(pull)],
        vec![Recorded {
            pull: Some(Number(1)),
            ..run(1, 1, done())
        }],
        waiting,
    )
}

fn failing_and_running() -> Vec<Check> {
    vec![
        Check {
            name: "lint".into(),
            state: CheckState::Pending,
        },
        Check {
            name: "test".into(),
            state: CheckState::Failed,
        },
    ]
}

fn held_with_failed_checks() -> Scene {
    stopped(
        PullSeen {
            checks: failing_and_running(),
            ..pull(1, &[])
        },
        vec![waits(1, Why::Hold(Hold::Drain))],
    )
}

fn queued_with_failed_checks() -> Scene {
    stopped(
        PullSeen {
            checks: failing_and_running(),
            ..pull(1, &[])
        },
        vec![waits(1, Why::Queued)],
    )
}

fn checks_failed_and_running() -> Scene {
    stopped(
        PullSeen {
            checks: failing_and_running(),
            mergeability: Mergeability::Conflicting,
            ..pull(1, &[])
        },
        vec![],
    )
}

fn checks_running_in_conflict() -> Scene {
    stopped(
        PullSeen {
            checks: vec![Check {
                name: "test".into(),
                state: CheckState::Pending,
            }],
            mergeability: Mergeability::Conflicting,
            ..pull(1, &[])
        },
        vec![],
    )
}

fn conflicting_draft() -> Scene {
    stopped(
        PullSeen {
            mergeability: Mergeability::Conflicting,
            state: PullState::Open { draft: true },
            ..pull(1, &[])
        },
        vec![],
    )
}

fn behind_draft() -> Scene {
    stopped(
        PullSeen {
            mergeability: Mergeability::Behind,
            state: PullState::Open { draft: true },
            ..pull(1, &[])
        },
        vec![],
    )
}

fn draft_with_changes_requested() -> Scene {
    stopped(
        PullSeen {
            state: PullState::Open { draft: true },
            review_decision: Some(ReviewDecision::ChangesRequested),
            ..pull(1, &[])
        },
        vec![],
    )
}

fn changes_requested_and_review_required() -> Scene {
    stopped(
        PullSeen {
            review_decision: Some(ReviewDecision::ChangesRequested),
            review_required: true,
            ..pull(1, &[])
        },
        vec![],
    )
}

fn review_required_of_a_code_owner() -> Scene {
    stopped(
        PullSeen {
            mergeability: Mergeability::Blocked {
                requires: vec![Requirement::CodeOwnerReview { owners: vec![] }],
            },
            review_decision: Some(ReviewDecision::Approved),
            review_required: true,
            ..pull(1, &[])
        },
        vec![],
    )
}

fn approved() -> Scene {
    stopped(
        PullSeen {
            review_decision: Some(ReviewDecision::Approved),
            ..pull(1, &[])
        },
        vec![],
    )
}

fn nothing_stops_it() -> Scene {
    stopped(pull(1, &[]), vec![])
}

#[rstest]
#[case::paused(
    held_with_failed_checks,
    Some("paused until `serve` restarts"),
    Some(CardStatus::PausedOrQueued)
)]
#[case::queued(
    queued_with_failed_checks,
    Some("queued"),
    Some(CardStatus::PausedOrQueued)
)]
#[case::checks_failed(
    checks_failed_and_running,
    Some("checks failed"),
    Some(CardStatus::Failed)
)]
#[case::checks_running(
    checks_running_in_conflict,
    Some("checks running"),
    Some(CardStatus::InFlight)
)]
#[case::conflicts(conflicting_draft, Some("conflicts"), Some(CardStatus::Failed))]
#[case::behind_the_default_branch(behind_draft, Some("behind main"), None)]
#[case::draft(draft_with_changes_requested, Some("draft"), None)]
#[case::changes_requested(
    changes_requested_and_review_required,
    Some("changes requested"),
    Some(CardStatus::WaitingForAPerson)
)]
#[case::review_required(
    review_required_of_a_code_owner,
    Some("review required"),
    Some(CardStatus::WaitingForAPerson)
)]
#[case::approved(approved, Some("approved"), None)]
#[case::nothing(nothing_stops_it, None, None)]
#[test_log::test]
fn what_stops_a_pull_request_merging_is_the_first_row_that_holds(
    #[case] scene: fn() -> Scene,
    #[case] line: Option<&str>,
    #[case] status: Option<CardStatus>,
) {
    assert_eq!(
        scene().card(1),
        Some((Column::InReview, line.map(str::to_string), status))
    );
}

/// A pull request, with a run on it, shows on the card of the issue that it
/// closes; one that closes no issue with a card has its own.
#[test_log::test]
fn a_pull_request_shows_on_the_card_of_the_issue_it_closes() {
    let scene = Scene::of(
        vec![
            ItemSeen::Issue(closed_by(issue(1), 42, "factory")),
            ItemSeen::Pull(pull(42, &[1])),
            ItemSeen::Pull(pull(43, &[9])),
        ],
        vec![
            Recorded {
                pull: Some(Number(42)),
                ..run(1, 1, done())
            },
            Recorded {
                stages: StageVisits::new(vec![visit(
                    "rework",
                    "2026-10-01T11:50:00Z",
                    None,
                    vec![],
                )]),
                ..run(2, 42, State::Working { session: None })
            },
            Recorded {
                pull: Some(Number(43)),
                ..run(3, 43, done())
            },
        ],
        vec![],
    );
    let board = scene.board();

    assert_eq!(
        scene.card(1),
        Some((
            Column::Working,
            Some("rework · 10m".into()),
            Some(CardStatus::InFlight)
        ))
    );
    assert!(board.card(Number(42)).is_none());
    assert_eq!(
        scene.card(43).map(|(column, ..)| column),
        Some(Column::InReview)
    );
}

/// With one run waiting on a pull request and another working on it, its
/// card shows the stage of the run that works, not of the one that waits.
#[test_log::test]
fn a_card_with_a_waiting_and_a_working_run_shows_the_stage_of_the_working_one() {
    let at_wait = StageVisit {
        kind: VisitKind::Wait,
        ..visit("review", "2026-10-01T11:00:00Z", None, vec![])
    };
    let scene = Scene::of(
        vec![
            ItemSeen::Issue(closed_by(issue(1), 42, "factory")),
            ItemSeen::Pull(pull(42, &[1])),
        ],
        vec![
            Recorded {
                pull: Some(Number(42)),
                stages: StageVisits::new(vec![at_wait]),
                ..run(1, 1, State::Waiting)
            },
            Recorded {
                stages: StageVisits::new(vec![visit(
                    "rework",
                    "2026-10-01T11:50:00Z",
                    None,
                    vec![],
                )]),
                ..run(2, 42, State::Working { session: None })
            },
        ],
        vec![],
    );

    assert_eq!(
        scene.card(1),
        Some((
            Column::Working,
            Some("rework · 10m".into()),
            Some(CardStatus::InFlight)
        ))
    );
}

/// A run at a stage inside groups shows the outermost group, for as long as
/// the run has been in it.
#[test_log::test]
fn a_working_card_shows_the_outermost_group_of_the_runs_stage_since_the_run_entered_it() {
    let in_loop = StageVisit {
        kind: VisitKind::Group {
            stages: StageVisits::new(vec![
                visit(
                    "checks",
                    "2026-10-01T11:35:00Z",
                    Some("2026-10-01T11:40:00Z"),
                    vec![],
                ),
                visit("fix-ci", "2026-10-01T11:40:00Z", None, vec![]),
            ]),
        },
        ..visit("fix-checks", "2026-10-01T11:35:00Z", None, vec![])
    };
    let in_implement = StageVisit {
        kind: VisitKind::Group {
            stages: StageVisits::new(vec![
                visit(
                    "build",
                    "2026-10-01T11:30:00Z",
                    Some("2026-10-01T11:35:00Z"),
                    vec![],
                ),
                in_loop,
            ]),
        },
        ..visit("implement", "2026-10-01T11:30:00Z", None, vec![])
    };
    let scene = Scene::of(
        vec![ItemSeen::Issue(issue(1))],
        vec![Recorded {
            stages: StageVisits::new(vec![
                visit(
                    "design",
                    "2026-10-01T11:00:00Z",
                    Some("2026-10-01T11:30:00Z"),
                    vec![],
                ),
                in_implement,
            ]),
            ..run(1, 1, State::Working { session: None })
        }],
        vec![],
    );

    assert_eq!(
        scene.card(1),
        Some((
            Column::Working,
            Some("implement · 30m".into()),
            Some(CardStatus::InFlight)
        ))
    );
}

/// Issue #43, which the merge of pull request #50 at [`MERGED_AT`] closed,
/// #50 with `undone_closes`, and `runs`.
fn closed_in_50(undone_closes: UndoneCloses, runs: Vec<Recorded>) -> Scene {
    let merged = PullState::Merged { at: at(MERGED_AT) };
    let issue_43 = IssueSeen {
        closed_by: vec![board::ClosingSeen {
            number: Number(50),
            author: linewright(),
            state: merged,
        }],
        closed: Some(IssueClosed {
            at: Some(at(MERGED_AT)),
            merged_in: Some(Number(50)),
            reason: Some(IssueCloseReason::Completed),
        }),
        ..issue(43)
    };
    Scene::of(
        vec![
            ItemSeen::Issue(issue_43),
            ItemSeen::Pull(PullSeen {
                state: merged,
                undone_closes,
                ..pull(50, &[43])
            }),
        ],
        runs,
        vec![],
    )
}

/// Run `id` on #`item`, started at `started`, standing as `state`, at
/// `stage` since it started.
fn run_at_stage(id: u64, item: u64, started: &str, stage: &str, state: State) -> Recorded {
    Recorded {
        started_at: at(started),
        stages: StageVisits::new(vec![visit(stage, started, None, vec![])]),
        ..run(id, item, state)
    }
}

/// A run that started on #50 after #50 merged is a run of #50 alone. #43 stays in Done, and #50 has a card and a lane of its own.
#[test_log::test]
fn a_run_that_started_on_a_merged_pull_request_is_its_alone() {
    let scene = closed_in_50(
        UndoneCloses::default(),
        vec![
            Recorded {
                pull: Some(Number(50)),
                ..run(1, 43, done())
            },
            run_at_stage(
                2,
                50,
                "2026-10-01T11:50:00Z",
                "design",
                State::Working { session: None },
            ),
        ],
    );

    assert_eq!(
        scene.card(43).map(|(column, ..)| column),
        Some(Column::Done)
    );
    assert_eq!(
        scene.card(50),
        Some((
            Column::Working,
            Some("design · 10m".into()),
            Some(CardStatus::InFlight)
        ))
    );
    assert_eq!(scene.lane_heads(), [50, 43]);
    let status = scene.facts(43).status;
    assert!(
        matches!(
            status,
            StatusFact::Card(Placed {
                column: Column::Done,
                ..
            })
        ),
        "{status:?}"
    );
}

/// A run that started on #50 while #50 was open, and still works after #50
/// merged, keeps #43 in Working: work on a closed item.
#[test_log::test]
fn a_run_that_started_on_a_pull_request_while_it_was_open_is_its_issues_too() {
    let scene = closed_in_50(
        UndoneCloses::default(),
        vec![
            Recorded {
                pull: Some(Number(50)),
                ..run(2, 43, done())
            },
            run_at_stage(
                1,
                50,
                "2026-10-01T11:30:00Z",
                "rework",
                State::Working { session: None },
            ),
        ],
    );

    assert_eq!(
        scene.card(43),
        Some((
            Column::Working,
            Some("rework · 30m".into()),
            Some(CardStatus::InFlight)
        ))
    );
    assert!(scene.board().card(Number(50)).is_none());
}

/// #50 closed at 10:00, reopened at 10:30 and merged: a run that started
/// while it was closed gives it a card of its own, and one that started
/// after the reopening counts for #43 too.
#[test_log::test]
fn a_run_that_started_while_a_pull_request_was_closed_once_gives_it_a_card_of_its_own() {
    let undone = UndoneCloses::of(
        [
            OpenChange::Closed {
                at: at("2026-10-01T10:00:00Z"),
            },
            OpenChange::Reopened {
                at: at("2026-10-01T10:30:00Z"),
            },
        ],
        PullState::Merged { at: at(MERGED_AT) },
    );
    let while_closed = run_at_stage(1, 50, "2026-10-01T10:10:00Z", "triage", done());
    let after_reopening =
        |state: State| run_at_stage(2, 50, "2026-10-01T10:40:00Z", "rework", state);

    let implemented = Recorded {
        pull: Some(Number(50)),
        ..run(3, 43, done())
    };

    let working = closed_in_50(
        undone.clone(),
        vec![
            implemented.clone(),
            while_closed.clone(),
            after_reopening(State::Working { session: None }),
        ],
    );
    assert_eq!(
        working.card(43).map(|(column, ..)| column),
        Some(Column::Working)
    );
    assert_eq!(
        working.card(50).map(|(column, ..)| column),
        Some(Column::Working)
    );

    let ended = closed_in_50(
        undone,
        vec![implemented, while_closed, after_reopening(done())],
    );
    assert_eq!(
        ended.card(43).map(|(column, ..)| column),
        Some(Column::Done)
    );
    assert_eq!(
        ended.card(50).map(|(column, ..)| column),
        Some(Column::Done)
    );
}

/// Where more than one of an item's runs is working, the line in Working is
/// for the one that started last.
#[test_log::test]
fn with_two_working_runs_the_line_is_for_the_one_that_started_last() {
    let scene = Scene::of(
        vec![
            ItemSeen::Issue(closed_by(issue(1), 42, "factory")),
            ItemSeen::Pull(pull(42, &[1])),
        ],
        vec![
            run_at_stage(
                1,
                42,
                "2026-10-01T09:00:00Z",
                "rework",
                State::Working { session: None },
            ),
            run_at_stage(
                2,
                1,
                "2026-10-01T11:00:00Z",
                "implement",
                State::Working { session: None },
            ),
        ],
        vec![],
    );

    assert_eq!(
        scene.card(1),
        Some((
            Column::Working,
            Some("implement · 1h".into()),
            Some(CardStatus::InFlight)
        ))
    );
}

/// A run on a pull request that started after it closed is no change to the
/// lane of the issue that it closes: #43's lane keeps its place behind #2's.
#[test_log::test]
fn a_lane_does_not_move_for_a_run_that_is_not_of_its_cards_items() {
    let closed_at = PullState::Closed {
        at: at("2026-10-01T11:00:00Z"),
    };
    let issue_43 = IssueSeen {
        closed_by: vec![board::ClosingSeen {
            number: Number(50),
            author: linewright(),
            state: closed_at,
        }],
        ..issue(43)
    };
    let issue_2 = IssueSeen {
        updated_at: at("2026-10-01T11:50:00Z"),
        ..issue(2)
    };
    let scene = Scene::of(
        vec![
            ItemSeen::Issue(issue_43),
            ItemSeen::Issue(issue_2),
            ItemSeen::Pull(PullSeen {
                state: closed_at,
                ..pull(50, &[43])
            }),
        ],
        vec![
            run(1, 43, failed()),
            run_at_stage(
                2,
                50,
                "2026-10-01T11:30:00Z",
                "design",
                State::Working { session: None },
            ),
        ],
        vec![waits(2, Why::Queued)],
    );

    assert_eq!(scene.lane_heads(), [50, 2, 43]);
}

/// #1, "Invoices", whose run is working, with sub-issues #2, whose run
/// failed, #3, closed, and #4, not Linewright's work; and #5 on its own, on
/// which an event waits.
fn a_parent_with_sub_issues() -> Scene {
    let parent = IssueSeen {
        title: "Invoices".into(),
        sub_issues: vec![
            SubIssueSeen {
                number: Number(2),
                open: true,
            },
            SubIssueSeen {
                number: Number(3),
                open: false,
            },
            SubIssueSeen {
                number: Number(4),
                open: true,
            },
        ],
        ..issue(1)
    };
    let sub = |n: u64| IssueSeen {
        parent: Some(Number(1)),
        author: linewright(),
        ..issue(n)
    };
    let filed = Recorded {
        stages: StageVisits::new(vec![visit(
            "design",
            "2026-10-01T10:00:00Z",
            Some("2026-10-01T10:10:00Z"),
            vec![Output::Issue(2), Output::Issue(3)],
        )]),
        ..run(1, 1, State::Working { session: None })
    };
    Scene::of(
        vec![
            ItemSeen::Issue(parent),
            ItemSeen::Issue(sub(2)),
            ItemSeen::Issue(IssueSeen {
                closed: Some(IssueClosed {
                    at: Some(at("2026-10-01T11:00:00Z")),
                    merged_in: None,
                    reason: Some(IssueCloseReason::Completed),
                }),
                ..sub(3)
            }),
            ItemSeen::Issue(issue(5)),
        ],
        vec![filed, run(2, 2, failed()), run(3, 3, done())],
        vec![waits(5, Why::Queued)],
    )
}

/// Sub-issues with cards make a lane headed by their parent, which has no
/// card of its own; an item alone is a lane of its own.
#[test_log::test]
fn sub_issues_with_cards_make_a_lane_headed_by_their_parent() {
    let scene = a_parent_with_sub_issues();
    let board = scene.board();
    let heads: Vec<LaneHead> = board.lanes.iter().map(|lane| lane.head.clone()).collect();
    let parents = board.lane_headed_by(Number(1)).unwrap();

    assert_eq!(
        heads,
        [
            LaneHead::Parent {
                number: Number(1),
                title: "Invoices".into(),
                sub_issues_closed: 1,
                sub_issues: 3,
                closed_at: None,
            },
            LaneHead::Item {
                number: Number(5),
                title: "Issue 5".into(),
                pull_request: false,
            },
        ]
    );
    assert_eq!(
        (
            parents.cards(Column::NeedsAPerson).len(),
            parents.cards(Column::Done).len()
        ),
        (1, 1)
    );
    assert!(
        parents.cards(Column::Working).is_empty(),
        "the parent has no card"
    );
    assert!(board.card(Number(1)).is_none());
    assert_eq!(board.needing_a_person, 1);
}

/// A lane is finished once its cards are all in Done and its head's issue is
/// closed, at the later of those times; finished lanes come after the rest,
/// and leave the board once they finished before the Done window.
#[test_log::test]
fn a_finished_lane_comes_last_and_leaves_once_the_done_window_passes() {
    let closed = |n: u64, when: &str| {
        ItemSeen::Issue(IssueSeen {
            closed: Some(IssueClosed {
                at: Some(at(when)),
                merged_in: None,
                reason: Some(IssueCloseReason::Completed),
            }),
            ..issue(n)
        })
    };
    let scene = Scene::of(
        vec![
            closed(1, "2026-09-30T10:00:00Z"),
            closed(2, "2026-09-20T10:00:00Z"),
            ItemSeen::Issue(issue(3)),
        ],
        vec![run(1, 1, done()), run(2, 2, done())],
        vec![waits(3, Why::Queued)],
    );
    let board = scene.board();

    assert_eq!(
        board
            .lanes
            .iter()
            .map(|lane| (lane.head.number(), lane.finished()))
            .collect::<Vec<_>>(),
        [
            (Number(3), None),
            (Number(1), Some(at("2026-09-30T10:00:00Z"))),
        ]
    );
}

/// A lane whose parent is closed and its sub-issues done is not finished
/// while a run works on the parent.
#[test_log::test]
fn a_lane_whose_closed_parent_a_run_works_on_is_not_finished() {
    let closed = |n: u64| {
        ItemSeen::Issue(IssueSeen {
            parent: (n == 2).then_some(Number(1)),
            closed: Some(IssueClosed {
                at: Some(at("2026-10-01T11:00:00Z")),
                merged_in: None,
                reason: Some(IssueCloseReason::Completed),
            }),
            ..issue(n)
        })
    };
    let scene = Scene::of(
        vec![closed(1), closed(2)],
        vec![
            run(1, 1, State::Working { session: None }),
            run(2, 2, done()),
        ],
        vec![],
    );

    assert_eq!(
        scene.board().lane_headed_by(Number(1)).unwrap().finished(),
        None
    );
}

/// A lane's sub-issues all closed leave it open while its parent is.
#[test_log::test]
fn a_lane_whose_parent_is_open_is_not_finished() {
    let mut scene = a_parent_with_sub_issues();
    scene
        .runs
        .retain(|run| run.item_number() != Some(Number(2)));
    scene.items.retain(|item| item.number() != Number(2));
    scene.waiting.clear();
    scene.items.retain(|item| item.number() != Number(5));
    let board = scene.board();

    assert_eq!(board.lane_headed_by(Number(1)).unwrap().finished(), None);
}

/// Person narrows the board to the cards of whoever opened, is assigned to or
/// reviews the item, its pull request or a sub-issue's parent; an issue a
/// run filed counts as opened by whoever opened the run's item.
#[test_log::test]
fn the_person_filter_matches_whoever_is_party_to_a_card() {
    let mut scene = a_parent_with_sub_issues();
    scene.items.push(ItemSeen::Pull(PullSeen {
        reviewers: vec![Login::new("rita")],
        assignees: vec![linewright()],
        ..pull(42, &[5])
    }));
    scene.runs.push(Recorded {
        pull: Some(Number(42)),
        ..run(4, 5, done())
    });
    for item in &mut scene.items {
        if let ItemSeen::Issue(issue) = item
            && issue.number == Number(5)
        {
            issue.author = Login::new("erin");
            issue.assignees = vec![Login::new("sam")];
        }
    }
    let board = scene.board();
    let cards_of = |person: &str| {
        let narrowed = board.narrowed(&Login::new(person));
        let mut numbers: Vec<u64> = Column::ALL
            .into_iter()
            .flat_map(|column| {
                narrowed
                    .lanes
                    .iter()
                    .flat_map(move |lane| lane.cards(column).iter().map(|card| card.number.0))
            })
            .collect();
        numbers.sort_unstable();
        (numbers, narrowed.needing_a_person)
    };

    assert_eq!(
        board.people(),
        ["alice", "erin", "rita", "sam"].map(Login::new)
    );
    assert_eq!(cards_of("alice"), (vec![2, 3], 1));
    assert_eq!(cards_of("erin"), (vec![5], 1));
    assert_eq!(cards_of("rita"), (vec![5], 1));
    assert_eq!(cards_of("sam"), (vec![5], 1));
    assert_eq!(cards_of(linewright().as_str()), (vec![], 1));
}

/// An issue that a run without an item filed stays Linewright's: it matches
/// no one.
#[test_log::test]
fn an_issue_a_run_without_an_item_filed_matches_no_one() {
    let scene = Scene::of(
        vec![ItemSeen::Issue(IssueSeen {
            author: linewright(),
            ..issue(7)
        })],
        vec![Recorded {
            item: None,
            stages: StageVisits::new(vec![visit(
                "sweep",
                "2026-10-01T10:00:00Z",
                Some("2026-10-01T10:10:00Z"),
                vec![Output::Issue(7)],
            )]),
            ..run(1, 1, done())
        }],
        vec![waits(7, Why::Queued)],
    );

    assert_eq!(scene.board().people(), Vec::<Login>::new());
}

/// An item with a status that heads no lane has its card; an issue that heads
/// a lane has its status, its lane's finish, and nothing more.
#[test_log::test]
fn the_status_fact_has_its_forms() {
    let scene = a_parent_with_sub_issues();

    match scene.facts(2).status {
        StatusFact::Card(Placed { column, card }) => {
            assert_eq!(column, Column::NeedsAPerson);
            assert_eq!(
                status_detail(&card).map(|line| line.to_string()),
                Some("run failed · 2026-10-01 11:00:00 UTC".into())
            );
        }
        status @ (StatusFact::LaneHead { .. } | StatusFact::LeftAlone { .. }) => {
            panic!("{status:?}")
        }
    }
    match scene.facts(1).status {
        StatusFact::LaneHead {
            own: Some(Placed { column, card }),
            no_required_label: false,
            finished: None,
        } => {
            assert_eq!(column, Column::Working);
            assert_eq!(
                status_detail(&card).map(|line| line.to_string()),
                Some("2h".into())
            );
        }
        status @ (StatusFact::Card(_)
        | StatusFact::LaneHead { .. }
        | StatusFact::LeftAlone { .. }) => {
            panic!("{status:?}")
        }
    }
}

/// An issue that heads a lane counts, in its status, the runs of the pull
/// requests that close it, as an issue's card on the board does.
#[test_log::test]
fn an_issue_that_heads_a_lane_counts_a_working_run_on_a_pull_request_that_closes_it() {
    let scene = a_parent_with_sub_issues();
    let mut items = scene.items;
    items[0] = match items.remove(0) {
        ItemSeen::Issue(parent) => ItemSeen::Issue(closed_by(parent, 42, "factory")),
        ItemSeen::Pull(pull) => panic!("{pull:?}"),
    };
    items.push(ItemSeen::Pull(pull(42, &[1])));
    let mut runs = scene.runs;
    runs[0].state = done();
    runs.push(Recorded {
        stages: StageVisits::new(vec![visit("rework", "2026-10-01T11:50:00Z", None, vec![])]),
        ..run(4, 42, State::Working { session: None })
    });
    let scene = Scene::of(items, runs, scene.waiting);

    assert!(scene.board().lane_headed_by(Number(1)).is_some());
    let status = scene.facts(1).status;
    assert!(
        matches!(
            status,
            StatusFact::LaneHead {
                own: Some(Placed {
                    column: Column::Working,
                    ..
                }),
                no_required_label: false,
                finished: None,
            }
        ),
        "{status:?}"
    );
}

/// A pull request that shows on its issue's card has, on the Item screen, the
/// card it would have on its own.
#[test_log::test]
fn a_pull_request_on_its_issues_card_has_its_own_card_on_the_item_screen() {
    let scene = in_review_on_linewrights_pull_request();

    assert!(scene.board().card(Number(42)).is_none());
    match scene.facts(42).status {
        StatusFact::Card(Placed { column, card }) => {
            assert_eq!(column, Column::InReview);
            assert_eq!(
                status_detail(&card).map(|line| line.to_string()),
                Some("checks failed".into())
            );
        }
        status @ (StatusFact::LaneHead { .. } | StatusFact::LeftAlone { .. }) => {
            panic!("{status:?}")
        }
    }
}

/// Parent issue, Sub-issues, Filed by, Pull requests and Closes, each related
/// item that Linewright read with its title and the status its own facts give
/// it, and one it has not read by its number alone.
#[test_log::test]
fn the_facts_name_the_related_items_and_the_run_that_filed_it() {
    let scene = a_parent_with_sub_issues();
    let facts = scene.facts(2);
    let parent = scene.facts(1);

    assert_eq!(facts.parent, Some(Number(1)));
    assert_eq!(facts.filed_by, RunId::new(1));
    assert_eq!(parent.filed_by, None);
    let sub_issues = parent.sub_issues.unwrap();
    assert_eq!(sub_issues.closed, 1);
    assert_eq!(
        sub_issues.items,
        [
            Related::Read {
                number: Number(2),
                title: "Issue 2".into(),
                status: scene.facts(2).status,
            },
            Related::Read {
                number: Number(3),
                title: "Issue 3".into(),
                status: scene.facts(3).status,
            },
            Related::Unread(Number(4)),
        ]
    );

    let review = in_review_on_linewrights_pull_request();
    assert_eq!(
        review.facts(1).pull_requests,
        [Related::Read {
            number: Number(42),
            title: "Pull 42".into(),
            status: review.facts(42).status,
        }]
    );
    assert_eq!(
        review.facts(42).closes,
        [Related::Read {
            number: Number(1),
            title: "Issue 1".into(),
            status: review.facts(1).status,
        }]
    );
}

/// Pull requests and Closes are in number order, and Sub-issues in GitHub's.
#[test_log::test]
fn pull_requests_and_closes_are_in_number_order_and_sub_issues_in_githubs() {
    let mut issue_1 = closed_by(issue(1), 42, "factory");
    issue_1.closed_by.insert(
        0,
        board::ClosingSeen {
            number: Number(43),
            author: linewright(),
            state: PullState::Open { draft: false },
        },
    );
    issue_1.sub_issues = [9, 8]
        .map(|n| SubIssueSeen {
            number: Number(n),
            open: true,
        })
        .to_vec();
    let scene = Scene::of(
        vec![
            ItemSeen::Issue(issue_1),
            ItemSeen::Pull(pull(43, &[7, 1, 5])),
        ],
        vec![],
        vec![],
    );
    let numbers = |items: &[Related]| items.iter().map(Related::number).collect::<Vec<_>>();

    assert_eq!(
        numbers(&scene.facts(1).pull_requests),
        [Number(42), Number(43)]
    );
    assert_eq!(
        numbers(&scene.facts(1).sub_issues.unwrap().items),
        [Number(9), Number(8)]
    );
    assert_eq!(
        numbers(&scene.facts(43).closes),
        [Number(1), Number(5), Number(7)]
    );
}

/// A related item that Linewright read only with the item takes its title and
/// status from that read: a sub-issue that the work holds no copy of, with and
/// without the required label, is left alone, lacking the label where it
/// does, as its own facts say.
#[rstest]
#[case::with_the_required_label(&["linewright"], false)]
#[case::without_the_required_label(&[], true)]
#[test_log::test]
fn a_sub_issue_read_with_the_item_takes_its_title_and_status_from_the_read(
    #[case] labels: &[&str],
    #[case] no_required_label: bool,
) {
    let parent = ItemSeen::Issue(IssueSeen {
        sub_issues: vec![SubIssueSeen {
            number: Number(7),
            open: true,
        }],
        ..issue(5)
    });
    let sub_issue = ItemSeen::Issue(IssueSeen {
        title: "Someone else's work".into(),
        parent: Some(Number(5)),
        labels: labels.iter().map(|label| (*label).into()).collect(),
        ..issue(7)
    });
    let work = Work {
        require_label: Some("linewright".into()),
        ..work_of(vec![parent.clone()], vec![])
    };

    let unread = board::item_facts(&work, &[], &parent, &[], at(NOW));
    let read = board::item_facts(
        &work,
        &[],
        &parent,
        std::slice::from_ref(&sub_issue),
        at(NOW),
    );
    let own = board::item_facts(&work, &[], &sub_issue, &[], at(NOW));

    assert_eq!(
        unread.sub_issues.unwrap().items,
        [Related::Unread(Number(7))]
    );
    assert_eq!(own.status, StatusFact::LeftAlone { no_required_label });
    assert_eq!(
        read.sub_issues.unwrap().items,
        [Related::Read {
            number: Number(7),
            title: "Someone else's work".into(),
            status: own.status,
        }]
    );
}

/// What the facts show of an item's status.
#[derive(Debug, PartialEq, Eq)]
enum Shown {
    /// Its card's card status, if it has one.
    Card(Option<CardStatus>),
    /// It heads a lane, finished where it is.
    LaneHead(Option<Timestamp>),
    LeftAlone {
        no_required_label: bool,
    },
}

impl Shown {
    /// What an item's own facts show of `status`.
    fn own(status: &StatusFact) -> Shown {
        match status {
            StatusFact::Card(Placed { card, .. }) => Shown::Card(card.status()),
            StatusFact::LaneHead { finished, .. } => Shown::LaneHead(*finished),
            StatusFact::LeftAlone { no_required_label } => Shown::LeftAlone {
                no_required_label: *no_required_label,
            },
        }
    }
}

/// The issue #5, with `labels`, and its sub-issue #1: no run held or filed
/// either, and no event waits on them.
fn left_alone_over_1(labels: &[&str]) -> Scene {
    Scene::of(
        vec![
            ItemSeen::Issue(IssueSeen {
                parent: Some(Number(5)),
                labels: labels.iter().map(|label| (*label).into()).collect(),
                ..issue(1)
            }),
            ItemSeen::Issue(IssueSeen {
                sub_issues: vec![SubIssueSeen {
                    number: Number(1),
                    open: true,
                }],
                ..issue(5)
            }),
        ],
        vec![],
        vec![],
    )
}

/// [`a_parent_with_sub_issues`], with Linewright's pull request #42 closing #1,
/// which heads a lane.
fn a_pull_request_closing_a_lanes_head() -> Scene {
    let mut scene = a_parent_with_sub_issues();
    scene.items.push(ItemSeen::Pull(pull(42, &[1])));
    scene
}

/// A related item has the status that its own facts give it: a card with a card status, a pull
/// request on its issue's card, an issue a pull request closes, an issue that
/// heads a lane, and an item left alone, with and without the required label.
#[rstest]
#[case::a_card_with_a_card_status(
    a_parent_with_sub_issues(),
    1,
    2,
    Shown::Card(Some(CardStatus::Failed))
)]
#[case::a_card_without_a_card_status(a_parent_with_sub_issues(), 1, 3, Shown::Card(None))]
#[case::a_pull_request_on_its_issues_card(
    in_review_on_linewrights_pull_request(),
    1,
    42,
    Shown::Card(Some(CardStatus::Failed))
)]
#[case::an_issue_a_pull_request_closes(
    in_review_on_linewrights_pull_request(),
    42,
    1,
    Shown::Card(Some(CardStatus::Failed))
)]
#[case::an_issue_that_heads_a_lane(
    a_pull_request_closing_a_lanes_head(),
    42,
    1,
    Shown::LaneHead(None)
)]
#[case::left_alone_with_the_required_label(
    left_alone_over_1(&["linewright"]),
    5,
    1,
    Shown::LeftAlone { no_required_label: false }
)]
#[case::left_alone_without_the_required_label(
    left_alone_over_1(&[]),
    5,
    1,
    Shown::LeftAlone { no_required_label: true }
)]
#[test_log::test]
fn a_related_item_shows_the_status_its_own_facts_give(
    #[case] scene: Scene,
    #[case] of: u64,
    #[case] related: u64,
    #[case] own: Shown,
) {
    let work = Work {
        require_label: Some("linewright".into()),
        ..scene.work()
    };
    let facts = |n: u64| {
        let read = scene
            .items
            .iter()
            .find(|item| item.number() == Number(n))
            .unwrap();
        board::item_facts(&work, &scene.runs, read, &[], at(NOW))
    };
    let of = facts(of);
    let listed = of
        .sub_issues
        .iter()
        .flat_map(|sub| &sub.items)
        .chain(&of.pull_requests)
        .chain(&of.closes)
        .find(|item| item.number() == Number(related))
        .unwrap();
    let own_status = facts(related).status;

    assert_eq!(Shown::own(&own_status), own);
    match listed {
        Related::Read { status, .. } => assert_eq!(*status, own_status),
        Related::Unread(_) => panic!("{listed:?}"),
    }
}

/// Waiting for names each thing that an event on the item waits for: the run
/// that holds it, its blockers, every hold in force, or a place among the
/// working runs.
#[test_log::test]
fn waiting_for_names_what_the_events_on_an_item_wait_for() {
    let scene = Scene {
        waiting: vec![
            waits(1, Why::Held(Holder::Run(RunId::new(3).unwrap()))),
            waits(1, Why::Blocked(vec![Number(7), Number(8)])),
            waits(1, Why::Hold(Hold::Environment)),
            waits(1, Why::Queued),
        ],
        ..Scene::of(
            vec![issue_with(|_| {})],
            vec![run(3, 1, State::Working { session: None })],
            vec![],
        )
    };
    let work = Work {
        holds: vec![Hold::Drain, Hold::UsageLimit { resets_at: None }],
        ..scene.work()
    };
    let facts = board::item_facts(&work, &scene.runs, &scene.items[0], &[], at(NOW));

    assert_eq!(
        facts
            .waiting_for
            .iter()
            .map(|wait| board::waiting_for_line(wait).to_string())
            .collect::<Vec<_>>(),
        [
            "run 3, until it ends or comes to a wait",
            "#7 and #8, until they are closed",
            "the drain, until `serve` restarts",
            "the usage limit, until no session waits for it",
            "the environment, until it is built",
            "a place among the working runs, until fewer than `max-runs` runs work",
        ]
    );
    assert_eq!(
        board::waiting_for_line(&WaitFor::Blocked(vec![Number(7)])).to_string(),
        "#7, until it is closed"
    );
    assert_eq!(
        board::waiting_for_line(&WaitFor::Hold(Hold::Files)).to_string(),
        "the repository's files, until the default branch has files that Linewright can use"
    );
}

/// Waiting for names what holds back a resumed run on the item: every hold
/// in force that keeps a run from going on, or a place among the working
/// runs.
#[test_log::test]
fn waiting_for_names_what_holds_back_a_resumed_run() {
    let waiting_for = |scene: Scene| {
        let work = Work {
            holds: vec![Hold::Environment, Hold::Files],
            ..scene.work()
        };
        board::item_facts(&work, &scene.runs, &scene.items[0], &[], at(NOW))
            .waiting_for
            .iter()
            .map(|wait| board::waiting_for_line(wait).to_string())
            .collect::<Vec<_>>()
    };

    assert_eq!(
        waiting_for(resumed_and_paused()),
        ["the environment, until it is built"]
    );
    assert_eq!(
        waiting_for(resumed_and_queued()),
        ["a place among the working runs, until fewer than `max-runs` runs work"]
    );
}

/// The waits are a row for each thing: the run, each blocking issue in number
/// order, titled where Linewright read it, each hold in its rank, then a place
/// among the working runs. The usage limit is one thing, whatever its reset
/// time.
#[test_log::test]
fn the_waits_are_a_row_for_each_thing_in_the_order_of_the_table() {
    let mut items = std::collections::BTreeMap::new();
    items.insert(
        Number(8),
        issue_with(|issue| {
            issue.number = Number(8);
            issue.title = "Fix the build".into();
        }),
    );
    let resets = at("2026-10-01T13:00:00Z");
    let rows = WaitRow::rows(
        &[
            WaitFor::Queued,
            WaitFor::Hold(Hold::Files),
            WaitFor::Blocked(vec![Number(8), Number(7)]),
            WaitFor::Hold(Hold::UsageLimit {
                resets_at: Some(resets),
            }),
            WaitFor::Hold(Hold::Environment),
            WaitFor::Run(RunId::new(3).unwrap()),
            WaitFor::Hold(Hold::Drain),
            WaitFor::Blocked(vec![Number(7)]),
            WaitFor::Hold(Hold::UsageLimit { resets_at: None }),
        ],
        &items,
    );

    let named = |name| Waited::Named { name };
    assert_eq!(
        rows.iter()
            .map(|row| (row.thing.clone(), row.until.to_string()))
            .collect::<Vec<_>>(),
        [
            (
                Waited::Run {
                    run_id: RunId::new(3).unwrap()
                },
                "the run ends or comes to a wait".to_string()
            ),
            (
                Waited::Issue {
                    number: Number(7),
                    title: None
                },
                "the issue is closed".into()
            ),
            (
                Waited::Issue {
                    number: Number(8),
                    title: Some("Fix the build".into())
                },
                "the issue is closed".into()
            ),
            (named(Named::Drain), "`serve` restarts".into()),
            (named(Named::UsageLimit), "2026-10-01 13:00:00 UTC".into()),
            (named(Named::Environment), "the environment is built".into()),
            (
                named(Named::Files),
                "the default branch has files that Linewright can use".into()
            ),
            (
                named(Named::Place),
                "fewer than `max-runs` runs work".into()
            ),
        ]
    );
    assert_eq!(
        WaitRow::rows(
            &[WaitFor::Hold(Hold::UsageLimit { resets_at: None })],
            &items
        )[0]
        .until
        .to_string(),
        "no session waits for the usage limit"
    );
}

/// What ends a hold is the column "Ends when" of the holds.
#[test_log::test]
fn what_ends_a_hold_is_the_column_ends_when_of_the_holds() {
    let ends = |hold| board::ends(hold).to_string();
    assert_eq!(ends(Hold::Drain), "`serve` restarts");
    assert_eq!(
        ends(Hold::UsageLimit { resets_at: None }),
        "no session waits for the usage limit"
    );
    assert_eq!(ends(Hold::Environment), "the environment is built");
    assert_eq!(
        ends(Hold::Files),
        "the default branch has files that Linewright can use"
    );
}

/// The Status stat of each form of status: its value, and its description.
#[rstest]
#[case::a_card(
    StatusFact::Card(Placed { column: Column::NeedsAPerson, card: run_failed_card() }),
    StatusValue::Status { status: Column::NeedsAPerson, card_status: Some(CardStatus::Failed) },
    Some("run failed · 2026-10-01 11:00:00 UTC")
)]
#[case::a_lane_head_finished_without_the_label(
    StatusFact::LaneHead {
        own: Some(Placed { column: Column::Done, card: run_failed_card() }),
        no_required_label: true,
        finished: Some(at("2026-09-29T12:00:00Z")),
    },
    StatusValue::Status { status: Column::Done, card_status: None },
    Some("no required label · finished 2026-09-29 12:00:00 UTC")
)]
#[case::a_lane_head_finished(
    StatusFact::LaneHead {
        own: Some(Placed { column: Column::Done, card: run_failed_card() }),
        no_required_label: false,
        finished: Some(at("2026-09-29T12:00:00Z")),
    },
    StatusValue::Status { status: Column::Done, card_status: None },
    Some("finished 2026-09-29 12:00:00 UTC")
)]
#[case::a_lane_head_without_a_status(
    StatusFact::LaneHead { own: None, no_required_label: false, finished: None },
    StatusValue::LeftAlone,
    None
)]
#[case::left_alone_without_the_label(
    StatusFact::LeftAlone { no_required_label: true },
    StatusValue::LeftAlone,
    Some("no required label")
)]
#[case::left_alone(
    StatusFact::LeftAlone { no_required_label: false },
    StatusValue::LeftAlone,
    None
)]
#[test_log::test]
fn the_status_stat_shows_the_status_and_describes_it(
    #[case] fact: StatusFact,
    #[case] value: StatusValue,
    #[case] description: Option<&str>,
) {
    let stat = StatusStat::of(&fact);

    assert_eq!(stat.value, value);
    assert_eq!(
        stat.description.map(|phrase| phrase.to_string()).as_deref(),
        description
    );
}

/// The card of an item whose last run failed at 11:00.
fn run_failed_card() -> board::Card {
    let scene = a_parent_with_sub_issues();
    match scene.facts(2).status {
        StatusFact::Card(Placed { card, .. }) => card,
        status @ (StatusFact::LaneHead { .. } | StatusFact::LeftAlone { .. }) => {
            panic!("{status:?}")
        }
    }
}

/// When a card last changed orders the unfinished lanes, latest first, and a
/// working run counts as a change now.
#[test_log::test]
fn unfinished_lanes_are_latest_changed_first() {
    let updated = |n: u64, when: &str| {
        ItemSeen::Issue(IssueSeen {
            updated_at: at(when),
            ..issue(n)
        })
    };
    let scene = Scene::of(
        vec![
            updated(1, "2026-10-01T11:00:00Z"),
            updated(2, "2026-10-01T11:50:00Z"),
            updated(3, "2026-10-01T09:00:00Z"),
        ],
        vec![run(1, 3, State::Working { session: None })],
        vec![waits(1, Why::Queued), waits(2, Why::Queued)],
    );

    assert_eq!(
        scene
            .board()
            .lanes
            .iter()
            .map(|lane| lane.head.number().0)
            .collect::<Vec<_>>(),
        [3, 2, 1]
    );
}

/// An item whose issue has no parent heads a lane of its own, its one card.
#[test_log::test]
fn an_item_alone_heads_its_own_lane() {
    let scene = an_event_waits();
    let board = scene.board();

    assert_eq!(
        board.lanes[0].head,
        LaneHead::Item {
            number: Number(1),
            title: "Issue 1".into(),
            pull_request: false,
        }
    );
}

/// Where a sub-issue's parent is itself a sub-issue, only the parent of the
/// cards heads a lane, and the issue above it keeps its card.
#[test_log::test]
fn an_issue_above_a_lanes_head_keeps_its_card() {
    let under = |n: u64, parent: Option<u64>| {
        ItemSeen::Issue(IssueSeen {
            parent: parent.map(Number),
            ..issue(n)
        })
    };
    let scene = Scene::of(
        vec![under(1, None), under(2, Some(1)), under(3, Some(2))],
        vec![
            run(1, 1, State::Working { session: None }),
            run(2, 2, State::Working { session: None }),
            run(3, 3, failed()),
        ],
        vec![],
    );
    let board = scene.board();

    assert_eq!(
        board
            .lanes
            .iter()
            .map(|lane| lane.head.number().0)
            .collect::<Vec<_>>(),
        [1, 2]
    );
    assert_eq!(
        scene.card(1).map(|(column, ..)| column),
        Some(Column::Working)
    );
    assert!(board.card(Number(2)).is_none());
    assert_eq!(
        board
            .lane_headed_by(Number(2))
            .unwrap()
            .cards(Column::NeedsAPerson)[0]
            .number,
        Number(3)
    );
}

/// `ready-for-human` on the pull request on an issue's card puts the card in
/// Needs a person.
#[test_log::test]
fn ready_for_human_on_the_pull_request_of_a_card_needs_a_person() {
    let scene = Scene::of(
        vec![
            ItemSeen::Issue(closed_by(issue(1), 42, "factory")),
            ItemSeen::Pull(PullSeen {
                labels: vec!["ready-for-human".into()],
                ready_for_human_since: Some(at("2026-10-01T10:45:00Z")),
                ..pull(42, &[1])
            }),
        ],
        vec![Recorded {
            pull: Some(Number(42)),
            ..run(1, 1, done())
        }],
        vec![],
    );

    assert_eq!(
        scene.card(1),
        Some((
            Column::NeedsAPerson,
            Some("2026-10-01 10:45:00 UTC".into()),
            Some(CardStatus::WaitingForAPerson)
        ))
    );
}

/// The board's items, each of `items` read from the store.
fn board_items_read(items: Vec<ItemSeen>) -> BoardItems {
    let mut read = BoardItems::default();
    for item in items {
        read.read(item.number(), Some(item));
    }
    read
}

/// A poll reads for the board each item of Linewright's work not read yet,
/// each read item that changed, lane heads and others' pull requests among
/// them, and each open pull request.
#[test_log::test]
fn the_board_reads_what_it_lacks_what_changed_and_the_open_pull_requests() {
    let mut read = board_items_read(vec![
        ItemSeen::Issue(issue(1)),
        ItemSeen::Issue(issue(2)),
        ItemSeen::Pull(pull(3, &[1])),
        ItemSeen::Pull(PullSeen {
            state: PullState::Merged {
                at: at("2026-10-01T10:00:00Z"),
            },
            ..pull(4, &[])
        }),
        ItemSeen::Issue(issue(9)),
    ]);
    read.changed([2, 9].map(Number));
    let work = [1, 2, 3, 4, 5].map(Number).into();

    assert_eq!(read.to_read(&work), [2, 3, 5, 9].map(Number));
    assert_eq!(
        board::read_with(&ItemSeen::Issue(IssueSeen {
            parent: Some(Number(7)),
            ..closed_by(issue(1), 42, "bob")
        })),
        [7, 42].map(Number)
    );
}

/// Only an item the board has read can be marked as changed: a change to a
/// number it never read, or a failed read of one, leaves nothing to read.
#[test_log::test]
fn a_change_to_an_item_the_board_never_read_is_ignored() {
    let mut read = board_items_read(vec![ItemSeen::Issue(issue(1))]);
    read.changed([8].map(Number));
    read.failed(Number(6));

    assert_eq!(read.to_read(&BTreeSet::new()), Vec::<Number>::new());
    assert_eq!(read.seen().map(|(n, _)| n).collect::<Vec<_>>(), [Number(1)]);
}

/// An item that reads is current until it changes again, one the store no
/// longer has is dropped, and one whose read failed is read again.
#[test_log::test]
fn a_read_item_is_kept_dropped_where_gone_and_read_again_where_its_read_failed() {
    let mut read = board_items_read([1, 2, 5].map(|n| ItemSeen::Issue(issue(n))).into());
    read.changed([1, 2, 5].map(Number));
    read.read(Number(1), Some(ItemSeen::Issue(issue(1))));
    read.read(Number(2), None);
    read.failed(Number(5));

    assert_eq!(read.to_read(&BTreeSet::new()), [5].map(Number));
    assert_eq!(
        read.seen().map(|(n, _)| n).collect::<Vec<_>>(),
        [1, 5].map(Number)
    );
}

#[test_log::test]
fn of_what_serve_last_read_and_the_item_just_read_the_newer_is_taken_and_the_read_on_a_tie() {
    let read = ItemSeen::Issue(issue(42));
    let later = ItemSeen::Issue(IssueSeen {
        updated_at: at("2026-10-01T11:00:00Z"),
        title: "Renamed".into(),
        ..issue(42)
    });
    let same = ItemSeen::Issue(IssueSeen {
        title: "Served".into(),
        ..issue(42)
    });

    assert_eq!(
        [
            ItemSeen::newer(Some(&later), &read).title(),
            ItemSeen::newer(Some(&same), &read).title(),
            ItemSeen::newer(None, &read).title(),
        ],
        ["Renamed", "Issue 42", "Issue 42"]
    );
}

/// An item whose resumed run waits to go on needs a person because its last
/// run failed.
#[test_log::test]
fn an_item_whose_resumed_run_is_held_back_needs_a_person_for_its_failed_run() {
    for scene in [resumed_and_paused(), resumed_and_queued()] {
        let cards = board::needing_a_person(&scene.work(), &scene.runs, at(NOW));

        assert_eq!(
            cards
                .iter()
                .map(|card| (card.number, card.last_run_failed()))
                .collect::<Vec<_>>(),
            [(Number(1), true)]
        );
    }
}
