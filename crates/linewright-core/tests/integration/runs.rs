use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use linewright_core::cost::SessionCost;
use linewright_core::domain::Number;
use linewright_core::engine::{Moved, Position};
use linewright_core::git::CommitId;
use linewright_core::layer::Layer;
use linewright_core::runs::{
    self, ListError, Listing, Next, NumberedSession, Output, Query, RunId, Runs, StageSession,
    Visit, WorkerSession,
};
use linewright_core::testing::runs::*;
use linewright_core::testing::*;
use linewright_core::work_settings::{Effort, Setting};
use serde_json::json;

/// The time the lists are made at.
const NOW: &str = "2026-10-14T13:00:00Z";

/// Records that `run` goes through `stages` from `start`, each a minute
/// after the one before, ending each but the last with `done`.
async fn through(runs: &Runs, run: RunId, stages: &[&str], start: &str) {
    let mut time = at(start);
    for (i, stage) in stages.iter().enumerate() {
        let visit = linewright_core::testing::runs::come_to(runs, run, stage, time)
            .await
            .unwrap();
        time += chrono::TimeDelta::minutes(1);
        if i + 1 < stages.len() {
            runs.stage_ended(run, visit, "done", &[], None, time)
                .await
                .unwrap();
        }
    }
}

/// A morning of runs, written into the record through its interface:
///
/// 1. on #12, through design and implement, done at 08:42;
/// 2. with no item, done at 09:05;
/// 3. on #13, at the wait `checks` since 10:01;
/// 4. on #12, failed at `rework` at 11:30;
/// 5. on #14, working at `design` since 12:00.
async fn morning(runs: &Runs) {
    let first = begun(runs, Some(12), "2026-10-14T08:00:00Z").await;
    through(
        runs,
        first,
        &["design", "implement"],
        "2026-10-14T08:00:00Z",
    )
    .await;
    runs.done(first, at("2026-10-14T08:42:00Z")).await.unwrap();
    let scheduled = begun(runs, None, "2026-10-14T09:00:00Z").await;
    runs.done(scheduled, at("2026-10-14T09:05:00Z"))
        .await
        .unwrap();
    let waiting = begun(runs, Some(13), "2026-10-14T10:00:00Z").await;
    through(runs, waiting, &["implement"], "2026-10-14T10:00:00Z").await;
    linewright_core::testing::runs::come_to_wait(
        runs,
        waiting,
        "checks",
        &CommitId::from("31859654f564891332c6299a483b8e11c0be1484"),
        at("2026-10-14T10:01:00Z"),
    )
    .await
    .unwrap();
    let failed = begun(runs, Some(12), "2026-10-14T11:00:00Z").await;
    through(runs, failed, &["rework"], "2026-10-14T11:00:00Z").await;
    runs.fail(
        failed,
        &"it timed out after 30m",
        at("2026-10-14T11:30:00Z"),
    )
    .await
    .unwrap();
    let working = begun(runs, Some(14), "2026-10-14T12:00:00Z").await;
    through(runs, working, &["design"], "2026-10-14T12:00:00Z").await;
}

/// The record of a work directory of its own, holding [`morning`].
async fn mornings() -> (tempfile::TempDir, Runs) {
    let dir = tempfile::tempdir().unwrap();
    let runs = runs_in(dir.path()).await;
    morning(&runs).await;
    (dir, runs)
}

async fn listed(runs: &Runs, query: &Query) -> Listing {
    runs::list(runs, query, at(NOW))
        .await
        .unwrap_or_else(|e| panic!("listing the runs: {e}"))
}

async fn lines(runs: &Runs, query: &Query) -> String {
    runs::render(&listed(runs, query).await, false)
}

