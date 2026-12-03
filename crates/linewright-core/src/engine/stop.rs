//! Which runs a person stopped, from what the store shows of what they
//! are on.

use std::collections::BTreeMap;

use crate::domain::Number;
use crate::runs::{Closing, RunId};

use super::RunState;

/// What the store shows now of an item that a run is on, as that run sees
/// it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldRead {
    /// How it stands against the run's start.
    pub closing: Closing,
    /// Whether the run's own writes closed or merged it.
    pub closed_by_the_run: bool,
    /// Whether Linewright is assigned to it now.
    pub assigned: bool,
    /// Whether the store showed Linewright assigned to it before, since the
    /// run took it.
    pub was_assigned: bool,
}

/// The runs of `runs` that a person stopped, as `read` shows each run the
/// items that it is on, in the order of `runs`: a run whose item or pull
/// request a person closed or merged since it started, or from either of
/// which Linewright was unassigned after the store showed it assigned. A
/// failed run is stopped by no one.
pub fn stopped(runs: &[RunState], read: &BTreeMap<(RunId, Number), HeldRead>) -> Vec<RunId> {
    runs.iter()
        .filter(|run| !run.failed)
        .filter(|run| {
            run.on().any(|on| {
                read.get(&(run.id, on)).is_some_and(|now| {
                    (now.closing == Closing::SinceStart && !now.closed_by_the_run)
                        || (now.was_assigned && !now.assigned)
                })
            })
        })
        .map(|run| run.id)
        .collect()
}
