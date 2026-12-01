//! Why a run failed, in the words that its record and its comment give.

use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;

use crate::domain::Requirement;
use crate::phrase::Phrase;
use crate::pipeline::{Operation, Problem, StageName};
use crate::runs::UnexpectedEnd;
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
    /// The operation or the wait `name` needed a pull request, and the run
    /// had none.
    NoPull { name: String },
    /// An action failed, and again on the retry where it was retried.
    ActionFailed {
        operation: Operation,
        error: ActionError,
    },
    /// A push was refused over a secret, after no stage's result.
    SecretPushedOutsideAResult,
    /// A resumed run's kept files have these problems now.
    FilesUnusable { problems: Vec<Problem> },
}

/// What a failed action's store gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionError {
    /// The store's error, as it gives it.
    Store(String),
    /// GitHub refused a push because Linewright's token lacks the
    /// permission that `reason` names.
    PushPermission { reason: String },
    /// GitHub refused Linewright's token the upload of the attachment
    /// `name`, for `reason`.
    AttachmentRefused { name: String, reason: String },
}

/// What a wait for `checks` lacked at its deadline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChecksLack {
    NoneAppeared,
    /// The names of the checks still running.
    Running(NonEmpty<String>),
}

/// What a wait for `merge-allowed` lacked at its deadline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeLack {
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
            FailReason::ActionFailed { operation, error } => {
                write!(f, "`{}` failed: {error}", operation.name())
            }
            FailReason::SecretPushedOutsideAResult => {
                f.write_str("a push was refused over a secret where no stage's result is applied")
            }
            FailReason::FilesUnusable { problems } => {
                let problems: Vec<String> = problems
                    .iter()
                    .map(|problem| format!(".linewright/{problem}"))
                    .collect();
                write!(
                    f,
                    "Linewright cannot use the run's files again: {}",
                    problems.join("; ")
                )
            }
        }
    }
}

impl fmt::Display for ActionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ActionError::Store(error) => f.write_str(error),
            ActionError::PushPermission { reason } => write!(
                f,
                "GitHub refused the push for a missing permission: {reason}; grant Linewright's \
                 token that permission, then resume the run"
            ),
            ActionError::AttachmentRefused { name, reason } => write!(
                f,
                "GitHub refused Linewright's token the upload of the attachment `{name}` \
                 ({reason}). Linewright's token needs write access to the repository, in a \
                 classic or fine-grained personal access token, to attach files to what it posts"
            ),
        }
    }
}

impl fmt::Display for ChecksLack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChecksLack::NoneAppeared => f.write_str("no check has appeared"),
            ChecksLack::Running(names) => {
                let names: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
                f.write_str(&names.join(", "))
            }
        }
    }
}

impl fmt::Display for MergeLack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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

fn duration(span: Duration) -> Phrase {
    Phrase::default().duration(span.as_secs(), None)
}
