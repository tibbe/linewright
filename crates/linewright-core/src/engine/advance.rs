//! A run's next step, from what happened to it.

use crate::domain::Timestamp;
use crate::git::CommitId;
use crate::pipeline::{
    Arrival, Entry, Outcome, Pipeline, Stage, StageName, Transition, WaitFor, WaitStage,
};
use crate::runs::RunId;
use crate::store::RequestFailed;

use super::reason::FailReason;
use super::wait::{Lack, WaitRead, stands};
use super::{After, At, Frame, Frames, Position, Root, RunState};

/// What happened to a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Happened {
    /// The run was recorded, at its entry.
    Started,
    /// Its agent stage ended with a result of this outcome.
    StageEnded(Outcome),
    /// The outputs that it was making are made.
    OutputsMade,
    /// What its wait waited for happened, with this outcome.
    WaitEnded(Outcome),
    /// Its wait's deadline passed, with what the store shows of its pull
    /// request. A wait whose store shows what it waited for ends as it
    /// would have.
    DeadlinePassed(WaitRead),
    /// It could not go on.
    Failed(FailReason),
    /// A person stopped it.
    Stopped,
    /// A person discarded the failed run, or closed its item after it
    /// started.
    Discarded,
    /// A person resumed it.
    Resumed,
    /// Linewright started again while the run was in flight.
    Restarted,
}

/// A run's next step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Advance {
    /// Make the outputs of the result that `after` ended with, then
    /// report [`Happened::OutputsMade`]. A restarted run makes those not
    /// made, and a resumed run those that failed and those that need them.
    Make {
        after: After,
    },
    /// Work at the agent stage, come to by `moved`.
    Work {
        position: Position,
        moved: Moved,
    },
    /// Wait at the wait, come to by `moved`, which fails at `deadline`.
    Wait {
        position: Position,
        deadline: Timestamp,
        moved: Moved,
    },
    /// The run is done, its last groups ended by `moved`.
    Done {
        moved: Moved,
    },
    Fail(FailReason),
    Cancelled,
    /// Remove the failed run's clone: it cannot be resumed.
    Discard,
}

/// How a run moved through its groups to where it comes: it ended the
/// `ends` innermost groups that it was in, then entered `enters`, outermost
/// first. A run that starts a new round of a loop neither ends nor enters
/// the loop.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moved {
    pub ends: usize,
    pub enters: Vec<Frame>,
}

/// What happened does not fit where the run is in `pipeline`, such as a
/// wait's outcome for a run that works, or a stage that the pipeline lacks.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("run {run}: {what}")]
pub struct Mismatch {
    run: RunId,
    what: String,
}

/// The agent stage of `pipeline` where `run` next has a session after
/// `happened` at `now`: `None` where its next step starts no session, being a
/// wait, its end or the outputs of an agent stage's result to make, or where
/// `happened` does not fit where it is.
pub fn next_stage(
    run: &RunState,
    pipeline: &Pipeline,
    happened: Happened,
    now: Timestamp,
) -> Option<StageName> {
    let mut run = run.clone();
    let mut step = advance(&run, pipeline, happened, now).ok()?;
    loop {
        match step {
            Advance::Work { position, .. } => return Some(position.stage),
            Advance::Make { after } => {
                if let After::Outcome { position, .. } = &after
                    && matches!(pipeline.stage(&position.stage), Some(Stage::Agent(_)))
                {
                    return None;
                }
                run.at = At::Acting(after);
                run.failed = false;
                step = advance(&run, pipeline, Happened::OutputsMade, now).ok()?;
            }
            Advance::Wait { .. }
            | Advance::Done { .. }
            | Advance::Fail(_)
            | Advance::Cancelled
            | Advance::Discard => return None,
        }
    }
}

/// The agent stage of `pipeline` where a run of its entry `entry` of `on`,
/// from 1, first has a session: `None` where it first comes to a wait, or
/// `pipeline` has no such entry.
pub fn entry_stage(pipeline: &Pipeline, entry: std::num::NonZeroU32) -> Option<StageName> {
    let then = pipeline
        .on()
        .get(usize::try_from(entry.get() - 1).ok()?)?
        .then();
    let stage = pipeline.entering(then)?.stage();
    matches!(pipeline.stage(stage), Some(Stage::Agent(_))).then(|| stage.clone())
}

