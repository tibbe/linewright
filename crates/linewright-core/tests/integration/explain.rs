//! `lw explain`: a line for each part of what Linewright knows of an item,
//! as "LABEL: VALUE".

use std::num::NonZeroU32;

use linewright_core::board::{
    ClosingSeen, IssueClosed, IssueSeen, ItemSeen, PullSeen, SubIssueSeen, Waiting,
};
use linewright_core::domain::{
    IssueCloseReason, Login, Mergeability, Number, PullState, UndoneCloses,
};
use linewright_core::engine::{Hold, Holder, Why};
use linewright_core::explain::{Explanation, explain, render};
use linewright_core::repo_files::FileError;
use linewright_core::runs::{
    AfterFailing, Outcome, Output, Recorded, RunId, StageVisit, StageVisits, State, VisitKind,
};
use linewright_core::status::View;
use linewright_core::testing::runs::{labeled, open_item};
use linewright_core::testing::{NOW, at, issue_seen as issue, linewright, view};
use rstest::rstest;

/// Linewright's open pull request #`n`, ready for review, closing `closes`.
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

/// A visit to `stage` from `started`, ended a minute later unless the run
/// is at it.
fn visit(stage: &str, started: &str, ended: bool) -> StageVisit {
    StageVisit {
        stage: stage.to_owned(),
        round: NonZeroU32::MIN,
        kind: VisitKind::Agent {
            outputs: vec![],
            cost: None,
        },
        outcome: ended.then(|| "done".to_owned()),
        started_at: at(started),
        ended_at: ended.then(|| at(started) + chrono::TimeDelta::minutes(1)),
    }
}

/// The run `id` on #`item`, at or last at `stage`, started at `started` and
/// standing as `outcome`: one that ended did so a minute later.
fn recorded(id: u64, item: u64, stage: &str, started: &str, outcome: Outcome) -> Recorded {
    let ended_at = at(started) + chrono::TimeDelta::minutes(1);
    let state = match outcome {
        Outcome::Failed => State::Failed {
            at: ended_at,
            reason: "it failed".to_owned(),
            then: AfterFailing::Kept,
        },
        Outcome::Done => State::Done { at: ended_at },
        Outcome::Cancelled => State::Cancelled { at: ended_at },
        Outcome::Working => State::Working { session: None },
        Outcome::Waiting => State::Waiting,
    };
    let mut run = Recorded::new(
        RunId::new(id).unwrap(),
        labeled("ready-for-agent"),
        at(started),
        state,
    );
    run.item = Some(open_item(item));
    run.stages = StageVisits::new(vec![visit(stage, started, !outcome.in_flight())]);
    run
}

/// `view` with `items` read and `waiting`.
fn view_of(items: Vec<ItemSeen>, waiting: Vec<Waiting>) -> View {
    let mut view = view();
    for item in items {
        view.work.items.insert(item.number(), item);
    }
    view.work.waiting = waiting;
    view
}

fn lines(view: &View, recorded: &[Recorded], read: &ItemSeen) -> Vec<String> {
    render(&explain(view, recorded, read, at(NOW)), false)
        .lines()
        .map(str::to_string)
        .collect()
}

/// Five failed runs of #42, and a run of #7.
fn runs_of_42() -> Vec<Recorded> {
    let mut runs: Vec<Recorded> = (1..=5)
        .map(|n| {
            recorded(
                n,
                42,
                "implement",
                &format!("2026-10-01T{:02}:00:00Z", 6 + n),
                Outcome::Failed,
            )
        })
        .collect();
    runs.push(recorded(
        6,
        7,
        "triage",
        "2026-10-01T11:00:00Z",
        Outcome::Done,
    ));
    runs
}

