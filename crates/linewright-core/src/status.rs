use std::fmt::{self, Write as _};
use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};

use crate::board;
use crate::cost::Money;
use crate::daily_cost::{self, Limit};
use crate::domain::{Number, Timestamp, label};
use crate::environment::shown::{self, EnvironmentShown};
use crate::harness::HarnessKind;
use crate::holds::{Drain, Memory};
use crate::phrase::Phrase;
use crate::repo_files::FileError;
use crate::runs::{self, Recorded, Run};
use crate::webhook::Received;

#[derive(Clone, Debug)]
pub struct Serving {
    pub since: Timestamp,
    pub max_runs: usize,
    /// `None` without a daily cost limit.
    pub max_daily_cost: Option<Limit>,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub linewright: Linewright,
    /// Each run in flight, newest first, as `lw runs` lists it. Absent from
    /// the answers of a `serve` that does not list them.
    #[serde(default)]
    pub runs: Vec<Run>,
    /// Each item that needs a person, by number. Absent from the answers of
    /// a `serve` that does not list them.
    #[serde(default)]
    pub needs_a_person: Vec<NeedsAPerson>,
}

/// An item that needs a person, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NeedsAPerson {
    pub number: Number,
    pub title: String,
    pub why: NeedsAPersonWhy,
}

/// Why an item needs a person.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NeedsAPersonWhy {
    /// Its last run failed.
    RunFailed,
    /// It has the label `ready-for-human`.
    ReadyForHuman,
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
    /// The usage limits in force, one for each harness held, by harness
    /// name. Absent from the answers of a `serve` of 0.30.0 or before, which
    /// read as none in force.
    #[serde(default)]
    pub usage_limits: Vec<UsageLimitShown>,
    /// Set only with `max-daily-cost`. Absent from the answers of a `serve`
    /// that does not limit the day's cost.
    #[serde(default)]
    pub day_cost: Option<DayCostShown>,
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
    /// The runs in flight that are not at a wait.
    #[serde(alias = "runs_in_flight")]
    pub working_runs: usize,
    pub max_runs: usize,
    /// Set only while any are in flight. An answer without it reads as
    /// `None`.
    #[serde(default)]
    pub trials_in_flight: Option<TrialsInFlight>,
    /// Set only with webhooks on.
    pub webhooks: Option<Received>,
}

/// A harness's usage limit in force, with the reset time stated last by a
/// session waiting for it, if any stated one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UsageLimitShown {
    pub harness: HarnessKind,
    pub resets_at: Option<Timestamp>,
}

/// The day's cost out of `max-daily-cost`, with when the next day begins
/// while the daily cost limit holds runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DayCostShown {
    spent: Money,
    limit: Money,
    held_until: Option<Timestamp>,
}

impl DayCostShown {
    /// The day's cost `spent` as of `now`, out of `limit`.
    pub fn of(spent: Money, limit: Limit, now: Timestamp) -> DayCostShown {
        DayCostShown {
            spent,
            limit: limit.amount(),
            held_until: daily_cost::held_until(spent, limit, now),
        }
    }

    /// When the next day begins, while the limit holds runs.
    pub fn held_until(self) -> Option<Timestamp> {
        self.held_until
    }

    /// "$SPENT of $LIMIT".
    pub fn spent_of_limit(self) -> Phrase {
        format!("{} of {}", self.spent, self.limit).into()
    }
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
    /// The runs in flight that are not at a wait.
    pub working_runs: usize,
    /// Set only with `max-daily-cost`.
    pub day_cost: Option<DayCostShown>,
}

/// The facts about Linewright itself.
pub fn linewright(sources: StatusSources<'_>) -> Linewright {
    let StatusSources {
        serving,
        webhooks,
        polling,
        view,
        environment,
        trials,
        drain_deadline,
        working_runs,
        day_cost,
    } = sources;
    Linewright {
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
        usage_limits: view.map_or_else(Vec::new, |v| {
            v.memory
                .usage_limits
                .iter()
                .map(|(harness, held)| UsageLimitShown {
                    harness: *harness,
                    resets_at: held.resets_at,
                })
                .collect()
        }),
        day_cost,
        unusable_files: view.map_or_else(Vec::new, unusable_files),
        drain: view
            .and_then(|v| v.memory.drain)
            .map(|Drain { since }| DrainShown {
                since,
                deadline: drain_deadline,
            }),
        environment,
        working_runs,
        max_runs: serving.max_runs,
        trials_in_flight: (trials.in_flight > 0).then_some(trials),
        webhooks,
    }
}

/// The runs of `runs` in flight that are not at a wait.
pub fn working_runs(runs: &[Recorded]) -> usize {
    runs.iter()
        .filter(|run| run.outcome() == runs::Outcome::Working)
        .count()
}

