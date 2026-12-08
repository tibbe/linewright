//! The order of a graph of steps: each step once each step that it needs
//! is done, the ready step whose place comes first each time; or, where
//! steps need each other, the cycles that they make.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

/// The steps, by their indices, in the order in which to make them, where
/// `needs[s]` holds the steps that step `s` needs, each once, and `place[s]`
/// is its place: of the steps that are ready, the one whose place comes
/// first goes first.
///
/// # Errors
///
/// Where steps need each other, the cycles that they make, as
/// [`cycles`] gives them.
pub(super) fn order(needs: &[Vec<usize>], place: &[usize]) -> Result<Vec<usize>, Vec<Vec<usize>>> {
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
    if order.len() == needs.len() {
        Ok(order)
    } else {
        Err(cycles(needs, place))
    }
}

/// The cycles of the steps that `needs` says need each other, `place`
/// giving each step's place: each a closed path that starts and ends at
/// its step whose place comes first, in which each step needs the next.
/// Every step on a cycle is on one of them, and each of them has a step
/// that no cycle before it has, so a strongly connected component has at
/// most as many as it has steps. They are, first, the shortest loop from
/// the component's first step back to it, then those of what remains
/// once that loop's last edge goes, searched again so; then, for each step
/// that none of those has, the shortest loop through it. They come in the
/// order of the places of their first steps, and of their finding where
/// those are the same.
pub(super) fn cycles(needs: &[Vec<usize>], place: &[usize]) -> Vec<Vec<usize>> {
    let by_place = |step: &usize| (place[*step], *step);
    let given: Vec<Vec<usize>> = needs
        .iter()
        .map(|needed| {
            let mut needed = needed.clone();
            needed.sort_unstable_by_key(by_place);
            needed.dedup();
            needed
        })
        .collect();
    let mut edges = given.clone();
    let all: Vec<usize> = (0..needs.len()).collect();
    let mut covered = vec![false; needs.len()];
    let mut found = Vec::new();
    for component in cyclic_components(&given, &all) {
        let whole = |marked: &[bool]| {
            component.iter().all(|&step| {
                tick();
                marked[step]
            })
        };
        let mut pending = vec![component.clone()];
        while let Some(within) = pending.pop() {
            if whole(&covered) {
                break;
            }
            let Some(&first) = within.iter().min_by_key(|step| by_place(step)) else {
                continue;
            };
            while !whole(&covered)
                && let Some(cycle) = shortest_loop(&edges, &within, first)
            {
                edges[cycle[cycle.len() - 2]].retain(|&need| need != first);
                if cycle.iter().any(|&step| !covered[step]) {
                    for &on in &cycle {
                        covered[on] = true;
                    }
                    found.push(cycle);
                }
            }
            let mut rest = cyclic_components(&edges, &within);
            rest.sort_unstable_by_key(|steps| Reverse(steps.iter().map(by_place).min()));
            pending.extend(rest);
        }
        for &step in &component {
            if covered[step] {
                continue;
            }
            let mut cycle = shortest_loop(&given, &component, step)
                .expect("each step of a strongly connected component with a cycle is on one");
            cycle.pop();
            let start = (0..cycle.len())
                .min_by_key(|&at| by_place(&cycle[at]))
                .unwrap_or_default();
            cycle.rotate_left(start);
            cycle.push(cycle[0]);
            for &on in &cycle {
                covered[on] = true;
            }
            found.push(cycle);
        }
    }
    found.sort_by_key(|cycle| by_place(&cycle[0]));
    found
}

/// The shortest closed path from `first` back to it, through `within`,
/// which is in increasing order, along `edges`, the first of those as
/// short in the order of `edges`.
fn shortest_loop(edges: &[Vec<usize>], within: &[usize], first: usize) -> Option<Vec<usize>> {
    let mut from: Vec<Option<usize>> = vec![None; edges.len()];
    let mut seen = vec![false; edges.len()];
    seen[first] = true;
    let mut queue = VecDeque::from([first]);
    while let Some(step) = queue.pop_front() {
        for &next in &edges[step] {
            tick();
            if next == first {
                return Some(closed_path(first, step, &from));
            }
            if !seen[next] && within.binary_search(&next).is_ok() {
                seen[next] = true;
                from[next] = Some(step);
                queue.push_back(next);
            }
        }
    }
    None
}

