//! Which runs a person stopped, from what the store shows of what they
//! hold.

use std::collections::BTreeMap;

use crate::domain::Number;
use crate::runs::RunId;

use super::RunState;

/// What the store shows now of an item that a run holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldRead {
    pub open: Openness,
    /// Whether Linewright is assigned to it now.
    pub assigned: bool,
    /// Whether the store showed Linewright assigned to it before, since the
    /// run took it.
    pub was_assigned: bool,
    /// Whether it was open when the run took it, or the store showed it open
    /// since.
    pub was_open: bool,
}

/// Whether an item is open: an issue not closed, a pull request neither
/// merged nor closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Openness {
    Open,
    /// Closed or merged by the run's own actions.
    ClosedByTheRun,
    /// Closed or merged otherwise.
    Closed,
}

/// The runs of `runs` that a person stopped, as `read` shows the items that
/// they hold, in the order of `runs`: a run whose item or pull request a
/// person closed or merged after it was open while the run held it, or from
/// either of which Linewright was unassigned after the store showed it
/// assigned. A failed run is stopped by no one.
pub fn stopped(runs: &[RunState], read: &BTreeMap<Number, HeldRead>) -> Vec<RunId> {
    runs.iter()
        .filter(|run| !run.failed)
        .filter(|run| {
            run.held().any(|held| {
                read.get(&held).is_some_and(|now| {
                    (now.was_open && now.open == Openness::Closed)
                        || (now.was_assigned && !now.assigned)
                })
            })
        })
        .map(|run| run.id)
        .collect()
}
