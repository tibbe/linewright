use std::time::Duration;

use super::*;
use crate::domain::CheckState::{Failed, Passed, Pending};
use crate::domain::{Check, CheckState, Mergeability, Requirement};
use crate::pipeline::WaitFor;

const CI_GRACE: Duration = Duration::from_secs(120);

/// A pull request last pushed at 12:00, with `checks`.
fn pull(checks: &[CheckState], mergeability: Mergeability) -> PullObserved {
    PullObserved {
        head: commit(),
        checks: checks
            .iter()
            .enumerate()
            .map(|(i, state)| Check {
                name: format!("check-{i}"),
                state: *state,
            })
            .collect(),
        last_push: at(12, 0),
        mergeability,
    }
}

fn checks(states: &[CheckState], now: Timestamp) -> Option<String> {
    wait_outcome(
        WaitFor::Checks,
        &commit(),
        &pull(states, Mergeability::Unknown),
        CI_GRACE,
        now,
    )
    .map(|outcome| outcome.to_string())
}

fn merge(mergeability: Mergeability) -> Option<String> {
    wait_outcome(
        WaitFor::MergeAllowed,
        &commit(),
        &pull(&[], mergeability),
        CI_GRACE,
        at(12, 0),
    )
    .map(|outcome| outcome.to_string())
}

#[test_log::test]
fn a_wait_for_checks_ends_once_every_check_has_finished() {
    assert_eq!(checks(&[Passed, Pending], at(13, 0)), None);
    assert_eq!(checks(&[Failed, Pending], at(13, 0)), None);
    assert_eq!(
        checks(&[Passed, Passed], at(13, 0)).as_deref(),
        Some("passed")
    );
    assert_eq!(
        checks(&[Passed, Failed], at(13, 0)).as_deref(),
        Some("failed")
    );
}

#[test_log::test]
fn a_wait_for_checks_passes_where_no_check_appeared_ci_grace_after_the_last_push() {
    assert_eq!(checks(&[], at(12, 1)), None);
    assert_eq!(checks(&[], at(12, 2)).as_deref(), Some("passed"));
}

#[test_log::test]
fn a_wait_for_merge_allowed_ends_when_the_merge_is_allowed_or_only_behind() {
    assert_eq!(merge(Mergeability::Clean).as_deref(), Some("allowed"));
    assert_eq!(merge(Mergeability::Behind).as_deref(), Some("behind"));
    assert_eq!(merge(Mergeability::Conflicting), None);
    assert_eq!(
        merge(Mergeability::Blocked {
            requires: vec![Requirement::Approval]
        }),
        None
    );
    assert_eq!(merge(Mergeability::Unknown), None);
}
