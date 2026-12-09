//! What happens next to runs: which event starts which run, and what
//! follows each stage, decided from values alone, the clock among them.

mod advance;
mod dispatch;
mod ended;
mod reason;
mod stop;
#[cfg(test)]
mod tests;
mod wait;

use std::collections::BTreeMap;
use std::num::NonZeroU32;

pub use advance::{
    Advance, Happened, Kept, Mismatch, Moved, Stood, Waited, advance, at_restart, waited, waits_for,
};
pub use dispatch::{
    Dispatched, Dispatching, HeldBack, Hold, Holder, ItemObserved, LastTimes, Ready, ScheduleKey,
    Start, Waits, Why, dispatch, first_entry, holder,
};
pub use ended::let_go;
pub use reason::{ChecksLack, FailReason, MergeLack, OutputFailed};
pub use stop::{HeldRead, stopped};
pub use wait::WaitRead;

use crate::domain::{Number, Timestamp};
use crate::git::CommitId;
use crate::pipeline::{Arrival, Outcome, Pipeline, StageName};
use crate::runs::RunId;
use crate::store::events::EventFacts;
use crate::store::json::EventJson;

/// Something that happened in the store, or a time of a schedule, as a
/// run's start reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub json: EventJson,
    /// The issue or pull request that it is about; `None` for a time of a
    /// schedule, and a workflow run that the store links to no one pull
    /// request.
    pub item: Option<Number>,
    /// For a time of a schedule, the entry of `on`, from 1, whose schedule
    /// it is; `None` for an event of the store.
    pub schedule: Option<NonZeroU32>,
    pub at: Timestamp,
    pub facts: EventFacts,
}

/// A run, as far as what happens next to it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunState {
    pub id: RunId,
    /// The entry of the pipeline's `on` that started it, from 1.
    pub entry: NonZeroU32,
    pub item: Option<Number>,
    pub pull: Option<Number>,
    /// What it runs: the whole pipeline, or one group of it.
    pub root: Root,
    /// Where it is, or, for a failed run, where it failed.
    pub at: At,
    pub failed: bool,
}

impl RunState {
    /// What the run is on: its item and its pull request, each once.
    pub fn on(&self) -> impl Iterator<Item = Number> + use<> {
        let pull = self.pull.filter(|pull| Some(*pull) != self.item);
        self.item.into_iter().chain(pull)
    }

    /// What the run holds, so that no other run works on it: all that it
    /// is [`on`](Self::on) while it works, or as a failed run about to be
    /// resumed, and nothing while it waits.
    pub fn holds(&self) -> impl Iterator<Item = Number> + use<> {
        let held = if self.waiting() && !self.failed {
            None
        } else {
            Some(self.on())
        };
        held.into_iter().flatten()
    }

    /// Whether the run is in flight at a wait.
    pub fn waiting(&self) -> bool {
        matches!(self.at, At::Waiting { .. })
    }
}

/// Where a run is in its pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum At {
    /// Making the outputs that follow `After`. A run starts here, after its
    /// entry.
    Acting(After),
    /// At an agent stage.
    Working(Position),
    /// At a wait, which fails at `deadline`, about `commit`: the head of the
    /// run's pull request when the run came to the wait.
    Waiting {
        position: Position,
        deadline: Timestamp,
        commit: CommitId,
    },
}

/// What a run's outputs follow: the entry of `on` that started it, or an
/// outcome of a stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum After {
    Entry,
    Outcome {
        position: Position,
        outcome: Outcome,
    },
}

/// What a run runs: the whole pipeline, or one group of it, whose end ends
/// the run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Root {
    Pipeline,
    Group(StageName),
}

/// An agent stage or a wait, in a round of each group around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub stage: StageName,
    pub frames: Frames,
}

impl Position {
    /// Where a run comes to by `arrival` from outside every group: each
    /// group that it enters in its first round.
    pub fn arriving(arrival: &Arrival) -> Position {
        Position {
            stage: arrival.stage().clone(),
            frames: Frames(arrival.enters().iter().map(Frame::first).collect()),
        }
    }

    /// The stage `stage` of `pipeline`, in the groups around it, each in its
    /// first round but for the innermost, in `round`: where a run is, by the
    /// round that its record keeps with its visit to the stage.
    pub fn recorded(stage: StageName, round: NonZeroU32, pipeline: &Pipeline) -> Position {
        let mut frames: Vec<Frame> = pipeline
            .groups_around(&stage)
            .iter()
            .map(Frame::first)
            .collect();
        if let Some(innermost) = frames.last_mut() {
            innermost.round = round;
        }
        Position {
            stage,
            frames: Frames(frames),
        }
    }

    /// The round of the innermost group around the stage; the first outside
    /// every group.
    pub fn round(&self) -> NonZeroU32 {
        self.frames
            .0
            .last()
            .map_or(NonZeroU32::MIN, |frame| frame.round)
    }
}

/// The groups around a stage, outermost first, each in a round.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frames(Vec<Frame>);

impl Frames {
    pub fn new(frames: Vec<Frame>) -> Frames {
        Frames(frames)
    }

    pub fn as_slice(&self) -> &[Frame] {
        &self.0
    }

    /// The same groups, each in its first round.
    #[must_use]
    pub fn first_rounds(&self) -> Frames {
        Frames(
            self.0
                .iter()
                .map(|frame| Frame::first(&frame.group))
                .collect(),
        )
    }

    /// Whether these are the frames of the groups `groups`, outermost
    /// first.
    fn are_of(&self, groups: &[StageName]) -> bool {
        self.0.len() == groups.len()
            && self
                .0
                .iter()
                .zip(groups)
                .all(|(frame, group)| frame.group == *group)
    }
}

/// A group that a run is in, and its round: always the first for a group
/// that is no loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub group: StageName,
    pub round: NonZeroU32,
}

impl Frame {
    /// The group `group` in its first round.
    pub fn first(group: &StageName) -> Frame {
        Frame {
            group: group.clone(),
            round: NonZeroU32::MIN,
        }
    }
}

/// The observed items by number.
pub type Observed = BTreeMap<Number, ItemObserved>;
