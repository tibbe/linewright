//! `lw status`: Linewright's own facts.

use std::num::NonZeroU32;

use linewright_core::board::{IssueSeen, ItemSeen, SubIssueSeen};
use linewright_core::domain::Number;
use linewright_core::environment::shown::{BuiltShown, EnvironmentShown};
use linewright_core::harness::HarnessKind;
use linewright_core::holds::Memory;
use linewright_core::repo_files::FileError;
use linewright_core::runs::{
    AfterFailing, Recorded, RunId, StageVisit, StageVisits, State, VisitKind,
};
use linewright_core::status::{DayCostShown, FailedPolls, Polling};
use linewright_core::status::{
    Serving, Status, StatusSources, TrialsInFlight, View, linewright, render, status, working_runs,
};
use linewright_core::testing::runs::open_item;
use linewright_core::testing::{
    at, daily_limit, dollars, draining_since, issue_seen, limited_until, view,
};
use linewright_core::usage_limit::UsageLimitHeld;
use linewright_core::webhook::Received;

const NOW: &str = "2026-10-01T12:00:00Z";

/// What `status` answers of `sources`, with no run.
fn answer(sources: StatusSources<'_>) -> Status {
    let view = sources.view;
    status(linewright(sources), view, &[], at(NOW))
}

fn serving() -> Serving {
    Serving {
        since: at("2026-10-01T11:00:00Z"),
        max_runs: 4,
        max_daily_cost: None,
    }
}

fn text(view: Option<&View>) -> Vec<String> {
    text_with(None, view)
}

fn text_with(webhooks: Option<Received>, view: Option<&View>) -> Vec<String> {
    let answer = answer(StatusSources {
        serving: &serving(),
        webhooks,
        polling: None,
        view,
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
        working_runs: 0,
        day_cost: None,
    });
    render(&answer, false).lines().map(str::to_string).collect()
}

#[test_log::test]
fn before_the_first_poll_there_is_no_last_poll_and_the_next_is_due_now() {
    assert_eq!(
        text(None),
        [
            "serving since: 2026-10-01 11:00:00 UTC",
            "last poll: none yet",
            "next poll: due now",
            "working runs: 0 of 4",
        ]
    );
}

fn with_trials(trials: TrialsInFlight) -> Status {
    answer(StatusSources {
        serving: &serving(),
        webhooks: Some(Received::default()),
        polling: None,
        view: Some(&view()),
        environment: None,
        trials,
        drain_deadline: None,
        working_runs: 0,
        day_cost: None,
    })
}

#[test_log::test]
fn the_trials_and_scorers_of_benchmark_runs_in_flight_follow_the_working_runs_while_there_are_any()
{
    let answer = with_trials(TrialsInFlight {
        in_flight: 2,
        max_trials: 3,
    });

    assert_eq!(
        render(&answer, false).lines().collect::<Vec<_>>()[3..],
        [
            "working runs: 0 of 4",
            "trials and scorers of benchmark runs in flight: 2 of 3",
            "last webhook delivery accepted: none yet",
            "webhook deliveries refused: 0",
        ]
    );
}

#[test_log::test]
fn with_no_trials_or_scorers_in_flight_nothing_is_said_of_them() {
    let answer = with_trials(TrialsInFlight {
        in_flight: 0,
        max_trials: 3,
    });

    assert_eq!(answer.linewright.trials_in_flight, None);
    assert!(
        !render(&answer, false).contains("trials and scorers"),
        "{answer:?}"
    );
}

#[test_log::test]
fn the_trials_in_flight_are_in_the_json_and_a_client_reads_an_answer_without_them() {
    let answer = with_trials(TrialsInFlight {
        in_flight: 2,
        max_trials: 3,
    });
    let mut json = serde_json::to_value(&answer).unwrap();

    assert_eq!(
        json["linewright"]["trials_in_flight"],
        serde_json::json!({"in_flight": 2, "max_trials": 3})
    );
    assert_eq!(
        serde_json::from_value::<Status>(json.clone()).unwrap(),
        answer
    );
    json["linewright"]
        .as_object_mut()
        .unwrap()
        .remove("trials_in_flight");
    let read: Status = serde_json::from_value(json).unwrap();
    assert_eq!(read.linewright.trials_in_flight, None);
}