#[test_log::test]
fn explain_shows_the_status_and_its_card_when_serve_read_it_and_the_latest_three_past_runs_cut() {
    let read = ItemSeen::Issue(issue(42));

    assert_eq!(
        lines(&view_of(vec![read.clone()], vec![]), &runs_of_42(), &read),
        [
            "#42: Issue 42",
            "status: Needs a person — run failed · 2026-10-01 11:01:00 UTC",
            "last read: 2026-10-01 12:00:30 UTC",
            "failed run: 5, which `lw resume 5` resumes",
            "past run: 5: failed — #42 implement, started 2026-10-01 11:00:00 UTC, ran 1m",
            "past run: 4: failed — #42 implement, started 2026-10-01 10:00:00 UTC, ran 1m",
            "past run: 3: failed — #42 implement, started 2026-10-01 09:00:00 UTC, ran 1m",
            "left out: 2 earlier runs; show them with lw runs 42",
        ]
    );
}

#[test_log::test]
fn the_heading_is_bold_on_a_terminal() {
    let read = ItemSeen::Issue(issue(42));
    let explanation = explain(&view(), &[], &read, at(NOW));

    assert_eq!(
        render(&explanation, true).lines().next(),
        Some("\x1b[1m#42\x1b[0m: Issue 42")
    );
}

#[test_log::test]
fn a_working_item_shows_its_card_its_run_in_flight_its_parent_and_the_run_that_filed_it() {
    let read = ItemSeen::Issue(IssueSeen {
        parent: Some(Number(40)),
        ..issue(42)
    });
    let mut filer = recorded(3, 40, "design", "2026-10-01T09:00:00Z", Outcome::Done);
    filer.stages = StageVisits::new(vec![StageVisit {
        kind: VisitKind::Agent {
            outputs: vec![Output::Issue(42)],
            cost: None,
        },
        ..filer.stages.top()[0].clone()
    }]);
    let working = recorded(7, 42, "implement", "2026-10-01T11:48:30Z", Outcome::Working);
    let view = view_of(vec![read.clone(), ItemSeen::Issue(issue(40))], vec![]);

    assert_eq!(
        lines(&view, &[filer, working], &read),
        [
            "#42: Issue 42",
            "status: Working — implement · 12m",
            "last read: 2026-10-01 12:00:30 UTC",
            "parent issue: #40",
            "filed by: run 3",
            "run in flight: 7: working — #42 implement, started 2026-10-01 11:48:30 UTC, ran 12m",
        ]
    );
}

#[test_log::test]
fn a_working_issue_whose_sub_issue_has_a_card_shows_its_status_detail() {
    let read = ItemSeen::Issue(IssueSeen {
        sub_issues: vec![SubIssueSeen {
            number: Number(43),
            open: true,
        }],
        ..issue(42)
    });
    let sub_issue = ItemSeen::Issue(IssueSeen {
        parent: Some(Number(42)),
        ..issue(43)
    });
    let working = recorded(7, 42, "implement", "2026-10-01T11:48:30Z", Outcome::Working);
    let sub_issues_failed_run = recorded(8, 43, "triage", "2026-10-01T11:00:00Z", Outcome::Failed);
    let view = view_of(vec![read.clone(), sub_issue], vec![]);
    let recorded = [working, sub_issues_failed_run];
    assert!(
        linewright_core::board::board(&view.work, &recorded, at(NOW))
            .lane_headed_by(Number(42))
            .is_some()
    );

    let shown = lines(&view, &recorded, &read);

    assert_eq!(shown[1], "status: Working — implement · 12m", "{shown:?}");
}

