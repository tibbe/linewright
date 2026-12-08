//! The order of a graph of steps: each step once each step that it needs
//! is done, the ready step whose place comes first each time.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// The steps, by their indices, in the order in which to make them, where
/// `needs[s]` holds the steps that step `s` needs, each once, and `place[s]`
/// is its place: of the steps that are ready, the one whose place comes
/// first goes first. Steps that need each other, which `check` refuses, are
/// left out.
pub(super) fn order(needs: &[Vec<usize>], place: &[usize]) -> Vec<usize> {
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
