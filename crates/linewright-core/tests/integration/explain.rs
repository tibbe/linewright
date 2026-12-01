//! `lw explain`: an item's title, when `serve` last read it, Linewright's own
//! facts and the item's runs.

use linewright_core::domain::Number;
use linewright_core::explain::{Explanation, explain, render};
use linewright_core::repo_files::FileError;
use linewright_core::runs::{Outcome, Recorded, RunId, StageVisit, State};
use linewright_core::status::View;
use linewright_core::store::AnyItem;
use linewright_core::testing::{NOW, at, open_pull, ticket, view};

/// The run `id` on `item` at `stage`, started at `started` and ended with
/// `outcome`, done or failed, a minute later.
fn recorded(id: u64, item: u64, stage: &str, started: &str, outcome: Outcome) -> Recorded {
    let ended_at = at(started) + chrono::TimeDelta::minutes(1);
    let state = match outcome {
        Outcome::Failed => State::Failed {
            at: ended_at,
            reason: "it failed".to_owned(),
            discarded: false,
        },
        Outcome::Done | Outcome::Cancelled | Outcome::Working | Outcome::Waiting => {
            State::Done { at: ended_at }
        }
    };
    let mut run = Recorded::new(RunId::new(id).unwrap(), at(started), state);
    run.item = Some(Number(item));
    run.stages = vec![StageVisit {
        stage: stage.to_owned(),
        round: std::num::NonZeroU32::MIN,
        wait: false,
        outcome: None,
        outputs: vec![],
        started_at: run.started_at,
        ended_at: Some(ended_at),
        cost: None,
    }];
    run
}

fn issue_42() -> AnyItem {
    AnyItem::HeldIssue(Box::new(ticket(42, "Add invoices")))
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

fn lines(view: &View, recorded: &[Recorded], read: &AnyItem) -> Vec<String> {
    render(&explain(view, recorded, read, at(NOW)), false)
        .lines()
        .map(str::to_string)
        .collect()
}

#[test_log::test]
fn explain_shows_the_title_when_serve_read_it_and_the_latest_three_runs() {
    assert_eq!(
        lines(&view(), &runs_of_42(), &issue_42()),
        [
            "#42: Add invoices",
            "last read: 2026-10-01 12:00:30 UTC",
            "past run: 5: failed — #42 implement, started 2026-10-01 11:00:00 UTC, ran 1m",
            "past run: 4: failed — #42 implement, started 2026-10-01 10:00:00 UTC, ran 1m",
            "past run: 3: failed — #42 implement, started 2026-10-01 09:00:00 UTC, ran 1m",
            "left out: 2 earlier runs; show them with lw runs 42",
        ]
    );
}

#[test_log::test]
fn explain_shows_each_file_of_the_repositorys_linewright_cannot_use() {
    let view = View {
        unusable: vec![FileError {
            path: ".linewright/automations/weekly.md".into(),
            error: "not one of Linewright's files".into(),
        }],
        ..view()
    };

    assert_eq!(
        lines(&view, &[], &issue_42()),
        [
            "#42: Add invoices",
            "last read: 2026-10-01 12:00:30 UTC",
            "repository file Linewright cannot use: `.linewright/automations/weekly.md`: not one \
             of Linewright's files",
        ]
    );
}

#[test_log::test]
fn a_pull_request_is_explained_as_one_with_its_own_runs() {
    let read = AnyItem::Pull(Box::new(open_pull(43, "factory", &[42], &[])));
    let mut run = recorded(1, 43, "rework", "2026-10-01T11:00:00Z", Outcome::Done);
    run.pull = Some(Number(43));
    let runs = vec![run];

    let explanation = explain(&view(), &runs, &read, at(NOW));

    assert!(explanation.pull_request);
    assert_eq!(explanation.number, Number(43));
    assert_eq!(
        render(&explanation, false).lines().last(),
        Some("past run: 1: done — #43 rework, started 2026-10-01 11:00:00 UTC, ran 1m")
    );
}

#[test_log::test]
fn the_json_names_the_latest_three_runs_and_how_many_it_left_out_and_reads_back() {
    let explanation = explain(&view(), &runs_of_42(), &issue_42(), at(NOW));

    let json = serde_json::to_value(&explanation).unwrap();

    let ids: Vec<&serde_json::Value> = json["past_runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| &run["id"])
        .collect();
    assert_eq!(ids, [5, 4, 3]);
    assert_eq!(json["past_runs_left_out"], 2);
    assert_eq!(json["runs_of"], 42);
    assert_eq!(json["title"], "Add invoices");
    assert_eq!(
        serde_json::from_value::<Explanation>(json).unwrap(),
        explanation
    );
}

#[test_log::test]
fn json_that_leaves_runs_out_before_showing_three_does_not_read_as_an_answer() {
    let explanation = explain(&view(), &runs_of_42(), &issue_42(), at(NOW));
    let mut json = serde_json::to_value(&explanation).unwrap();
    json["past_runs"].as_array_mut().unwrap().truncate(1);

    assert!(serde_json::from_value::<Explanation>(json).is_err());
}
