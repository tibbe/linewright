//! The action that shows a run, and what it shows: the model that the page
//! renders its heading from and the tool returns.

use std::num::NonZeroU32;

use anyhow::Result;
use schemars::JsonSchema;
use serde::Serialize;

use crate::access::{Permit, Read};
use crate::api::Sources;
use crate::domain::{Number, Timestamp};
use crate::logs::{self, Followed};

use crate::runs::{Outcome, Output, Ran, Recorded, RunId, StageVisit, Visit, VisitKind};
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
    /// The run's stage: the stage it is at, or that it was last at, or
    /// where that is inside groups, the outermost of them.
    pub stage: Option<String>,
    /// What started it, for a run without an item: the event's name, such
    /// as `cron_fired` or `workflow_run_completed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    pub started_at: Timestamp,
    /// From its start to its end, waits included, or so far.
    pub duration_seconds: i64,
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
}

impl RunOutline {
    /// Whether a person can resume it: it failed, was not discarded, and
    /// no other run holds what it held.
    pub fn resumable(&self) -> bool {
        self.discardable() && self.held_by.is_none()
    }

    /// Whether a person can discard it: it failed, and was not discarded.
    pub fn discardable(&self) -> bool {
        self.heading.outcome == Outcome::Failed && !self.heading.discarded
    }
}

/// A time that a run came to an agent stage or a wait, or entered a group,
/// as Run's Stages show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageScreen {
    pub stage: String,
    /// Its place among the run's visits, each group's before those of its
    /// own stages, from 1.
    pub visit: Visit,
    /// From 1; 1 outside a loop.
    pub round: NonZeroU32,
    pub outcome: StageOutcome,
    /// The issues and pull requests that the actions of its outcome made, in
    /// the order in which they were made; for a group, those of the stages
    /// in it.
    pub outputs: Vec<Output>,
    /// When the run came to it.
    pub started_at: Timestamp,
    /// How long the run was at it, or has been so far.
    pub duration_seconds: i64,
    /// For a group, the times the run came to its own stages, in order;
    /// `None` for an agent stage or a wait.
    pub stages: Option<Vec<StageScreen>>,
}