fn unusable(path: &str, error: &str) -> FileError {
    FileError {
        path: path.into(),
        error: error.into(),
    }
}

fn with_unusable_files() -> View {
    View {
        memory: Memory {
            usage_limits: limited_until("2026-10-01T14:30:00Z").usage_limits,
            ..draining_since("2026-10-01T12:00:20Z")
        },
        unusable: vec![
            unusable(
                ".linewright/automations/weekly.md",
                "not one of Linewright's files",
            ),
            unusable(
                ".linewright/config.yaml",
                "the setting `max-runs` is the operator's",
            ),
        ],
        ..view()
    }
}

#[test_log::test]
fn each_file_of_the_repositorys_linewright_cannot_use_is_shown_with_its_error_after_the_usage_limit()
 {
    let lines = text(Some(&with_unusable_files()));

    assert_eq!(
        lines[3..],
        [
            "claude usage limit: in force until 2026-10-01 14:30:00 UTC",
            "repository file Linewright cannot use: `.linewright/automations/weekly.md`: \
             not one of Linewright's files",
            "repository file Linewright cannot use: `.linewright/config.yaml`: the setting \
             `max-runs` is the operator's",
            "drain: under way since 2026-10-01 12:00:20 UTC",
            "working runs: 0 of 4",
        ]
    );
}

#[test_log::test]
fn the_files_of_the_repositorys_linewright_cannot_use_are_in_the_json_and_a_client_reads_an_answer_without_them()
 {
    let answer = answer(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&with_unusable_files()),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
        working_runs: 0,
        day_cost: None,
    });
    let mut json = serde_json::to_value(&answer).unwrap();

    assert_eq!(
        json["linewright"]["unusable_files"],
        serde_json::json!([
            {
                "path": ".linewright/automations/weekly.md",
                "error": "not one of Linewright's files",
            },
            {
                "path": ".linewright/config.yaml",
                "error": "the setting `max-runs` is the operator's",
            },
        ])
    );
    assert_eq!(
        serde_json::from_value::<Status>(json.clone()).unwrap(),
        answer
    );
    json["linewright"]
        .as_object_mut()
        .unwrap()
        .remove("unusable_files");
    let read: Status = serde_json::from_value(json).unwrap();
    assert_eq!(read.linewright.unusable_files, []);
}

#[test_log::test]
fn a_drain_under_way_is_in_the_json_and_is_null_without_one() {
    let draining = View {
        memory: draining_since("2026-10-01T12:00:20Z"),
        ..view()
    };

    let shown = serde_json::to_value(answer(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&draining),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
        working_runs: 0,
        day_cost: None,
    }))
    .unwrap();
    let none = serde_json::to_value(answer(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&view()),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
        working_runs: 0,
        day_cost: None,
    }))
    .unwrap();

    assert_eq!(
        shown["linewright"]["drain"],
        serde_json::json!({"since": "2026-10-01T12:00:20Z", "deadline": null})
    );
    assert_eq!(none["linewright"]["drain"], serde_json::Value::Null);
}

#[test_log::test]
fn a_drain_with_a_deadline_shows_it_in_text_and_json() {
    let draining = View {
        memory: draining_since("2026-10-01T12:00:20Z"),
        ..view()
    };
    let deadline = Some(at("2026-10-01T14:00:20Z"));

    let answer = answer(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&draining),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: deadline,
        working_runs: 0,
        day_cost: None,
    });
    let shown = serde_json::to_value(&answer).unwrap();
    let text = render(&answer, false);

    assert_eq!(
        shown["linewright"]["drain"],
        serde_json::json!({"since": "2026-10-01T12:00:20Z", "deadline": "2026-10-01T14:00:20Z"})
    );
    assert!(
        text.lines().any(|line| line
            == "drain: under way since 2026-10-01 12:00:20 UTC; deadline 2026-10-01 14:00:20 UTC"),
        "{text}"
    );
}

#[test_log::test]
fn a_usage_limit_in_force_with_no_reset_time_is_shown_without_one() {
    let view = View {
        memory: Memory {
            usage_limits: [(HarnessKind::Claude, UsageLimitHeld { resets_at: None })].into(),
            ..Memory::default()
        },
        ..view()
    };

    let lines = text(Some(&view));

    assert_eq!(
        lines[3..],
        ["claude usage limit: in force", "working runs: 0 of 4"]
    );
}