#[test_log::test(tokio::test)]
async fn each_run_is_a_line_newest_first_with_its_outcome_where_it_is_and_how_long_it_ran() {
    let (_dir, runs) = mornings().await;

    assert_eq!(
        lines(&runs, &Query::default()).await,
        "5: working — #14 design, started 2026-10-14 12:00:00 UTC, ran 1h\n\
         4: failed — #12 rework, started 2026-10-14 11:00:00 UTC, ran 30m\n\
         3: waiting — #13 checks, started 2026-10-14 10:00:00 UTC, ran 3h\n\
         2: done — no item, started 2026-10-14 09:00:00 UTC, ran 5m\n\
         1: done — #12 implement, started 2026-10-14 08:00:00 UTC, ran 42m\n"
    );
}

#[test_log::test(tokio::test)]
async fn on_a_terminal_a_failed_runs_outcome_is_red_and_a_working_runs_bold() {
    let (_dir, runs) = mornings().await;

    let shown = runs::render(&listed(&runs, &Query::default()).await, true);

    let outcomes: Vec<&str> = shown
        .lines()
        .map(|line| {
            let (_, rest) = line.split_once(": ").unwrap();
            rest.split_once(" — ").unwrap().0
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            "\x1b[1mworking\x1b[0m",
            "\x1b[31mfailed\x1b[0m",
            "waiting",
            "done",
            "done"
        ]
    );
}

#[test_log::test(tokio::test)]
async fn stage_keeps_the_runs_that_went_through_it() {
    let (_dir, runs) = mornings().await;
    let query = Query {
        stage: Some("implement".to_owned()),
        ..Query::default()
    };

    assert_eq!(
        lines(&runs, &query).await,
        "3: waiting — #13 checks, started 2026-10-14 10:00:00 UTC, ran 3h\n\
         1: done — #12 implement, started 2026-10-14 08:00:00 UTC, ran 42m\n"
    );
}

#[test_log::test(tokio::test)]
async fn since_keeps_the_runs_started_then_or_after() {
    let (_dir, runs) = mornings().await;
    let query = Query {
        since: Some(at("2026-10-14T11:00:00Z")),
        ..Query::default()
    };

    assert_eq!(
        lines(&runs, &query).await,
        "5: working — #14 design, started 2026-10-14 12:00:00 UTC, ran 1h\n\
         4: failed — #12 rework, started 2026-10-14 11:00:00 UTC, ran 30m\n"
    );
}

#[test_log::test(tokio::test)]
async fn a_list_cut_to_its_limit_ends_saying_how_many_it_left_out_and_how_to_show_them() {
    let (_dir, runs) = mornings().await;
    let limited = |limit| Query {
        limit: Some(limit),
        ..Query::default()
    };

    assert_eq!(
        lines(&runs, &limited(3)).await,
        "5: working — #14 design, started 2026-10-14 12:00:00 UTC, ran 1h\n\
         4: failed — #12 rework, started 2026-10-14 11:00:00 UTC, ran 30m\n\
         3: waiting — #13 checks, started 2026-10-14 10:00:00 UTC, ran 3h\n\
         left out: 2 earlier runs; show them with --limit 5\n"
    );
    assert!(
        lines(&runs, &limited(4))
            .await
            .ends_with("left out: 1 earlier run; show them with --limit 5\n")
    );
}

/// What run 4 of [`morning`], on #12, ran with: a designer's session and a
/// builder's.
async fn sessions_of_12(runs: &Runs, dir: &Path) {
    let run = RunId::new(4).unwrap();
    for (worker, model, effort, source) in [
        ("designer", "claude-opus-5-5", Effort::High, Layer::Worker),
        (
            "builder",
            "claude-sonnet-5-5",
            Effort::Medium,
            Layer::Operator,
        ),
    ] {
        let mut ran = ran("opus", Some(model), effort);
        ran.layers.settings = BTreeMap::from([
            (Setting::MODEL, source),
            (Setting::EFFORT, Layer::Repository),
        ]);
        let session = WorkerSession {
            worker: worker.to_owned(),
            harness: format!("{worker}-session"),
            record: dir.join(format!("sessions/issue-12/{worker}")),
            counted: Duration::from_secs(60),
            ran,
            cost: SessionCost::default(),
        };
        let number = runs
            .stage_session(run, Visit::new(1).unwrap(), StageSession::New(&session))
            .await
            .unwrap();
        runs.keep_session(run, &NumberedSession { number, session }, Next::GoesOnInIt)
            .await
            .unwrap();
    }
}

