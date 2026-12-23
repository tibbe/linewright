//! Creation Methods: each writes into the fakes, through the back door, the
//! state that a run left, as this release records it.

use serde_json::json;

use super::records::{keep_input, keep_record, keep_stage_input, recorded_input};
use super::world::World;
use linewright_core::clock::Clock;
use linewright_core::domain::Number;
use linewright_db::database::time_text;

impl World {
    /// Records the run `id` on `item`, through its one agent stage `stage`,
    /// that ended done, with one session with its transcript, and the input
    /// it recorded at its start and as its stage started: `items` and
    /// `branches`, read from the store as it is, and its event.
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
            dir.join(linewright_core::transcript::OUTPUT),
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
        let input =
            serde_json::to_value(recorded_input(&self.store, items, branches, at).await).unwrap();
        keep_record(&self.work_dir, &record).await;
        keep_input(&self.work_dir, &id.to_string(), &input).await;
        keep_stage_input(&self.work_dir, &id.to_string(), 1, &input).await;
    }
}