/// A stage's outcome as Stages shows it: by its name in the pipeline, or,
/// for the last stage of a run that did not end done, the run's own there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StageOutcome {
    /// By its name in the pipeline; `None` for a stage that the run's end
    /// ended, failed or cancelled, before the run went on from it.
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
    /// Each stage of `recorded` outside every group as Stages shows it as of
    /// `now`, each group's with those of its own.
    pub fn all_of(recorded: &Recorded, now: Timestamp) -> Vec<StageScreen> {
        let mut numbers = recorded.stages.numbered().map(|(visit, _)| visit);
        StageScreen::of_visits(recorded, recorded.stages.top(), true, &mut numbers, now)
    }

    /// `visits` of `recorded` as Stages shows them as of `now`, numbered in
    /// turn by `numbers`; the last of them is where the run is, or where it
    /// ended, where `holds_run`.
    fn of_visits(
        recorded: &Recorded,
        visits: &[StageVisit],
        holds_run: bool,
        numbers: &mut impl Iterator<Item = Visit>,
        now: Timestamp,
    ) -> Vec<StageScreen> {
        let mut screens = Vec::with_capacity(visits.len());
        for (i, visit) in visits.iter().enumerate() {
            let Some(number) = numbers.next() else {
                break;
            };
            let run_here = holds_run && i + 1 == visits.len();
            let (outcome, stages) = match &visit.kind {
                VisitKind::Group { stages } => (
                    StageScreen::group_outcome(recorded, visit, run_here),
                    Some(StageScreen::of_visits(
                        recorded,
                        stages.top(),
                        run_here,
                        numbers,
                        now,
                    )),
                ),
                VisitKind::Agent { .. } | VisitKind::Wait => {
                    (StageScreen::outcome_of(recorded, visit, run_here), None)
                }
            };
            let at_it = run_here && recorded.outcome().in_flight() && visit.outcome.is_none();
            let ended_at = if at_it {
                now
            } else {
                visit
                    .ended_at
                    .or_else(|| run_here.then(|| recorded.state.ended_at()).flatten())
                    .unwrap_or(now)
            };
            screens.push(StageScreen {
                stage: visit.stage.clone(),
                visit: number,
                round: visit.round,
                outcome,
                outputs: visit.outputs(),
                started_at: visit.started_at,
                duration_seconds: (ended_at - visit.started_at).num_seconds(),
                stages,
            });
        }
        screens
    }

    /// The outcome Stages shows for `visit` of an agent stage or a wait of
    /// `recorded`, the last that the run came to where `last`.
    fn outcome_of(recorded: &Recorded, visit: &StageVisit, last: bool) -> StageOutcome {
        let run = recorded.outcome();
        let named = || StageOutcome::Named(visit.outcome.clone());
        match run {
            _ if !last || visit.outcome.is_some() => named(),
            Outcome::Working | Outcome::Waiting if visit.is_wait() => {
                StageOutcome::Run(Outcome::Waiting)
            }
            Outcome::Working | Outcome::Waiting => StageOutcome::Run(Outcome::Working),
            Outcome::Failed | Outcome::Cancelled => StageOutcome::Run(run),
            Outcome::Done => named(),
        }
    }

    /// The outcome Stages shows for `visit` of a group of `recorded`, which
    /// holds where the run is, or where it ended, where `run_here`: the
    /// run's own while the run is in that visit, or failed or was cancelled
    /// in it.
    fn group_outcome(recorded: &Recorded, visit: &StageVisit, run_here: bool) -> StageOutcome {
        match recorded.outcome() {
            run if run_here && visit.outcome.is_none() && run != Outcome::Done => {
                StageOutcome::Run(run)
            }
            _ => StageOutcome::Named(visit.outcome.clone()),
        }
    }

    /// Whether its row starts open: it is a group's, and the run is in that
    /// visit to the group, or failed or was cancelled in it.
    pub fn starts_open(&self) -> bool {
        self.stages.is_some() && matches!(self.outcome, StageOutcome::Run(_))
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
    /// `None` for a trial's scorer until it keeps its score.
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
                Some(Working::Waiting { until }) => Some(UsageLimitWaitScreen { resets_at: until }),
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
            item: recorded.item_number(),
            pull: recorded.pull,
            stage: recorded.stage().map(str::to_owned),
            event: recorded.started_by.event_name().map(str::to_owned),
            started_at: recorded.started_at,
            duration_seconds: recorded.duration(now).num_seconds(),
            outcome: recorded.outcome(),
            discarded: recorded.state.discarded(),
            reason: recorded.state.reason().map(str::to_owned),
            started_no_session: !recorded.outcome().in_flight() && recorded.sessions.is_empty(),
        }
    }

    /// The heading of a trial's scorer, followed as `scorer`, as of `now`:
    /// on no item and at no stage, which nothing started.
    pub fn of_scorer(scorer: &Followed, now: Timestamp) -> RunHeading {
        RunHeading {
            id: scorer.id,
            item: None,
            pull: None,
            stage: None,
            event: None,
            started_at: scorer.started_at,
            duration_seconds: scorer.state.lasted(scorer.started_at, now).num_seconds(),
            outcome: scorer.state.outcome(),
            discarded: false,
            reason: None,
            started_no_session: false,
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
        let held = recorded.held();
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
        RunScreen::followed(
            RunHeading::of(recorded, now),
            &Followed::from(recorded),
            verbosity,
            now,
        )
    }

    /// A trial's scorer, followed as `scorer`, as its screen shows it as of
    /// `now`, its transcript in the view `verbosity` says.
    ///
    /// # Errors
    ///
    /// When the scorer's record cannot be read.
    pub fn of_scorer(scorer: &Followed, verbosity: Verbosity, now: Timestamp) -> Result<RunScreen> {
        RunScreen::followed(RunHeading::of_scorer(scorer, now), scorer, verbosity, now)
    }

    /// The screen of `followed` under `heading`.
    fn followed(
        heading: RunHeading,
        followed: &Followed,
        verbosity: Verbosity,
        now: Timestamp,
    ) -> Result<RunScreen> {
        let transcript = logs::transcript_of(followed)?;
        let sessions = transcript
            .sessions
            .iter()
            .zip(&followed.sessions)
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
            heading,
            sessions,
            entries,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::{AfterFailing, StageVisits, State, VisitKind};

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
            kind: if wait {
                VisitKind::Wait
            } else {
                VisitKind::Agent {
                    outputs: vec![],
                    cost: None,
                }
            },
            outcome: outcome.map(str::to_owned),
            started_at: at(start),
            ended_at: end.map(at),
        }
    }

    /// A run that `state` stands as, which came to `design`, ended
    /// `designed` at 12:05, then to `last`, from 12:05.
    fn run(state: State, last: StageVisit) -> Recorded {
        let mut run = Recorded::new(
            RunId::new(1).unwrap(),
            crate::testing::runs::labeled("ready-for-agent"),
            at("2026-10-14T12:00:00Z"),
            state,
        );
        run.stages = StageVisits::new(vec![
            visit(
                "design",
                false,
                ("2026-10-14T12:00:00Z", Some("2026-10-14T12:05:00Z")),
                Some("designed"),
            ),
            last,
        ]);
        run
    }

    /// Each stage's outcome and duration, and whether it is current.
    fn shown(run: &Recorded) -> Vec<(StageOutcome, i64, bool)> {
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

    fn designed() -> (StageOutcome, i64, bool) {
        (StageOutcome::Named(Some("designed".into())), 300, false)
    }

    #[test_log::test]
    fn the_stage_a_run_is_at_is_working_or_waiting_by_its_kind_and_lasts_until_now() {
        let at_implement = visit("implement", false, ("2026-10-14T12:05:00Z", None), None);
        let at_checks = visit("checks", true, ("2026-10-14T12:05:00Z", None), None);

        assert_eq!(
            shown(&run(State::Working { session: None }, at_implement)),
            [designed(), (StageOutcome::Run(Outcome::Working), 600, true)]
        );
        assert_eq!(
            shown(&run(State::Waiting, at_checks)),
            [designed(), (StageOutcome::Run(Outcome::Waiting), 600, true)]
        );
    }

    #[test_log::test]
    fn the_stage_a_run_failed_or_was_cancelled_at_shows_that_and_lasts_until_the_runs_end() {
        let ended = at("2026-10-14T12:10:00Z");
        let failed = State::Failed {
            at: ended,
            reason: "it failed".into(),
            then: AfterFailing::Kept,
        };
        let at_implement = || visit("implement", false, ("2026-10-14T12:05:00Z", None), None);

        assert_eq!(
            shown(&run(failed, at_implement())),
            [designed(), (StageOutcome::Run(Outcome::Failed), 300, false)]
        );
        assert_eq!(
            shown(&run(State::Cancelled { at: ended }, at_implement())),
            [
                designed(),
                (StageOutcome::Run(Outcome::Cancelled), 300, false)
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
                (StageOutcome::Named(Some("passed".into())), 420, false)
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
                (StageOutcome::Named(Some("done".into())), 180, false)
            ]
        );
    }

    /// A visit of the loop `fix-checks` from 12:05, ended at `end` with
    /// `outcome` where it ended, holding `stages`.
    fn fix_checks(end: Option<&str>, outcome: Option<&str>, stages: Vec<StageVisit>) -> StageVisit {
        StageVisit {
            kind: VisitKind::Group {
                stages: StageVisits::new(stages),
            },
            ..visit("fix-checks", false, ("2026-10-14T12:05:00Z", end), outcome)
        }
    }

    /// The loop's first round's `checks`, failed from 12:05 to 12:07.
    fn checks_failed() -> StageVisit {
        visit(
            "checks",
            true,
            ("2026-10-14T12:05:00Z", Some("2026-10-14T12:07:00Z")),
            Some("failed"),
        )
    }

    /// Each row of Stages, a line each: its stage, indented by the groups
    /// it is in, its visit, outcome and duration, and for a group's row,
    /// whether it starts open.
    fn rows(run: &Recorded) -> Vec<String> {
        fn push(screens: &[StageScreen], depth: usize, rows: &mut Vec<String>) {
            for screen in screens {
                let open = match screen.stages {
                    Some(_) if screen.starts_open() => " open",
                    Some(_) => " closed",
                    None => "",
                };
                rows.push(format!(
                    "{}{} #{}: {:?} {}s{open}",
                    "  ".repeat(depth),
                    screen.stage,
                    screen.visit.get(),
                    screen.outcome,
                    screen.duration_seconds,
                ));
                push(
                    screen.stages.as_deref().unwrap_or_default(),
                    depth + 1,
                    rows,
                );
            }
        }
        let mut rows = vec![];
        push(
            &StageScreen::all_of(run, at("2026-10-14T12:15:00Z")),
            0,
            &mut rows,
        );
        rows
    }

    #[test_log::test]
    fn a_group_the_run_is_in_shows_its_stage_working_and_starts_open() {
        let at_fix_ci = visit("fix-ci", false, ("2026-10-14T12:07:00Z", None), None);
        let in_loop = fix_checks(None, None, vec![checks_failed(), at_fix_ci]);
        let recorded = run(State::Working { session: None }, in_loop);

        assert_eq!(
            rows(&recorded),
            [
                r#"design #1: Named(Some("designed")) 300s"#,
                "fix-checks #2: Run(Working) 600s open",
                r#"  checks #3: Named(Some("failed")) 120s"#,
                "  fix-ci #4: Run(Working) 480s",
            ]
        );
        let screens = StageScreen::all_of(&recorded, at("2026-10-14T12:15:00Z"));
        assert!(screens[1].current(), "a group the run is in goes on");
    }

    #[test_log::test]
    fn a_group_shows_the_runs_status_and_starts_open_while_the_run_acts_on_its_last_stage() {
        let fixed = visit(
            "fix-ci",
            false,
            ("2026-10-14T12:07:00Z", Some("2026-10-14T12:10:00Z")),
            Some("fixed"),
        );
        let in_loop = fix_checks(None, None, vec![checks_failed(), fixed]);

        assert_eq!(
            rows(&run(State::Working { session: None }, in_loop))[1],
            "fix-checks #2: Run(Working) 600s open"
        );
    }

    #[test_log::test]
    fn a_group_the_run_failed_or_was_cancelled_in_shows_that_and_starts_open() {
        let ended = at("2026-10-14T12:10:00Z");
        let failed = State::Failed {
            at: ended,
            reason: "it failed".into(),
            then: AfterFailing::Kept,
        };
        let in_loop = || {
            fix_checks(
                None,
                None,
                vec![
                    checks_failed(),
                    visit("fix-ci", false, ("2026-10-14T12:07:00Z", None), None),
                ],
            )
        };

        for (state, outcome) in [
            (failed, "Failed"),
            (State::Cancelled { at: ended }, "Cancelled"),
        ] {
            let shown = rows(&run(state, in_loop()));

            assert_eq!(
                shown[1],
                format!("fix-checks #2: Run({outcome}) 300s open"),
                "{outcome}"
            );
            assert_eq!(shown[3], format!("  fix-ci #4: Run({outcome}) 180s"));
        }
    }

    #[test_log::test]
    fn a_group_the_run_left_shows_its_outcome_and_starts_closed() {
        let passed = visit(
            "checks",
            true,
            ("2026-10-14T12:07:00Z", Some("2026-10-14T12:09:00Z")),
            Some("passed"),
        );
        let left = fix_checks(
            Some("2026-10-14T12:09:00Z"),
            Some("passed"),
            vec![checks_failed(), passed],
        );
        let mut recorded = run(State::Working { session: None }, left);
        let mut top = recorded.stages.top().to_vec();
        top.push(visit("review", false, ("2026-10-14T12:09:00Z", None), None));
        recorded.stages = StageVisits::new(top);

        let shown = rows(&recorded);

        assert_eq!(
            shown[1..],
            [
                r#"fix-checks #2: Named(Some("passed")) 240s closed"#,
                r#"  checks #3: Named(Some("failed")) 120s"#,
                r#"  checks #4: Named(Some("passed")) 120s"#,
                "review #5: Run(Working) 360s",
            ]
        );
    }
}
