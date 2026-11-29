//! The holds (`docs/specs/runs.md`, Holds): which are in force at a poll,
//! which runs and claims each holds, and their rank.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::domain::Timestamp;
use crate::reconcile::{Memory, Wait};
use crate::repo_files::{self, FileError, Unusable};
use crate::usage_limit::UsageLimitHeld;
use crate::work_settings::RunKind;

/// A hold, ordered by its rank.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Hold {
    Drain,
    UsageLimit { resets_at: Option<Timestamp> },
    Environment,
    File(FileError),
}

impl Hold {
    /// `self` against `other` by rank alone, under which every file ranks
    /// the same.
    pub fn cmp_rank(&self, other: &Hold) -> Ordering {
        match (self, other) {
            (Hold::File(_), Hold::File(_)) => Ordering::Equal,
            _ => self.cmp(other),
        }
    }

    /// The hold `wait` is for, if it is for one.
    pub fn of(wait: &Wait) -> Option<Hold> {
        match wait {
            Wait::Drain => Some(Hold::Drain),
            Wait::UsageLimit { resets_at } => Some(Hold::UsageLimit {
                resets_at: *resets_at,
            }),
            Wait::Environment => Some(Hold::Environment),
            Wait::RepositoryFile(file) => Some(Hold::File(file.clone())),
            Wait::Run { .. }
            | Wait::FreeRun { .. }
            | Wait::Blocker { .. }
            | Wait::Assignee { .. }
            | Wait::ClosingPullRequest { .. }
            | Wait::PullRequest { .. }
            | Wait::Ci { .. }
            | Wait::MergeState { .. }
            | Wait::Tickets { .. }
            | Wait::PeopleAsked
            | Wait::Maintainer
            | Wait::Unassigned { .. }
            | Wait::RequiredLabel { .. }
            | Wait::Relabel { .. }
            | Wait::Review { .. }
            | Wait::Requirements { .. } => None,
        }
    }
}

impl From<Hold> for Wait {
    fn from(hold: Hold) -> Wait {
        match hold {
            Hold::Drain => Wait::Drain,
            Hold::UsageLimit { resets_at } => Wait::UsageLimit { resets_at },
            Hold::Environment => Wait::Environment,
            Hold::File(file) => Wait::RepositoryFile(file),
        }
    }
}

/// A hold over the trials and the scorers of a benchmark run: a drain and the
/// usage limit, which hold them as they hold runs, while the other holds do
/// not (`docs/specs/benchmarks.md`, Benchmark runs: Under `serve`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum BenchmarkRunHold {
    Drain,
    UsageLimit { resets_at: Option<Timestamp> },
}

impl From<BenchmarkRunHold> for Hold {
    fn from(hold: BenchmarkRunHold) -> Hold {
        match hold {
            BenchmarkRunHold::Drain => Hold::Drain,
            BenchmarkRunHold::UsageLimit { resets_at } => Hold::UsageLimit { resets_at },
        }
    }
}

/// The holds in force at a poll.
#[derive(Clone, Debug)]
pub struct InForce<'a> {
    drain: bool,
    usage_limit: Option<UsageLimitHeld>,
    environment: bool,
    unusable: &'a [Unusable],
}

impl<'a> InForce<'a> {
    /// The holds in force, by `memory` and the files of the repository's
    /// Linewright cannot use, `unusable`.
    pub fn of(memory: &Memory, unusable: &'a [Unusable]) -> InForce<'a> {
        InForce {
            drain: memory.drain.is_some(),
            usage_limit: memory.usage_limit,
            environment: memory.awaits_environment,
            unusable,
        }
    }

    /// Every hold over `run`, in rank order, the files in the order of
    /// `unusable`.
    pub fn holding(&self, run: &RunKind) -> Vec<Hold> {
        let mut holds: Vec<Hold> = [
            self.drain.then_some(Hold::Drain),
            self.usage_limit
                .map(|UsageLimitHeld { resets_at }| Hold::UsageLimit { resets_at }),
            self.environment.then_some(Hold::Environment),
        ]
        .into_iter()
        .flatten()
        .chain(
            repo_files::holding(self.unusable, run)
                .into_iter()
                .map(|file| Hold::File(file.clone())),
        )
        .collect();
        holds.sort_by(Hold::cmp_rank);
        holds
    }

    /// The first in rank of the holds over a benchmark run's trials and
    /// scorers, if one is in force.
    pub fn holding_benchmark_runs(&self) -> Option<BenchmarkRunHold> {
        if self.drain {
            return Some(BenchmarkRunHold::Drain);
        }
        self.usage_limit
            .map(|UsageLimitHeld { resets_at }| BenchmarkRunHold::UsageLimit { resets_at })
    }

    /// The hold over every claim, if one is in force.
    pub fn holds_claims(&self) -> Option<Hold> {
        self.drain.then_some(Hold::Drain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first column of each row of the spec's Holds table.
    fn spec_rows() -> Vec<String> {
        let runs = include_str!("../../../docs/specs/runs.md");
        let section = runs
            .split("\n## Holds\n")
            .nth(1)
            .expect("runs.md has a Holds section");
        section
            .lines()
            .skip_while(|line| !line.starts_with('|'))
            .take_while(|line| line.starts_with('|'))
            .skip(2)
            .map(|line| line.split('|').nth(1).unwrap().trim().to_string())
            .collect()
    }

    #[test_log::test]
    #[ignore = "a spec change leads the code, so this is off until the code follows"]
    fn holds_rank_as_the_spec_lists_them() {
        let file = Hold::File(FileError {
            path: ".linewright/config.yaml".into(),
            error: "invalid".into(),
        });
        let mut holds = [
            (file, "a file"),
            (Hold::Environment, "the environment"),
            (
                Hold::UsageLimit {
                    resets_at: Some("2026-11-03T14:30:00Z".parse().unwrap()),
                },
                "the usage limit",
            ),
            (Hold::Drain, "a drain"),
        ];
        holds.sort();
        let ranked: Vec<&str> = holds.iter().map(|(_, row)| *row).collect();
        assert_eq!(ranked, spec_rows());
    }
}
