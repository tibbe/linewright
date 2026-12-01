//! When a wait ends, and what it lacks while it does not.

use std::time::Duration;

use crate::domain::{Check, CheckState, Mergeability, Pull, Timestamp};
use crate::pipeline::{Outcome, WaitFor};
use crate::store::json::NonEmpty;

use super::reason::{ChecksLack, MergeLack};

/// What the store shows of a run's pull request that a wait reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullObserved {
    /// The checks on its head.
    pub checks: Vec<Check>,
    /// When its head was last pushed.
    pub last_push: Timestamp,
    pub mergeability: Mergeability,
}

impl PullObserved {
    /// What a wait reads of `pull`, last pushed at its newest push, or at
    /// its opening where it has none.
    pub fn of(pull: Pull) -> PullObserved {
        PullObserved {
            last_push: pull.pushes.last().map_or(pull.created_at, |push| push.at),
            checks: pull.checks,
            mergeability: pull.mergeability,
        }
    }
}

/// The outcome that a wait for `wait` ends with, by what the store shows of
/// `pull` at `now`, or `None` while it goes on.
pub fn wait_outcome(
    wait: WaitFor,
    pull: &PullObserved,
    ci_grace: Duration,
    now: Timestamp,
) -> Option<Outcome> {
    finished(wait, pull).or_else(|| {
        let grace = chrono::TimeDelta::from_std(ci_grace).unwrap_or(chrono::TimeDelta::MAX);
        let [passed, _] = WaitFor::Checks.outcomes();
        (wait == WaitFor::Checks
            && pull.checks.is_empty()
            && now.signed_duration_since(pull.last_push) >= grace)
            .then(|| Outcome::new(passed))
    })
}

/// The outcome of a wait whose store shows what it waited for, whatever the
/// time: checks that appeared and finished, or a merge allowed or behind.
pub(super) fn finished(wait: WaitFor, pull: &PullObserved) -> Option<Outcome> {
    let [first, second] = wait.outcomes();
    let outcome = match wait {
        WaitFor::Checks => {
            let states = || pull.checks.iter().map(|check| check.state);
            if pull.checks.is_empty() || states().any(|state| state == CheckState::Pending) {
                return None;
            }
            if states().any(|state| state == CheckState::Failed) {
                second
            } else {
                first
            }
        }
        WaitFor::MergeAllowed => match pull.mergeability {
            Mergeability::Clean => first,
            Mergeability::Behind => second,
            Mergeability::Conflicting | Mergeability::Blocked { .. } | Mergeability::Unknown => {
                return None;
            }
        },
    };
    Some(Outcome::new(outcome))
}

/// What a wait for `checks` lacks, by `pull`, where it has not
/// [`finished`].
pub(super) fn checks_lack(pull: &PullObserved) -> ChecksLack {
    let running: Vec<String> = pull
        .checks
        .iter()
        .filter(|check| check.state == CheckState::Pending)
        .map(|check| check.name.clone())
        .collect();
    NonEmpty::from_vec(running).map_or(ChecksLack::NoneAppeared, ChecksLack::Running)
}

/// What a wait for `merge-allowed` lacks, by `pull`, where it has not
/// [`finished`].
pub(super) fn merge_lack(pull: &PullObserved) -> MergeLack {
    match &pull.mergeability {
        Mergeability::Conflicting => MergeLack::Conflicts,
        Mergeability::Blocked { requires } => {
            NonEmpty::from_vec(requires.clone()).map_or(MergeLack::NotSaid, MergeLack::Requires)
        }
        Mergeability::Clean | Mergeability::Behind | Mergeability::Unknown => MergeLack::NotSaid,
    }
}
