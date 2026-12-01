use linewright_core::testing::*;
use linewright_core::transcript::{clone_ended, clone_started, session_ended};
use serde_json::json;

use crate::programs::*;

/// The session of #1's earlier implement run, by its directory under the
/// work directory.
const SESSION: &str = "sessions/issue-1/20261013T100906Z-implement";

/// #1 implemented in a run of an earlier release, its one session's
/// transcript the recorded one: its clone made, then its two turns.
async fn implemented_as_recorded() -> (World, tempfile::TempDir) {
    let (world, work_dir) = world_in_work_dir().await;
    let started = at("2026-10-13T10:09:06Z");
    let transcript = [
        clone_started(started) + "\n",
        clone_ended(started, 0.2, None) + "\n",
        TURN_1.to_string(),
        TURN_2.to_string(),
        session_ended(at("2026-10-13T10:12:00Z")) + "\n",
    ]
    .concat();
    let dir = world.work_dir.join(SESSION);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(linewright_core::transcript::OUTPUT), transcript).unwrap();
    keep_record(
        &world.work_dir,
        &json!({
            "item": 1,
            "stage": "implement",
            "n": 1,
            "started_at": "2026-10-13T10:09:06Z",
            "end": {"at": "2026-10-13T10:12:01Z", "ending": "done"},
            "sessions": [SESSION],
        }),
    )
    .await;
    (world, work_dir)
}

#[test_log::test(tokio::test)]
async fn logs_shows_the_items_latest_run_compact() {
    let (_world, work_dir) = implemented_as_recorded().await;

    let output = lw_in(work_dir.path(), &["logs", "1"]).await;

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    let lines: Vec<&str> = output.stdout.lines().collect();
    assert_eq!(lines[0], "run: 1/implement-1", "{}", output.stdout);
    assert_eq!(lines[1], "session 1: started 2026-10-13 10:09:06 UTC");
    assert_eq!(lines[2], " 0:00  clone → 0s");
}

#[test_log::test(tokio::test)]
async fn an_unknown_item_or_run_exits_4_saying_so() {
    let (_world, work_dir) = implemented_as_recorded().await;

    let no_item = lw_in(work_dir.path(), &["logs", "7"]).await;
    let no_run = lw_in(work_dir.path(), &["logs", "1", "--run", "1/rework-1"]).await;
    let other_item = lw_in(work_dir.path(), &["logs", "7", "--run", "1/implement-1"]).await;
    let neither = lw_in(work_dir.path(), &["logs"]).await;

    for (output, error) in [
        (&no_item, "#7 has no runs"),
        (&no_run, "there is no run 1/rework-1"),
        (&other_item, "1/implement-1 is not a run on #7"),
    ] {
        assert_eq!(output.code, Some(4), "{}", output.stderr);
        assert_eq!(output.stdout, "");
        assert!(output.stderr.contains(error), "{}", output.stderr);
    }
    assert_eq!(neither.code, Some(2), "{}", neither.stderr);
}

#[test_log::test(tokio::test)]
async fn following_a_run_that_has_ended_shows_its_transcript_and_exits() {
    let (_world, work_dir) = implemented_as_recorded().await;

    for way in [
        &[][..],
        &["--verbose"],
        &["--json"],
        &["--verbose", "--json"],
    ] {
        let shown = lw_in(work_dir.path(), &[&["logs", "1"], way].concat()).await;
        let followed = lw_in(work_dir.path(), &[&["logs", "1", "--follow"], way].concat()).await;

        assert_eq!(followed.code, Some(0), "{}", followed.stderr);
        assert_eq!(followed.stdout, shown.stdout, "{way:?}");
    }
}
