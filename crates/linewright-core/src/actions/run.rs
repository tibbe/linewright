//! The action that shows a run, and what it shows: the model that the page
//! renders its heading from and the tool returns.

use std::num::NonZeroU32;

use anyhow::Result;
use schemars::JsonSchema;
use serde::Serialize;

use crate::access::{Permit, Read};
use crate::api::Sources;
use crate::domain::{Number, Timestamp};
use crate::logs;

use crate::runs::{Outcome, Output, Ran, Recorded, RunId, StageVisit, StartedBy};
use crate::transcript::lines::{self, Stamped, Verbosity};
use crate::transcript::{Session, Working};

/// A run as its screen shows it, with the names `runs` and `logs` give the
/// same facts: its heading, its sessions with their settings, and its
/// transcripts' entries.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct RunScreen {
    #[serde(flatten)]
    pub heading: RunHeading,
    /// The sessions it shows, in order.
    pub sessions: Vec<SessionScreen>,
    /// The entries of its transcripts, in order.
    pub entries: Vec<EntryScreen>,
}

/// An entry of a run's transcripts, as Run shows it, by the names `logs
/// --json` gives its facts.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct EntryScreen {
    /// Its own, as the transcript grows: what `before` names.
    pub id: String,
    #[serde(flatten)]
    pub line: Stamped,
}

/// A run's heading, as `runs` lists the run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct RunHeading {
    pub id: RunId,
    /// Its item; `None` for a run without one.
    pub item: Option<Number>,
    /// Its pull request.
    pub pull: Option<Number>,
    /// The stage it is at, or that it was last at.
    pub stage: Option<String>,
    /// What started it, for a run without an item: the event's name, such
    /// as `cron_fired` or `workflow_run_completed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    pub started_at: Timestamp,
    /// From its start to its end, waits included, or so far; `None` for a
    /// run that ended at no known time.
    pub duration_seconds: Option<i64>,
    pub outcome: Outcome,
    /// Whether the failed run was discarded.
    pub discarded: bool,
    /// Why it failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Whether it ended without starting a session, which its sessions
    /// say.
    #[serde(skip)]
    pub started_no_session: bool,
}

/// A run's heading, with each time that it came to an agent stage or a
/// wait, in order: what Run shows above its transcripts.
#[derive(Clone, Debug, PartialEq)]
pub struct RunOutline {
    pub heading: RunHeading,
    pub stages: Vec<StageScreen>,
    /// For a failed run, the run in flight that holds its item or its pull
    /// request, if one does.
    pub held_by: Option<RunId>,
    /// Whether the record keeps what the run goes on from: what started it
    /// and its files.
    pub goes_on_from: bool,
}

impl RunOutline {
    /// Whether a person can resume it: it failed, was not discarded, and
    /// no other run holds what it held.
    pub fn resumable(&self) -> bool {
        self.discardable() && self.held_by.is_none() && self.goes_on_from
    }

    /// Whether a person can discard it: it failed, and was not discarded.
    pub fn discardable(&self) -> bool {
        self.heading.outcome == Outcome::Failed && !self.heading.discarded
    }
}

/// A time that a run came to an agent stage or a wait, as Run's Stages show
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageScreen {
    pub stage: String,
    /// From 1; 1 outside a loop.
    pub round: NonZeroU32,
    pub outcome: StageOutcome,
    /// The issues and pull requests that the actions of its outcome made, in
    /// the order in which they were made.
    pub outputs: Vec<Output>,
    /// When the run came to it.
    pub started_at: Timestamp,
    /// How long the run was at it, or has been so far; `None` where it
    /// ended at no known time.
    pub duration_seconds: Option<i64>,
}

/// A stage's outcome as Stages shows it: by its name in the pipeline, or,
/// for the last stage of a run that did not end done, the run's own there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StageOutcome {
    /// By its name in the pipeline; `None` for the stage of a run an
    /// earlier release kept.
    Named(Option<String>),
    /// The run's: working at an agent stage, waiting at a wait, failed or
    /// cancelled.
    Run(Outcome),
}

