use std::collections::BTreeMap;
use std::num::NonZeroU32;

use chrono::TimeDelta;

use crate::domain::Number;
use crate::runs::{
    AtStart, Begin, Layers, Ran, Recorded, RunId, Runs, SessionEntry, SessionKept, StartedBy,
    StartedItem, State,
};
use crate::testing::at;
use crate::work_settings::Effort;

/// The run `id` that started at `start` and ended done a minute later,
/// having started `sessions`.
pub fn ended_done(id: u64, start: &str, sessions: Vec<SessionEntry>) -> Recorded {
    let mut recorded = Recorded::new(
        RunId::new(id).unwrap(),
        at(start),
        State::Done {
            at: at(start) + TimeDelta::minutes(1),
        },
    );
    recorded.sessions = sessions;
    recorded
}

/// What started a run in a test: `issue_labeled` with `label`, which the
/// first entry of `on` fitted.
pub fn labeled(label: &str) -> StartedBy {
    StartedBy {
        event: serde_json::json!({"event": "issue_labeled", "label": label, "actor": "alice"}),
        entry: NonZeroU32::MIN,
    }
}

/// Begins a run on `item` in `runs` at `start`, started by
/// [`labeled`] `ready-for-agent`, from a pipeline of one file, and gives its
/// ID.
pub async fn begun(runs: &Runs, item: Option<u64>, start: &str) -> RunId {
    let files = runs
        .keep_files(&BTreeMap::from([(
            "pipeline.yaml".to_owned(),
            "stages: {}\n".to_owned(),
        )]))
        .await
        .unwrap_or_else(|e| panic!("keeping the run's files: {e:#}"));
    runs.begin(&Begin {
        started_by: labeled("ready-for-agent"),
        item: item.map(|item| StartedItem {
            number: Number(item),
            at_start: AtStart::Open,
        }),
        pull: None,
        branch: item.map(|item| format!("linewright/{item}")),
        files,
        operator_env: crate::session_env::SessionEnv::default(),
        at: at(start),
    })
    .await
    .unwrap_or_else(|e| panic!("beginning a run: {e:#}"))
}

pub fn ran(model: Option<&str>, reported_model: Option<&str>, effort: Option<Effort>) -> Ran {
    Ran {
        model: model.map(str::to_string),
        reported_model: reported_model.map(str::to_string),
        effort,
        layers: Layers {
            settings: BTreeMap::new(),
            briefs: BTreeMap::new(),
        },
    }
}

pub fn session(n: usize, ran: Option<Ran>) -> SessionEntry {
    SessionEntry {
        dir: format!("sessions/1/{n}").into(),
        worker: None,
        kept: ran.map(|ran| SessionKept { ran, cost: None }),
    }
}

/// The operator's settings that pass the variables `pass` names and set
/// `MODE` to `mode`.
pub fn operator_env(pass: &[&str], mode: &str) -> crate::session_env::SessionEnv {
    use crate::session_env::{PassEnv, SessionEnv, SetEnv};
    let harness = crate::harness::Variables {
        credentials: &[],
        headers: &[],
        settings: &[],
    };
    SessionEnv::new(
        PassEnv::new(pass.iter().map(ToString::to_string))
            .unwrap_or_else(|e| panic!("the operator's `session-pass-env`: {e}")),
        SetEnv::new([("MODE".to_owned(), mode.to_owned())], &harness)
            .unwrap_or_else(|e| panic!("the operator's `session-env`: {e}")),
    )
}
