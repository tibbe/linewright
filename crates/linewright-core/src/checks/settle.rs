//! Whether the checks on a commit have settled, and with which conclusion.

use std::collections::BTreeSet;
use std::fmt;

use crate::domain::{ChecksRead, Required};
use crate::git::CommitId;
use crate::store::json::NonEmpty;

use super::{Check, CheckState};

/// Whether the checks on a commit have settled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Settlement {
    Settled(Settled),
    /// What they lack: the first of the reasons, in the order of
    /// [`ChecksLack`]'s variants, that fits.
    Unsettled(ChecksLack),
}

/// How the settled checks on a commit concluded.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "a settlement is matched where it is decided, not kept"
)]
pub enum Settled {
    /// No check failed.
    Success { commit: CommitId },
    /// The failed checks, sorted by name.
    Failure {
        commit: CommitId,
        failed: NonEmpty<Check>,
    },
}

/// What keeps the checks on a commit from settling.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChecksLack {
    /// The checks that the base branch requires could not be read, with
    /// what the store said.
    RequiredUnreadable(String),
    NoneAppeared,
    /// The names of the checks still running, sorted.
    Running(NonEmpty<String>),
    /// The names of the checks that the base branch requires and that have
    /// not reported, sorted.
    RequiredMissing(NonEmpty<String>),
    /// The names of the workflows whose runs on the commit are unfinished
    /// or wait for approval.
    Unfinished(NonEmpty<String>),
}

/// Whether the checks on the commit of `read` have settled: at least one
/// has reported, none is running, every required one has reported, and no
/// workflow run on the commit is unfinished or waits for approval.
pub fn settle(read: &ChecksRead) -> Settlement {
    match lack(read) {
        Some(lack) => Settlement::Unsettled(lack),
        None => Settlement::Settled(concluded(read)),
    }
}

fn lack(read: &ChecksRead) -> Option<ChecksLack> {
    let required = match &read.required {
        Required::Read(names) => names,
        Required::Unreadable(error) => return Some(ChecksLack::RequiredUnreadable(error.clone())),
    };
    if read.checks.is_empty() {
        return Some(ChecksLack::NoneAppeared);
    }
    let running: BTreeSet<String> = read
        .checks
        .iter()
        .filter(|check| check.state == CheckState::Running)
        .map(|check| check.name.to_string())
        .collect();
    if let Some(running) = NonEmpty::from_vec(running.into_iter().collect()) {
        return Some(ChecksLack::Running(running));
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
        return Some(ChecksLack::RequiredMissing(missing));
    }
    NonEmpty::from_vec(read.unfinished.clone()).map(ChecksLack::Unfinished)
}

fn concluded(read: &ChecksRead) -> Settled {
    let commit = read.head().clone();
    let failed = read
        .checks
        .iter()
        .filter(|check| check.state == CheckState::Failed)
        .cloned()
        .collect();
    match NonEmpty::from_vec(failed) {
        Some(failed) => Settled::Failure { commit, failed },
        None => Settled::Success { commit },
    }
}

impl fmt::Display for ChecksLack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChecksLack::RequiredUnreadable(error) => write!(
                f,
                "the checks that the base branch requires could not be read: {error}"
            ),
            ChecksLack::NoneAppeared => f.write_str("no check has appeared"),
            ChecksLack::Running(names) => f.write_str(&quoted(names)),
            ChecksLack::RequiredMissing(names) => write!(
                f,
                "{}, which the base branch requires, have not reported",
                quoted(names)
            ),
            ChecksLack::Unfinished(workflows) => {
                write!(f, "{} have not finished", quoted(workflows))
            }
        }
    }
}

/// Each of `names` in backticks, joined by ", ".
fn quoted(names: &NonEmpty<String>) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    names.join(", ")
}

#[cfg(test)]
mod tests;
