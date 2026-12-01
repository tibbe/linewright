//! The completed attempts of workflow runs, as the store reads them.

use std::num::NonZeroU32;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::domain::Timestamp;

/// GitHub's id of a workflow run, which its re-runs keep.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
pub struct WorkflowRunId(pub u64);

impl std::fmt::Display for WorkflowRunId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// One attempt of a workflow run: its first run, or a re-run of it.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
pub struct AttemptId {
    pub run: WorkflowRunId,
    pub attempt: NonZeroU32,
}

impl AttemptId {
    /// The attempt the database's columns `run` and `attempt` hold.
    pub(crate) fn of_columns(run: i64, attempt: i64) -> Result<AttemptId> {
        Ok(AttemptId {
            run: WorkflowRunId(u64::try_from(run)?),
            attempt: NonZeroU32::try_from(u32::try_from(attempt)?)?,
        })
    }
}

/// A conclusion GitHub gives a completed attempt, in its wire spelling
/// (<https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-repository>).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Conclusion {
    Success,
    Failure,
    Cancelled,
    Skipped,
    TimedOut,
    ActionRequired,
    Neutral,
    Stale,
    StartupFailure,
}

impl Conclusion {
    pub const ALL: [Conclusion; 9] = [
        Conclusion::Success,
        Conclusion::Failure,
        Conclusion::Cancelled,
        Conclusion::Skipped,
        Conclusion::TimedOut,
        Conclusion::ActionRequired,
        Conclusion::Neutral,
        Conclusion::Stale,
        Conclusion::StartupFailure,
    ];

    /// The conclusion spelt `wire` on GitHub's wire, or `None` where it is
    /// none of [`Conclusion::ALL`].
    pub fn from_wire(wire: &str) -> Option<Conclusion> {
        Conclusion::ALL.into_iter().find(|c| c.wire() == wire)
    }

    /// Its spelling on GitHub's wire, such as `timed_out`.
    pub fn wire(self) -> &'static str {
        match self {
            Conclusion::Success => "success",
            Conclusion::Failure => "failure",
            Conclusion::Cancelled => "cancelled",
            Conclusion::Skipped => "skipped",
            Conclusion::TimedOut => "timed_out",
            Conclusion::ActionRequired => "action_required",
            Conclusion::Neutral => "neutral",
            Conclusion::Stale => "stale",
            Conclusion::StartupFailure => "startup_failure",
        }
    }
}

/// The conclusion of a completed attempt: one of [`Conclusion`], or one
/// GitHub has added since.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AttemptConclusion {
    Known(Conclusion),
    Other(String),
}

impl AttemptConclusion {
    /// Its spelling on GitHub's wire, such as `failure`.
    pub fn wire(&self) -> &str {
        match self {
            AttemptConclusion::Known(conclusion) => conclusion.wire(),
            AttemptConclusion::Other(conclusion) => conclusion,
        }
    }
}

/// An attempt of a workflow run that has completed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedAttempt {
    pub id: AttemptId,
    /// The name of the workflow run's workflow.
    pub workflow: String,
    /// When GitHub created the workflow run, its first attempt.
    pub run_created_at: Timestamp,
    pub completed_at: Timestamp,
    pub conclusion: AttemptConclusion,
    /// The workflow run's head branch: none for a run of a fork's commit.
    pub branch: Option<String>,
    /// The full name of the commit the workflow run ran on.
    pub commit: String,
    /// The attempt's page on GitHub,
    /// `https://github.com/OWNER/REPO/actions/runs/ID/attempts/N`.
    pub link: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test_log::test]
    fn the_conclusions_are_those_that_github_gives() {
        let wire: Vec<&str> = Conclusion::ALL.iter().map(|c| c.wire()).collect();
        assert_eq!(
            wire,
            [
                "success",
                "failure",
                "cancelled",
                "skipped",
                "timed_out",
                "action_required",
                "neutral",
                "stale",
                "startup_failure"
            ]
        );
        assert_eq!(
            Conclusion::from_wire("timed_out"),
            Some(Conclusion::TimedOut)
        );
        assert_eq!(Conclusion::from_wire("timed-out"), None);
    }
}
