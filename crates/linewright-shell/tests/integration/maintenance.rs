//! The maintenance command, run in each session's clone before the agent's
//! first prompt: here a scorer's session, as no run starts a session yet.

use std::sync::{Arc, Mutex};

use linewright_core::testing::*;
use linewright_core::transcript::MaintenanceStatus;
use linewright_shell::session::{AfterMaintenance, after_maintenance};
use linewright_shell::testing::*;
use rstest::rstest;

use crate::scorer::scoring;

/// What each scorer's session found its clone holding as `made.txt`, and
/// its scratch directory, scored with the operator's maintenance `command`.
async fn scored_maintaining_with(command: &str) -> Vec<(Option<String>, std::path::PathBuf)> {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    let seen = Arc::new(Mutex::new(vec![]));
    harness.on_scorer({
        let seen = seen.clone();
        move |call| {
            seen.lock().unwrap().push((
                std::fs::read_to_string(call.spec.dir.join("made.txt")).ok(),
                call.spec.scratch.clone(),
            ));
            Ok(linewright_shell::testing::scores::scored_as("pass", &[]))
        }
    });
    let command = command.to_string();
    scoring(&task, &out, under.path(), harness, |config| {
        maintaining_with(config, &command);
    })
    .await
    .unwrap_or_else(|e| panic!("scoring: {e}"));
    seen.lock().unwrap().clone()
}

#[test_log::test(tokio::test)]
async fn the_maintenance_command_runs_in_the_clones_root_with_the_sessions_tmpdir_before_the_session_starts()
 {
    let seen =
        scored_maintaining_with("printf '%s\\n' \"$TMPDIR\" > made.txt; cat README.md >> made.txt")
            .await;

    let [(made, scratch)] = seen.as_slice() else {
        panic!("one session: {seen:?}");
    };
    assert_eq!(
        made.as_deref(),
        Some(format!("{}\n# Widgets\n", scratch.display()).as_str())
    );
}

#[test_log::test(tokio::test)]
async fn a_session_goes_on_to_its_prompt_after_a_maintenance_command_that_exits_non_zero() {
    let seen = scored_maintaining_with("echo made > made.txt; exit 3").await;

    let [(made, _)] = seen.as_slice() else {
        panic!("one session: {seen:?}");
    };
    assert_eq!(made.as_deref(), Some("made\n"));
}

#[test_log::test(tokio::test)]
async fn what_the_maintenance_command_left_runs_through_the_session_and_ends_with_its_clone() {
    let marks = Marks::new();
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    let running_in_the_turn = Arc::new(Mutex::new(vec![]));
    harness.on_scorer({
        let (left, running) = (marks.path("left"), running_in_the_turn.clone());
        move |_| {
            running.lock().unwrap().push(is_running(&left));
            Ok(linewright_shell::testing::scores::scored_as("pass", &[]))
        }
    });
    let command = marks.leaving_a_process("left", crate::IN_OWN_SESSION);

    scoring(&task, &out, under.path(), harness, |config| {
        maintaining_with(config, &command);
    })
    .await
    .unwrap_or_else(|e| panic!("scoring: {e}"));

    assert!(marks.was_running("left"), "running once it was left");
    assert_eq!(*running_in_the_turn.lock().unwrap(), [true]);
    assert!(!marks.is_running("left"));
}

#[rstest]
#[case::exiting_with_status_0(MaintenanceStatus::Exited(0), AfterMaintenance::GoesOn)]
#[case::exiting_with_another_status(
    MaintenanceStatus::Exited(3),
    AfterMaintenance::GoesOnPastAFailure
)]
#[case::ended_by_a_signal(MaintenanceStatus::Signalled(9), AfterMaintenance::GoesOnPastAFailure)]
#[case::still_running_at_the_deadline(MaintenanceStatus::TimedOut, AfterMaintenance::TimesOut)]
#[case::cancelled(MaintenanceStatus::Cancelled, AfterMaintenance::Cancelled)]
#[test_log::test]
fn a_session_goes_on_after_its_maintenance_command_unless_it_timed_out_or_was_cancelled(
    #[case] status: MaintenanceStatus,
    #[case] expected: AfterMaintenance,
) {
    assert_eq!(after_maintenance(status), expected);
}
