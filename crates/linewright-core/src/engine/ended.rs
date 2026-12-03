//! What a run that ended lets go of.

use crate::domain::Number;
use crate::runs::RunId;

use super::RunState;

/// The items of `on`, what the run `ended` was on, that no run of `runs`,
/// the runs in flight, other than `ended` is on: those that Linewright is
/// unassigned from as `ended` ends.
pub fn let_go(
    runs: &[RunState],
    ended: RunId,
    on: impl IntoIterator<Item = Number>,
) -> Vec<Number> {
    on.into_iter()
        .filter(|item| {
            !runs
                .iter()
                .any(|run| run.id != ended && run.on().any(|n| n == *item))
        })
        .collect()
}
