//! The environment's pure types and lifecycle state machine.

pub mod lifecycle;

use serde::{Deserialize, Serialize};

use crate::domain::Timestamp;
use crate::phrase::Phrase;
use crate::status::Fact;

/// A build's number, counting up.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct BuildId(pub u64);

impl std::fmt::Display for BuildId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::str::FromStr for BuildId {
    type Err = std::num::ParseIntError;

    fn from_str(s: &str) -> Result<BuildId, Self::Err> {
        s.parse().map(BuildId)
    }
}

/// The environment as `status` shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct EnvironmentShown {
    /// `None` while there is no environment yet.
    pub built: Option<BuiltShown>,
    /// When the build in progress started, if one is.
    pub building_since: Option<Timestamp>,
    /// When the latest build that ended failed, if it did.
    pub latest_failed: Option<Timestamp>,
}

/// What the environment was built from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct BuiltShown {
    /// The commit of the default branch.
    pub commit: String,
    /// When its build started.
    pub at: Timestamp,
}

/// Why the environment asks for attention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attention {
    /// Its latest build failed, at this time.
    LatestFailed(Timestamp),
    /// There is none yet, and its first build is in progress, since then.
    FirstBuilding(Timestamp),
    /// There is none yet, and no build is in progress.
    NoneYet,
}

/// The environment's state, as the first that holds of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvironmentState {
    /// A build runs.
    Building,
    /// Its latest build failed.
    LatestFailed,
    /// There is none yet.
    NoneYet,
    /// It was built.
    Built,
}

impl EnvironmentShown {
    /// Its state: the first of [`EnvironmentState`]'s that holds.
    pub fn state(&self) -> EnvironmentState {
        match (self.building_since, self.latest_failed, &self.built) {
            (Some(_), _, _) => EnvironmentState::Building,
            (None, Some(_), _) => EnvironmentState::LatestFailed,
            (None, None, None) => EnvironmentState::NoneYet,
            (None, None, Some(_)) => EnvironmentState::Built,
        }
    }

    /// Why it asks for attention as one that is missing, if it does: with
    /// no environment yet, while its first build is in progress or
    /// otherwise.
    pub fn missing(&self) -> Option<Attention> {
        match (&self.built, self.building_since) {
            (Some(_), _) => None,
            (None, Some(since)) => Some(Attention::FirstBuilding(since)),
            (None, None) => Some(Attention::NoneYet),
        }
    }
}

/// A commit as the environment's facts name it.
pub fn short(commit: &str) -> String {
    commit.chars().take(12).collect()
}

/// The facts `environment` gives to `status` and `environment`.
pub fn facts(environment: &EnvironmentShown) -> Vec<Fact> {
    let built = match &environment.built {
        Some(built) => Fact::Plain(
            Phrase::from("environment: built from ")
                .code(short(&built.commit))
                .text(" ")
                .time(built.at),
        ),
        None => Fact::Warning("environment: none yet".into()),
    };
    let building = environment.building_since.map(|since| {
        Fact::Plain(Phrase::from("environment build: in progress since ").time(since))
    });
    let failed = environment
        .latest_failed
        .map(|at| Fact::Problem(Phrase::from("environment build: the latest failed ").time(at)));
    [Some(built), building, failed]
        .into_iter()
        .flatten()
        .collect()
}
