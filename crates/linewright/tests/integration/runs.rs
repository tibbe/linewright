use linewright_core::testing::*;
use serde_json::json;

use crate::programs::*;

/// Keeps in `world`'s database the triage run `n` of #`item` that an earlier
/// release ran, started at `started_at` and ended done a minute later, with
/// `sessions`.
async fn triaged(world: &World, item: u64, n: u32, started_at: &str, sessions: serde_json::Value) {
    let ended_at = (at(started_at) + chrono::TimeDelta::minutes(1)).to_rfc3339();
    keep_record(
        &world.work_dir,
        &json!({
            "item": item,
            "stage": "triage",
            "id": n,
            "started_at": started_at,
            "ended_at": ended_at,
            "outcome": "done",
            "sessions": sessions,
        }),
    )
    .await;
}

#[test_log::test(tokio::test)]
async fn an_earlier_triage_run_is_listed_under_its_run_id_with_its_outcome() {
    let (world, work_dir) = world_in_work_dir().await;
    triaged(&world, 1, 1, "2026-10-01T12:00:00Z", json!([])).await;

    let output = lw_in(work_dir.path(), &["runs"]).await;

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    let lines: Vec<&str> = output.stdout.lines().collect();
    assert_eq!(lines.len(), 1, "{}", output.stdout);
    assert!(
        lines[0].starts_with("1: done — #1 triage, started 2026-10-01 12:00:"),
        "{}",
        output.stdout
    );
}

#[test_log::test(tokio::test)]
async fn an_earlier_session_lists_the_model_and_effort_set_where_they_came_from_and_the_model_the_harness_reported()
 {
    let (world, work_dir) = world_in_work_dir().await;
    let kept = json!({
        "dir": "sessions/issue-1/20261001T120000Z-triage",
        "model": MODEL,
        "reported_model": "claude-opus-5-5-20261101",
        "effort": "medium",
        "layers": {
            "settings": {"model": "operator", "effort": "linewright"},
            "briefs": {"prompts/triage.md": "linewright"},
        },
    });
    triaged(&world, 1, 1, "2026-10-01T12:00:00Z", json!([kept])).await;

    let json = lw_in(work_dir.path(), &["runs", "1", "--json"]).await;

    assert_eq!(json.code, Some(0), "{}", json.stderr);
    let answer: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
    let session = &answer["runs"][0]["sessions"][0];
    assert_eq!(session["model"], MODEL);
    assert_eq!(session["reported_model"], "claude-opus-5-5-20261101");
    assert_eq!(session["effort"], "medium");
    assert_eq!(session["layers"]["settings"]["model"], "operator");
    assert_eq!(session["layers"]["settings"]["effort"], "linewright");
}

#[test_log::test(tokio::test)]
async fn runs_of_an_item_with_none_exits_4_saying_so() {
    let (world, work_dir) = world_in_work_dir().await;
    triaged(&world, 1, 1, "2026-10-01T12:00:00Z", json!([])).await;

    let output = lw_in(work_dir.path(), &["runs", "7"]).await;

    assert_eq!(output.code, Some(4), "{}", output.stderr);
    assert_eq!(output.stdout, "");
    assert!(
        output.stderr.contains("#7 has no runs"),
        "{}",
        output.stderr
    );
}

#[test_log::test(tokio::test)]
async fn runs_json_prints_the_answer_as_json() {
    let (world, work_dir) = world_in_work_dir().await;
    triaged(&world, 1, 1, "2026-10-01T12:00:00Z", json!([])).await;

    let output = lw_in(work_dir.path(), &["runs", "--json"]).await;

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    let answer: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
    assert_eq!(answer["runs"][0]["id"], 1);
    assert_eq!(answer["runs"][0]["stages"][0]["stage"], "triage");
}

