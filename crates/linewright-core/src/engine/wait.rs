//! When a wait ends, and what it lacks while it does not.

use std::collections::BTreeSet;

use crate::domain::{CheckState, ChecksRead, Mergeability, Pull, Required};
use crate::git::CommitId;
use crate::pipeline::{Outcome, WaitFor};
use crate::store::json::NonEmpty;

use super::reason::{ChecksLack, MergeLack};

/// What the store shows of a run's pull request that its wait reads, one
/// kind for each kind of wait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaitRead {
    /// For a wait for `checks`.
    Checks(ChecksRead),
    /// For a wait for `merge-allowed`.
    Merge {
        /// The pull request's head, as the store shows it with the rest.
        head: CommitId,
        mergeability: Mergeability,
    },
}

impl WaitRead {
    /// What a wait for `merge-allowed` reads of `pull`.
    pub fn merge(pull: Pull) -> WaitRead {
        WaitRead::Merge {
            head: CommitId::from(pull.head_sha.as_str()),
            mergeability: pull.mergeability,
        }
    }

    /// The kind of wait that reads it.
    pub fn wait(&self) -> WaitFor {
        match self {
            WaitRead::Checks(_) => WaitFor::Checks,
            WaitRead::Merge { .. } => WaitFor::MergeAllowed,
        }
    }
}

/// What a wait lacks, where it has not ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Lack {
    Checks(ChecksLack),
    Merge(MergeLack),
}

/// The outcome that a wait about `commit` ends with by `read`, whatever
/// the time, or what it lacks while it goes on: always the commit while
/// it is not the head. `None` where `read` is not of the wait's kind.
pub(super) fn stands(
    wait: WaitFor,
    commit: &CommitId,
    read: &WaitRead,
) -> Option<Result<Outcome, Lack>> {
    match (wait, read) {
        (WaitFor::Checks, WaitRead::Checks(read)) => {
            Some(checks_stand(commit, read).map_err(Lack::Checks))
        }
        (WaitFor::MergeAllowed, WaitRead::Merge { head, mergeability }) => {
            Some(merge_stands(commit, head, mergeability).map_err(Lack::Merge))
        }
        (WaitFor::Checks, WaitRead::Merge { .. })
        | (WaitFor::MergeAllowed, WaitRead::Checks(_)) => None,
    }
}

/// `failed` where a check failed, else `passed`, once the checks on
/// `commit` have settled; else the first thing that they lack, in the
/// order that the reasons of a deadline take.
fn checks_stand(commit: &CommitId, read: &ChecksRead) -> Result<Outcome, ChecksLack> {
    if read.head() != commit {
        return Err(ChecksLack::HeadMoved(commit.clone()));
    }
    let required = match &read.required {
        Required::Read(names) => names,
        Required::Unreadable(error) => return Err(ChecksLack::RequiredUnreadable(error.clone())),
    };
    if read.checks.is_empty() {
        return Err(ChecksLack::NoneAppeared);
    }
    let running: BTreeSet<String> = read
        .checks
        .iter()
        .filter(|check| check.state == CheckState::Running)
        .map(|check| check.name.to_string())
        .collect();
    if let Some(running) = NonEmpty::from_vec(running.into_iter().collect()) {
        return Err(ChecksLack::Running(running));
    }
    let reported: BTreeSet<&str> = read
        .checks
        .iter()
        .map(|check| check.name.as_str())
        .collect();
    let missing = required
        .iter()
        .filter(|name| !reported.contains(name.as_str()))
        .cloned();
    if let Some(missing) = NonEmpty::from_vec(missing.collect()) {
        return Err(ChecksLack::RequiredMissing(missing));
    }
    if let Some(unfinished) = NonEmpty::from_vec(read.unfinished.clone()) {
        return Err(ChecksLack::Unfinished(unfinished));
    }
    let [passed, failed] = WaitFor::Checks.outcomes();
    let a_check_failed = read
        .checks
        .iter()
        .any(|check| check.state == CheckState::Failed);
    Ok(Outcome::new(if a_check_failed { failed } else { passed }))
}

/// `allowed` or `behind` where the store says so of `commit`, the head;
/// else what the merge lacks.
fn merge_stands(
    commit: &CommitId,
    head: &CommitId,
    mergeability: &Mergeability,
) -> Result<Outcome, MergeLack> {
    if head != commit {
        return Err(MergeLack::HeadMoved(commit.clone()));
    }
    let [allowed, behind] = WaitFor::MergeAllowed.outcomes();
    match mergeability {
        Mergeability::Clean => Ok(Outcome::new(allowed)),
        Mergeability::Behind => Ok(Outcome::new(behind)),
        Mergeability::Conflicting => Err(MergeLack::Conflicts),
        Mergeability::Blocked { requires } => {
            Err(NonEmpty::from_vec(requires.clone())
                .map_or(MergeLack::NotSaid, MergeLack::Requires))
        }
        Mergeability::Unknown => Err(MergeLack::NotSaid),
    }
}