#[test_log::test]
fn a_pull_request_with_a_working_and_a_waiting_run_shows_the_working_one_first() {
    let read = ItemSeen::Pull(pull(43, &[42]));
    let mut waiting = recorded(7, 42, "review", "2026-10-01T11:00:00Z", Outcome::Waiting);
    waiting.pull = Some(Number(43));
    waiting.stages = StageVisits::new(vec![StageVisit {
        kind: VisitKind::Wait,
        ..waiting.stages.top()[0].clone()
    }]);
    let working = recorded(8, 43, "rework", "2026-10-01T11:50:30Z", Outcome::Working);

    let explanation = explain(&view(), &[waiting, working], &read, at(NOW));

    assert_eq!(
        render(&explanation, false).lines().collect::<Vec<_>>()[3..],
        [
            "closes: #42",
            "run in flight: 8: working — #43 rework, started 2026-10-01 11:50:30 UTC, ran 10m",
            "run in flight: 7: waiting — #42 review, started 2026-10-01 11:00:00 UTC, ran 1h 30s",
        ]
    );
    let json = serde_json::to_value(&explanation).unwrap();
    let ids: Vec<&serde_json::Value> = json["runs_in_flight"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| &run["id"])
        .collect();
    assert_eq!(ids, [8, 7]);
    assert_eq!(
        serde_json::from_value::<Explanation>(json).unwrap(),
        explanation
    );
}

#[test_log::test]
fn an_older_serves_one_run_in_flight_reads_as_a_list_of_it() {
    let read = ItemSeen::Issue(issue(42));
    let working = recorded(7, 42, "implement", "2026-10-01T11:48:30Z", Outcome::Working);
    let explanation = explain(&view(), &[working], &read, at(NOW));
    let mut json = serde_json::to_value(&explanation).unwrap();
    let object = json.as_object_mut().unwrap();
    let runs = object.remove("runs_in_flight").unwrap();
    object.insert("run_in_flight".into(), runs[0].clone());

    assert_eq!(
        serde_json::from_value::<Explanation>(json).unwrap(),
        explanation
    );
}

#[test_log::test]
fn an_issue_with_sub_issues_and_pull_requests_shows_them_and_how_many_are_closed() {
    let read = ItemSeen::Issue(IssueSeen {
        sub_issues: vec![
            SubIssueSeen {
                number: Number(43),
                open: false,
            },
            SubIssueSeen {
                number: Number(44),
                open: true,
            },
        ],
        closed_by: vec![
            ClosingSeen {
                number: Number(50),
                author: linewright(),
                state: PullState::Open { draft: false },
            },
            ClosingSeen {
                number: Number(51),
                author: Login::new("bob"),
                state: PullState::Open { draft: true },
            },
        ],
        ..issue(42)
    });

    let shown = lines(&view(), &[], &read);

    assert_eq!(
        shown[3..],
        [
            "sub-issues: #43, #44 (1 of 2 closed)",
            "pull requests: #50, #51",
        ]
    );
}

#[test_log::test]
fn a_pull_request_shows_the_issues_it_closes_and_its_own_runs() {
    let read = ItemSeen::Pull(pull(43, &[41, 42]));
    let mut run = recorded(1, 43, "rework", "2026-10-01T11:00:00Z", Outcome::Done);
    run.pull = Some(Number(43));

    let explanation = explain(&view(), &[run], &read, at(NOW));

    assert!(explanation.pull_request);
    assert_eq!(
        render(&explanation, false).lines().collect::<Vec<_>>()[3..],
        [
            "closes: #41, #42",
            "past run: 1: done — #43 rework, started 2026-10-01 11:00:00 UTC, ran 1m",
        ]
    );
}

#[test_log::test]
fn a_failed_run_that_can_be_resumed_says_how() {
    let read = ItemSeen::Issue(issue(42));
    let failed = recorded(5, 42, "implement", "2026-10-01T11:00:00Z", Outcome::Failed);

    let shown = lines(&view_of(vec![read.clone()], vec![]), &[failed], &read);

    assert_eq!(
        shown[3..],
        [
            "failed run: 5, which `lw resume 5` resumes",
            "past run: 5: failed — #42 implement, started 2026-10-01 11:00:00 UTC, ran 1m",
        ]
    );
}

