use std::fmt::{self, Write as _};
use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};

use crate::domain::Timestamp;
use crate::environment::shown::{self, EnvironmentShown};
use crate::holds::{Drain, Hold, Memory};
use crate::phrase::Phrase;
use crate::repo_files::FileError;
use crate::usage_limit::UsageLimitHeld;
use crate::webhook::Received;

#[derive(Clone, Debug)]
pub struct Serving {
    pub since: Timestamp,
    pub max_runs: usize,
}

/// What `serve` knows as its last poll that succeeded left it.
#[derive(Clone, Debug)]
pub struct View {
    pub polls: Polls,
    /// Holds the usage limit last refused for, whether or not it has reset.
    pub memory: Memory,
    /// The files of the repository's Linewright cannot use, as last read.
    pub unusable: Vec<FileError>,
    /// What the board is made from, beside the run record.
    pub work: crate::board::Work,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub linewright: Linewright,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Linewright {
    pub serving_since: Timestamp,
    /// `None` until the first poll ends; it is due at once.
    pub polls: Option<PollsShown>,
    /// Set only while polls have failed since the last that succeeded.
    /// Absent from the answers of a `serve` that does not count them.
    #[serde(default)]
    pub failed_polls: Option<FailedPolls>,
    /// Set only while a usage limit is in force. Absent from the answers of
    /// a `serve` of 0.27.0 or before, which read as none in force.
    #[serde(default)]
    pub usage_limit: Option<UsageLimitHeld>,
    /// The files of the repository's Linewright cannot use, by path.
    /// Absent from the answers of a `serve` that does not read them.
    #[serde(default)]
    pub unusable_files: Vec<FileError>,
    /// Set only while a drain is under way.
    pub drain: Option<DrainShown>,
    /// Set only with a setup command. Absent from the answers of a `serve`
    /// that does not build one.
    #[serde(default)]
    pub environment: Option<EnvironmentShown>,
    pub runs_in_flight: usize,
    pub max_runs: usize,
    /// Set only while any are in flight. An answer without it reads as
    /// `None`.
    #[serde(default)]
    pub trials_in_flight: Option<TrialsInFlight>,
    /// Set only with webhooks on.
    pub webhooks: Option<Received>,
}

/// The trials and scorers of benchmark runs in flight, out of `max-trials`.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct TrialsInFlight {
    pub in_flight: usize,
    pub max_trials: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Polls {
    pub last: Timestamp,
    pub next: Timestamp,
}

/// The last poll that succeeded, `None` before the first, and the next
/// poll.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PollsShown {
    pub last: Option<Timestamp>,
    pub next: Timestamp,
}

/// Where `serve`'s polling stands once a poll has ended, kept apart from
/// its [`View`], which only a poll that succeeds makes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Polling {
    pub next: Timestamp,
    /// `None` unless polls have failed since the last that succeeded.
    pub failed: Option<FailedPolls>,
}

/// The polls failed since the last that succeeded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FailedPolls {
    pub count: NonZeroU64,
    /// When the first of them failed.
    pub since: Timestamp,
    /// When the latest of them failed.
    pub last_at: Timestamp,
    /// The latest's error, with Linewright's secrets redacted.
    pub last_error: String,
}

/// How a poll ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Poll {
    Succeeded,
    Failed { at: Timestamp, error: String },
}

impl FailedPolls {
    /// The polls failed since the last that succeeded, `previous` before
    /// `poll` and the returned after it.
    pub fn after(previous: Option<FailedPolls>, poll: Poll) -> Option<FailedPolls> {
        let Poll::Failed { at, error } = poll else {
            return None;
        };
        Some(match previous {
            None => FailedPolls {
                count: NonZeroU64::MIN,
                since: at,
                last_at: at,
                last_error: error,
            },
            Some(previous) => FailedPolls {
                count: previous.count.saturating_add(1),
                since: previous.since,
                last_at: at,
                last_error: error,
            },
        })
    }
}

/// A drain under way, as shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DrainShown {
    pub since: Timestamp,
    /// When the drain becomes a stop, if it has a deadline.
    pub deadline: Option<Timestamp>,
}

/// What `status` answers from.
pub struct StatusSources<'a> {
    pub serving: &'a Serving,
    /// Set with webhooks on.
    pub webhooks: Option<Received>,
    /// `None` until the first poll ends.
    pub polling: Option<&'a Polling>,
    /// `None` before the first poll that succeeded.
    pub view: Option<&'a View>,
    /// `None` without a setup command.
    pub environment: Option<EnvironmentShown>,
    pub trials: TrialsInFlight,
    /// The deadline of the drain under way, if any.
    pub drain_deadline: Option<Timestamp>,
}

