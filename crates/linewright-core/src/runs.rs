pub mod files;
mod rows;

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::TimeDelta;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::cost::{RunCost, SessionCost, SessionSpend};
use crate::database::Database;
use crate::domain::{ItemKind, Number, Repo, Timestamp};
use crate::harness::Reported;
use crate::input::Input;
use crate::layer::Layer;
use crate::phrase::{Phrase, Status};
use crate::stage::AutomationName;
use crate::stage::WorkKind;
use crate::status::Paint;
use crate::work_settings::{Effort, SessionSettings, Setting, TimeoutSetting};
use crate::workflow_run::AttemptId;
use files::RunFiles;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum RunOf {
    Work {
        item: Number,
        stage: WorkKind,
    },
    Automation {
        /// Read also from `workflow`, its key in records written before
        /// automations were renamed.
        #[serde(alias = "workflow")]
        automation: AutomationName,
    },
}

impl RunOf {
    pub fn item(&self) -> Option<Number> {
        match self {
            RunOf::Work { item, .. } => Some(*item),
            RunOf::Automation { .. } => None,
        }
    }
}

/// How an automation's run started: on its schedule, by hand, or by the
/// attempt of a workflow run. Not part of which run it is, so kept off
/// [`RunOf`] and [`RunId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum StartedBy {
    Schedule,
    Hand,
    WorkflowRun(AttemptId),
}

/// A run's ID with, of an automation's run, how it started; an item's run
/// says nothing of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "StartedFields", try_from = "StartedFields")]
pub struct Started {
    id: RunId,
    by: Option<StartedBy>,
}

impl Started {
    /// An automation's run that says nothing of how it started, as those from
    /// before runs did, reads as scheduled: runs by hand from then cannot be
    /// told apart.
    pub fn new(id: RunId, by: Option<StartedBy>) -> Result<Started, String> {
        let by = match (&id.of, by) {
            (RunOf::Work { .. }, None) => None,
            (RunOf::Work { .. }, Some(_)) => {
                return Err(format!(
                    "the run {id} is an item's, which does not say how it started"
                ));
            }
            (RunOf::Automation { .. }, by) => Some(by.unwrap_or(StartedBy::Schedule)),
        };
        Ok(Started { id, by })
    }

    pub fn id(&self) -> &RunId {
        &self.id
    }

    /// `Some` for an automation's run, `None` for an item's.
    pub fn by(&self) -> Option<StartedBy> {
        self.by
    }

    pub fn by_hand(&self) -> bool {
        self.by == Some(StartedBy::Hand)
    }
}

#[derive(Serialize, Deserialize)]
struct StartedFields {
    run: RunId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_by: Option<StartedBy>,
}

impl From<Started> for StartedFields {
    fn from(started: Started) -> StartedFields {
        StartedFields {
            run: started.id,
            started_by: started.by,
        }
    }
}

impl TryFrom<StartedFields> for Started {
    type Error = String;

    fn try_from(fields: StartedFields) -> Result<Started, String> {
        Started::new(fields.run, fields.started_by)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[schemars(with = "String")]
pub struct RunId {
    pub of: RunOf,
    pub n: u32,
}

impl std::str::FromStr for RunId {
    type Err = String;

    fn from_str(id: &str) -> Result<RunId, String> {
        let not_one = || format!("{id:?} is not a run ID");
        let (head, tail) = id.rsplit_once('/').ok_or_else(not_one)?;
        let (of, n) = match tail.rsplit_once('-') {
            Some((stage, n)) => {
                let item = head.parse().map(Number).map_err(|_| not_one())?;
                let stage = stage.parse()?;
                (RunOf::Work { item, stage }, n)
            }
            None => {
                let automation = head.parse()?;
                (RunOf::Automation { automation }, tail)
            }
        };
        let n = n.parse().map_err(|_| not_one())?;
        Ok(RunId { of, n })
    }
}

impl Serialize for RunId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for RunId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<RunId, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for RunId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.of {
            RunOf::Work { item, stage } => write!(f, "{}/{}-{}", item.0, stage.name(), self.n),
            RunOf::Automation { automation } => write!(f, "{automation}/{}", self.n),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Ending {
    Done,
    HandedBack,
    /// Also what a record kept as `usage-limit` reads as.
    #[serde(alias = "usage-limit")]
    Cancelled,
    Failed,
}

/// Why a session ended unexpectedly, other than its agent giving up.
/// `Display` gives the reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UnexpectedEnd {
    /// It reached its timeout, `after`, which `setting` gives.
    TimedOut {
        after: std::time::Duration,
        setting: TimeoutSetting,
    },
    /// Its last result was still not accepted, `why` being what was last
    /// sent back to it.
    NotAccepted { why: String },
    /// It failed on its infrastructure, and again on the retry, with `error`.
    Infrastructure { error: String },
    /// The harness ended it with the error `kind`.
    HarnessError { kind: String },
    /// The harness stopped without a result.
    NoResult,
}

impl fmt::Display for UnexpectedEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UnexpectedEnd::TimedOut { after, .. } => write!(
                f,
                "it timed out after {}",
                Phrase::default().duration(after.as_secs(), None)
            ),
            UnexpectedEnd::NotAccepted { why } => write!(f, "its result was not accepted: {why}"),
            UnexpectedEnd::Infrastructure { error } => {
                write!(f, "it failed on its infrastructure: {error}")
            }
            UnexpectedEnd::HarnessError { kind } => write!(f, "the harness ended it with `{kind}`"),
            UnexpectedEnd::NoResult => f.write_str("the harness stopped without a result"),
        }
    }
}

