//! Why a run failed, in the words that its record and its comment give.

use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;

use crate::checks;
use crate::domain::Requirement;
use crate::git::CommitId;
use crate::outputs::{OutputError, OutputName};
use crate::phrase::Phrase;
use crate::pipeline::StageName;
use crate::runs::UnexpectedEnd;
use crate::store::RequestFailed;
use crate::store::json::NonEmpty;

/// Why a run failed. `Display` gives the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FailReason {
    /// A session ended unexpectedly.
    Session(UnexpectedEnd),
    /// A wait for `checks` passed its deadline.
    ChecksDeadline {
        deadline: Duration,
        lack: ChecksLack,
    },
    /// A wait for `merge-allowed` passed its deadline.
    MergeDeadline { deadline: Duration, lack: MergeLack },
    /// The loop `name` would have started one round more than `rounds`.
    OutOfRounds { name: StageName, rounds: NonZeroU32 },
    /// The output or the wait `name` needed a pull request, and the run
    /// had none.
    NoPull { name: String },
    /// Outputs failed, each again on its retry where it was retried.
    OutputsFailed(NonEmpty<OutputFailed>),
    /// A push was refused over a secret, after no stage's result.
    SecretPushedOutsideAResult,
    /// A read of GitHub that the run needed failed, after the client's
    /// retry where GitHub failed it, with what GitHub gave.
    GitHub { error: String },
}

impl From<&RequestFailed> for FailReason {
    fn from(failed: &RequestFailed) -> FailReason {
        FailReason::GitHub {
            error: failed.error.clone(),
        }
    }
}

/// An output that failed, with why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputFailed {
    pub output: OutputName,
    pub error: OutputError,
}

/// What a wait for `checks` lacked at its deadline: the head moved off
/// the wait's commit, or what kept the commit's checks from settling, in
/// the words of [`checks::ChecksLack`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChecksLack {
    /// The head of the pull request is no longer the wait's commit.
    HeadMoved(CommitId),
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

impl From<checks::ChecksLack> for ChecksLack {
    fn from(lack: checks::ChecksLack) -> ChecksLack {
        match lack {
            checks::ChecksLack::RequiredUnreadable(error) => ChecksLack::RequiredUnreadable(error),
            checks::ChecksLack::NoneAppeared => ChecksLack::NoneAppeared,
            checks::ChecksLack::Running(names) => ChecksLack::Running(names),
            checks::ChecksLack::RequiredMissing(names) => ChecksLack::RequiredMissing(names),
            checks::ChecksLack::Unfinished(workflows) => ChecksLack::Unfinished(workflows),
        }
    }
}

/// What a wait for `merge-allowed` lacked at its deadline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeLack {
    /// The head of the pull request is no longer the wait's commit.
    HeadMoved(CommitId),
    Conflicts,
    /// What GitHub requires.
    Requires(NonEmpty<Requirement>),
    NotSaid,
}

impl fmt::Display for FailReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FailReason::Session(end) => end.fmt(f),
            FailReason::ChecksDeadline { deadline, lack } => write!(
                f,
                "the checks did not finish within {}: {lack}",
                duration(*deadline)
            ),
            FailReason::MergeDeadline { deadline, lack } => write!(
                f,
                "the merge was not allowed within {}: {lack}",
                duration(*deadline)
            ),
            FailReason::OutOfRounds { name, rounds } => {
                write!(f, "the loop `{name}` did not end in {rounds} rounds")
            }
            FailReason::NoPull { name } => {
                write!(f, "`{name}` needs a pull request, and the run has none")
            }
            FailReason::OutputsFailed(failed) => {
                let each: Vec<String> = failed
                    .iter()
                    .map(|one| format!("`{}`: {}", one.output, one.error))
                    .collect();
                write!(f, "outputs failed: {}", each.join("; "))
            }
            FailReason::SecretPushedOutsideAResult => {
                f.write_str("a push was refused over a secret where no stage's result is applied")
            }
            FailReason::GitHub { error } => {
                write!(f, "the request to GitHub failed: {error}")
            }
        }
    }
}

impl fmt::Display for ChecksLack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let unsettled = match self.clone() {
            ChecksLack::HeadMoved(commit) => return head_moved(f, &commit),
            ChecksLack::RequiredUnreadable(error) => checks::ChecksLack::RequiredUnreadable(error),
            ChecksLack::NoneAppeared => checks::ChecksLack::NoneAppeared,
            ChecksLack::Running(names) => checks::ChecksLack::Running(names),
            ChecksLack::RequiredMissing(names) => checks::ChecksLack::RequiredMissing(names),
            ChecksLack::Unfinished(workflows) => checks::ChecksLack::Unfinished(workflows),
        };
        unsettled.fmt(f)
    }
}

impl fmt::Display for MergeLack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MergeLack::HeadMoved(commit) => head_moved(f, commit),
            MergeLack::Conflicts => {
                f.write_str("the pull request conflicts with the default branch")
            }
            MergeLack::Requires(requires) => {
                let names: Vec<String> = requires.iter().map(ToString::to_string).collect();
                write!(f, "GitHub requires {}", names.join(" and "))
            }
            MergeLack::NotSaid => {
                f.write_str("GitHub has not said whether the pull request can merge")
            }
        }
    }
}

fn head_moved(f: &mut fmt::Formatter<'_>, commit: &CommitId) -> fmt::Result {
    write!(f, "the head of the pull request is not `{commit}`")
}

fn duration(span: Duration) -> Phrase {
    Phrase::default().duration(span.as_secs(), None)
}