fn of_item(item: u64) -> Query {
    Query {
        item: Some(Number(item)),
        ..Query::default()
    }
}

#[test_log::test(tokio::test)]
async fn an_items_runs_add_a_line_for_each_session_with_its_worker_model_and_effort() {
    let (dir, runs) = mornings().await;
    sessions_of_12(&runs, dir.path()).await;

    assert_eq!(
        lines(&runs, &of_item(12)).await,
        "4: failed — #12 rework, started 2026-10-14 11:00:00 UTC, ran 30m\n \
         designer: model claude-opus-5-5, effort high\n \
         builder: model claude-sonnet-5-5, effort medium\n\
         1: done — #12 implement, started 2026-10-14 08:00:00 UTC, ran 42m\n"
    );
}

/// Run 1 on #12 opened pull request #14, which closes #12; run 5 works on
/// #14. #12's runs, as Item and `lw runs 12` list them, are those that held
/// #12 alone, not run 5.
#[test_log::test(tokio::test)]
async fn an_items_runs_leave_out_those_of_a_pull_request_that_closes_it() {
    let (_dir, runs) = mornings().await;
    runs.hold_pull(RunId::new(1).unwrap(), Number(14))
        .await
        .unwrap();

    assert_eq!(
        lines(&runs, &of_item(12)).await,
        "4: failed — #12 rework, started 2026-10-14 11:00:00 UTC, ran 30m\n\
         1: done — #12 implement, started 2026-10-14 08:00:00 UTC, ran 42m\n"
    );
}

#[test_log::test(tokio::test)]
async fn an_items_runs_are_those_that_held_it_as_their_pull_request_too() {
    let (_dir, runs) = mornings().await;
    runs.hold_pull(RunId::new(3).unwrap(), Number(50))
        .await
        .unwrap();

    assert_eq!(
        lines(&runs, &of_item(50)).await,
        "3: waiting — #13 checks, started 2026-10-14 10:00:00 UTC, ran 3h\n"
    );
}

