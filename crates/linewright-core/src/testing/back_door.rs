//! Creation Methods: each writes into the fakes the state that a run of an
//! earlier release left.

use serde_json::json;

use super::records::{keep_input, keep_record, recorded_input};
use super::world::World;
use crate::clock::Clock;
use crate::database::time_text;
use crate::domain::Number;
use crate::runs::{RunId, RunOf};
use crate::stage::WorkKind;

impl World {
    /// Records the run `run`, such as `3/triage-1`, as a triage, design or
    /// implement run of an earlier release that ended done, with one session
    /// with its transcript, and the input it recorded: `items` and
    /// `branches`, read from the store as it is.
    pub async fn run_recorded(&self, run: &str, items: &[Number], branches: &[&str]) {
        let id: RunId = run.parse().unwrap_or_else(|e| panic!("the run {run}: {e}"));
        let RunOf::Work {
            item,
            stage: stage @ (WorkKind::Triage | WorkKind::Design | WorkKind::Implement),
        } = id.of
        else {
            panic!("only a triage, design or implement run records its input");
        };
        let at = self.clock.now();
        let session = format!(
            "sessions/issue-{}/{}-{}",
            item.0,
            at.format("%Y%m%dT%H%M%SZ"),
            stage.name()
        );
        let dir = self.work_dir.join(&session);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(crate::transcript::OUTPUT),
            "{\"type\":\"scripted\"}\n",
        )
        .unwrap();
        let record = json!({
            "item": item.0,
            "stage": stage.name(),
            "n": id.n,
            "started_at": time_text(at),
            "end": {"at": time_text(at), "ending": "done"},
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