impl StageScreen {
    /// Whether the run is at it now, so that its duration goes on.
    pub fn current(&self) -> bool {
        matches!(&self.outcome, StageOutcome::Run(outcome) if outcome.in_flight())
    }
}

impl StageScreen {
    /// Each stage of `recorded` as Stages shows it as of `now`.
    pub fn all_of(recorded: &Recorded, now: Timestamp) -> Vec<StageScreen> {
        let last = recorded.stages.len().checked_sub(1);
        recorded
            .stages
            .iter()
            .enumerate()
            .map(|(i, visit)| StageScreen::of(recorded, visit, Some(i) == last, now))
            .collect()
    }

    /// `visit` of `recorded`, the last that the run came to where `last`.
    fn of(recorded: &Recorded, visit: &StageVisit, last: bool, now: Timestamp) -> StageScreen {
        let run = recorded.outcome();
        let named = || StageOutcome::Named(visit.outcome.clone());
        let outcome = match run {
            _ if !last || visit.outcome.is_some() => named(),
            Outcome::Working | Outcome::Waiting if visit.wait => {
                StageOutcome::Run(Outcome::Waiting)
            }
            Outcome::Working | Outcome::Waiting => StageOutcome::Run(Outcome::Working),
            Outcome::Failed | Outcome::Cancelled => StageOutcome::Run(run),
            Outcome::Done => named(),
        };
        let at_it = last && run.in_flight() && visit.outcome.is_none();
        let ended_at = if at_it {
            Some(now)
        } else {
            visit
                .ended_at
                .or_else(|| last.then(|| recorded.state.ended_at()).flatten())
        };
        StageScreen {
            stage: visit.stage.clone(),
            round: visit.round,
            outcome,
            outputs: visit.outputs.clone(),
            started_at: visit.started_at,
            duration_seconds: ended_at.map(|ended_at| (ended_at - visit.started_at).num_seconds()),
        }
    }
}

/// A session of a run: its number, when it started and how long it has run,
/// what it ran with as `runs N` gives it, and while it goes on with no entry
/// running, what it does.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct SessionScreen {
    /// Its number in the run, from 1.
    pub session: usize,
    pub started_at: Option<Timestamp>,
    /// How long it has run, leaving out its waits for the usage limit;
    /// `None` where when it started is not known.
    pub duration_seconds: Option<f64>,
    /// `None` for a session recorded before Linewright kept it.
    #[serde(flatten)]
    pub ran: Option<Ran>,
    /// While it waits for the usage limit, in its turn or between turns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage_limit: Option<UsageLimitWaitScreen>,
    /// While a turn goes on, how long it has gone on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub working_seconds: Option<f64>,
}

impl SessionScreen {
    /// The `n`th session, from 1, as `session` holds its transcript, which
    /// ran with `ran`, as of `now`.
    fn of(n: usize, session: &Session, ran: Option<Ran>, now: Timestamp) -> SessionScreen {
        let working = session.working();
        SessionScreen {
            session: n,
            started_at: session.started_at,
            duration_seconds: session.lasted_so_far().map(|lasted| lasted.seconds(now)),
            ran,
            usage_limit: match working {
                Some(Working::Waiting { until, .. }) => {
                    Some(UsageLimitWaitScreen { resets_at: until })
                }
                Some(Working::Working(_)) | None => None,
            },
            working_seconds: match working {
                Some(Working::Working(lasted)) => Some(lasted.seconds(now)),
                Some(Working::Waiting { .. }) | None => None,
            },
        }
    }
}

/// A session's wait for the usage limit under way.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct UsageLimitWaitScreen {
    /// The reset time the harness stated last; `None` where it stated none.
    pub resets_at: Option<Timestamp>,
}

