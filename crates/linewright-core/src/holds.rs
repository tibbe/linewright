//! The holds: which are in force at a poll, and their rank.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::domain::Timestamp;
use crate::engine::{self, Next};
use crate::harness::HarnessKind;
use crate::repo_files::FileError;
use crate::usage_limit::UsageLimitsHeld;

/// What `serve` keeps in memory of the holds.
#[derive(Clone, Debug, Default)]
pub struct Memory {
    /// The usage limit of each harness that a session waits for.
    pub usage_limits: UsageLimitsHeld,
    /// Set from when a drain of `serve` begins until it exits.
    pub drain: Option<Drain>,
    /// Set while there is a setup command and no environment.
    pub awaits_environment: bool,
}

impl Memory {
    /// Whether a drain has ended `serve`, with `in_flight` trials and
    /// scorers still in flight.
    pub fn drained(&self, in_flight: usize) -> bool {
        self.drain.is_some() && in_flight == 0
    }
}

/// A drain of `serve` under way: no trial or scorer starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Drain {
    pub since: Timestamp,
}

/// A hold, ordered by its rank.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Hold {
    Drain,
    UsageLimit {
        harness: HarnessKind,
        resets_at: Option<Timestamp>,
    },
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
}

/// A hold over the trials and the scorers of a benchmark run: a drain and the
/// usage limits, which hold them as they hold runs, while the other holds do
/// not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum BenchmarkRunHold {
    Drain,
    UsageLimit {
        harness: HarnessKind,
        resets_at: Option<Timestamp>,
    },
}

impl From<BenchmarkRunHold> for engine::Hold {
    fn from(hold: BenchmarkRunHold) -> engine::Hold {
        match hold {
            BenchmarkRunHold::Drain => engine::Hold::Drain,
            BenchmarkRunHold::UsageLimit { harness, resets_at } => {
                engine::Hold::UsageLimit { harness, resets_at }
            }
        }
    }
}

/// The holds in force at a poll over the trials and scorers of benchmark
/// runs.
#[derive(Clone, Debug)]
pub struct InForce {
    drain: bool,
    usage_limits: UsageLimitsHeld,
}

impl InForce {
    /// The holds in force, by `memory`.
    pub fn of(memory: &Memory) -> InForce {
        InForce {
            drain: memory.drain.is_some(),
            usage_limits: memory.usage_limits.clone(),
        }
    }

    /// The first in rank of the holds over a trial or a scorer whose first
    /// step is `next`, if one is in force.
    pub fn holding_step(&self, next: Next) -> Option<BenchmarkRunHold> {
        let drain = self.drain.then_some(BenchmarkRunHold::Drain);
        let usage_limits =
            self.usage_limits
                .iter()
                .map(|(harness, held)| BenchmarkRunHold::UsageLimit {
                    harness: *harness,
                    resets_at: held.resets_at,
                });
        drain
            .into_iter()
            .chain(usage_limits)
            .find(|hold| engine::Hold::from(*hold).applies(next))
    }
}
