//! What starts next of the open benchmark runs.

use std::collections::BTreeMap;

use crate::benchmarks::{
    BenchmarkRunId, BenchmarkRunRecord, Shown, TrialKey, TrialRef, TrialState, WaitingFor,
};
use crate::engine::{self, Next};
use crate::holds::{BenchmarkRunHold, InForce};

/// Whether the steps of benchmark runs may start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    Open,
    /// The first in rank of the holds over them.
    Held(BenchmarkRunHold),
    /// A run of the pipeline waits for a place under `max-runs`.
    PipelineWaitsForRoom,
}

impl Gate {
    /// The gate of a step whose first step is `next` under the holds
    /// `in_force`, while a run of the pipeline waits for room or not: held by
    /// the first in rank of the holds over it.
    pub fn at(in_force: &InForce, pipeline_waits_for_room: bool, next: Next) -> Gate {
        match in_force.holding_step(next) {
            Some(hold) => Gate::Held(hold),
            None if pipeline_waits_for_room => Gate::PipelineWaitsForRoom,
            None => Gate::Open,
        }
    }
}

/// A trial or a scorer of a trial, to start.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    Trial(TrialRef),
    Scorer(TrialRef),
}

impl Step {
    pub fn trial(self) -> TrialRef {
        match self {
            Step::Trial(trial) | Step::Scorer(trial) => trial,
        }
    }
}

/// What starts, and how each open benchmark run shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// In the order they start.
    pub starts: Vec<Step>,
    /// Each open benchmark run: running, waiting, or ended once none of its
    /// trials is left to end.
    pub shown: BTreeMap<BenchmarkRunId, Shown>,
}

/// Whether a benchmark run shows that it waits for `one` rather than for
/// `other`: a hold before anything else, and the first hold by rank.
fn waits_before(one: &WaitingFor, other: &WaitingFor) -> bool {
    match (one, other) {
        (WaitingFor::Hold(one), WaitingFor::Hold(other)) => {
            engine::Hold::from(*one) < engine::Hold::from(*other)
        }
        (WaitingFor::Hold(_), _) => true,
        (_, _) => false,
    }
}

/// What starts of `open`, the open benchmark runs, with `in_flight` trials and
/// scorers of benchmark runs in flight of `max_trials` at most, each step
/// only once its `gate` is open. Benchmark runs go in the order they were
/// launched. In each, a scorer waiting for its trial starts before the
/// next trial, and trials start by repetition, then task, then
/// configuration. A benchmark run that waits shows the first hold by rank
/// that holds one of its steps, else what its first step waits for.
pub fn plan(
    open: &[BenchmarkRunRecord],
    in_flight: usize,
    max_trials: usize,
    gate: impl Fn(Step) -> Gate,
) -> Plan {
    let mut benchmark_runs: Vec<&BenchmarkRunRecord> = open.iter().collect();
    benchmark_runs.sort_by_key(|record| record.id);
    let mut taken = in_flight;
    let mut plan = Plan::default();
    for record in benchmark_runs {
        let trial = |key: TrialKey| TrialRef {
            benchmark_run: record.id,
            key,
        };
        let scorers = record
            .trials
            .iter()
            .filter(|(_, state)| matches!(state, TrialState::Ran { .. }))
            .map(|(key, _)| Step::Scorer(trial(*key)));
        let trials = record
            .trials
            .iter()
            .filter(|(_, state)| matches!(state, TrialState::Pending))
            .map(|(key, _)| Step::Trial(trial(*key)));
        let mut started = record
            .trials
            .values()
            .any(|state| matches!(state, TrialState::Running | TrialState::Scoring { .. }));
        let mut waiting = None;
        for step in scorers.chain(trials) {
            let waits_for = match gate(step) {
                Gate::Open if taken < max_trials => {
                    plan.starts.push(step);
                    taken += 1;
                    started = true;
                    continue;
                }
                Gate::Open => WaitingFor::FreePlace {
                    in_flight: taken,
                    max_trials,
                },
                Gate::Held(hold) => WaitingFor::Hold(hold),
                Gate::PipelineWaitsForRoom => WaitingFor::Pipeline,
            };
            waiting = Some(match waiting {
                Some(waited) if !waits_before(&waits_for, &waited) => waited,
                _ => waits_for,
            });
        }
        let shown = match waiting {
            _ if started => Shown::Running,
            Some(waiting) => Shown::Waiting(waiting),
            None => Shown::Ended,
        };
        plan.shown.insert(record.id, shown);
    }
    plan
}
