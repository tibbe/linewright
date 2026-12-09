//! The groups of a result's outputs that depend on each other, each with
//! the cycle that its reason shows.

use std::collections::{BTreeSet, VecDeque};

use super::asked::Step;
use crate::store::json::NonEmpty;

/// A closed path of outputs, by their places in the list. It is never
/// empty, starts and ends at the first output of its group, and each of
/// its outputs depends on the next or is in one step with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cycle(Vec<usize>);

impl Cycle {
    /// The places of its outputs, from the group's first output back to it.
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().copied()
    }
}

/// A result's steps, where no outputs depend on each other.
pub(super) struct AcyclicSteps {
    step_of: Vec<usize>,
    needs: Vec<Vec<usize>>,
}

impl AcyclicSteps {
    /// The index of each output's step, by the output's index.
    pub(super) fn step_of(&self) -> &[usize] {
        &self.step_of
    }

    /// The steps that each step needs, by the step's index, each once and
    /// none of them itself.
    pub(super) fn needs(&self) -> &[Vec<usize>] {
        &self.needs
    }
}

/// The `steps` of the outputs that `needs` says what each depends on, by
/// index.
///
/// # Errors
///
/// Where outputs depend on each other, one cycle for each group of them, in
/// the order of the groups' first outputs.
///
/// Two outputs are in one group where their steps need each other; a step
/// alone is a group where its outputs make a cycle inside it, the review
/// of a step needing each of its comments. The cycle of a group is the
/// shortest closed path from its first output back to it, each move one
/// of: to an output in another step of the group that the output needs; to
/// an output of the same step along a need on a cycle inside the step; or
/// to another output of the same step, though never twice in a row. Of two
/// as short, it is the one whose output is earlier in the list where they
/// first differ.
pub(super) fn acyclic(
    needs: &[Vec<usize>],
    steps: &[Step],
) -> Result<AcyclicSteps, NonEmpty<Cycle>> {
    let outputs_of: Vec<Vec<usize>> = steps.iter().map(Step::outputs).collect();
    let mut step_of = vec![0; needs.len()];
    for (step, outputs) in outputs_of.iter().enumerate() {
        for &output in outputs {
            step_of[output] = step;
        }
    }
    let mut step_needs: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); steps.len()];
    for (output, needed) in needs.iter().enumerate() {
        for &need in needed {
            if step_of[need] != step_of[output] {
                step_needs[step_of[output]].insert(step_of[need]);
            }
        }
    }
    let step_needs: Vec<Vec<usize>> = step_needs
        .into_iter()
        .map(|needed| needed.into_iter().collect())
        .collect();
    let within_step = within_step_needs(needs, steps, &step_of);
    let within_step_components = components(&within_step);
    let step_components = components(&step_needs);
    let moves = Moves {
        needs,
        within_step: &within_step,
        component_within_step: &within_step_components.of,
        step_of: &step_of,
        outputs_of: &outputs_of,
        group_of_step: &step_components.of,
    };
    let cycles = firsts_of_groups(&moves, &step_components)
        .into_iter()
        .map(|first| moves.shortest_cycle(first))
        .collect();
    match NonEmpty::from_vec(cycles) {
        Some(cycles) => Err(cycles),
        None => Ok(AcyclicSteps {
            step_of,
            needs: step_needs,
        }),
    }
}

/// What each output needs of its own step, by index, where `needs` says
/// what each needs and `step_of` its step among `steps`: the review of a
/// step needs each of its comments.
fn within_step_needs(needs: &[Vec<usize>], steps: &[Step], step_of: &[usize]) -> Vec<Vec<usize>> {
    let mut within_step: Vec<Vec<usize>> = needs
        .iter()
        .enumerate()
        .map(|(output, needed)| {
            needed
                .iter()
                .copied()
                .filter(|&need| step_of[need] == step_of[output])
                .collect()
        })
        .collect();
    for step in steps {
        if let Step::Review(review) = step
            && let Some(at) = review.review()
        {
            within_step[at].extend(review.comments());
        }
    }
    within_step
}

/// The first output of each group, in increasing order, where `steps` are
/// the components of the steps that `moves` joins.
fn firsts_of_groups(moves: &Moves<'_>, steps: &Components) -> Vec<usize> {
    let mut first_of: Vec<Option<usize>> = vec![None; steps.sizes.len()];
    let mut cyclic = vec![false; steps.sizes.len()];
    for (output, &step) in moves.step_of.iter().enumerate() {
        let group = steps.of[step];
        first_of[group] = Some(first_of[group].map_or(output, |first| first.min(output)));
        cyclic[group] |= steps.sizes[group] > 1 || moves.on_cycle_within_step(output);
    }
    let mut firsts: Vec<usize> = first_of
        .iter()
        .zip(&cyclic)
        .filter_map(|(first, &cyclic)| first.filter(|_| cyclic))
        .collect();
    firsts.sort_unstable();
    firsts
}