/// A session of a run: where its records are, and what Linewright kept of
/// it.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionEntry {
    pub dir: PathBuf,
    /// `None` for a session recorded before Linewright kept what it ran
    /// with.
    pub kept: Option<SessionKept>,
}

impl SessionEntry {
    /// What it ran with, `None` for a session recorded before Linewright
    /// kept it.
    pub fn ran(&self) -> Option<&Ran> {
        self.kept.as_ref().map(|kept| &kept.ran)
    }
}

impl From<PathBuf> for SessionEntry {
    fn from(dir: PathBuf) -> SessionEntry {
        SessionEntry { dir, kept: None }
    }
}

/// What Linewright kept of a session: what it ran with, and what it cost.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionKept {
    pub ran: Ran,
    /// `None` for a session recorded before Linewright kept it.
    pub cost: Option<SessionCost>,
}

/// What the reports of a session make of what it ran with and what it
/// cost: the last model reported wins, its spend is as its turns' reports
/// make it, and its time is the one its end reports.
#[derive(Debug)]
pub(crate) struct SessionReports {
    ran: Ran,
    spend: SessionSpend,
    time: Option<std::time::Duration>,
}

impl SessionReports {
    /// A session that runs with `ran`, before any report.
    pub(crate) fn new(ran: Ran) -> SessionReports {
        SessionReports {
            ran,
            spend: SessionSpend::new(),
            time: None,
        }
    }

    pub(crate) fn reported(&mut self, reported: Reported) {
        match reported {
            Reported::Model(model) => self.ran.reported_model = Some(model),
            Reported::TurnStarted => self.spend.turn_started(),
            Reported::TurnEnded(turn) => self.spend.turn_ended(turn),
        }
    }

    /// The session ended, its session timeout having counted `time`.
    pub(crate) fn ended(&mut self, time: std::time::Duration) {
        self.time = Some(time);
    }

    pub(crate) fn ran(&self) -> &Ran {
        &self.ran
    }

    pub(crate) fn cost(&self) -> SessionCost {
        SessionCost {
            time: self.time,
            spend: self.spend.figures().cloned(),
        }
    }
}

/// What a session ran with: its model and effort as Linewright set them,
/// the model as the harness reported it ran, and where each of its settings
/// and brief files came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(from = "KeptRan")]
pub struct Ran {
    /// `None` only in a record kept before every session had a model.
    pub model: Option<String>,
    /// `None` until the harness reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_model: Option<String>,
    /// `None` only in a record kept before every session had an effort.
    pub effort: Option<Effort>,
    pub layers: Layers,
}

/// A [`Ran`] as a record holds it.
#[derive(Deserialize, schemars::JsonSchema)]
struct KeptRan {
    model: Option<String>,
    #[serde(default)]
    reported_model: Option<String>,
    effort: Option<Effort>,
    layers: Layers,
}

