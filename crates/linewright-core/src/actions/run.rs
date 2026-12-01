//! The action that shows a run, and what it shows: the model that the page
//! renders its heading from and the tool returns.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Serialize;

use crate::access::{Permit, Read};
use crate::api::Sources;
use crate::domain::{Number, Timestamp};
use crate::logs;
use crate::runs::{Outcome, Ran, Recorded, RunId, StartedBy};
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
    /// as `schedule` or `workflow-run.completed`.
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