#[test_log::test(tokio::test)]
async fn the_filters_narrow_the_list_from_the_command_line() {
    let (world, work_dir) = world_in_work_dir().await;
    triaged(&world, 1, 1, "2026-10-01T12:00:00Z", json!([])).await;
    triaged(&world, 1, 2, "2026-10-01T13:00:00Z", json!([])).await;
    let dir = work_dir.path();

    let limited = lw_in(
        dir,
        &[
            "runs",
            "1",
            "--stage",
            "triage",
            "--since",
            "2026-10-01",
            "--limit",
            "1",
        ],
    )
    .await;
    let later = lw_in(dir, &["runs", "--since", "2026-10-02T00:00:00Z"]).await;
    let other_stage = lw_in(dir, &["runs", "--stage", "fix-ci"]).await;

    let runs: Vec<&str> = limited
        .stdout
        .lines()
        .filter_map(|line| line.split_once(':').map(|(run, _)| run))
        .filter(|run| run.parse::<u64>().is_ok())
        .collect();
    assert_eq!(runs, ["2"], "{}{}", limited.stdout, limited.stderr);
    assert_eq!((later.code, later.stdout.as_str()), (Some(0), ""));
    assert_eq!(
        (other_stage.code, other_stage.stdout.as_str()),
        (Some(0), "")
    );
}

#[test_log::test(tokio::test)]
async fn lw_runs_where_there_is_no_database_lists_none_and_makes_none() {
    let (base, _work_dir) = work_dir_holding(&[(
        "runs/items/1/triage-1.json",
        &item_run_record(1, 1, "triage", Some("done"), &json!([])),
    )]);

    let output = lw_in(base.path(), &["runs"]).await;

    assert_eq!(
        (output.code, output.stdout.as_str()),
        (Some(0), ""),
        "{}",
        output.stderr
    );
    assert!(!base.path().join(REPO).join("linewright.db").exists());
}

#[test_log::test(tokio::test)]
async fn lw_runs_on_a_database_a_newer_release_made_exits_1_naming_that_release() {
    let (base, work_dir) = work_dir_holding(&[]);
    drop(runs_in(&work_dir.resolve()).await);
    let pool = back_door(&work_dir.resolve()).await;
    sqlx::raw_sql("PRAGMA user_version = 999; INSERT INTO releases VALUES (999, '99.0.0')")
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;

    let output = lw_in(base.path(), &["runs"]).await;

    assert_eq!(output.code, Some(1), "{}", output.stderr);
    assert!(
        output.stderr.contains(
            "was made by Linewright 99.0.0, a newer release: to run this release, restore a backup"
        ),
        "{}",
        output.stderr
    );
}

#[test_log::test(tokio::test)]
async fn a_command_on_a_database_an_earlier_release_made_exits_1_naming_that_release() {
    let (base, work_dir) = work_dir_holding(&[]);
    drop(runs_in(&work_dir.resolve()).await);
    let pool = back_door(&work_dir.resolve()).await;
    let current: u32 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await
        .unwrap();
    let earlier = current - 1;
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "PRAGMA user_version = {earlier}; INSERT INTO releases VALUES ({earlier}, '0.1.0')"
    )))
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let out = tempfile::tempdir().unwrap();
    let export = out.path().join("export");
    let export = export.to_str().unwrap();

    for args in [&["runs"][..], &["benchmarks"], &["export", "1", export]] {
        let output = lw_in(base.path(), args).await;

        assert_eq!(output.code, Some(1), "{args:?}: {}", output.stderr);
        assert!(
            output.stderr.contains(
                "lw: The database is from Linewright 0.1.0. Start `lw serve` once to upgrade it."
            ),
            "{args:?}: {}",
            output.stderr
        );
    }
}

#[test_log::test(tokio::test)]
async fn a_command_refuses_a_run_id_that_is_not_a_number() {
    let (_world, work_dir) = world_in_work_dir().await;
    let out = tempfile::tempdir().unwrap();
    let dir = out.path().join("export");
    let dir = dir.to_str().unwrap();

    for (args, value) in [
        (&["logs", "--run", "43/implement-1"][..], "43/implement-1"),
        (&["export", "abc", dir], "abc"),
        (&["capture", "0", "--benchmark", "1", "--name", "zero"], "0"),
    ] {
        let output = lw_in(work_dir.path(), args).await;

        assert_eq!(output.code, Some(2), "{args:?}: {}", output.stderr);
        assert!(
            output
                .stderr
                .contains(&format!("\"{value}\" is not a run ID")),
            "{args:?}: {}",
            output.stderr
        );
    }
}

#[test_log::test(tokio::test)]
async fn runs_help_says_what_stage_keeps() {
    let (_world, work_dir) = world_in_work_dir().await;

    let output = lw_in(work_dir.path(), &["runs", "--help"]).await;

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    assert!(
        output
            .stdout
            .contains("Only the runs that went through this stage"),
        "{}",
        output.stdout
    );
}
