//! A run's next step, from what happened to it.

use std::num::NonZeroU32;

use crate::domain::Timestamp;
use crate::git::CommitId;
use crate::pipeline::{
    AgentStage, Inner, LoopStage, Outcome, Pipeline, Stage, StageName, Then, WaitFor, WaitStage,
};
use crate::runs::RunId;
use crate::store::RequestFailed;

use super::reason::FailReason;
use super::wait::{Lack, WaitRead, stands};
use super::{After, At, Position, RunState};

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
    /// Work at the agent stage.
    Work(Position),
    /// Wait at the wait, which fails at `deadline`.
    Wait {
        position: Position,
        deadline: Timestamp,
    },
    Done,
    Fail(FailReason),
    Cancelled,
    /// Remove the failed run's clone: it cannot be resumed.
    Discard,
}

/// What happened does not fit where the run is in `pipeline`, such as a
/// wait's outcome for a run that works, or a stage that the pipeline lacks.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("run {run}: {what}")]
pub struct Mismatch {
    run: RunId,
    what: String,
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
            let Located::Agent(..) = walk.locate(&position.stage)? else {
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
    match locate(pipeline, &position.stage) {
        Some(Located::Wait(wait, _)) => Ok(wait.wait()),
        Some(Located::Agent(..) | Located::Loop(_)) | None => Err(mismatch(format!(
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
/// agent stage, or an agent stage as a wait.
pub fn at_restart(run: RunId, kept: Option<&Kept>, pipeline: &Pipeline) -> Result<At, Mismatch> {
    let Some(kept) = kept else {
        return Ok(At::Acting(After::Entry));
    };
    let mismatch = |what: String| Mismatch { run, what };
    let position = kept.position.clone();
    match (locate(pipeline, &position.stage), &kept.stood) {
        (Some(Located::Wait(..)), Stood::WaitEnded(outcome))
        | (Some(Located::Agent(..)), Stood::Accepted(outcome)) => Ok(At::Acting(After::Outcome {
            position,
            outcome: outcome.clone(),
        })),
        (Some(Located::Wait(wait, _)), Stood::Waiting(commit)) => Ok(At::Waiting {
            deadline: deadline_after(kept.since, wait),
            position,
            commit: commit.clone(),
        }),
        (Some(Located::Agent(..)), Stood::Working) => Ok(At::Working(position)),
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

/// When the wait `wait` that a run came to at `since` passes its deadline.
fn deadline_after(since: Timestamp, wait: &WaitStage) -> Timestamp {
    chrono::TimeDelta::from_std(wait.deadline())
        .ok()
        .and_then(|deadline| since.checked_add_signed(deadline))
        .unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC)
}

/// The stage `name` of `pipeline`, loops' own included.
fn locate<'a>(pipeline: &'a Pipeline, name: &StageName) -> Option<Located<'a>> {
    for (top, stage) in pipeline.stages().iter() {
        match stage {
            Stage::Agent(agent) if top == name => return Some(Located::Agent(agent, None)),
            Stage::Wait(wait) if top == name => return Some(Located::Wait(wait, None)),
            Stage::Loop(stage) => {
                let found = Loop { name: top, stage };
                if top == name {
                    return Some(Located::Loop(found));
                }
                match stage.stages().get(name) {
                    Some(Inner::Agent(agent)) => return Some(Located::Agent(agent, Some(found))),
                    Some(Inner::Wait(wait)) => return Some(Located::Wait(wait, Some(found))),
                    None => {}
                }
            }
            Stage::Agent(_) | Stage::Wait(_) => {}
        }
    }
    None
}

/// A stage found by its name, with the loop that it is in.
enum Located<'a> {
    Agent(&'a AgentStage, Option<Loop<'a>>),
    Wait(&'a WaitStage, Option<Loop<'a>>),
    Loop(Loop<'a>),
}

#[derive(Clone, Copy)]
struct Loop<'a> {
    name: &'a StageName,
    stage: &'a LoopStage,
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

    /// What follows `outcome` of the agent stage or the wait at `position`.
    fn follow(&self, position: &Position, outcome: &Outcome) -> Result<&'a Then, Mismatch> {
        let next = match self.locate(&position.stage)? {
            Located::Agent(stage, _) => stage.next(),
            Located::Wait(stage, _) => stage.next(),
            Located::Loop(_) => {
                return Err(self.mismatch(format!("`{}` is a loop", position.stage)));
            }
        };
        next.get(outcome.as_str()).ok_or_else(|| {
            self.mismatch(format!("`{}` has no outcome `{outcome}`", position.stage))
        })
    }

    /// The stage that the entry that started the run starts at.
    fn entry(&self) -> Result<Then, Mismatch> {
        usize::try_from(self.run.entry.get() - 1)
            .ok()
            .and_then(|i| self.pipeline.on().get(i))
            .map(|entry| Then::Stage(entry.then().clone()))
            .ok_or_else(|| self.mismatch(format!("the pipeline has no entry {}", self.run.entry)))
    }

    fn locate(&self, name: &StageName) -> Result<Located<'a>, Mismatch> {
        locate(self.pipeline, name)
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
        match self.locate(&position.stage)? {
            Located::Wait(wait, _) => Ok(wait),
            Located::Agent(..) | Located::Loop(_) => {
                Err(self.mismatch(format!("`{}` is no wait", position.stage)))
            }
        }
    }

    /// The loop that the stage at `position` is in.
    fn scope(&self, position: &Position) -> Result<Option<Loop<'a>>, Mismatch> {
        match self.locate(&position.stage)? {
            Located::Agent(_, scope) | Located::Wait(_, scope) => Ok(scope),
            Located::Loop(_) => Err(self.mismatch(format!("`{}` is a loop", position.stage))),
        }
    }

    fn act_on(&self, position: Position, outcome: Outcome) -> Result<Advance, Mismatch> {
        self.follow(&position, &outcome)?;
        Ok(Advance::Make {
            after: After::Outcome { position, outcome },
        })
    }

    fn after_outputs(&self, after: &After) -> Result<Advance, Mismatch> {
        match after {
            After::Entry => self.then(None, &self.entry()?),
            After::Outcome { position, outcome } => {
                let then = self.follow(position, outcome)?;
                let scope = self.scope(position)?.map(|found| (found, position.round));
                self.then(scope, then)
            }
        }
    }

    /// What follows `then`, from a place in `scope`: a loop in a round, or
    /// outside any loop.
    fn then(
        &self,
        scope: Option<(Loop<'a>, NonZeroU32)>,
        then: &Then,
    ) -> Result<Advance, Mismatch> {
        match (scope, then) {
            (None, Then::End) => Ok(Advance::Done),
            (Some((found, _)), Then::End) => self.then(None, found.stage.then()),
            (None, Then::Stage(name)) => match self.locate(name)? {
                Located::Loop(found) => Ok(self.enter(found.stage.start(), NonZeroU32::MIN)?),
                Located::Agent(..) | Located::Wait(..) => self.enter(name, NonZeroU32::MIN),
            },
            (Some((found, round)), Then::Stage(name)) => {
                if name != found.stage.start() {
                    return self.enter(name, round);
                }
                match round
                    .checked_add(1)
                    .filter(|next| *next <= found.stage.rounds())
                {
                    Some(next) => self.enter(name, next),
                    None => Ok(Advance::Fail(FailReason::OutOfRounds {
                        name: found.name.clone(),
                        rounds: found.stage.rounds(),
                    })),
                }
            }
        }
    }

    /// Coming to the agent stage or the wait `name` in `round`.
    fn enter(&self, name: &StageName, round: NonZeroU32) -> Result<Advance, Mismatch> {
        let position = Position {
            stage: name.clone(),
            round,
        };
        match self.locate(name)? {
            Located::Agent(..) => Ok(Advance::Work(position)),
            Located::Wait(wait, _) => Ok(self.wait_at(position, wait)),
            Located::Loop(_) => Err(self.mismatch(format!("`{name}` is a loop in a loop"))),
        }
    }

    fn wait_at(&self, position: Position, wait: &WaitStage) -> Advance {
        if self.run.pull.is_none() {
            return Advance::Fail(FailReason::NoPull {
                name: position.stage.to_string(),
            });
        }
        Advance::Wait {
            position,
            deadline: deadline_after(self.now, wait),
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
            At::Working(position) => Ok(Advance::Work(position.clone())),
            At::Waiting {
                position, deadline, ..
            } => {
                self.wait(position)?;
                Ok(Advance::Wait {
                    position: position.clone(),
                    deadline: *deadline,
                })
            }
        }
    }

    /// A failed run, resumed at the stage where it failed, its loop's
    /// rounds counted again from that stage's.
    fn resume(&self) -> Result<Advance, Mismatch> {
        let again = |position: &Position| Position::first(position.stage.clone());
        match &self.run.at {
            At::Acting(After::Entry) => self.entry_outputs(),
            At::Acting(After::Outcome { position, outcome }) => {
                self.act_on(again(position), outcome.clone())
            }
            At::Working(position) => Ok(Advance::Work(again(position))),
            At::Waiting { position, .. } => {
                let wait = self.wait(position)?;
                Ok(self.wait_at(again(position), wait))
            }
        }
    }
}