/// The next step of `run`, by its pipeline, after `happened` at `now`.
///
/// # Errors
///
/// A [`Mismatch`] where `happened` does not fit where `run` is.
pub fn advance(
    run: &RunState,
    pipeline: &Pipeline,
    happened: Happened,
    now: Timestamp,
) -> Result<Advance, Mismatch> {
    let walk = Walk { run, pipeline, now };
    if run.failed {
        return match happened {
            Happened::Discarded => Ok(Advance::Discard),
            Happened::Resumed => walk.resume(),
            other @ (Happened::Started
            | Happened::Stopped
            | Happened::StageEnded(_)
            | Happened::OutputsMade
            | Happened::WaitEnded(_)
            | Happened::DeadlinePassed(_)
            | Happened::Failed(_)
            | Happened::Restarted) => Err(walk.mismatch(format!("{other:?} to a failed run"))),
        };
    }
    match (happened, &run.at) {
        (Happened::Started, At::Acting(After::Entry)) => walk.entry_outputs(),
        (Happened::StageEnded(outcome), At::Working(position)) => {
            let Stage::Agent(_) = walk.stage(&position.stage)? else {
                return Err(walk.mismatch(format!("`{}` is no agent stage", position.stage)));
            };
            walk.act_on(position.clone(), outcome)
        }
        (Happened::WaitEnded(outcome), At::Waiting { position, .. }) => {
            walk.wait(position)?;
            walk.act_on(position.clone(), outcome)
        }
        (Happened::OutputsMade, At::Acting(after)) => walk.after_outputs(after),
        (
            Happened::DeadlinePassed(read),
            At::Waiting {
                position, commit, ..
            },
        ) => {
            let wait = walk.wait(position)?;
            match walk.stands_by(wait, commit, &read)? {
                Ok(outcome) => walk.act_on(position.clone(), outcome),
                Err(lack) => Ok(Advance::Fail(past_deadline(wait, lack))),
            }
        }
        (Happened::Restarted, _) => walk.restart(),
        (Happened::Failed(reason), _) => Ok(Advance::Fail(reason)),
        (Happened::Stopped, _) => Ok(Advance::Cancelled),
        (other, at) => Err(walk.mismatch(format!("{other:?} to a run at {at:?}"))),
    }
}

/// Where `run` comes to at `position` from outside every group, entering
/// each group around its stage in the round that `position` gives: work at
/// an agent stage, or a wait, at `now`.
///
/// # Errors
///
/// A [`Mismatch`] where `position` names no agent stage or wait of
/// `pipeline`, or groups other than those around its stage.
pub fn come_to(
    run: &RunState,
    pipeline: &Pipeline,
    position: Position,
    now: Timestamp,
) -> Result<Advance, Mismatch> {
    let walk = Walk { run, pipeline, now };
    in_its_groups(pipeline, &position).map_err(|what| walk.mismatch(what))?;
    let moved = Moved {
        ends: 0,
        enters: position.frames.as_slice().to_vec(),
    };
    match walk.stage(&position.stage)? {
        Stage::Agent(_) => Ok(Advance::Work { position, moved }),
        Stage::Wait(wait) => Ok(walk.wait_at(position, moved, wait)),
        Stage::Group(_) => Err(walk.mismatch(format!("`{}` is a group", position.stage))),
    }
}

/// Where a waiting run's wait stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waited {
    /// It ended with this outcome.
    Ended(Outcome),
    /// It goes on.
    Waits,
    /// It passed its deadline, which fails the run.
    Failed(FailReason),
}

/// Where the wait of `run`, a run at a wait of `pipeline`, stands at `now`,
/// by what the store shows of its pull request, `read`: ended once the
/// store shows what it waits for at its commit, else failed once its
/// deadline has passed. A read that failed is as a failed poll before the
/// deadline, and fails the run past it.
///
/// # Errors
///
/// A [`Mismatch`] where `run` is not at a wait of `pipeline`, or `read` is
/// not of its wait's kind.
pub fn waited(
    run: &RunState,
    pipeline: &Pipeline,
    read: Result<&WaitRead, &RequestFailed>,
    now: Timestamp,
) -> Result<Waited, Mismatch> {
    let walk = Walk { run, pipeline, now };
    let At::Waiting {
        position,
        deadline,
        commit,
    } = &run.at
    else {
        return Err(walk.mismatch(format!("a wait's end to a run at {:?}", run.at)));
    };
    let wait = walk.wait(position)?;
    let read = match read {
        Ok(read) => read,
        Err(_) if now < *deadline => return Ok(Waited::Waits),
        Err(failed) => return Ok(Waited::Failed(failed.into())),
    };
    match walk.stands_by(wait, commit, read)? {
        Ok(outcome) => Ok(Waited::Ended(outcome)),
        Err(_) if now < *deadline => Ok(Waited::Waits),
        Err(lack) => Ok(Waited::Failed(past_deadline(wait, lack))),
    }
}

