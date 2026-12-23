use std::path::PathBuf;

use crate::runs::{Recorded, SessionEntry};
use linewright_core::cost::SessionCost;
use linewright_core::work_settings::Effort;
use linewright_db::testing::runs::{ended_done, open_item, ran};

/// The run `id` on `item`, started at `start` and ended done, with
/// `sessions` sessions of the worker `worker` in `sessions/ID/N`.
pub fn run(id: u64, item: Option<u64>, start: &str, sessions: usize) -> Recorded {
    let mut run = ended_done(
        id,
        start,
        (0..sessions)
            .map(|n| SessionEntry {
                dir: PathBuf::from(format!("sessions/{id}/{n}")),
                worker: "worker".to_owned(),
                ran: ran("claude-opus-5-5", None, Some(Effort::High)),
                cost: SessionCost::default(),
            })
            .collect(),
    );
    run.item = item.map(open_item);
    run
}