/// What `status` answers: `linewright`, then, as of `now`, the runs in
/// flight of the run record `runs` and the items of `view` that need a
/// person.
pub fn status(
    linewright: Linewright,
    view: Option<&View>,
    runs: &[Recorded],
    now: Timestamp,
) -> Status {
    let mut in_flight: Vec<&Recorded> = runs
        .iter()
        .filter(|run| run.outcome().in_flight())
        .collect();
    runs::newest_first(&mut in_flight);
    Status {
        linewright,
        runs: in_flight
            .into_iter()
            .map(|run| run.clone().listed(now, false))
            .collect(),
        needs_a_person: view.map_or_else(Vec::new, |view| {
            board::needing_a_person(&view.work, runs, now)
                .into_iter()
                .map(|card| NeedsAPerson {
                    why: if card.last_run_failed() {
                        NeedsAPersonWhy::RunFailed
                    } else {
                        NeedsAPersonWhy::ReadyForHuman
                    },
                    number: card.number,
                    title: card.title,
                })
                .collect()
        }),
    }
}

/// The files of `view`'s repository Linewright cannot use, by path.
fn unusable_files(view: &View) -> Vec<FileError> {
    view.unusable.clone()
}

/// `status` as `lw status` writes it: Linewright's facts, then a line for
/// each run in flight, then one for each item that needs a person, each
/// part after an empty line.
pub fn render(status: &Status, colour: bool) -> String {
    let paint = Paint(colour);
    let facts: Vec<String> = linewright_facts(&status.linewright)
        .iter()
        .map(|fact| fact.render(paint))
        .collect();
    let runs: Vec<String> = status
        .runs
        .iter()
        .map(|run| runs::render_run(run, paint))
        .collect();
    let needing: Vec<String> = status
        .needs_a_person
        .iter()
        .map(needs_a_person_line)
        .collect();
    let mut text = String::new();
    for (i, part) in [facts, runs, needing]
        .into_iter()
        .filter(|part| !part.is_empty())
        .enumerate()
    {
        if i > 0 {
            text.push('\n');
        }
        for line in part {
            let _ = writeln!(text, "{line}");
        }
    }
    text
}

/// An item that needs a person, as `status` writes it.
fn needs_a_person_line(item: &NeedsAPerson) -> String {
    let why = match item.why {
        NeedsAPersonWhy::RunFailed => "its last run failed".to_owned(),
        NeedsAPersonWhy::ReadyForHuman => {
            format!("it has the label `{}`", label::READY_FOR_HUMAN)
        }
    };
    format!(
        "{}: needs a person, {why} — {}",
        Phrase::default().issue(item.number),
        item.title
    )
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
    UsageLimit(UsageLimitShown),
    DayCost(DayCostShown),
    UnusableFile(&'a FileError),
    Drain(DrainShown),
    Environment(&'a EnvironmentShown),
    WorkingRuns {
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
        ]
        .into_iter()
        .chain(
            self.usage_limits
                .iter()
                .map(|held| Some(LinewrightFact::UsageLimit(*held))),
        )
        .chain([self.day_cost.map(LinewrightFact::DayCost)])
        .chain(
            self.unusable_files
                .iter()
                .map(|file| Some(LinewrightFact::UnusableFile(file))),
        )
        .chain([
            self.drain.map(LinewrightFact::Drain),
            self.environment.as_ref().map(LinewrightFact::Environment),
            Some(LinewrightFact::WorkingRuns {
                runs: self.working_runs,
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
            LinewrightFact::UsageLimit(held) => vec![Fact::Warning(usage_limit(held))],
            LinewrightFact::DayCost(cost) => vec![match cost.held_until() {
                Some(_) => Fact::Warning(day_cost(cost)),
                None => Fact::Plain(day_cost(cost)),
            }],
            LinewrightFact::UnusableFile(file) => vec![Fact::Problem(unusable_file(file))],
            LinewrightFact::Drain(drain) => vec![Fact::Warning(drain_under_way(drain))],
            LinewrightFact::Environment(environment) => shown::facts(environment),
            LinewrightFact::WorkingRuns { runs, max_runs } => vec![Fact::Plain(
                format!("working runs: {runs} of {max_runs}").into(),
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
                {
                    let refused = format!("webhook deliveries refused: {}", received.refused);
                    if received.refused_since_accepted().is_some() {
                        Fact::Problem(refused.into())
                    } else {
                        Fact::Plain(refused.into())
                    }
                },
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

/// A harness's usage limit's hold, named by its harness, until its reset
/// time where one is known.
pub fn usage_limit(held: UsageLimitShown) -> Phrase {
    Phrase::from(format!("{} usage limit: ", held.harness)).then(usage_limit_in_force(held))
}

/// How long a harness's usage limit is in force: until its reset time
/// where one is known.
pub fn usage_limit_in_force(held: UsageLimitShown) -> Phrase {
    match held.resets_at {
        Some(resets_at) => Phrase::from("in force until ").time(resets_at),
        None => "in force".into(),
    }
}

/// The day's cost out of its limit, and, while the limit holds runs, until
/// when.
pub fn day_cost(cost: DayCostShown) -> Phrase {
    let phrase = Phrase::from("cost today: ").then(cost.spent_of_limit());
    match cost.held_until() {
        Some(until) => phrase.text("; no run starts until ").time(until),
        None => phrase,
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