/// What the wait of `run`, a run at a wait of `pipeline`, waits for, which
/// says what of its pull request to read for [`waited`].
///
/// # Errors
///
/// A [`Mismatch`] where `run` is not at a wait of `pipeline`.
pub fn waits_for(run: &RunState, pipeline: &Pipeline) -> Result<WaitFor, Mismatch> {
    let mismatch = |what: String| Mismatch { run: run.id, what };
    let At::Waiting { position, .. } = &run.at else {
        return Err(mismatch(format!("a wait's read to a run at {:?}", run.at)));
    };
    match pipeline.stage(&position.stage) {
        Some(Stage::Wait(wait)) => Ok(wait.wait()),
        Some(Stage::Agent(_) | Stage::Group(_)) | None => Err(mismatch(format!(
            "`{}` is no wait of the pipeline",
            position.stage
        ))),
    }
}

/// Why a run fails whose wait `wait` passed its deadline lacking `lack`.
fn past_deadline(wait: &WaitStage, lack: Lack) -> FailReason {
    let deadline = wait.deadline();
    match lack {
        Lack::Checks(lack) => FailReason::ChecksDeadline { deadline, lack },
        Lack::Merge(lack) => FailReason::MergeDeadline { deadline, lack },
    }
}

/// The last stage that a run in flight came to, as its record keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub position: Position,
    /// When the run came to it.
    pub since: Timestamp,
    pub stood: Stood,
}

/// How a run stood at the last stage that it came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stood {
    /// Working at an agent stage, its result not yet accepted.
    Working,
    /// Waiting at a wait about this commit, which has not ended.
    Waiting(CommitId),
    /// At an agent stage whose result was accepted with this outcome, whose
    /// outputs follow it.
    Accepted(Outcome),
    /// At a wait that ended with this outcome, whose outputs follow it.
    WaitEnded(Outcome),
}

/// Where the run `run` was when Linewright stopped, by `pipeline`, from
/// `kept`, the last stage that it came to, `None` before its first: at its
/// entry's outputs before its first stage, at a stage's outcome's outputs
/// once the stage's result was accepted or its wait ended, at a wait about
/// the kept commit until its deadline, counted from when the run came to
/// it, and else working at its stage.
///
/// # Errors
///
/// A [`Mismatch`] where `kept` names no stage of `pipeline`, or a wait as an
/// agent stage, or an agent stage as a wait, or groups other than those
/// around its stage.
pub fn at_restart(run: RunId, kept: Option<&Kept>, pipeline: &Pipeline) -> Result<At, Mismatch> {
    let Some(kept) = kept else {
        return Ok(At::Acting(After::Entry));
    };
    let mismatch = |what: String| Mismatch { run, what };
    let position = kept.position.clone();
    let stage = pipeline.stage(&position.stage);
    if stage.is_some() {
        in_its_groups(pipeline, &position).map_err(mismatch)?;
    }
    match (stage, &kept.stood) {
        (Some(Stage::Wait(_)), Stood::WaitEnded(outcome))
        | (Some(Stage::Agent(_)), Stood::Accepted(outcome)) => Ok(At::Acting(After::Outcome {
            position,
            outcome: outcome.clone(),
        })),
        (Some(Stage::Wait(wait)), Stood::Waiting(commit)) => Ok(At::Waiting {
            deadline: deadline_after(kept.since, wait),
            position,
            commit: commit.clone(),
        }),
        (Some(Stage::Agent(_)), Stood::Working) => Ok(At::Working(position)),
        (None, ..) => Err(mismatch(format!(
            "the pipeline has no stage `{}`",
            position.stage
        ))),
        (Some(_), ..) => Err(mismatch(format!(
            "`{}` is not the kind of stage that the record keeps",
            position.stage
        ))),
    }
}