impl RunHeading {
    /// `recorded`'s heading as of `now`.
    pub fn of(recorded: &Recorded, now: Timestamp) -> RunHeading {
        RunHeading {
            id: recorded.id,
            item: recorded.item,
            pull: recorded.pull,
            stage: recorded.stage().map(str::to_owned),
            event: recorded
                .started_by
                .as_ref()
                .and_then(StartedBy::event_name)
                .map(str::to_owned),
            started_at: recorded.started_at,
            duration_seconds: recorded.duration(now).map(|span| span.num_seconds()),
            outcome: recorded.outcome(),
            discarded: recorded.state.discarded(),
            reason: recorded.state.reason().map(str::to_owned),
            started_no_session: !recorded.outcome().in_flight() && recorded.sessions.is_empty(),
        }
    }
}

/// Run `id`'s heading now, `None` where there is no such run.
pub async fn run_heading(
    _: &Permit<Read>,
    sources: &Sources,
    id: &RunId,
) -> Result<Option<RunHeading>> {
    let recorded = sources.runs.get(*id).await?;
    Ok(recorded.map(|recorded| RunHeading::of(&recorded, sources.clock.now())))
}

/// Run `id`'s heading and stages now, `None` where there is no such run.
pub async fn run_outline(
    _: &Permit<Read>,
    sources: &Sources,
    id: &RunId,
) -> Result<Option<RunOutline>> {
    let Some(recorded) = sources.runs.get(*id).await? else {
        return Ok(None);
    };
    let now = sources.clock.now();
    let held_by = if recorded.outcome() == Outcome::Failed && !recorded.state.discarded() {
        let held: Vec<Number> = [recorded.item, recorded.pull]
            .into_iter()
            .flatten()
            .collect();
        sources
            .runs
            .in_flight()
            .await?
            .into_iter()
            .find(|other| {
                [other.item.map(|item| item.number), other.pull]
                    .into_iter()
                    .flatten()
                    .any(|n| held.contains(&n))
            })
            .map(|other| other.id)
    } else {
        None
    };
    Ok(Some(RunOutline {
        heading: RunHeading::of(&recorded, now),
        stages: StageScreen::all_of(&recorded, now),
        held_by,
        goes_on_from: recorded.goes_on_from(),
    }))
}

/// Run `id` as its screen shows it now, its transcripts in the view
/// `verbosity` says; `None` where there is no such run.
pub async fn get_run(
    _: &Permit<Read>,
    sources: &Sources,
    id: &RunId,
    verbosity: Verbosity,
) -> Result<Option<RunScreen>> {
    let Some(recorded) = sources.runs.get(*id).await? else {
        return Ok(None);
    };
    RunScreen::of(&recorded, verbosity, sources.clock.now()).map(Some)
}