pub fn status(sources: StatusSources<'_>) -> Status {
    let StatusSources {
        serving,
        webhooks,
        polling,
        view,
        environment,
        trials,
        drain_deadline,
    } = sources;
    let linewright = Linewright {
        serving_since: serving.since,
        polls: match (view, polling) {
            (Some(view), _) => Some(PollsShown {
                last: Some(view.polls.last),
                next: view.polls.next,
            }),
            (None, Some(polling)) => Some(PollsShown {
                last: None,
                next: polling.next,
            }),
            (None, None) => None,
        },
        failed_polls: polling.and_then(|polling| polling.failed.clone()),
        usage_limit: view.and_then(|v| v.memory.usage_limit),
        unusable_files: view.map_or_else(Vec::new, unusable_files),
        drain: view
            .and_then(|v| v.memory.drain)
            .map(|Drain { since }| DrainShown {
                since,
                deadline: drain_deadline,
            }),
        environment,
        runs_in_flight: 0,
        max_runs: serving.max_runs,
        trials_in_flight: (trials.in_flight > 0).then_some(trials),
        webhooks,
    };
    Status { linewright }
}

/// The files of `view`'s repository Linewright cannot use, by path.
fn unusable_files(view: &View) -> Vec<FileError> {
    view.unusable.clone()
}

pub fn render(status: &Status, colour: bool) -> String {
    let paint = Paint(colour);
    let mut text = String::new();
    for fact in linewright_facts(&status.linewright) {
        let _ = writeln!(text, "{}", fact.render(paint));
    }
    text
}

#[derive(Clone, Copy)]
pub(crate) struct Paint(pub bool);