#[test_log::test(tokio::test)]
async fn an_items_runs_as_json_give_their_stages_and_where_each_setting_came_from() {
    let (dir, runs) = mornings().await;
    sessions_of_12(&runs, dir.path()).await;

    let listing = listed(&runs, &of_item(12)).await;

    let json = serde_json::to_value(&listing).unwrap();
    let first = &json["runs"][1];
    assert_eq!(first["id"], 1);
    assert_eq!(first["outcome"], "done");
    assert_eq!(first["stage"], "implement");
    assert_eq!(
        first["stages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|stage| (stage["stage"].clone(), stage["outcome"].clone()))
            .collect::<Vec<_>>(),
        [
            (json!("design"), json!("done")),
            (json!("implement"), json!(null))
        ]
    );
    let failed = &json["runs"][0];
    assert_eq!(failed["reason"], "it timed out after 30m");
    assert_eq!(failed["duration_seconds"], 1800);
    let designer = &failed["sessions"][0];
    assert_eq!(designer["worker"], "designer");
    assert_eq!(designer["reported_model"], "claude-opus-5-5");
    assert_eq!(designer["effort"], "high");
    assert_eq!(
        designer["layers"]["settings"],
        json!({"model": "worker", "effort": "repository"})
    );
    assert_eq!(
        serde_json::from_value::<Listing>(json).unwrap(),
        listing,
        "it reads back"
    );
}

#[test_log::test(tokio::test)]
async fn the_whole_list_as_json_leaves_the_sessions_out() {
    let (dir, runs) = mornings().await;
    sessions_of_12(&runs, dir.path()).await;

    let json = serde_json::to_value(listed(&runs, &Query::default()).await).unwrap();

    assert!(
        json["runs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|run| run.get("sessions").is_none()),
        "{json}"
    );
    assert_eq!(json["runs"][1]["stages"][0]["stage"], "rework");
}

#[test_log::test(tokio::test)]
async fn an_item_with_no_runs_has_none_to_list_however_the_query_narrows() {
    let (_dir, runs) = mornings().await;
    let narrowed = Query {
        stage: Some("triage".to_owned()),
        ..of_item(12)
    };

    let none = runs::list(&runs, &of_item(99), at(NOW)).await;
    let narrowed_to_none = listed(&runs, &narrowed).await;

    assert!(
        matches!(none, Err(ListError::NoRuns(runs::NoRuns(Number(99))))),
        "{none:?}"
    );
    assert_eq!(narrowed_to_none.runs, []);
}

#[test_log::test(tokio::test)]
async fn a_stage_that_a_run_made_issues_in_keeps_them() {
    let dir = tempfile::tempdir().unwrap();
    let runs = runs_in(dir.path()).await;
    let run = begun(&runs, Some(1), "2026-10-14T12:00:00Z").await;
    let visit =
        linewright_core::testing::runs::come_to(&runs, run, "design", at("2026-10-14T12:00:00Z"))
            .await
            .unwrap();
    runs.stage_ended(
        run,
        visit,
        "cut",
        &[Output::Issue(2), Output::PullRequest(3)],
        None,
        at("2026-10-14T12:10:00Z"),
    )
    .await
    .unwrap();

    let json = serde_json::to_value(listed(&runs, &Query::default()).await).unwrap();

    assert_eq!(
        json["runs"][0]["stages"][0]["outputs"],
        json!([{"issue": 2}, {"pull_request": 3}])
    );
}

#[test_log::test(tokio::test)]
async fn runs_whose_records_cannot_be_read_are_none_to_an_answer_that_does_without_them() {
    let (_base, work_dir) = work_dir_holding(&[]);
    let runs = runs_in(&work_dir.resolve()).await;
    let unreadable_session = json!([{"dir": "sessions/1/triage-1", "model": 5}]);
    keep_record(
        &work_dir.resolve(),
        &serde_json::from_str(&item_run_record(1, 1, "triage", None, &unreadable_session)).unwrap(),
    )
    .await;

    assert!(runs.read().await.is_err());
    assert_eq!(runs.read_or_none().await, []);
}

/// Runs through the loop `fix-checks`, around the wait `checks` and the
/// agent stage `fix-ci`, written into the record through its interface:
///
/// 1. on #20, through `implement`, the loop's two rounds and `review`,
///    done at 09:05;
/// 2. on #21, through `implement`, then failed at `fix-ci` in the loop's
///    first round at 11:30.
async fn loops(runs: &Runs) {
    let commit = CommitId::from("31859654f564891332c6299a483b8e11c0be1484");
    let passed = begun(runs, Some(20), "2026-10-14T09:00:00Z").await;
    through(runs, passed, &["implement"], "2026-10-14T09:00:00Z").await;
    let implement = Visit::new(1).unwrap();
    runs.stage_ended(
        passed,
        implement,
        "done",
        &[],
        None,
        at("2026-10-14T09:01:00Z"),
    )
    .await
    .unwrap();
    let steps: [(Moved, Position, &str, &str); 4] = [
        (
            moving(0, &["fix-checks"]),
            in_groups("checks", &[("fix-checks", 1)]),
            "09:01",
            "failed",
        ),
        (
            moving(0, &[]),
            in_groups("fix-ci", &[("fix-checks", 1)]),
            "09:02",
            "fixed",
        ),
        (
            moving(0, &[]),
            in_groups("checks", &[("fix-checks", 2)]),
            "09:03",
            "passed",
        ),
        (moving(1, &[]), at_top("review"), "09:04", "approved"),
    ];
    for (moved, to, start, outcome) in steps {
        let start = at(&format!("2026-10-14T{start}:00Z"));
        let visit = if to.stage.as_str() == "checks" {
            runs.come_to_wait(passed, &moved, &to, &commit, start)
                .await
                .unwrap()
                .arrived
                .visit
        } else {
            runs.arrive(passed, &moved, &to, start).await.unwrap().visit
        };
        runs.stage_ended(
            passed,
            visit,
            outcome,
            &[],
            None,
            start + chrono::TimeDelta::minutes(1),
        )
        .await
        .unwrap();
    }
    runs.done(passed, at("2026-10-14T09:05:00Z")).await.unwrap();

    let failed = begun(runs, Some(21), "2026-10-14T11:00:00Z").await;
    through(runs, failed, &["implement"], "2026-10-14T11:00:00Z").await;
    runs.stage_ended(
        failed,
        implement,
        "done",
        &[],
        None,
        at("2026-10-14T11:01:00Z"),
    )
    .await
    .unwrap();
    runs.arrive(
        failed,
        &moving(0, &["fix-checks"]),
        &in_groups("fix-ci", &[("fix-checks", 1)]),
        at("2026-10-14T11:01:00Z"),
    )
    .await
    .unwrap();
    runs.fail(
        failed,
        &"it timed out after 30m",
        at("2026-10-14T11:30:00Z"),
    )
    .await
    .unwrap();
}

/// The record of a work directory of its own, holding [`loops`].
async fn looped() -> (tempfile::TempDir, Runs) {
    let dir = tempfile::tempdir().unwrap();
    let runs = runs_in(dir.path()).await;
    loops(&runs).await;
    (dir, runs)
}

#[test_log::test(tokio::test)]
async fn a_runs_stage_is_the_outermost_group_around_the_last_stage_it_was_at() {
    let (_dir, runs) = looped().await;

    assert_eq!(
        lines(&runs, &Query::default()).await,
        "2: failed — #21 fix-checks, started 2026-10-14 11:00:00 UTC, ran 30m\n\
         1: done — #20 review, started 2026-10-14 09:00:00 UTC, ran 5m\n"
    );
}

#[test_log::test(tokio::test)]
async fn stage_keeps_the_runs_that_went_through_a_group() {
    let (_dir, runs) = looped().await;
    let query = Query {
        stage: Some("fix-checks".to_owned()),
        ..Query::default()
    };

    let ids: Vec<u64> = listed(&runs, &query)
        .await
        .runs
        .iter()
        .map(|run| run.id.get())
        .collect();

    assert_eq!(ids, [2, 1]);
}

#[test_log::test(tokio::test)]
async fn the_stages_runs_went_through_are_their_groups_too() {
    let (_dir, runs) = looped().await;

    assert_eq!(
        runs.stages().await.unwrap(),
        ["checks", "fix-checks", "fix-ci", "implement", "review"]
    );
}

#[test_log::test(tokio::test)]
async fn as_json_the_stages_of_a_group_are_under_it() {
    let (_dir, runs) = looped().await;

    let listing = listed(&runs, &Query::default()).await;

    let json = serde_json::to_value(&listing).unwrap();
    let shape = |stages: &serde_json::Value| -> Vec<serde_json::Value> {
        stages
            .as_array()
            .unwrap()
            .iter()
            .map(|stage| {
                json!([
                    stage["stage"],
                    stage["round"],
                    stage["kind"],
                    stage["outcome"],
                    stage["stages"]
                        .as_array()
                        .map(|under| under.iter().map(|s| s["stage"].clone()).collect::<Vec<_>>())
                ])
            })
            .collect()
    };
    let passed = &json["runs"][1];
    assert_eq!(
        shape(&passed["stages"]),
        [
            json!(["implement", 1, "agent", "done", null]),
            json!([
                "fix-checks",
                1,
                "group",
                "passed",
                ["checks", "fix-ci", "checks"]
            ]),
            json!(["review", 1, "agent", "approved", null]),
        ]
    );
    assert_eq!(
        shape(&passed["stages"][1]["stages"]),
        [
            json!(["checks", 1, "wait", "failed", null]),
            json!(["fix-ci", 1, "agent", "fixed", null]),
            json!(["checks", 2, "wait", "passed", null]),
        ]
    );
    assert_eq!(
        serde_json::from_value::<Listing>(json).unwrap(),
        listing,
        "it reads back"
    );
}
