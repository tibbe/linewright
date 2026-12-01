//! Creation Methods: each writes into the fakes the state that a run of an
//! earlier release left.

use serde_json::json;

use super::records::{keep_input, keep_record, recorded_input};
use super::world::World;
use crate::clock::Clock;
use crate::database::time_text;
use crate::domain::Number;

impl World {
    /// Records the run `id` of `stage` on `item`, as a triage, design or
    /// implement run of an earlier release that ended done, with one session
    /// with its transcript, and the input it recorded: `items` and
    /// `branches`, read from the store as it is.
    pub async fn run_recorded(
        &self,
        id: u64,
        item: Number,
        stage: &str,
        items: &[Number],
        branches: &[&str],
    ) {
        let at = self.clock.now();
        let session = format!(
            "sessions/issue-{}/{}-{stage}",
            item.0,
            at.format("%Y%m%dT%H%M%SZ"),
        );
        let dir = self.work_dir.join(&session);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::transcript::OUTPUT),
            "{\"type\":\"scripted\"}\n",
        )
        .unwrap();
        let record = json!({
            "id": id,
            "item": item.0,
            "stage": stage,
            "started_at": time_text(at),
            "ended_at": time_text(at),
            "sessions": [session],
        });
        let input = recorded_input(&self.store, items, branches, at).await;
        keep_record(&self.work_dir, &record).await;
        keep_input(
            &self.work_dir,
            &id.to_string(),
            &serde_json::to_value(input).unwrap(),
        )
        .await;
    }
}
