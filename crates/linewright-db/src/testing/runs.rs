use std::collections::BTreeMap;
use std::num::NonZeroU32;

use chrono::TimeDelta;

use crate::runs::{
    AtStart, Begin, Layers, Ran, Recorded, RunId, Runs, SessionEntry, StartedItem, State,
};
use linewright_core::cost::SessionCost;
use linewright_core::domain::Number;
use linewright_core::testing::at;
use linewright_core::work_settings::Effort;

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
pub use linewright_core::testing::{labeled, open_item};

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
        entry_key: None,
        started_by: labeled("ready-for-agent"),
        item: item.map(|item| StartedItem {
            number: Number(item),
            at_start: AtStart::Open,
        }),
        pull: None,
        branch: item.map(|item| format!("linewright/{item}")),
        files,
        operator_env: linewright_core::session_env::OperatorEnv::default(),
        at: at(start),
    })
    .await
    .unwrap_or_else(|e| panic!("beginning a run: {e:#}"))
}

pub fn ran(model: &str, reported_model: Option<&str>, effort: Option<Effort>) -> Ran {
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
pub fn operator_env(pass: &[&str], mode: &str) -> linewright_core::session_env::OperatorEnv {
    use linewright_core::session_env::{OperatorEnv, PassEnv, SetEnv};
    OperatorEnv::new(
        PassEnv::new(pass.iter().map(ToString::to_string))
            .unwrap_or_else(|e| panic!("the operator's `session-pass-env`: {e}")),
        SetEnv::new(
            [("MODE".to_owned(), mode.to_owned())],
            &linewright_core::testing::programs(),
        )
        .unwrap_or_else(|e| panic!("the operator's `session-env`: {e}")),
    )
}

/// Where a run is at the stage `stage`, outside every group.
pub fn at_top(stage: &str) -> linewright_core::engine::Position {
    linewright_core::engine::Position {
        stage: linewright_core::pipeline::StageName::new(stage)
            .unwrap_or_else(|| panic!("`{stage}` is no stage's name")),
        frames: linewright_core::engine::Frames::default(),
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
    at: linewright_core::domain::Timestamp,
) -> anyhow::Result<linewright_core::runs::Visit> {
    let moved = linewright_core::engine::Moved::default();
    Ok(runs.arrive(run, &moved, &at_top(stage), at).await?.visit)
}

/// The group named `group`.
fn group_name(group: &str) -> linewright_core::pipeline::StageName {
    linewright_core::pipeline::StageName::new(group)
        .unwrap_or_else(|| panic!("`{group}` is no group's name"))
}

/// Where a run is at the stage `stage`, inside `groups`, outermost first,
/// each with its round.
pub fn in_groups(stage: &str, groups: &[(&str, u32)]) -> linewright_core::engine::Position {
    linewright_core::engine::Position {
        frames: linewright_core::engine::Frames::new(
            groups
                .iter()
                .map(|(group, round)| linewright_core::engine::Frame {
                    group: group_name(group),
                    round: NonZeroU32::new(*round).unwrap_or_else(|| panic!("{round} is no round")),
                })
                .collect(),
        ),
        ..at_top(stage)
    }
}

/// A move that ends the `ends` innermost groups the run is in, then enters
/// `enters`, outermost first, each in its first round.
pub fn moving(ends: usize, enters: &[&str]) -> linewright_core::engine::Moved {
    linewright_core::engine::Moved {
        ends,
        enters: enters
            .iter()
            .map(|group| linewright_core::engine::Frame::first(&group_name(group)))
            .collect(),
    }
}