#[test_log::test]
fn each_harness_held_is_in_the_json_with_its_reset_time() {
    let view = View {
        memory: limited_until("2026-10-01T14:30:00Z"),
        ..view()
    };
    let answer = answer(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&view),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
        working_runs: 0,
        day_cost: None,
    });

    assert_eq!(
        serde_json::to_value(&answer).unwrap()["linewright"]["usage_limits"],
        serde_json::json!([{"harness": "claude", "resets_at": "2026-10-01T14:30:00Z"}])
    );
}

#[test_log::test]
fn with_webhooks_on_the_last_accepted_delivery_and_the_refused_ones_are_shown() {
    let webhooks = Received {
        last_accepted: Some(at("2026-10-01T11:59:00Z")),
        refused: 2,
        last_refused: Some(at("2026-10-01T11:58:00Z")),
    };

    let lines = text_with(Some(webhooks), Some(&view()));

    assert_eq!(
        lines[4..],
        [
            "last webhook delivery accepted: 2026-10-01 11:59:00 UTC",
            "webhook deliveries refused: 2",
        ]
    );
}

/// Open issue #`n`, "Issue N", with `labels`.
fn issue(n: u64, labels: &[&str]) -> ItemSeen {
    ItemSeen::Issue(IssueSeen {
        labels: labels.iter().map(|label| (*label).to_owned()).collect(),
        ready_for_human_since: labels
            .contains(&"ready-for-human")
            .then(|| at("2026-10-01T09:00:00Z")),
        ..issue_seen(n)
    })
}

/// Run `id` on #`item`, started at 10:00 and at `stage` since, standing as
/// `state`.
fn run(id: u64, item: u64, stage: &str, state: State) -> Recorded {
    let mut run = Recorded::new(
        RunId::new(id).unwrap(),
        linewright_core::testing::runs::labeled("ready-for-agent"),
        at("2026-10-01T10:00:00Z"),
        state,
    );
    run.item = Some(open_item(item));
    run.stages = StageVisits::new(vec![StageVisit {
        stage: stage.to_owned(),
        round: NonZeroU32::MIN,
        kind: if stage == "checks" {
            VisitKind::Wait
        } else {
            VisitKind::Agent {
                outputs: vec![],
                cost: None,
            }
        },
        outcome: None,
        started_at: run.started_at,
        ended_at: None,
    }]);
    run
}

/// A view in which #12's last run failed and #14 has `ready-for-human`,
/// and the runs: run 5 works on #20 and run 4 waits on #21.
fn with_runs() -> (View, Vec<Recorded>) {
    let mut view = view();
    for item in [
        issue(12, &[]),
        issue(14, &["ready-for-human"]),
        issue(20, &[]),
        issue(21, &[]),
    ] {
        view.work.items.insert(item.number(), item);
    }
    let failed = State::Failed {
        at: at("2026-10-01T11:00:00Z"),
        reason: "it timed out after 30m".into(),
        then: AfterFailing::Kept,
    };
    let done = State::Done {
        at: at("2026-10-01T11:00:00Z"),
    };
    let runs = vec![
        run(5, 20, "implement", State::Working { session: None }),
        run(4, 21, "checks", State::Waiting),
        run(3, 12, "design", failed),
        run(2, 14, "triage", done),
    ];
    (view, runs)
}

fn status_with_runs(view: &View, runs: &[Recorded]) -> Status {
    let linewright = linewright(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(view),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
        working_runs: working_runs(runs),
        day_cost: None,
    });
    status(linewright, Some(view), runs, at(NOW))
}

