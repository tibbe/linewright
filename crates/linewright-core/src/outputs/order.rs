//! The order of a graph of steps: each step once each step that it needs
//! is done, the ready step whose place comes first each time.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::cycles::AcyclicSteps;

/// The indices of `steps` in the order in which to make them, where
/// `place[s]` is the place of step `s`: of the steps that are ready, the one
/// whose place comes first goes first.
pub(super) fn order(steps: &AcyclicSteps, place: &[usize]) -> Vec<usize> {
    let needs = steps.needs();
    let mut waiting: Vec<usize> = needs.iter().map(Vec::len).collect();
    let mut dependents: Vec<Vec<usize>> = vec![vec![]; needs.len()];
    for (step, needed) in needs.iter().enumerate() {
        for &need in needed {
            dependents[need].push(step);
        }
    }
    let mut ready: BinaryHeap<Reverse<(usize, usize)>> = (0..needs.len())
        .filter(|&step| waiting[step] == 0)
        .map(|step| Reverse((place[step], step)))
        .collect();
    let mut order = Vec::with_capacity(needs.len());
    while let Some(Reverse((_, step))) = ready.pop() {
        order.push(step);
        for &next in &dependents[step] {
            waiting[next] -= 1;
            if waiting[next] == 0 {
                ready.push(Reverse((place[next], next)));
            }
        }
    }
    order
}
