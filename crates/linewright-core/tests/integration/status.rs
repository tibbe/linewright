//! `lw status`: Linewright's own facts.

use linewright_core::holds::Memory;
use linewright_core::repo_files::FileError;
use linewright_core::status::{
    Serving, Status, StatusSources, TrialsInFlight, View, render, status,
};
use linewright_core::testing::{at, draining_since, limited_until, view};
use linewright_core::usage_limit::UsageLimitHeld;
use linewright_core::webhook::Received;

fn serving() -> Serving {
    Serving {
        since: at("2026-10-01T11:00:00Z"),
        max_runs: 4,
    }
}

fn text(view: Option<&View>) -> Vec<String> {
    text_with(None, view)
}

fn text_with(webhooks: Option<Received>, view: Option<&View>) -> Vec<String> {
    let answer = status(StatusSources {
        serving: &serving(),
        webhooks,
        polling: None,
        view,
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
    });
    render(&answer, false).lines().map(str::to_string).collect()
}

#[test_log::test]
fn status_says_since_when_serve_runs_its_polls_and_the_runs_in_flight_and_nothing_else() {
    assert_eq!(
        text(Some(&view())),
        [
            "serving since: 2026-10-01 11:00:00 UTC",
            "last poll: 2026-10-01 12:00:00 UTC",
            "next poll: 2026-10-01 12:01:00 UTC",
            "runs in flight: 0 of 4",
        ]
    );
}

#[test_log::test]
fn before_the_first_poll_there_is_no_last_poll_and_the_next_is_due_now() {
    assert_eq!(
        text(None),
        [
            "serving since: 2026-10-01 11:00:00 UTC",
            "last poll: none yet",
            "next poll: due now",
            "runs in flight: 0 of 4",
        ]
    );
}

fn with_trials(trials: TrialsInFlight) -> Status {
    status(StatusSources {
        serving: &serving(),
        webhooks: Some(Received::default()),
        polling: None,
        view: Some(&view()),
        environment: None,
        trials,
        drain_deadline: None,
    })
}

#[test_log::test]
fn the_trials_and_scorers_of_benchmark_runs_in_flight_follow_the_runs_in_flight_while_there_are_any()
 {
    let answer = with_trials(TrialsInFlight {
        in_flight: 2,
        max_trials: 3,
    });

    assert_eq!(
        render(&answer, false).lines().collect::<Vec<_>>()[3..],
        [
            "runs in flight: 0 of 4",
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

#[test_log::test]
fn a_usage_limit_in_force_is_shown_with_its_reset() {
    let view = View {
        memory: limited_until("2026-10-01T14:30:00Z"),
        ..view()
    };

    let lines = text(Some(&view));

    assert_eq!(
        lines[3..],
        [
            "usage limit: in force until 2026-10-01 14:30:00 UTC",
            "runs in flight: 0 of 4",
        ]
    );
}

#[test_log::test]
fn a_drain_under_way_is_shown_with_since_when_after_the_usage_limit() {
    let view = View {
        memory: Memory {
            usage_limit: limited_until("2026-10-01T14:30:00Z").usage_limit,
            ..draining_since("2026-10-01T12:00:20Z")
        },
        ..view()
    };

    let lines = text(Some(&view));

    assert_eq!(
        lines[3..],
        [
            "usage limit: in force until 2026-10-01 14:30:00 UTC",
            "drain: under way since 2026-10-01 12:00:20 UTC",
            "runs in flight: 0 of 4",
        ]
    );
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
            usage_limit: limited_until("2026-10-01T14:30:00Z").usage_limit,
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
            "usage limit: in force until 2026-10-01 14:30:00 UTC",
            "repository file Linewright cannot use: `.linewright/automations/weekly.md`: \
             not one of Linewright's files",
            "repository file Linewright cannot use: `.linewright/config.yaml`: the setting \
             `max-runs` is the operator's",
            "drain: under way since 2026-10-01 12:00:20 UTC",
            "runs in flight: 0 of 4",
        ]
    );
}

#[test_log::test]
fn a_repository_whose_files_linewright_can_use_shows_none() {
    let lines = text(Some(&view()));

    assert!(
        !lines.iter().any(|line| line.contains("repository file")),
        "{lines:?}"
    );
}

#[test_log::test]
fn the_files_of_the_repositorys_linewright_cannot_use_are_in_the_json_and_a_client_reads_an_answer_without_them()
 {
    let answer = status(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&with_unusable_files()),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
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

    let shown = serde_json::to_value(status(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&draining),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
    }))
    .unwrap();
    let none = serde_json::to_value(status(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&view()),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: None,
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

    let answer = status(StatusSources {
        serving: &serving(),
        webhooks: None,
        polling: None,
        view: Some(&draining),
        environment: None,
        trials: TrialsInFlight::default(),
        drain_deadline: deadline,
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
            usage_limit: Some(UsageLimitHeld { resets_at: None }),
            ..Memory::default()
        },
        ..view()
    };

    let lines = text(Some(&view));

    assert_eq!(
        lines[3..],
        ["usage limit: in force", "runs in flight: 0 of 4"]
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

#[test_log::test]
fn with_webhooks_on_and_no_delivery_yet_none_is_shown_accepted() {
    let lines = text_with(Some(Received::default()), Some(&view()));

    assert_eq!(
        lines[4..],
        [
            "last webhook delivery accepted: none yet",
            "webhook deliveries refused: 0"
        ]
    );
}