/// The moves that a cycle of [`acyclic`] can make between outputs.
struct Moves<'a> {
    needs: &'a [Vec<usize>],
    /// What each output needs of its own step.
    within_step: &'a [Vec<usize>],
    /// The component of each output among those of its own step.
    component_within_step: &'a [usize],
    step_of: &'a [usize],
    outputs_of: &'a [Vec<usize>],
    group_of_step: &'a [usize],
}

/// An output that a path has come to, and whether it came there by a move
/// to another output of the same step.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Reached {
    output: usize,
    within_step: bool,
}

impl Reached {
    /// Its slot among those of every output, two for each.
    fn slot(self) -> usize {
        self.output * 2 + usize::from(self.within_step)
    }
}

impl Moves<'_> {
    /// Whether `output` needs an output of its own step along a cycle
    /// inside the step.
    fn on_cycle_within_step(&self, output: usize) -> bool {
        self.within_step[output]
            .iter()
            .any(|&need| self.component_within_step[need] == self.component_within_step[output])
    }

    /// The cycle of the group whose first output is `first`, as
    /// [`acyclic`] gives it.
    fn shortest_cycle(&self, first: usize) -> Cycle {
        let start = Reached {
            output: first,
            within_step: false,
        };
        let mut from: Vec<Option<Reached>> = vec![None; self.needs.len() * 2];
        let mut seen = vec![false; self.needs.len() * 2];
        seen[start.slot()] = true;
        let mut queue = VecDeque::from([start]);
        while let Some(at) = queue.pop_front() {
            for next in self.from(at) {
                tick();
                if next.output == first {
                    return Cycle(closed_path(start, at, &from));
                }
                let plain = Reached {
                    within_step: false,
                    ..next
                };
                if !seen[next.slot()] && !seen[plain.slot()] {
                    seen[next.slot()] = true;
                    from[next.slot()] = Some(at);
                    queue.push_back(next);
                }
            }
        }
        unreachable!("the first output of a group is on a cycle of the group")
    }

    /// Where a path can go from `at`, in the order of the outputs, a move
    /// along a need before one to another output of the step.
    fn from(&self, at: Reached) -> Vec<Reached> {
        let output = at.output;
        let step = self.step_of[output];
        let across = self.needs[output].iter().copied().filter(|&need| {
            let to = self.step_of[need];
            to != step && self.group_of_step[to] == self.group_of_step[step]
        });
        let along = self.within_step[output]
            .iter()
            .copied()
            .filter(|&need| self.component_within_step[need] == self.component_within_step[output]);
        let mut moves: Vec<Reached> = across
            .chain(along)
            .map(|to| Reached {
                output: to,
                within_step: false,
            })
            .collect();
        if !at.within_step {
            moves.extend(
                self.outputs_of[step]
                    .iter()
                    .filter(|&&other| other != output)
                    .map(|&other| Reached {
                        output: other,
                        within_step: true,
                    }),
            );
        }
        moves.sort_unstable();
        moves.dedup_by_key(|reached| reached.output);
        moves
    }
}

/// The outputs of the path from `start` to `last` through `from`, then
/// back to `start`.
fn closed_path(start: Reached, last: Reached, from: &[Option<Reached>]) -> Vec<usize> {
    let mut path = vec![start.output];
    let mut at = last;
    while at != start {
        path.push(at.output);
        at = from[at.slot()].expect("each output on the path was reached from another");
    }
    path[1..].reverse();
    path.push(start.output);
    path
}

/// The strongly connected components of a graph.
struct Components {
    /// The component of each node.
    of: Vec<usize>,
    /// How many nodes each component has.
    sizes: Vec<usize>,
}

/// The strongly connected components of the nodes that `edges` joins.
fn components(edges: &[Vec<usize>]) -> Components {
    let count = edges.len();
    let mut index: Vec<Option<usize>> = vec![None; count];
    let mut low = vec![0; count];
    let mut on_stack = vec![false; count];
    let mut stack = Vec::new();
    let mut of = vec![0; count];
    let mut sizes = Vec::new();
    let mut next_index = 0;
    for root in 0..count {
        if index[root].is_some() {
            continue;
        }
        let mut calls: Vec<(usize, usize)> = vec![(root, 0)];
        index[root] = Some(next_index);
        low[root] = next_index;
        next_index += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&mut (node, ref mut edge)) = calls.last_mut() {
            if let Some(&next) = edges[node].get(*edge) {
                tick();
                *edge += 1;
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
                    low[node] = low[node].min(reached);
                }
                continue;
            }
            calls.pop();
            if let Some(&(caller, _)) = calls.last() {
                low[caller] = low[caller].min(low[node]);
            }
            if Some(low[node]) == index[node] {
                let component = sizes.len();
                let mut size = 0;
                while let Some(member) = stack.pop() {
                    on_stack[member] = false;
                    of[member] = component;
                    size += 1;
                    if member == node {
                        break;
                    }
                }
                sizes.push(size);
            }
        }
    }
    Components { of, sizes }
}

/// Counts one step of the search for [`acyclic`]: one edge or move looked
/// at. Only test builds count, and only within [`within_steps`].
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

/// Runs `run` with the search for [`acyclic`] on the current thread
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
