//! Why a run failed, in the words that its record and its comment give.

use std::fmt;
use std::num::NonZeroU32;

use crate::outputs::{OutputError, OutputName};
use crate::pipeline::{StageName, WorkerName};
use crate::runs::UnexpectedEnd;
use crate::store::RequestFailed;
use crate::store::json::NonEmpty;

/// Why a run failed. `Display` gives the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FailReason {
    /// A session ended unexpectedly.
    Session(UnexpectedEnd),
    /// The loop `name` would have started one round more than `rounds`.
    OutOfRounds { name: StageName, rounds: NonZeroU32 },
    /// The output `name` needed a pull request, and the run had none.
    NoPull { name: String },
    /// Outputs failed, each again on its retry where it was retried.
    OutputsFailed(NonEmpty<OutputFailed>),
    /// A push was refused over a secret, after no stage's result.
    SecretPushedOutsideAResult,
    /// A read of GitHub that the run needed failed, after the client's
    /// retry where GitHub failed it, with what GitHub gave.
    GitHub { error: String },
    /// The harness could not continue the recorded session of `worker`
    /// that a trial's task holds, saying `error`.
    RecordedSession { worker: WorkerName, error: String },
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

impl fmt::Display for FailReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FailReason::Session(end) => end.fmt(f),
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
            FailReason::RecordedSession { worker, error } => {
                write!(
                    f,
                    "the recorded session of `{worker}` could not be continued: {error}"
                )
            }
        }
    }
}