/// A model or effort a record does not hold has no source. A record kept
/// before every session had both gives one it does not hold a source
/// anyway, Linewright's or the harness's, which no layer was.
impl From<KeptRan> for Ran {
    fn from(kept: KeptRan) -> Ran {
        let mut layers = kept.layers;
        for (setting, set) in [
            (Setting::MODEL, kept.model.is_some()),
            (Setting::EFFORT, kept.effort.is_some()),
        ] {
            if !set {
                layers.settings.remove(&setting);
            }
        }
        Ran {
            model: kept.model,
            reported_model: kept.reported_model,
            effort: kept.effort,
            layers,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(from = "KeptLayers")]
pub struct Layers {
    pub settings: BTreeMap<Setting, Layer>,
    /// By the file's path under `briefs/`, such as `prompts/triage.md` or
    /// `plugin/skills/tdd/SKILL.md`.
    pub briefs: BTreeMap<String, Layer>,
}

/// [`Layers`] as a record holds it: its brief files under `briefs`, or
/// under `prompts` by their paths under `briefs/prompts/`.
#[derive(Deserialize, schemars::JsonSchema)]
struct KeptLayers {
    settings: BTreeMap<Setting, KeptSource>,
    briefs: Option<BTreeMap<String, Layer>>,
    prompts: Option<BTreeMap<String, Layer>>,
}

impl From<KeptLayers> for Layers {
    fn from(kept: KeptLayers) -> Layers {
        let briefs = match (kept.briefs, kept.prompts) {
            (Some(briefs), _) => briefs,
            (None, prompts) => prompts
                .into_iter()
                .flatten()
                .map(|(path, layer)| (format!("prompts/{path}"), layer))
                .collect(),
        };
        Layers {
            settings: kept
                .settings
                .into_iter()
                .filter_map(|(setting, source)| match source {
                    KeptSource::Layer(layer) => Some((setting, layer)),
                    KeptSource::Harness => None,
                })
                .collect(),
            briefs,
        }
    }
}

/// Where a setting came from, as a record holds it: a layer, or, in a
/// record kept before every session had a model and effort, `harness`,
/// for a model or effort none set.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(try_from = "String")]
enum KeptSource {
    Layer(Layer),
    Harness,
}

/// The error is `Layer`'s, naming the source and the layers.
impl TryFrom<String> for KeptSource {
    type Error = serde::de::value::Error;

    fn try_from(name: String) -> Result<KeptSource, Self::Error> {
        if name == "harness" {
            return Ok(KeptSource::Harness);
        }
        Layer::deserialize(serde::de::value::StrDeserializer::new(&name)).map(KeptSource::Layer)
    }
}

impl Ran {
    /// What a session ran with `settings`.
    pub fn new(settings: &SessionSettings) -> Ran {
        Ran {
            model: Some(settings.model.value.to_string()),
            reported_model: None,
            effort: Some(settings.effort.value),
            layers: Layers {
                settings: settings.sources(),
                briefs: BTreeMap::new(),
            },
        }
    }

    /// The model the harness reported the session ran, else the one set.
    pub fn model_ran(&self) -> Option<&str> {
        self.reported_model.as_deref().or(self.model.as_deref())
    }
}

/// The work directory's store of runs, in its database.
#[derive(Clone)]
pub struct Runs {
    db: Database,
}

/// The directory of a work directory under which a run in flight holds its
/// lock, at the path of its record in the file form of runs.
const LOCKS: &str = "locks";

impl Runs {
    pub fn new(db: Database) -> Runs {
        Runs { db }
    }

    fn work_dir(&self) -> &Path {
        self.db.work_dir()
    }

    /// The database the runs are kept in.
    pub fn database(&self) -> &Database {
        &self.db
    }

    /// The input run `id` recorded at its start, `None` when it recorded
    /// none.
    pub async fn read_input(&self, id: &RunId) -> Result<Option<Input>> {
        rows::read_input(self.db.pool(), id).await
    }

    /// A record that does not read is logged and taken as missing.
    pub async fn read_run(&self, id: &RunId) -> Option<Recorded> {
        self.try_read_run(id)
            .await
            .inspect_err(|e| warn!(run = %id, error = format!("{e:#}"), "ignoring a run's record"))
            .ok()
            .flatten()
    }

    /// `None` if the run has no record; a record that does not read fails.
    /// A run with no end reads as in flight if its lock was held as its
    /// record was read: a run records its end before it lets go of its lock.
    pub async fn try_read_run(&self, id: &RunId) -> Result<Option<Recorded>> {
        let held_before = self.is_held(id);
        rows::read_one(self.db.pool(), self.work_dir(), id, |id| {
            held_before || self.is_held(id)
        })
        .await
    }

    /// As [`Runs::read`], with a failure to read logged and taken as no
    /// runs.
    pub async fn read_or_none(&self) -> Vec<Recorded> {
        self.read().await.unwrap_or_else(|e| {
            warn!(error = format!("{e:#}"), "reading the runs' records failed");
            vec![]
        })
    }

    pub async fn read(&self) -> Result<Vec<Recorded>> {
        rows::read_all(self.db.pool(), self.work_dir(), |id| self.is_held(id)).await
    }

    /// Whether the lock of run `id` is held, by this process or another.
    fn is_held(&self, id: &RunId) -> bool {
        is_locked(&lock_path(self.work_dir(), id))
    }
}

/// Where the lock of run `id` is in `work_dir`.
fn lock_path(work_dir: &Path, id: &RunId) -> PathBuf {
    RunFiles::new(&work_dir.join(LOCKS))
        .record_path(id)
        .with_extension("lock")
}

/// Whether the lock at `path` is held, by this process or another.
fn is_locked(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    matches!(file.try_lock(), Err(TryLockError::WouldBlock))
}

fn describe_of(of: &RunOf) -> Phrase {
    match of {
        RunOf::Work { item, stage } => {
            let named = match stage.item_kind() {
                ItemKind::PullRequest => Phrase::default().pull_request(*item),
                ItemKind::Issue => Phrase::default().issue(*item),
            };
            named.text(format!(" {}", stage.name()))
        }
        RunOf::Automation { automation } => format!("automation {automation}").into(),
    }
}

/// The directory of a work directory that keeps the records of the
/// sessions of its runs.
pub(crate) const SESSIONS: &str = "sessions";

#[derive(Clone, Debug, PartialEq)]
pub struct Recorded {
    pub id: RunId,
    /// Set with `id`, from a [`Started`], so that the two agree.
    started_by: Option<StartedBy>,
    pub started_at: Timestamp,
    pub state: State,
    /// In the order it started them.
    pub sessions: Vec<SessionEntry>,
    /// For a rework, when it last read the feedback it answered.
    pub answered_until: Option<Timestamp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ended { at: Timestamp, ending: Ending },
    InFlight,
    Interrupted,
}

impl State {
    /// Whether the run ended with an outcome that does not show as
    /// cancelled.
    pub fn ended_not_cancelled(self) -> bool {
        match self {
            State::Ended { ending, .. } => OutcomeName::Ended(ending).status() != Status::Cancelled,
            State::InFlight | State::Interrupted => false,
        }
    }
}

impl Recorded {
    pub fn new(
        started: Started,
        started_at: Timestamp,
        state: State,
        sessions: Vec<SessionEntry>,
        answered_until: Option<Timestamp>,
    ) -> Recorded {
        Recorded {
            id: started.id,
            started_by: started.by,
            started_at,
            state,
            sessions,
            answered_until,
        }
    }

    pub fn started(&self) -> Started {
        Started {
            id: self.id.clone(),
            by: self.started_by,
        }
    }

    /// What the run cost: the sum of its sessions' costs. A session with no
    /// cost kept counts as one with no figures.
    pub fn cost(&self) -> RunCost {
        cost_of(&self.sessions)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub item: Option<Number>,
    pub stage: Option<WorkKind>,
    pub since: Option<Timestamp>,
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Listing {
    /// Newest first.
    pub runs: Vec<Run>,
    pub left_out: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(into = "RunAnswer", try_from = "RunAnswer")]
pub struct Run {
    pub id: RunId,
    /// Set with `id`, from a [`Started`], so that the two agree.
    started_by: Option<StartedBy>,
    pub started_at: Timestamp,
    pub outcome: Outcome,
    /// What each of its sessions ran with, in a list of one item's runs:
    /// `None` for a session recorded before Linewright kept it.
    pub sessions: Option<Vec<Option<Ran>>>,
}

impl Run {
    pub fn started(&self) -> Started {
        Started {
            id: self.id.clone(),
            by: self.started_by,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Ended { ending: Ending, seconds: i64 },
    InFlight { seconds: i64 },
    Interrupted,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct RunAnswer {
    id: String,
    #[serde(flatten)]
    of: RunOf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_by: Option<StartedBy>,
    started_at: Timestamp,
    duration_seconds: Option<i64>,
    outcome: OutcomeName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sessions: Option<Vec<Option<Ran>>>,
}

/// A run's outcome by its name in JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum OutcomeName {
    Ended(Ending),
    Unended(Unended),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Unended {
    InFlight,
    Interrupted,
}

impl OutcomeName {
    /// Whether the run failed at its work, as opposed to being stopped.
    pub fn failed(self) -> bool {
        matches!(
            self,
            OutcomeName::Ended(Ending::Failed | Ending::HandedBack)
        )
    }

    /// Its words.
    pub fn word(self) -> &'static str {
        match self {
            OutcomeName::Ended(ending) => match ending {
                Ending::Done => "done",
                Ending::HandedBack => "handed back",
                Ending::Cancelled => "cancelled",
                Ending::Failed => "failed",
            },
            OutcomeName::Unended(Unended::InFlight) => "in flight",
            OutcomeName::Unended(Unended::Interrupted) => "interrupted",
        }
    }

    /// The status it shows as.
    pub fn status(self) -> Status {
        match self {
            OutcomeName::Ended(ending) => match ending {
                Ending::Done => Status::Done,
                Ending::Failed => Status::Failed,
                Ending::HandedBack => Status::Waiting,
                Ending::Cancelled => Status::Cancelled,
            },
            OutcomeName::Unended(Unended::InFlight) => Status::InFlight,
            OutcomeName::Unended(Unended::Interrupted) => Status::Cancelled,
        }
    }
}

impl From<Run> for RunAnswer {
    fn from(run: Run) -> RunAnswer {
        let duration_seconds = run.outcome.duration_seconds();
        RunAnswer {
            id: run.id.to_string(),
            of: run.id.of,
            started_by: run.started_by,
            started_at: run.started_at,
            duration_seconds,
            outcome: run.outcome.name(),
            sessions: run.sessions,
        }
    }
}

impl TryFrom<RunAnswer> for Run {
    type Error = String;

    fn try_from(answer: RunAnswer) -> Result<Run, String> {
        let id: RunId = answer.id.parse()?;
        if id.of != answer.of {
            return Err(format!("the run {id} is not of what the answer says"));
        }
        let Started { id, by: started_by } = Started::new(id, answer.started_by)?;
        let outcome = match (answer.outcome, answer.duration_seconds) {
            (OutcomeName::Ended(ending), Some(seconds)) => Outcome::Ended { ending, seconds },
            (OutcomeName::Unended(Unended::InFlight), Some(seconds)) => {
                Outcome::InFlight { seconds }
            }
            (OutcomeName::Unended(Unended::Interrupted), None) => Outcome::Interrupted,
            _ => {
                return Err(format!(
                    "the run {id} has a duration only if it is not interrupted"
                ));
            }
        };
        Ok(Run {
            id,
            started_by,
            started_at: answer.started_at,
            outcome,
            sessions: answer.sessions,
        })
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0} has no runs")]
pub struct NoRuns(pub Number);

pub fn of_item(recorded: &[Recorded], number: Number) -> Vec<Recorded> {
    recorded
        .iter()
        .filter(|run| run.id.of.item() == Some(number))
        .cloned()
        .collect()
}

/// Asking for an item's runs when it has none is an error, however the rest
/// of the query narrows them.
pub fn list(recorded: Vec<Recorded>, query: &Query, now: Timestamp) -> Result<Listing, NoRuns> {
    let mut runs: Vec<Recorded> = match query.item {
        Some(number) => {
            let of_item = of_item(&recorded, number);
            if of_item.is_empty() {
                return Err(NoRuns(number));
            }
            of_item
        }
        None => recorded,
    };
    runs.retain(|run| {
        query
            .stage
            .is_none_or(|wanted| matches!(run.id.of, RunOf::Work { stage, .. } if stage == wanted))
            && query.since.is_none_or(|since| run.started_at >= since)
    });
    sort_newest_first(&mut runs);
    let left_out = query
        .limit
        .map_or(0, |limit| runs.len().saturating_sub(limit));
    runs.truncate(runs.len() - left_out);
    let with_sessions = query.item.is_some();
    Ok(Listing {
        runs: runs
            .into_iter()
            .map(|run| {
                let sessions = with_sessions.then(|| run.ran());
                run.listed(now, sessions)
            })
            .collect(),
        left_out,
    })
}

pub(crate) fn sort_newest_first(runs: &mut [Recorded]) {
    runs.sort_by(newest_first);
}

fn newest_first(a: &Recorded, b: &Recorded) -> Ordering {
    (b.started_at, b.id.n)
        .cmp(&(a.started_at, a.id.n))
        .then_with(|| b.id.to_string().cmp(&a.id.to_string()))
}

impl Recorded {
    /// As a list of runs shows it, without its sessions.
    pub(crate) fn at(self, now: Timestamp) -> Run {
        self.listed(now, None)
    }

    /// What each of its sessions ran with, `None` for one recorded before
    /// Linewright kept it.
    pub fn ran(&self) -> Vec<Option<Ran>> {
        self.sessions
            .iter()
            .map(|session| session.ran().cloned())
            .collect()
    }

    fn listed(self, now: Timestamp, sessions: Option<Vec<Option<Ran>>>) -> Run {
        let seconds = |until: Timestamp| (until - self.started_at).num_seconds();
        let outcome = match self.state {
            State::Ended { at, ending } => Outcome::Ended {
                ending,
                seconds: seconds(at),
            },
            State::InFlight => Outcome::InFlight {
                seconds: seconds(now),
            },
            State::Interrupted => Outcome::Interrupted,
        };
        Run {
            id: self.id,
            started_by: self.started_by,
            started_at: self.started_at,
            outcome,
            sessions,
        }
    }
}

pub fn render(listing: &Listing, colour: bool) -> String {
    let paint = Paint(colour);
    let mut text = String::new();
    for run in &listing.runs {
        let _ = writeln!(text, "{}", render_run(run, paint));
        for (i, ran) in run.sessions.iter().flatten().enumerate() {
            let _ = writeln!(text, "  session {}: {}", i + 1, describe_ran(ran.as_ref()));
        }
    }
    if listing.left_out > 0 {
        let shown = listing.runs.len() + listing.left_out;
        let _ = writeln!(
            text,
            "{}",
            render_left_out(listing.left_out, &format!("--limit {shown}"))
        );
    }
    text
}

/// The sum of the costs of `sessions`, as [`Recorded::cost`] gives it.
fn cost_of(sessions: &[SessionEntry]) -> RunCost {
    let unkept = SessionCost::default();
    RunCost::of(sessions.iter().map(|session| {
        session
            .kept
            .as_ref()
            .and_then(|kept| kept.cost.as_ref())
            .unwrap_or(&unkept)
    }))
}

/// A session's model, as the harness reported it ran or else as set, and
/// its effort as set.
pub fn describe_ran(ran: Option<&Ran>) -> String {
    let Some(ran) = ran else {
        return "model and effort not recorded".into();
    };
    format!(
        "model {}, effort {}",
        ran.model_ran().unwrap_or(NOT_RECORDED),
        ran.effort.map_or(NOT_RECORDED, Effort::name)
    )
}

/// A model or effort a record kept before every session had one does not
/// hold.
const NOT_RECORDED: &str = "not recorded";

pub(crate) fn render_left_out(left_out: usize, how: &str) -> String {
    format!("left out: {}", left_out_phrase(left_out, how))
}

/// How many earlier runs a list left out, and the command that shows them.
pub(crate) fn left_out_phrase(left_out: usize, how: &str) -> Phrase {
    format!("{}; show them with {how}", earlier_runs(left_out)).into()
}

/// How many earlier runs a list left out.
pub fn earlier_runs(left_out: usize) -> String {
    let runs = if left_out == 1 { "run" } else { "runs" };
    format!("{left_out} earlier {runs}")
}

impl Outcome {
    /// How long the run ran, or has run so far; `None` for an interrupted
    /// run, which ran for no known time.
    pub(crate) fn duration_seconds(self) -> Option<i64> {
        match self {
            Outcome::Ended { seconds, .. } | Outcome::InFlight { seconds } => Some(seconds),
            Outcome::Interrupted => None,
        }
    }

    pub fn word(self) -> &'static str {
        self.name().word()
    }

    /// Its name in JSON.
    pub(crate) fn name(self) -> OutcomeName {
        match self {
            Outcome::Ended { ending, .. } => OutcomeName::Ended(ending),
            Outcome::InFlight { .. } => OutcomeName::Unended(Unended::InFlight),
            Outcome::Interrupted => OutcomeName::Unended(Unended::Interrupted),
        }
    }

    /// The status it shows as.
    pub fn status(self) -> Status {
        self.name().status()
    }
}

pub(crate) fn render_run(run: &Run, paint: Paint) -> String {
    let word = run.outcome.word();
    let outcome = match run.outcome {
        Outcome::Ended { ending, .. } => match ending {
            Ending::Done | Ending::Cancelled => word.into(),
            Ending::Failed => paint.red(word),
            Ending::HandedBack => paint.yellow(word),
        },
        Outcome::InFlight { .. } => paint.bold(word),
        Outcome::Interrupted => paint.yellow(word),
    };
    format!("{}: {outcome} — {}", paint.bold(&run.id), describe_run(run))
}

/// What a run is of, whether by hand, when it started and how long it ran,
/// after its outcome.
pub(crate) fn describe_run(run: &Run) -> Phrase {
    let phrase =
        describe_of(&run.id.of).then(describe_start(run.started().by_hand(), run.started_at));
    match duration(run) {
        Some(duration) => phrase.text(", ran ").then(duration),
        None => phrase,
    }
}

/// How long a run ran, running on while it is in flight; `None` for an
/// interrupted run, which ran for no known time.
pub fn duration(run: &Run) -> Option<Phrase> {
    match run.outcome {
        Outcome::Ended { seconds, .. } => {
            Some(Phrase::default().span(TimeDelta::seconds(seconds), None))
        }
        Outcome::InFlight { seconds } => {
            Some(Phrase::default().span(TimeDelta::seconds(seconds), Some(run.started_at)))
        }
        Outcome::Interrupted => None,
    }
}

/// Whether a run was by hand and when it started, after what it is of or its
/// ID.
pub fn describe_start(by_hand: bool, started_at: Timestamp) -> Phrase {
    let by_hand = if by_hand { " by hand" } else { "" };
    Phrase::from(by_hand).text(", started ").time(started_at)
}

#[derive(Debug, thiserror::Error)]
pub enum ListError {
    #[error(transparent)]
    NoRuns(#[from] NoRuns),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// The runs `query` asks for, of `runs`, or of none where there is no
/// database.
pub async fn answer(
    runs: Option<&Runs>,
    query: &Query,
    now: Timestamp,
) -> Result<Listing, ListError> {
    let recorded = match runs {
        Some(runs) => runs.read().await?,
        None => vec![],
    };
    Ok(list(recorded, query, now)?)
}

#[derive(Clone, Debug)]
pub struct RepoWorkDir {
    pub base: PathBuf,
    pub repo: Repo,
}

impl RepoWorkDir {
    /// The work directory `base/owner/name` when it exists; else one whose
    /// owner and name match those ignoring ASCII case, as GitHub names
    /// repositories case-insensitively; else `base/owner/name`. It is looked
    /// up afresh on every call.
    pub fn resolve(&self) -> PathBuf {
        work_dir(&self.base, &self.repo)
    }
}

fn work_dir(base: &Path, repo: &Repo) -> PathBuf {
    let exact = base.join(&**repo);
    if exact.exists() {
        return exact;
    }
    let spelled = |dir: &Path, name: &str| {
        entries(dir).unwrap_or_default().into_iter().find(|path| {
            path.file_name()
                .and_then(|found| found.to_str())
                .is_some_and(|found| found.eq_ignore_ascii_case(name))
        })
    };
    spelled(base, repo.owner())
        .and_then(|owner| spelled(&owner, repo.name()))
        .unwrap_or(exact)
}

fn entries(dir: &Path) -> Result<Vec<PathBuf>> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| Ok(entry?.path()))
            .collect::<std::io::Result<_>>()
            .with_context(|| format!("reading {}", dir.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e).with_context(|| format!("reading {}", dir.display())),
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    fn at(time: &str) -> Timestamp {
        time.parse().unwrap()
    }

    /// Keeps `record` in the database of `runs`, as a run left it.
    async fn keep(runs: &Runs, record: serde_json::Value) {
        crate::testing::keep_record(runs.database().work_dir(), &record).await;
    }

    /// Each outcome, by its name in JSON, and the status it shows as.
    #[test_log::test]
    fn each_outcome_shows_as_the_status_the_ending_table_gives_it() {
        let shown: Vec<(&str, Status)> = [
            "done",
            "handed-back",
            "cancelled",
            "failed",
            "in-flight",
            "interrupted",
        ]
        .into_iter()
        .map(|name| {
            let outcome: OutcomeName = serde_json::from_value(name.into()).unwrap();
            (name, outcome.status())
        })
        .collect();

        assert_eq!(
            shown,
            [
                ("done", Status::Done),
                ("handed-back", Status::Waiting),
                ("cancelled", Status::Cancelled),
                ("failed", Status::Failed),
                ("in-flight", Status::InFlight),
                ("interrupted", Status::Cancelled),
            ]
        );
    }

    /// A run kept as ended for the usage limit reads as cancelled.
    #[test_log::test]
    fn an_outcome_kept_as_usage_limit_reads_as_cancelled() {
        let outcome: OutcomeName = serde_json::from_value("usage-limit".into()).unwrap();

        assert_eq!(outcome, OutcomeName::Ended(Ending::Cancelled));
        assert_eq!(outcome.word(), "cancelled");
    }

    fn ended(item: u64, stage: &str, n: u32) -> serde_json::Value {
        serde_json::json!({
            "item": item,
            "stage": stage,
            "n": n,
            "started_at": "2026-10-14T12:00:00Z",
            "end": {"at": "2026-10-14T12:01:00Z", "ending": "done"},
            "sessions": [],
        })
    }

    /// The runs of the database of `work_dir`.
    async fn runs_in(work_dir: &Path) -> Runs {
        let db = Database::open(work_dir)
            .await
            .unwrap_or_else(|e| panic!("opening the database: {e:#}"));
        Runs::new(db)
    }

    #[test_log::test(tokio::test)]
    async fn a_runs_cost_counts_a_session_recorded_before_costs_were_kept_as_one_with_no_figures() {
        let work_dir = tempfile::tempdir().unwrap();
        let runs = runs_in(work_dir.path()).await;
        let ran = |cost: Option<serde_json::Value>| {
            let mut session = serde_json::json!({
                "dir": "sessions/1/triage-1",
                "model": "opus",
                "reported_model": "claude-opus-5-5",
                "effort": null,
                "layers": {"settings": {}, "briefs": {}},
            });
            if let Some(cost) = cost {
                session["cost"] = cost;
            }
            session
        };
        let mut record = ended(1, "triage", 1);
        record["sessions"] = serde_json::json!([
            ran(Some(serde_json::json!({
                "seconds": 30.0,
                "models": {"claude-haiku-5-5": {
                    "tokens": {"input": 1, "output": 2, "cache_write": 3, "cache_read": 4},
                    "usd": 0.5,
                }},
            }))),
            ran(None),
        ]);
        keep(&runs, record).await;

        let recorded = runs.read().await.unwrap();

        let [run] = &recorded[..] else {
            panic!("one run: {recorded:#?}");
        };
        assert_eq!(
            run.cost(),
            RunCost {
                time: None,
                spend: None,
            }
        );
    }

    #[test_log::test]
    fn a_run_written_as_files_is_its_record_at_its_place_and_one_with_no_end_is_written_with_none()
    {
        let out = tempfile::tempdir().unwrap();
        let session = out.path().join("sessions/7/implement-2");
        let handed_back = Recorded::new(
            Started::new("7/implement-2".parse().unwrap(), None).unwrap(),
            at("2026-10-15T09:00:00Z"),
            State::Ended {
                at: at("2026-10-15T09:05:00Z"),
                ending: Ending::HandedBack,
            },
            vec![session.into()],
            None,
        );
        let in_flight = |state| {
            Recorded::new(
                Started::new("team/weekly.md/3".parse().unwrap(), Some(StartedBy::Hand)).unwrap(),
                at("2026-10-15T10:00:00Z"),
                state,
                vec![],
                None,
            )
        };
        let files = RunFiles::new(out.path());

        files.write(&handed_back).unwrap();
        files.write(&in_flight(State::InFlight)).unwrap();

        let written = |path: &str| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(out.path().join(path)).unwrap()).unwrap()
        };
        assert_eq!(
            [
                written("runs/items/7/implement-2.json"),
                written("runs/automations/team%2Fweekly.md/3.json"),
            ],
            [
                serde_json::json!({
                    "item": 7,
                    "stage": "implement",
                    "n": 2,
                    "started_at": "2026-10-15T09:00:00Z",
                    "end": {"at": "2026-10-15T09:05:00Z", "ending": "handed-back"},
                    "sessions": ["sessions/7/implement-2"],
                }),
                serde_json::json!({
                    "automation": "team/weekly.md",
                    "n": 3,
                    "started_by": "hand",
                    "started_at": "2026-10-15T10:00:00Z",
                    "end": null,
                    "sessions": [],
                }),
            ]
        );
    }
}