/// The closed path from `first` to `last` through `from`, then back to
/// `first`.
fn closed_path(first: usize, last: usize, from: &[Option<usize>]) -> Vec<usize> {
    let mut path = vec![first];
    let mut at = last;
    while at != first {
        path.push(at);
        at = from[at].expect("each step on the path was reached from another");
    }
    path[1..].reverse();
    path.push(first);
    path
}

/// The strongly connected components of the steps `within`, which are in
/// increasing order, along `edges` inside them, that have a cycle: more
/// than one step, or one step that needs itself. Each holds its steps in
/// increasing order.
fn cyclic_components(edges: &[Vec<usize>], within: &[usize]) -> Vec<Vec<usize>> {
    let mut is_within = vec![false; edges.len()];
    for &step in within {
        is_within[step] = true;
    }
    let inside = |step: usize| is_within[step];
    let mut index: Vec<Option<usize>> = vec![None; edges.len()];
    let mut low = vec![0; edges.len()];
    let mut on_stack = vec![false; edges.len()];
    let mut stack = Vec::new();
    let mut components = Vec::new();
    let mut next_index = 0;
    for &root in within {
        if index[root].is_some() {
            continue;
        }
        let mut calls: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = Some(next_index);
        low[root] = next_index;
        next_index += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&mut (step, ref mut edge)) = calls.last_mut() {
            if let Some(&next) = edges[step].get(*edge) {
                tick();
                *edge += 1;
                if !inside(next) {
                    continue;
                }
                if index[next].is_none() {
                    index[next] = Some(next_index);
                    low[next] = next_index;
                    next_index += 1;
                    stack.push(next);
                    on_stack[next] = true;
                    calls.push((next, 0));
                } else if on_stack[next]
                    && let Some(reached) = index[next]
                {
                    low[step] = low[step].min(reached);
                }
                continue;
            }
            calls.pop();
            if let Some(&(caller, _)) = calls.last() {
                low[caller] = low[caller].min(low[step]);
            }
            if Some(low[step]) == index[step] {
                let mut component = Vec::new();
                while let Some(member) = stack.pop() {
                    on_stack[member] = false;
                    component.push(member);
                    if member == step {
                        break;
                    }
                }
                if component.len() > 1 || edges[step].contains(&step) {
                    component.sort_unstable();
                    components.push(component);
                }
            }
        }
    }
    components
}

/// Counts one step of the search for [`cycles`]: one edge looked at, or
/// one step looked at in checking whether a component is covered. Only
/// test builds count, and only within [`within_steps`].
#[inline]
fn tick() {
    #[cfg(test)]
    BUDGET.with(|budget| {
        if let Some(Budget { taken, limit }) = budget.get() {
            let taken = taken + 1;
            assert!(taken <= limit, "the search took more than {limit} steps");
            budget.set(Some(Budget { taken, limit }));
        }
    });
}

/// Runs `run` with the search for [`cycles`] on the current thread
/// allowed at most `limit` steps, as [`tick`] counts them, and gives what
/// `run` gives. Inside another call, its steps count toward that call's
/// limit too.
///
/// # Panics
///
/// At the first step past `limit`, or past the limit of a call around it,
/// naming how many steps were left.
#[cfg(test)]
pub(super) fn within_steps<T>(limit: u64, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Budget>);
    impl Drop for Restore {
        fn drop(&mut self) {
            BUDGET.with(|budget| {
                let inner = budget.get().map_or(0, |inner| inner.taken);
                budget.set(self.0.map(|outer| Budget {
                    taken: outer.taken + inner,
                    ..outer
                }));
            });
        }
    }
    let limit = BUDGET.with(std::cell::Cell::get).map_or(limit, |outer| {
        limit.min(outer.limit.saturating_sub(outer.taken))
    });
    let _restore = Restore(BUDGET.with(|budget| budget.replace(Some(Budget { taken: 0, limit }))));
    run()
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct Budget {
    taken: u64,
    limit: u64,
}

#[cfg(test)]
thread_local! {
    static BUDGET: std::cell::Cell<Option<Budget>> = const { std::cell::Cell::new(None) };
}