#[test_log::test]
fn a_failed_run_that_was_discarded_is_no_failed_run_to_resume() {
    let read = ItemSeen::Issue(issue(42));
    let mut discarded = recorded(5, 42, "implement", "2026-10-01T10:00:00Z", Outcome::Failed);
    discarded.state = State::Failed {
        at: at("2026-10-01T10:01:00Z"),
        reason: "it failed".into(),
        then: AfterFailing::Discarded,
    };

    let explanation = explain(&view(), &[discarded], &read, at(NOW));

    assert_eq!(explanation.failed_run, None);
}

#[test_log::test]
fn a_failed_run_whose_item_another_run_holds_is_no_failed_run_to_resume() {
    let read = ItemSeen::Issue(issue(42));
    let held = recorded(6, 42, "implement", "2026-10-01T10:30:00Z", Outcome::Failed);
    let working = recorded(7, 42, "design", "2026-10-01T11:00:00Z", Outcome::Working);

    let explanation = explain(&view(), &[held, working], &read, at(NOW));

    assert_eq!(explanation.failed_run, None);
}

#[test_log::test]
fn an_item_without_a_status_is_left_alone() {
    let read = ItemSeen::Issue(issue(42));

    assert_eq!(
        lines(&view(), &[], &read),
        [
            "#42: Issue 42",
            "status: none: Linewright leaves it alone",
            "last read: 2026-10-01 12:00:30 UTC",
        ]
    );
}

#[test_log::test]
fn an_item_without_a_status_that_lacks_the_required_label_says_no_run_starts_without_it() {
    let read = ItemSeen::Issue(issue(42));
    let mut view = view();
    view.work.require_label = Some("linewright".into());

    assert_eq!(
        lines(&view, &[], &read)[1],
        "status: none: Linewright leaves it alone, and no run starts on it without the label \
         `linewright`"
    );
}

#[test_log::test]
fn each_file_of_the_repositorys_linewright_cannot_use_is_a_line() {
    let view = View {
        unusable: vec![FileError {
            path: ".linewright/pipeline.yaml".into(),
            error: "`stages` is not a mapping".into(),
        }],
        ..view()
    };

    assert_eq!(
        lines(&view, &[], &ItemSeen::Issue(issue(42)))[3..],
        [
            "repository file Linewright cannot use: `.linewright/pipeline.yaml`: `stages` is not a \
          mapping"
        ]
    );
}

#[rstest]
#[case::a_run_that_holds_it(
    Why::Held(Holder::Run(RunId::new(9).unwrap())),
    "run 9, until it ends or comes to a wait"
)]
#[case::one_open_issue(Why::Blocked(vec![Number(5)]), "#5, until it is closed")]
#[case::two_open_issues(
    Why::Blocked(vec![Number(5), Number(6)]),
    "#5 and #6, until they are closed"
)]
#[case::three_open_issues(
    Why::Blocked(vec![Number(5), Number(6), Number(7)]),
    "#5, #6 and #7, until they are closed"
)]
#[case::the_drain(Why::Hold(Hold::Drain), "the drain, until `serve` restarts")]
#[case::the_usage_limit_with_a_reset_time(
    Why::Hold(Hold::UsageLimit { resets_at: Some(at("2026-10-01T14:30:00Z")) }),
    "the usage limit, until 2026-10-01 14:30:00 UTC"
)]
#[case::the_usage_limit_with_no_reset_time(
    Why::Hold(Hold::UsageLimit { resets_at: None }),
    "the usage limit, until no session waits for it"
)]
#[case::the_environment(Why::Hold(Hold::Environment), "the environment, until it is built")]
#[case::the_files(
    Why::Hold(Hold::Files),
    "the repository's files, until the default branch has files that Linewright can use"
)]
#[case::a_place_among_the_working_runs(
    Why::Queued,
    "a place among the working runs, until fewer than `max-runs` runs work"
)]
#[test_log::test]
fn each_thing_it_waits_for_is_a_line(#[case] why: Why, #[case] line: &str) {
    let read = ItemSeen::Issue(issue(42));
    let waiting = Waiting {
        item: Some(Number(42)),
        at: at("2026-10-01T11:30:00Z"),
        why,
    };
    let view = view_of(vec![read.clone()], vec![waiting]);

    let shown = lines(&view, &[], &read);

    assert_eq!(shown[3], format!("waiting for: {line}"), "{shown:?}");
}