impl Paint {
    fn with(self, code: &str, text: impl fmt::Display) -> String {
        if self.0 {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    pub(crate) fn bold(self, text: impl fmt::Display) -> String {
        self.with("1", text)
    }

    pub(crate) fn yellow(self, text: impl fmt::Display) -> String {
        self.with("33", text)
    }

    pub(crate) fn red(self, text: impl fmt::Display) -> String {
        self.with("31", text)
    }
}

/// A line about Linewright itself, and how much it asks
/// for the reader's attention: a warning is a usage limit in force or a
/// drain under way.
pub(crate) enum Fact {
    Plain(Phrase),
    Warning(Phrase),
    Problem(Phrase),
}

impl Fact {
    pub(crate) fn render(&self, paint: Paint) -> String {
        match self {
            Fact::Plain(phrase) => phrase.to_string(),
            Fact::Warning(phrase) => paint.yellow(phrase),
            Fact::Problem(phrase) => paint.red(phrase),
        }
    }
}

/// A fact about Linewright itself, of those `status` and the server page
/// show, each in its own words.
pub enum LinewrightFact<'a> {
    ServingSince(Timestamp),
    /// The last poll and the next.
    Polls(Option<PollsShown>),
    FailedPolls(&'a FailedPolls),
    UsageLimit {
        resets_at: Option<Timestamp>,
    },
    UnusableFile(&'a FileError),
    Drain(DrainShown),
    Environment(&'a EnvironmentShown),
    RunsInFlight {
        runs: usize,
        max_runs: usize,
    },
    /// The trials and scorers of benchmark runs in flight, while there are
    /// any.
    TrialsInFlight(TrialsInFlight),
    /// The last delivery accepted and the deliveries refused.
    Webhooks(Received),
}

impl Linewright {
    /// The facts shown of it, in the specs' order, each only while it shows.
    pub fn facts(&self) -> Vec<LinewrightFact<'_>> {
        [
            Some(LinewrightFact::ServingSince(self.serving_since)),
            Some(LinewrightFact::Polls(self.polls)),
            self.failed_polls.as_ref().map(LinewrightFact::FailedPolls),
            self.usage_limit
                .map(|UsageLimitHeld { resets_at }| LinewrightFact::UsageLimit { resets_at }),
        ]
        .into_iter()
        .chain(
            self.unusable_files
                .iter()
                .map(|file| Some(LinewrightFact::UnusableFile(file))),
        )
        .chain([
            self.drain.map(LinewrightFact::Drain),
            self.environment.as_ref().map(LinewrightFact::Environment),
            Some(LinewrightFact::RunsInFlight {
                runs: self.runs_in_flight,
                max_runs: self.max_runs,
            }),
            self.trials_in_flight.map(LinewrightFact::TrialsInFlight),
            self.webhooks.map(LinewrightFact::Webhooks),
        ])
        .flatten()
        .collect()
    }
}

pub(crate) fn linewright_facts(linewright: &Linewright) -> Vec<Fact> {
    linewright
        .facts()
        .into_iter()
        .flat_map(|fact| match fact {
            LinewrightFact::ServingSince(since) => {
                vec![Fact::Plain(Phrase::from("serving since: ").time(since))]
            }
            LinewrightFact::Polls(polls) => vec![
                Fact::Plain(last_poll(polls)),
                Fact::Plain(match polls {
                    Some(polls) => Phrase::from("next poll: ").time(polls.next),
                    None => "next poll: due now".into(),
                }),
            ],
            LinewrightFact::FailedPolls(failed) => vec![Fact::Problem(polls_failed(failed))],
            LinewrightFact::UsageLimit { resets_at } => vec![Fact::Warning(usage_limit(resets_at))],
            LinewrightFact::UnusableFile(file) => vec![Fact::Problem(unusable_file(file))],
            LinewrightFact::Drain(drain) => vec![Fact::Warning(drain_under_way(drain))],
            LinewrightFact::Environment(environment) => shown::facts(environment),
            LinewrightFact::RunsInFlight { runs, max_runs } => vec![Fact::Plain(
                format!("runs in flight: {runs} of {max_runs}").into(),
            )],
            LinewrightFact::TrialsInFlight(TrialsInFlight {
                in_flight,
                max_trials,
            }) => vec![Fact::Plain(
                format!(
                    "trials and scorers of benchmark runs in flight: {in_flight} of {max_trials}"
                )
                .into(),
            )],
            LinewrightFact::Webhooks(received) => vec![
                Fact::Plain(match received.last_accepted {
                    Some(at) => Phrase::from("last webhook delivery accepted: ").time(at),
                    None => "last webhook delivery accepted: none yet".into(),
                }),
                Fact::Plain(format!("webhook deliveries refused: {}", received.refused).into()),
            ],
        })
        .collect()
}

fn last_poll(polls: Option<PollsShown>) -> Phrase {
    match polls.and_then(|polls| polls.last) {
        Some(last) => Phrase::from("last poll: ").time(last),
        None => "last poll: none yet".into(),
    }
}

fn polls_failed(failed: &FailedPolls) -> Phrase {
    let phrase = polls_failed_since(failed);
    let phrase = if failed.count == NonZeroU64::MIN {
        phrase
    } else {
        phrase.text(", the last at ").time(failed.last_at)
    };
    phrase.text(": ").text(&failed.last_error)
}

/// How many polls failed since the last that succeeded, and since when.
pub fn polls_failed_since(failed: &FailedPolls) -> Phrase {
    if failed.count == NonZeroU64::MIN {
        Phrase::from("polls failed: 1 at ").time(failed.since)
    } else {
        Phrase::from(format!("polls failed: {} since ", failed.count)).time(failed.since)
    }
}

/// The usage limit's hold, until `resets_at` where a reset time is known.
pub fn usage_limit(resets_at: Option<Timestamp>) -> Phrase {
    match resets_at {
        Some(resets_at) => Phrase::from("usage limit: in force until ").time(resets_at),
        None => "usage limit: in force".into(),
    }
}

/// A file of the repository's Linewright cannot use, and its error.
pub fn unusable_file(file: &FileError) -> Phrase {
    Phrase::from("repository file Linewright cannot use: ").then(file_error(file))
}

/// A file's path and its error.
pub fn file_error(file: &FileError) -> Phrase {
    Phrase::default()
        .code(file.path.clone())
        .text(format!(": {}", file.error))
}

pub fn drain_under_way(drain: DrainShown) -> Phrase {
    let phrase = Phrase::from("drain: under way since ").time(drain.since);
    match drain.deadline {
        Some(deadline) => phrase.text("; deadline ").time(deadline),
        None => phrase,
    }
}

/// What a hold holds Linewright's work until, as a phrase after "waiting
/// for".
pub fn describe_hold(hold: &Hold) -> Phrase {
    match hold {
        Hold::UsageLimit {
            resets_at: Some(resets_at),
        } => Phrase::from("the usage limit, until ").time(*resets_at),
        Hold::UsageLimit { resets_at: None } => "the usage limit".into(),
        Hold::Drain => Phrase::from("the drain, until ")
            .code("serve")
            .text(" restarts"),
        Hold::Environment => "the environment, until it is built".into(),
        Hold::File(FileError { path, error }) => Phrase::from("the default branch to fix ")
            .code(path.clone())
            .text(format!(", which Linewright cannot use: {error}")),
    }
}