/// Whether `position` is in the groups around its stage in `pipeline`: else
/// the words of the mismatch.
fn in_its_groups(pipeline: &Pipeline, position: &Position) -> Result<(), String> {
    if position
        .frames
        .are_of(pipeline.groups_around(&position.stage))
    {
        Ok(())
    } else {
        Err(format!(
            "`{}` is not in the groups {:?}",
            position.stage, position.frames
        ))
    }
}

/// When the wait `wait` that a run came to at `since` passes its deadline.
fn deadline_after(since: Timestamp, wait: &WaitStage) -> Timestamp {
    chrono::TimeDelta::from_std(wait.deadline())
        .ok()
        .and_then(|deadline| since.checked_add_signed(deadline))
        .unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC)
}

struct Walk<'a> {
    run: &'a RunState,
    pipeline: &'a Pipeline,
    now: Timestamp,
}

impl<'a> Walk<'a> {
    fn mismatch(&self, what: String) -> Mismatch {
        Mismatch {
            run: self.run.id,
            what,
        }
    }

    /// A run at its start: no outputs, before the stage of its entry.
    fn entry_outputs(&self) -> Result<Advance, Mismatch> {
        self.entry()?;
        Ok(Advance::Make {
            after: After::Entry,
        })
    }

    /// Where `outcome` of the agent stage or the wait at `position` leads.
    fn follow(&self, position: &Position, outcome: &Outcome) -> Result<&'a Transition, Mismatch> {
        self.pipeline
            .follow(&position.stage, outcome)
            .ok_or_else(|| {
                self.mismatch(format!(
                    "`{}` is no agent stage or wait with the outcome `{outcome}`",
                    position.stage
                ))
            })
    }

    /// Where the entry that started the run arrives.
    fn entry(&self) -> Result<&'a Arrival, Mismatch> {
        let then = usize::try_from(self.run.entry.get() - 1)
            .ok()
            .and_then(|i| self.pipeline.on().get(i))
            .map(Entry::then)
            .ok_or_else(|| {
                self.mismatch(format!("the pipeline has no entry {}", self.run.entry))
            })?;
        self.pipeline
            .entering(then)
            .ok_or_else(|| self.mismatch(format!("the pipeline has no stage `{then}`")))
    }

    fn stage(&self, name: &StageName) -> Result<&'a Stage, Mismatch> {
        self.pipeline
            .stage(name)
            .ok_or_else(|| self.mismatch(format!("the pipeline has no stage `{name}`")))
    }

    /// Where `wait`, about `commit`, stands by `read`: a mismatch where
    /// `read` is of another kind of wait.
    fn stands_by(
        &self,
        wait: &WaitStage,
        commit: &CommitId,
        read: &WaitRead,
    ) -> Result<Result<Outcome, Lack>, Mismatch> {
        stands(wait.wait(), commit, read).ok_or_else(|| {
            self.mismatch(format!(
                "a read for `{}` to a wait for `{}`",
                read.wait(),
                wait.wait()
            ))
        })
    }

    fn wait(&self, position: &Position) -> Result<&'a WaitStage, Mismatch> {
        match self.stage(&position.stage)? {
            Stage::Wait(wait) => Ok(wait),
            Stage::Agent(_) | Stage::Group(_) => {
                Err(self.mismatch(format!("`{}` is no wait", position.stage)))
            }
        }
    }

    /// The frames of the run at `position`: those of the groups around its
    /// stage.
    fn frames(&self, position: &Position) -> Result<Vec<Frame>, Mismatch> {
        in_its_groups(self.pipeline, position).map_err(|what| self.mismatch(what))?;
        Ok(position.frames.as_slice().to_vec())
    }

    fn act_on(&self, position: Position, outcome: Outcome) -> Result<Advance, Mismatch> {
        self.follow(&position, &outcome)?;
        self.frames(&position)?;
        Ok(Advance::Make {
            after: After::Outcome { position, outcome },
        })
    }

    fn after_outputs(&self, after: &After) -> Result<Advance, Mismatch> {
        match after {
            After::Entry => self.arrive(Vec::new(), Moved::default(), self.entry()?),
            After::Outcome { position, outcome } => {
                let transition = self.follow(position, outcome)?;
                let mut frames = self.frames(position)?;
                let ends = transition.ends();
                if let Root::Group(root) = &self.run.root
                    && let Some(at) = ends.iter().position(|ended| ended == root)
                {
                    return Ok(Advance::Done {
                        moved: Moved {
                            ends: at + 1,
                            enters: Vec::new(),
                        },
                    });
                }
                let left = frames.len().checked_sub(ends.len()).ok_or_else(|| {
                    self.mismatch(format!(
                        "`{}` ends more groups than it is in",
                        position.stage
                    ))
                })?;
                frames.truncate(left);
                let moved = Moved {
                    ends: ends.len(),
                    enters: Vec::new(),
                };
                match transition.to() {
                    None => Ok(Advance::Done { moved }),
                    Some(arrival) => self.arrive(frames, moved, arrival),
                }
            }
        }
    }

    /// Where the run comes to by `arrival`, from the groups `frames`, having
    /// ended the groups of `moved`: a new round of a loop where it starts
    /// one, past which the run fails.
    fn arrive(
        &self,
        mut frames: Vec<Frame>,
        mut moved: Moved,
        arrival: &Arrival,
    ) -> Result<Advance, Mismatch> {
        if let Some(group) = arrival.new_round_of() {
            let rounds = match self.stage(group)? {
                Stage::Group(found) => found.rounds(),
                Stage::Agent(_) | Stage::Wait(_) => None,
            }
            .ok_or_else(|| self.mismatch(format!("`{group}` is no loop")))?;
            let frame = frames
                .last_mut()
                .filter(|frame| frame.group == *group)
                .ok_or_else(|| self.mismatch(format!("the run is not in the loop `{group}`")))?;
            match frame.round.checked_add(1).filter(|next| *next <= rounds) {
                Some(next) => frame.round = next,
                None => {
                    return Ok(Advance::Fail(FailReason::OutOfRounds {
                        name: group.clone(),
                        rounds,
                    }));
                }
            }
        }
        moved.enters = arrival.enters().iter().map(Frame::first).collect();
        frames.extend(moved.enters.iter().cloned());
        let position = Position {
            stage: arrival.stage().clone(),
            frames: Frames(frames),
        };
        match self.stage(&position.stage)? {
            Stage::Agent(_) => Ok(Advance::Work { position, moved }),
            Stage::Wait(wait) => Ok(self.wait_at(position, moved, wait)),
            Stage::Group(_) => Err(self.mismatch(format!("`{}` is a group", position.stage))),
        }
    }

    fn wait_at(&self, position: Position, moved: Moved, wait: &WaitStage) -> Advance {
        if self.run.pull.is_none() {
            return Advance::Fail(FailReason::NoPull {
                name: position.stage.to_string(),
            });
        }
        Advance::Wait {
            position,
            deadline: deadline_after(self.now, wait),
            moved,
        }
    }

    /// A run in flight, gone on with after a restart where it was: its
    /// outputs made again, which makes those not made, its agent stage
    /// worked again, and its wait waited out to the same deadline.
    fn restart(&self) -> Result<Advance, Mismatch> {
        match &self.run.at {
            At::Acting(After::Entry) => self.entry_outputs(),
            At::Acting(After::Outcome { position, outcome }) => {
                self.act_on(position.clone(), outcome.clone())
            }
            At::Working(position) => Ok(Advance::Work {
                position: position.clone(),
                moved: Moved::default(),
            }),
            At::Waiting {
                position, deadline, ..
            } => {
                self.wait(position)?;
                Ok(Advance::Wait {
                    position: position.clone(),
                    deadline: *deadline,
                    moved: Moved::default(),
                })
            }
        }
    }

    /// A failed run, resumed at the stage where it failed, in the same
    /// groups, each loop's rounds counted again from the first.
    fn resume(&self) -> Result<Advance, Mismatch> {
        let again = |position: &Position| Position {
            stage: position.stage.clone(),
            frames: position.frames.first_rounds(),
        };
        match &self.run.at {
            At::Acting(After::Entry) => self.entry_outputs(),
            At::Acting(After::Outcome { position, outcome }) => {
                self.act_on(again(position), outcome.clone())
            }
            At::Working(position) => Ok(Advance::Work {
                position: again(position),
                moved: Moved::default(),
            }),
            At::Waiting { position, .. } => {
                let wait = self.wait(position)?;
                Ok(self.wait_at(again(position), Moved::default(), wait))
            }
        }
    }
}