#[test_log::test]
fn after_the_facts_come_the_runs_in_flight_then_the_items_that_need_a_person_each_part_after_an_empty_line()
 {
    let (view, runs) = with_runs();

    let answer = status_with_runs(&view, &runs);

    assert_eq!(
        render(&answer, false).lines().collect::<Vec<_>>(),
        [
            "serving since: 2026-10-01 11:00:00 UTC",
            "last poll: 2026-10-01 12:00:00 UTC",
            "next poll: 2026-10-01 12:01:00 UTC",
            "working runs: 1 of 4",
            "",
            "5: working — #20 implement, started 2026-10-01 10:00:00 UTC, ran 2h",
            "4: waiting — #21 checks, started 2026-10-01 10:00:00 UTC, ran 2h",
            "",
            "#12: needs a person, its last run failed — Issue 12",
            "#14: needs a person, it has the label `ready-for-human` — Issue 14",
        ]
    );
}

#[test_log::test]
fn the_runs_in_flight_and_the_items_that_need_a_person_are_in_the_json_and_read_back() {
    let (view, runs) = with_runs();
    let answer = status_with_runs(&view, &runs);

    let mut json = serde_json::to_value(&answer).unwrap();

    assert_eq!(json["linewright"]["working_runs"], 1);
    assert_eq!(json["runs"][0]["id"], 5);
    assert_eq!(
        json["needs_a_person"],
        serde_json::json!([
            {"number": 12, "title": "Issue 12", "why": "run-failed"},
            {"number": 14, "title": "Issue 14", "why": "ready-for-human"},
        ])
    );
    assert_eq!(
        serde_json::from_value::<Status>(json.clone()).unwrap(),
        answer
    );
    let object = json.as_object_mut().unwrap();
    object.remove("runs");
    object.remove("needs_a_person");
    let read: Status = serde_json::from_value(json).unwrap();
    assert_eq!((read.runs.len(), read.needs_a_person.len()), (0, 0));
}

#[test_log::test]
fn on_a_terminal_a_line_that_shows_a_problem_is_red_and_one_that_shows_a_hold_yellow() {
    let view = View {
        memory: Memory {
            usage_limits: limited_until("2026-10-01T14:30:00Z").usage_limits,
            ..draining_since("2026-10-01T12:00:20Z")
        },
        unusable: vec![unusable(".linewright/config.yaml", "it is not YAML")],
        ..view()
    };
    let polling = Polling {
        next: at("2026-10-01T12:01:00Z"),
        failed: Some(FailedPolls {
            count: std::num::NonZeroU64::MIN,
            since: at("2026-10-01T11:59:00Z"),
            last_at: at("2026-10-01T11:59:00Z"),
            last_error: "GitHub is down".into(),
        }),
    };
    let answer = answer(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: Some(&polling),
        view: Some(&view),
        environment: Some(EnvironmentShown {
            built: None,
            building_since: None,
            latest_failed: Some(at("2026-10-01T11:00:00Z")),
        }),
        trials: TrialsInFlight::default(),
        drain_deadline: None,
        working_runs: 0,
        day_cost: Some(day_cost(51.2, 50.0)),
    });

    assert_eq!(
        render(&answer, true).lines().collect::<Vec<_>>(),
        [
            "serving since: 2026-10-01 11:00:00 UTC",
            "last poll: 2026-10-01 12:00:00 UTC",
            "next poll: 2026-10-01 12:01:00 UTC",
            "\x1b[31mpolls failed: 1 at 2026-10-01 11:59:00 UTC: GitHub is down\x1b[0m",
            "\x1b[33mclaude usage limit: in force until 2026-10-01 14:30:00 UTC\x1b[0m",
            "\x1b[33mcost today: $51.20 of $50.00; no run starts until 2026-10-02 00:00:00 \
             UTC\x1b[0m",
            "\x1b[31mrepository file Linewright cannot use: `.linewright/config.yaml`: it is not \
             YAML\x1b[0m",
            "\x1b[33mdrain: under way since 2026-10-01 12:00:20 UTC\x1b[0m",
            "\x1b[33menvironment: none yet\x1b[0m",
            "\x1b[31menvironment build: the latest failed 2026-10-01 11:00:00 UTC\x1b[0m",
            "working runs: 0 of 4",
        ]
    );
}

/// The day's cost of `spent` dollars out of a limit of `limit` dollars, as
/// of now.
fn day_cost(spent: f64, limit: f64) -> DayCostShown {
    DayCostShown::of(dollars(spent), daily_limit(limit), at(NOW))
}