impl RunScreen {
    /// The run `recorded` as its screen shows it as of `now`, its
    /// transcripts in the view `verbosity` says.
    ///
    /// # Errors
    ///
    /// When the records of its sessions cannot be read.
    pub fn of(recorded: &Recorded, verbosity: Verbosity, now: Timestamp) -> Result<RunScreen> {
        let transcript = logs::transcript_of(recorded)?;
        let sessions = transcript
            .sessions
            .iter()
            .zip(&recorded.sessions)
            .enumerate()
            .filter(|(i, _)| lines::shows_session(&transcript, i + 1))
            .map(|(i, (session, entry))| {
                SessionScreen::of(i + 1, session, entry.ran().cloned(), now)
            })
            .collect();
        let entries = lines::entries(&transcript, verbosity)
            .into_iter()
            .map(|(entry, line)| EntryScreen { id: entry, line })
            .collect();
        Ok(RunScreen {
            heading: RunHeading::of(recorded, now),
            sessions,
            entries,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::State;

    fn at(time: &str) -> Timestamp {
        time.parse().unwrap()
    }

    /// A visit of `stage`, a wait where `wait`, from `start` to `end` where
    /// it ended, with the outcome `outcome`.
    fn visit(
        stage: &str,
        wait: bool,
        (start, end): (&str, Option<&str>),
        outcome: Option<&str>,
    ) -> StageVisit {
        StageVisit {
            stage: stage.into(),
            round: NonZeroU32::MIN,
            wait,
            outcome: outcome.map(str::to_owned),
            outputs: vec![],
            started_at: at(start),
            ended_at: end.map(at),
            cost: None,
        }
    }

    /// A run that `state` stands as, which came to `design`, ended
    /// `designed` at 12:05, then to `last`, from 12:05.
    fn run(state: State, last: StageVisit) -> Recorded {
        let mut run = Recorded::new(RunId::new(1).unwrap(), at("2026-10-14T12:00:00Z"), state);
        run.stages = vec![
            visit(
                "design",
                false,
                ("2026-10-14T12:00:00Z", Some("2026-10-14T12:05:00Z")),
                Some("designed"),
            ),
            last,
        ];
        run
    }

    /// Each stage's outcome and duration, and whether it is current.
    fn shown(run: &Recorded) -> Vec<(StageOutcome, Option<i64>, bool)> {
        StageScreen::all_of(run, at("2026-10-14T12:15:00Z"))
            .into_iter()
            .map(|stage| {
                (
                    stage.outcome.clone(),
                    stage.duration_seconds,
                    stage.current(),
                )
            })
            .collect()
    }

    fn designed() -> (StageOutcome, Option<i64>, bool) {
        (
            StageOutcome::Named(Some("designed".into())),
            Some(300),
            false,
        )
    }

    #[test_log::test]
    fn the_stage_a_run_is_at_is_working_or_waiting_by_its_kind_and_lasts_until_now() {
        let at_implement = visit("implement", false, ("2026-10-14T12:05:00Z", None), None);
        let at_checks = visit("checks", true, ("2026-10-14T12:05:00Z", None), None);

        assert_eq!(
            shown(&run(State::Working { session: None }, at_implement)),
            [
                designed(),
                (StageOutcome::Run(Outcome::Working), Some(600), true)
            ]
        );
        assert_eq!(
            shown(&run(State::Waiting, at_checks)),
            [
                designed(),
                (StageOutcome::Run(Outcome::Waiting), Some(600), true)
            ]
        );
    }

    #[test_log::test]
    fn the_stage_a_run_failed_or_was_cancelled_at_shows_that_and_lasts_until_the_runs_end() {
        let ended = at("2026-10-14T12:10:00Z");
        let failed = State::Failed {
            at: ended,
            reason: "it failed".into(),
            discarded: false,
        };
        let at_implement = || visit("implement", false, ("2026-10-14T12:05:00Z", None), None);

        assert_eq!(
            shown(&run(failed, at_implement())),
            [
                designed(),
                (StageOutcome::Run(Outcome::Failed), Some(300), false)
            ]
        );
        assert_eq!(
            shown(&run(State::Cancelled { at: Some(ended) }, at_implement())),
            [
                designed(),
                (StageOutcome::Run(Outcome::Cancelled), Some(300), false)
            ]
        );
        assert_eq!(
            shown(&run(State::Cancelled { at: None }, at_implement())),
            [
                designed(),
                (StageOutcome::Run(Outcome::Cancelled), None, false)
            ]
        );
    }

    #[test_log::test]
    fn a_wait_that_ended_shows_its_outcome_while_the_run_acts_on_it() {
        let passed = visit(
            "checks",
            true,
            ("2026-10-14T12:05:00Z", Some("2026-10-14T12:12:00Z")),
            Some("passed"),
        );

        assert_eq!(
            shown(&run(State::Working { session: None }, passed)),
            [
                designed(),
                (StageOutcome::Named(Some("passed".into())), Some(420), false)
            ]
        );
    }

    #[test_log::test]
    fn a_done_runs_stages_show_their_outcomes() {
        let done = visit(
            "implement",
            false,
            ("2026-10-14T12:05:00Z", Some("2026-10-14T12:08:00Z")),
            Some("done"),
        );

        assert_eq!(
            shown(&run(
                State::Done {
                    at: at("2026-10-14T12:08:00Z")
                },
                done
            )),
            [
                designed(),
                (StageOutcome::Named(Some("done".into())), Some(180), false)
            ]
        );
    }
}
