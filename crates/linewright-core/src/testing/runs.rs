use std::collections::BTreeMap;
use std::num::NonZeroU32;

use chrono::TimeDelta;

use crate::cost::SessionCost;
use crate::domain::Number;
use crate::runs::{
    AtStart, Begin, Layers, Ran, Recorded, RunId, Runs, SessionEntry, StartedBy, StartedItem, State,
};
use crate::testing::at;
use crate::work_settings::Effort;

/// The run `id` that started at `start` and ended done a minute later,
/// having started `sessions`.
pub fn ended_done(id: u64, start: &str, sessions: Vec<SessionEntry>) -> Recorded {
    let mut recorded = Recorded::new(
        RunId::new(id).unwrap(),
        labeled("ready-for-agent"),
        at(start),
        State::Done {
            at: at(start) + TimeDelta::minutes(1),
        },
    );
    recorded.sessions = sessions;
    recorded
}

/// The item #`number`, open as a run started on it.
pub fn open_item(number: u64) -> StartedItem {
    StartedItem {
        number: Number(number),
        at_start: AtStart::Open,
    }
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
        operator_env: crate::session_env::OperatorEnv::default(),
        at: at(start),
    })
    .await
    .unwrap_or_else(|e| panic!("beginning a run: {e:#}"))
}

pub fn ran(model: &str, reported_model: Option<&str>, effort: Effort) -> Ran {
    Ran {
        model: model.to_owned(),
        reported_model: reported_model.map(str::to_string),
        effort,
        layers: Layers {
            settings: BTreeMap::new(),
            briefs: BTreeMap::new(),
        },
    }
}

/// The `n`th session of a run, of `worker`, which ran with `ran` and kept
/// no figures of its cost.
pub fn session(n: usize, worker: &str, ran: Ran) -> SessionEntry {
    SessionEntry {
        dir: format!("sessions/1/{n}").into(),
        worker: worker.to_owned(),
        ran,
        cost: SessionCost::default(),
    }
}

/// The operator's settings that pass the variables `pass` names and set
/// `MODE` to `mode`.
pub fn operator_env(pass: &[&str], mode: &str) -> crate::session_env::OperatorEnv {
    use crate::session_env::{OperatorEnv, PassEnv, SetEnv};
    let harness = crate::harness::Variables {
        credentials: &[],
        headers: &[],
        settings: &[],
    };
    OperatorEnv::new(
        PassEnv::new(pass.iter().map(ToString::to_string))
            .unwrap_or_else(|e| panic!("the operator's `session-pass-env`: {e}")),
        SetEnv::new([("MODE".to_owned(), mode.to_owned())], &harness)
            .unwrap_or_else(|e| panic!("the operator's `session-env`: {e}")),
    )
}

/// Where a run is at the stage `stage`, outside every group.
pub fn at_top(stage: &str) -> crate::engine::Position {
    crate::engine::Position {
        stage: crate::pipeline::StageName::new(stage)
            .unwrap_or_else(|| panic!("`{stage}` is no stage's name")),
        frames: crate::engine::Frames::default(),
    }
}

/// Records that run `run` came to the agent stage `stage`, outside every
/// group, at `at`, and gives its visit.
///
/// # Errors
///
/// As [`Runs::arrive`].
pub async fn come_to(
    runs: &Runs,
    run: RunId,
    stage: &str,
    at: crate::domain::Timestamp,
) -> anyhow::Result<crate::runs::Visit> {
    let moved = crate::engine::Moved::default();
    Ok(runs.arrive(run, &moved, &at_top(stage), at).await?.visit)
}

/// Records that run `run` came to the wait `stage`, outside every group,
/// about `commit`, at `at`.
///
/// # Errors
///
/// As [`Runs::come_to_wait`].
pub async fn come_to_wait(
    runs: &Runs,
    run: RunId,
    stage: &str,
    commit: &crate::git::CommitId,
    at: crate::domain::Timestamp,
) -> anyhow::Result<crate::runs::CameToWait> {
    let moved = crate::engine::Moved::default();
    runs.come_to_wait(run, &moved, &at_top(stage), commit, at)
        .await
}