#[test_log::test]
fn the_days_cost_below_its_limit_is_a_plain_line_after_the_usage_limits() {
    let answer = answer(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&view()),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
        working_runs: 0,
        day_cost: Some(day_cost(12.4, 50.0)),
    });

    assert_eq!(
        render(&answer, true).lines().collect::<Vec<_>>()[3..],
        ["cost today: $12.40 of $50.00", "working runs: 0 of 4"]
    );
}

#[test_log::test]
fn the_days_cost_is_in_the_json_and_a_client_reads_an_answer_without_it() {
    let shown = answer(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: None,
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
        working_runs: 0,
        day_cost: Some(day_cost(50.0, 50.0)),
    });
    let mut json = serde_json::to_value(&shown).unwrap();

    assert_eq!(
        json["linewright"]["day_cost"],
        serde_json::json!({
            "spent": 50.0,
            "limit": 50.0,
            "held_until": "2026-10-02T00:00:00Z",
        })
    );
    assert_eq!(
        serde_json::from_value::<Status>(json.clone()).unwrap(),
        shown
    );
    json["linewright"]
        .as_object_mut()
        .unwrap()
        .remove("day_cost");
    assert_eq!(
        serde_json::from_value::<Status>(json)
            .unwrap()
            .linewright
            .day_cost,
        None
    );
}

#[test_log::test]
fn an_environment_built_shows_its_commit_and_when_as_a_plain_line() {
    let answer = answer(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&view()),
        environment: Some(EnvironmentShown {
            built: Some(BuiltShown {
                commit: "0123456789abcdef".into(),
                at: at("2026-10-01T11:00:00Z"),
            }),
            building_since: Some(at("2026-10-01T11:50:00Z")),
            latest_failed: None,
        }),
        trials: TrialsInFlight::default(),
        drain_deadline: None,
        working_runs: 0,
        day_cost: None,
    });

    assert_eq!(
        render(&answer, true).lines().collect::<Vec<_>>()[3..5],
        [
            "environment: built from `0123456789ab` 2026-10-01 11:00:00 UTC",
            "environment build: in progress since 2026-10-01 11:50:00 UTC",
        ]
    );
}

#[test_log::test]
fn an_issue_that_heads_a_lane_and_has_ready_for_human_needs_a_person_too() {
    let mut view = view();
    let mut head = issue(30, &["ready-for-human"]);
    if let ItemSeen::Issue(issue) = &mut head {
        issue.sub_issues = vec![SubIssueSeen {
            number: Number(31),
            open: true,
        }];
    }
    let mut sub_issue = issue(31, &[]);
    if let ItemSeen::Issue(issue) = &mut sub_issue {
        issue.parent = Some(Number(30));
    }
    for item in [head, sub_issue] {
        view.work.items.insert(item.number(), item);
    }
    let done = State::Done {
        at: at("2026-10-01T11:00:00Z"),
    };
    let runs = vec![
        run(2, 31, "implement", State::Working { session: None }),
        run(1, 30, "design", done),
    ];

    let answer = status_with_runs(&view, &runs);

    assert_eq!(
        render(&answer, false).lines().last(),
        Some("#30: needs a person, it has the label `ready-for-human` — Issue 30")
    );
}

#[test_log::test]
fn on_a_terminal_the_refused_deliveries_are_red_while_none_was_accepted_since() {
    let refused_since = Received {
        last_accepted: Some(at("2026-10-01T11:58:00Z")),
        refused: 2,
        last_refused: Some(at("2026-10-01T11:59:00Z")),
    };
    let accepted_since = Received {
        last_accepted: Some(at("2026-10-01T11:59:30Z")),
        ..refused_since
    };
    let shown = |webhooks| {
        render(
            &answer(StatusSources {
                serving: &serving(),
                webhooks: Some(webhooks),
                polling: None,
                view: Some(&view()),
                environment: None,
                trials: TrialsInFlight::default(),
                drain_deadline: None,
                working_runs: 0,
                day_cost: None,
            }),
            true,
        )
        .lines()
        .last()
        .map(str::to_owned)
    };

    assert_eq!(
        [shown(refused_since), shown(accepted_since)],
        [
            Some("\x1b[31mwebhook deliveries refused: 2\x1b[0m".to_owned()),
            Some("webhook deliveries refused: 2".to_owned()),
        ]
    );
}
