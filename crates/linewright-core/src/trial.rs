//! Pure trial cost and score types shared across crates.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::cost::Usd;
use crate::domain::Timestamp;

/// The score file written inside a trial's output directory.
pub const SCORE: &str = "score.json";

/// A directory holding `gh` configuration for a trial session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GhConfigDir(PathBuf);

impl GhConfigDir {
    pub fn new(path: PathBuf) -> GhConfigDir {
        GhConfigDir(path)
    }

    /// The directory, for `GH_CONFIG_DIR`.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// Where a trial output's outcome, sessions and writes live.
pub const OUTCOME: &str = "outcome";
pub const SESSIONS: &str = crate::runs::SESSIONS;
pub const WRITES: &str = "writes";

/// The copy of a trial's output passed to a scorer.
#[derive(Clone, Debug)]
pub struct TrialCopy {
    root: PathBuf,
}

impl TrialCopy {
    /// A trial copy rooted at `root`.
    pub fn at(root: &Path) -> TrialCopy {
        TrialCopy {
            root: root.to_path_buf(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where the copy's outcome is.
    pub fn outcome(&self) -> PathBuf {
        self.root.join(OUTCOME)
    }

    /// Where the copy's sessions' records are.
    pub fn sessions(&self) -> PathBuf {
        self.root.join(SESSIONS)
    }

    /// Where the copy's writes are.
    pub fn writes(&self) -> PathBuf {
        self.root.join(WRITES)
    }
}

/// What a trial spent.
#[derive(Clone, Debug, PartialEq)]
pub struct Spent {
    pub time: Duration,
    /// `None` when its run has no cost, or did not begin.
    pub money: Option<Usd>,
    /// Each stage of its target that its run went through, in its pipeline
    /// file's order.
    pub stages: Vec<StageSpent>,
    /// Each session of its run, in the order the run started them.
    pub sessions: Vec<SessionSpent>,
}

/// What a session of a trial's run, or a scorer's session, cost, and when
/// it started.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SessionSpent {
    pub started_at: Timestamp,
    /// `None` when the harness gave no figures for it.
    pub money: Option<Usd>,
}

/// What a stage of a trial's run cost, its rounds and its times through it
/// together: for a group, those of every agent stage under it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageSpent {
    pub stage: String,
    /// `None` when a time through it has no cost.
    pub money: Option<Usd>,
}

/// Infers when an earlier release's trial session started from visit times
/// and creation time.
pub fn kept_session_start(
    visits: &[Timestamp],
    made: Option<Timestamp>,
    run_started: Timestamp,
) -> Timestamp {
    let Some(made) = made else {
        return run_started;
    };
    visits
        .iter()
        .copied()
        .filter(|started| started.timestamp() <= made.timestamp())
        .max()
        .unwrap_or(made)
}
