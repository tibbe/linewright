use std::path::PathBuf;

use super::runs::ended_done;
use crate::domain::Number;
use crate::runs::Recorded;

/// The run `id` on `item`, started at `start` and ended done, with
/// `sessions` sessions in `sessions/ID/N`.
pub fn run(id: u64, item: Option<u64>, start: &str, sessions: usize) -> Recorded {
    let mut run = ended_done(
        id,
        start,
        (0..sessions)
            .map(|n| PathBuf::from(format!("sessions/{id}/{n}")).into())
            .collect(),
    );
    run.item = item.map(Number);
    run
}