#[test_log::test]
fn the_json_gives_the_status_in_kebab_case_and_reads_back() {
    let read = ItemSeen::Issue(issue(42));
    let explanation = explain(
        &view_of(vec![read.clone()], vec![]),
        &runs_of_42(),
        &read,
        at(NOW),
    );

    let json = serde_json::to_value(&explanation).unwrap();

    assert_eq!(json["status"], "needs-a-person");
    let ids: Vec<&serde_json::Value> = json["past_runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| &run["id"])
        .collect();
    assert_eq!(ids, [5, 4, 3]);
    assert_eq!(json["past_runs_left_out"], 2);
    assert_eq!(json["runs_of"], 42);
    assert_eq!(json["title"], "Issue 42");
    assert_eq!(
        serde_json::from_value::<Explanation>(json).unwrap(),
        explanation
    );
}

#[test_log::test]
fn the_json_of_an_item_without_a_status_gives_null() {
    let explanation = explain(&view(), &[], &ItemSeen::Issue(issue(42)), at(NOW));

    let json = serde_json::to_value(&explanation).unwrap();

    assert_eq!(json["status"], serde_json::Value::Null);
}

#[test_log::test]
fn json_that_leaves_runs_out_before_showing_three_does_not_read_as_an_answer() {
    let read = ItemSeen::Issue(issue(42));
    let explanation = explain(&view(), &runs_of_42(), &read, at(NOW));
    let mut json = serde_json::to_value(&explanation).unwrap();
    json["past_runs"].as_array_mut().unwrap().truncate(1);

    assert!(serde_json::from_value::<Explanation>(json).is_err());
}

/// #50 merged at 11:45 and closed #43. A run that started
/// on #50 after the merge leaves #43 Done, and `explain 43` lists only the
/// runs that held #43, none of #50's.
#[test_log::test]
fn a_run_on_a_merged_pull_request_leaves_the_issue_it_closed_done_and_unlisted() {
    let merged = PullState::Merged {
        at: at("2026-10-01T11:45:00Z"),
    };
    let read = ItemSeen::Issue(IssueSeen {
        closed_by: vec![ClosingSeen {
            number: Number(50),
            author: linewright(),
            state: merged,
        }],
        closed: Some(IssueClosed {
            at: Some(at("2026-10-01T11:45:00Z")),
            merged_in: Some(Number(50)),
            reason: Some(IssueCloseReason::Completed),
        }),
        ..issue(43)
    });
    let pull_50 = ItemSeen::Pull(PullSeen {
        state: merged,
        ..pull(50, &[43])
    });
    let mut implemented = recorded(1, 43, "implement", "2026-10-01T10:00:00Z", Outcome::Done);
    implemented.pull = Some(Number(50));
    let reworked = recorded(2, 50, "rework", "2026-10-01T11:00:00Z", Outcome::Done);
    let designing = recorded(3, 50, "design", "2026-10-01T11:50:00Z", Outcome::Working);
    let view = view_of(vec![read.clone(), pull_50], vec![]);

    assert_eq!(
        lines(&view, &[implemented, reworked, designing], &read),
        [
            "#43: Issue 43",
            "status: Done — closed in #50 · 2026-10-01 11:45:00 UTC",
            "last read: 2026-10-01 12:00:30 UTC",
            "pull requests: #50",
            "past run: 1: done — #43 implement, started 2026-10-01 10:00:00 UTC, ran 1m",
        ]
    );
}
