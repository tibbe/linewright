use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::Path;
use std::time::Duration;

use linewright_core::cost::SessionCost;
use linewright_core::domain::Number;
use linewright_core::layer::Layer;
use linewright_core::runs::{
    self, Layers, ListError, Listing, Next, NumberedSession, Output, Position, Query, Ran,
    Recorded, RunId, Runs, SessionEntry, SessionKept, StageSession, Visit, WorkerSession,
};
use linewright_core::testing::runs::*;
use linewright_core::testing::*;
use linewright_core::work_settings::{Effort, Setting};
use serde_json::json;

/// The time the lists are made at.
const NOW: &str = "2026-10-14T13:00:00Z";

fn position(stage: &str, waiting: bool) -> Position {
    Position {
        stage: stage.to_owned(),
        round: NonZeroU32::MIN,
        waiting,
    }
}

/// Records that `run` goes through `stages` from `start`, each a minute
/// after the one before, ending each but the last with `done`.
async fn through(runs: &Runs, run: RunId, stages: &[&str], start: &str) {
    let mut time = at(start);
    for (i, stage) in stages.iter().enumerate() {
        let visit = runs.at(run, &position(stage, false), time).await.unwrap();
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
    runs.at(
        waiting,
        &position("checks", true),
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
        let mut ran = ran(Some("opus"), Some(model), Some(effort));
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
            cost: Some(SessionCost::default()),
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
    let visit = runs
        .at(run, &position("design", false), at("2026-10-14T12:00:00Z"))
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

/// What `Runs` reads of the run 1, on #5 at `rework`, done in a minute,
/// whose record gives its sessions as `sessions`.
async fn rework_of_5_read(sessions: &serde_json::Value) -> (tempfile::TempDir, Vec<Recorded>) {
    let record = item_run_record(1, 5, "rework", Some("done"), sessions);
    let (base, work_dir) = work_dir_keeping(&[&record], &[]).await;
    let recorded = runs_in(&work_dir.resolve())
        .await
        .read()
        .await
        .unwrap_or_else(|e| panic!("reading the runs: {e:#}"));
    (base, recorded)
}

#[test_log::test(tokio::test)]
async fn a_record_from_before_sessions_kept_what_they_ran_with_reads_none_of_it() {
    let (base, recorded) = rework_of_5_read(&json!(["sessions/5/rework-1"])).await;

    let [run] = &recorded[..] else {
        panic!("one run: {recorded:#?}");
    };
    assert_eq!(
        run.sessions,
        [SessionEntry {
            dir: base.path().join(REPO).join("sessions/5/rework-1"),
            worker: None,
            kept: None,
        }]
    );
}

/// What the one session of #5's rework ran with, as read from a record
/// giving its sessions as `sessions`.
async fn ran_as_read(sessions: &serde_json::Value) -> Ran {
    let (_base, recorded) = rework_of_5_read(sessions).await;
    let [run] = &recorded[..] else {
        panic!("one run: {recorded:#?}");
    };
    let [
        SessionEntry {
            kept: Some(SessionKept { ran, .. }),
            ..
        },
    ] = &run.sessions[..]
    else {
        panic!("one session with what it ran with: {run:#?}");
    };
    ran.clone()
}

#[test_log::test(tokio::test)]
async fn a_record_from_before_the_harness_was_a_source_reads_a_model_and_effort_none_set_as_not_recorded()
 {
    let read = ran_as_read(&json!([{
        "dir": "sessions/5/rework-1",
        "model": null,
        "effort": null,
        "layers": {
            "settings": {
                "model": "linewright",
                "effort": "linewright",
                "session-timeout": "linewright",
                "session-env": "linewright"
            },
            "prompts": {"rework.md": "linewright"}
        }
    }]))
    .await;

    assert_eq!(
        read,
        Ran {
            layers: Layers {
                settings: BTreeMap::from([
                    (Setting::SESSION_TIMEOUT, Layer::Linewright),
                    (Setting::SESSION_ENV, Layer::Linewright),
                ]),
                briefs: BTreeMap::from([("prompts/rework.md".to_string(), Layer::Linewright)]),
            },
            ..ran(None, None, None)
        }
    );
}

#[test_log::test(tokio::test)]
async fn a_record_from_when_the_harness_was_a_source_reads_what_it_left_to_the_harness_as_not_recorded()
 {
    let read = ran_as_read(&json!([{
        "dir": "sessions/5/rework-1",
        "model": "opus",
        "reported_model": "claude-opus-5-5",
        "effort": null,
        "layers": {
            "settings": {
                "model": "operator",
                "effort": "harness",
                "session-timeout": "linewright"
            },
            "briefs": {"prompts/rework.md": "linewright"}
        }
    }]))
    .await;

    assert_eq!(
        read.layers.settings,
        BTreeMap::from([
            (Setting::MODEL, Layer::Operator),
            (Setting::SESSION_TIMEOUT, Layer::Linewright),
        ])
    );
    assert_eq!(
        runs::describe_ran(Some(&read)),
        "model claude-opus-5-5, effort not recorded"
    );
}

#[test_log::test(tokio::test)]
async fn a_record_from_when_only_the_prompts_came_in_layers_reads_them_by_their_paths_under_briefs()
{
    let ran = ran_as_read(&json!([{
        "dir": "sessions/5/rework-1",
        "model": "opus",
        "effort": null,
        "layers": {
            "settings": {"model": "operator", "effort": "linewright"},
            "prompts": {
                "rework.md": "operator",
                "follow-ups/result-error.md": "repository"
            }
        }
    }]))
    .await;

    assert_eq!(
        ran.layers.briefs,
        BTreeMap::from([
            ("prompts/rework.md".to_string(), Layer::Operator),
            (
                "prompts/follow-ups/result-error.md".to_string(),
                Layer::Repository
            ),
        ])
    );
}

#[test_log::test(tokio::test)]
async fn a_record_from_when_skills_came_in_layers_reads_its_layers_as_kept() {
    let ran = ran_as_read(&json!([{
        "dir": "sessions/5/rework-1",
        "model": "opus",
        "effort": null,
        "layers": {
            "settings": {"model": "operator", "effort": "linewright"},
            "briefs": {
                "prompts/rework.md": "operator",
                "plugin/skills/tdd/SKILL.md": "linewright"
            }
        }
    }]))
    .await;

    assert_eq!(
        ran.layers.briefs,
        BTreeMap::from([
            ("prompts/rework.md".to_string(), Layer::Operator),
            ("plugin/skills/tdd/SKILL.md".to_string(), Layer::Linewright),
        ])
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
