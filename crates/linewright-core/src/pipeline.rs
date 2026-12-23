//! A repository's pipeline: its pipeline file, `.linewright/pipeline.yaml`,
//! and the other files under `.linewright/`, checked into one typed value,
//! or every problem that they have.

mod files;
mod names;
mod paths;
mod routes;
mod schema;
#[cfg(test)]
mod tests;
mod walk;

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;

pub use files::{CONFIG_FILE, Contract, Files, FilesRead, check, lines};
pub use names::{END, StageName, WorkerName};

use crate::outputs::Can;
use crate::session_env::PassEnv;
use crate::store::filters::{EventName, Filter};
use crate::work_settings::Partial;

/// The path of the pipeline file under `.linewright/`.
pub const PIPELINE_FILE: &str = "pipeline.yaml";

/// A problem of one of a pipeline's files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The file's path under `.linewright/`.
    pub file: String,
    pub text: String,
}

/// "FILE: PROBLEM".
impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.file, self.text)
    }
}

/// `text`, the pipeline file, `None` where there is none, as its pipeline.
///
/// # Errors
///
/// Every problem that the file shows, each once: those of each place in
/// the order of the file, then those across places.
pub fn check_pipeline(text: Option<&str>) -> Result<Pipeline, Vec<Problem>> {
    let (draft, problems) = walk_file(text);
    if !problems.is_empty() {
        return Err(problems
            .into_iter()
            .map(|problem| Problem {
                file: PIPELINE_FILE.to_string(),
                text: problem,
            })
            .collect());
    }
    Ok(draft
        .and_then(walk::Draft::finish)
        .expect("a draft without problems makes a pipeline"))
}

/// `text`, the pipeline file, `None` where there is none, as its draft,
/// `None` where it does not parse, with each problem that it shows once.
fn walk_file(text: Option<&str>) -> (Option<walk::Draft>, Vec<String>) {
    let (draft, problems) = match text {
        None => (None, vec!["the file is not there".to_string()]),
        Some(text) => {
            let (draft, mut problems) = walk::walk(text);
            if let Some(draft) = &draft {
                problems.extend(paths::check(draft));
            }
            (draft, problems)
        }
    };
    let mut seen = Vec::new();
    for problem in problems {
        if !seen.contains(&problem) {
            seen.push(problem);
        }
    }
    (draft, seen)
}

/// A repository's pipeline: its workers, what starts its runs and its
/// stages, as a checked file gives them, with where each outcome of each
/// stage leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pipeline {
    workers: Workers,
    on: Vec<Entry>,
    stages: Stages<Stage>,
    routes: routes::Resolved,
}

impl Pipeline {
    pub fn workers(&self) -> &Workers {
        &self.workers
    }

    /// The entries of `on`, in the file's order.
    pub fn on(&self) -> &[Entry] {
        &self.on
    }

    /// Whether an entry of `on` has a `limit`.
    pub fn has_limits(&self) -> bool {
        self.on.iter().any(|entry| entry.limit.is_some())
    }

    /// The stages outside every group, in the file's order.
    pub fn stages(&self) -> &Stages<Stage> {
        &self.stages
    }

    /// The stage `name`, at any depth.
    pub fn stage(&self, name: &StageName) -> Option<&Stage> {
        let mut found = None;
        each_stage(&self.stages, &mut |given, stage| {
            if found.is_none() && given == name {
                found = Some(stage);
            }
        });
        found
    }

    /// The groups that the stage `name` is in, outermost first: none for a
    /// stage outside every group, or a name that is no stage.
    pub fn groups_around(&self, name: &StageName) -> &[StageName] {
        self.routes.around(name)
    }

    /// Where the outcome `outcome` of the agent stage or wait `name` leads;
    /// `None` where it is no outcome of such a stage.
    pub fn follow(&self, name: &StageName, outcome: &Outcome) -> Option<&Transition> {
        self.routes.follow(name, outcome)
    }

    /// Where a run that comes to the stage `name` from outside every group
    /// around it arrives: each of those groups entered and, for a group,
    /// each group down to an agent stage or wait through their `start`;
    /// `None` where it is no stage.
    pub fn entering(&self, name: &StageName) -> Option<&Arrival> {
        self.routes.entering(name)
    }

    /// Every agent stage, at any depth, in the file's order.
    pub fn agent_stages(&self) -> Vec<(&StageName, &AgentStage)> {
        let mut agents = Vec::new();
        each_stage(&self.stages, &mut |name, stage| {
            if let Stage::Agent(agent) = stage {
                agents.push((name, agent));
            }
        });
        agents
    }

    /// Every stage that a benchmark can target, at any depth, in the file's
    /// order: the agent stages and the groups.
    pub fn targets(&self) -> Vec<(&StageName, TargetKind)> {
        let mut targets = Vec::new();
        each_stage(&self.stages, &mut |name, stage| match stage {
            Stage::Agent(_) => targets.push((name, TargetKind::Agent)),
            Stage::Group(_) => targets.push((name, TargetKind::Group)),
            Stage::Wait(_) => {}
        });
        targets
    }

    /// The workers of the agent stages that the stage `name` is or holds, at
    /// any depth, each once, in the file's order: none for a wait, or a
    /// name that is no stage.
    pub fn workers_in(&self, name: &StageName) -> Vec<&WorkerName> {
        let mut stages: Vec<&Stage> = Vec::new();
        match self.stage(name) {
            Some(Stage::Group(group)) => each_stage(group.stages(), &mut |_, stage| {
                stages.push(stage);
            }),
            Some(stage) => stages.push(stage),
            None => {}
        }
        let mut workers: Vec<&WorkerName> = Vec::new();
        for stage in stages {
            if let Stage::Agent(agent) = stage
                && !workers.contains(&agent.worker())
            {
                workers.push(agent.worker());
            }
        }
        workers
    }
}

/// Calls `f` on each stage of `stages`, groups' own included, in the file's
/// order, a group before its own.
fn each_stage<'a>(stages: &'a Stages<Stage>, f: &mut impl FnMut(&'a StageName, &'a Stage)) {
    for (name, stage) in stages.iter() {
        f(name, stage);
        if let Stage::Group(group) = stage {
            each_stage(group.stages(), f);
        }
    }
}

/// The kind of stage that a benchmark targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind {
    Agent,
    Group,
}

/// Where an outcome of an agent stage or a wait leads: the groups that it
/// ends, then where the run arrives, or the end of the run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transition {
    ends: Vec<StageName>,
    to: Option<Arrival>,
}

impl Transition {
    /// The groups that it ends, innermost first: each ends with the outcome
    /// followed.
    pub fn ends(&self) -> &[StageName] {
        &self.ends
    }

    /// Where the run arrives; `None` where the run ends.
    pub fn to(&self) -> Option<&Arrival> {
        self.to.as_ref()
    }
}

/// Where a run arrives: the next round of a loop that it may start, the
/// groups that it enters, and the agent stage or wait that it comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrival {
    new_round_of: Option<StageName>,
    enters: Vec<StageName>,
    stage: StageName,
}

impl Arrival {
    /// The loop whose next round it starts, by coming back to its `start`.
    pub fn new_round_of(&self) -> Option<&StageName> {
        self.new_round_of.as_ref()
    }

    /// The groups that it enters, outermost first.
    pub fn enters(&self) -> &[StageName] {
        &self.enters
    }

    /// The agent stage or wait that it comes to.
    pub fn stage(&self) -> &StageName {
        &self.stage
    }
}

/// The workers by name, in the file's order, each named by a stage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Workers(Vec<(WorkerName, WorkerSettings)>);

impl Workers {
    pub fn iter(&self) -> impl Iterator<Item = (&WorkerName, &WorkerSettings)> {
        self.0.iter().map(|(name, settings)| (name, settings))
    }

    pub fn get(&self, name: &WorkerName) -> Option<&WorkerSettings> {
        self.0
            .iter()
            .find_map(|(given, settings)| (given == name).then_some(settings))
    }
}

/// The session settings that a worker gives, each `None` where it leaves
/// the setting out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkerSettings {
    pub settings: Partial,
    /// `session-env`'s values by name, each one that an environment can
    /// hold.
    pub session_env: Option<BTreeMap<String, String>>,
    pub session_pass_env: Option<PassEnv>,
}

/// Stages by name, in the file's order, each name unique in the pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stages<S>(Vec<(StageName, S)>);

impl<S> Stages<S> {
    pub fn iter(&self) -> impl Iterator<Item = (&StageName, &S)> {
        self.0.iter().map(|(name, stage)| (name, stage))
    }

    pub fn get(&self, name: &StageName) -> Option<&S> {
        self.0
            .iter()
            .find_map(|(given, stage)| (given == name).then_some(stage))
    }
}

/// A stage: an agent stage, a wait, or a group of stages of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    Agent(AgentStage),
    Wait(WaitStage),
    Group(GroupStage),
}

/// A stage at which a worker's session works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentStage {
    worker: WorkerName,
    prompt: FilePath,
    result: FilePath,
    can: Can,
    next: Next,
}

impl AgentStage {
    /// Its worker, which is in the pipeline's `workers`.
    pub fn worker(&self) -> &WorkerName {
        &self.worker
    }

    pub fn prompt(&self) -> &FilePath {
        &self.prompt
    }

    pub fn result(&self) -> &FilePath {
        &self.result
    }

    /// The outputs that its agent may ask for, with their settings.
    pub fn can(&self) -> &Can {
        &self.can
    }

    pub fn next(&self) -> &Next {
        &self.next
    }
}

/// A path under `.linewright/`, as the pipeline gives it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FilePath(String);

impl FilePath {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for FilePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A stage at which a run waits, with an entry of `next` for each of the
/// wait's outcomes and no other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitStage {
    wait: WaitFor,
    deadline: Duration,
    next: Next,
}

impl WaitStage {
    pub fn wait(&self) -> WaitFor {
        self.wait
    }

    pub fn deadline(&self) -> Duration {
        self.deadline
    }

    pub fn next(&self) -> &Next {
        &self.next
    }
}

/// What a run can wait for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitFor {
    Checks,
    MergeAllowed,
}

impl WaitFor {
    pub const ALL: [WaitFor; 2] = [WaitFor::Checks, WaitFor::MergeAllowed];

    /// Its name in a pipeline, such as `merge-allowed`.
    pub fn name(self) -> &'static str {
        match self {
            WaitFor::Checks => "checks",
            WaitFor::MergeAllowed => "merge-allowed",
        }
    }

    pub fn from_name(name: &str) -> Option<WaitFor> {
        WaitFor::ALL.into_iter().find(|wait| wait.name() == name)
    }

    /// The outcomes that the wait ends with.
    pub fn outcomes(self) -> [&'static str; 2] {
        match self {
            WaitFor::Checks => ["passed", "failed"],
            WaitFor::MergeAllowed => ["allowed", "behind"],
        }
    }
}

impl fmt::Display for WaitFor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A group: its own stages, which it starts at `start` and which end it
/// with an outcome; a loop where it has `rounds`, done one round after
/// another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupStage {
    start: StageName,
    stages: Stages<Stage>,
    rounds: Option<NonZeroU32>,
    next: Next,
}

impl GroupStage {
    /// The stage that it starts with, and each round of a loop, one of its
    /// own.
    pub fn start(&self) -> &StageName {
        &self.start
    }

    pub fn stages(&self) -> &Stages<Stage> {
        &self.stages
    }

    /// The most rounds that it does where it is a loop; `None` for a group
    /// that is done once.
    pub fn rounds(&self) -> Option<NonZeroU32> {
        self.rounds
    }

    /// What follows each outcome that its stages end it with: its keys are
    /// those outcomes.
    pub fn next(&self) -> &Next {
        &self.next
    }
}

/// How a stage ended, by its name in the pipeline.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Outcome(String);

impl Outcome {
    pub fn new(name: impl Into<String>) -> Outcome {
        Outcome(name.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The stage that follows each outcome of a stage, in the file's order,
/// each outcome once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Next(Vec<(Outcome, Then)>);

impl Next {
    pub fn iter(&self) -> impl Iterator<Item = (&Outcome, &Then)> {
        self.0.iter().map(|(outcome, then)| (outcome, then))
    }

    pub fn get(&self, outcome: &str) -> Option<&Then> {
        self.0
            .iter()
            .find_map(|(given, then)| (given.as_str() == outcome).then_some(then))
    }
}

/// What follows: a stage, or the end of the run, or of the group that the
/// stage is in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Then {
    Stage(StageName),
    End,
}

/// An entry of `on`: what starts a run, what its event does on an item that
/// a run in flight holds, how many runs it starts on one item without a
/// person acting on it, and the stage that the run starts at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    trigger: Trigger,
    overlap: Overlap,
    limit: Option<NonZeroU32>,
    then: StageName,
    key: EntryKey,
}

impl Entry {
    pub fn trigger(&self) -> &Trigger {
        &self.trigger
    }

    pub fn overlap(&self) -> Overlap {
        self.overlap
    }

    /// How many runs it may start on one item without a person acting on
    /// the item: `None` for no such limit.
    pub fn limit(&self) -> Option<NonZeroU32> {
        self.limit
    }

    /// What tells it apart from the other entries of `on` wherever it is
    /// among them.
    pub fn key(&self) -> &EntryKey {
        &self.key
    }

    /// The stage that the run starts at.
    pub fn then(&self) -> &StageName {
        &self.then
    }

    /// The event that starts its runs.
    pub fn event(&self) -> EventName {
        match &self.trigger {
            Trigger::Event(filter) => filter.event(),
            Trigger::Cron(_) => EventName::CronFired,
        }
    }
}

/// What an entry of `on` is, whatever its place among the entries: the
/// same for two entries whose `event`, `filter`, `schedule` and `then` the
/// file gives alike, whatever the order of a mapping's keys, and whatever
/// their `overlap` and `limit`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntryKey(String);

impl EntryKey {
    /// The key as the database keeps it.
    pub(crate) fn from_text(text: impl Into<String>) -> EntryKey {
        EntryKey(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What an entry's event does where the run that it would start finds its
/// item, or for a run without an item its entry, held by a run in flight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overlap {
    /// It waits until that run ends or comes to a wait.
    #[default]
    Queue,
    /// It is dropped.
    Skip,
}

impl Overlap {
    pub fn from_name(name: &str) -> Option<Overlap> {
        match name {
            "queue" => Some(Overlap::Queue),
            "skip" => Some(Overlap::Skip),
            _ => None,
        }
    }
}

/// What starts the runs of an entry of `on`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// An event of the store, with the entry's filter.
    Event(Filter),
    /// `cron_fired`, at the times of a schedule.
    Cron(Schedule),
}

/// A schedule: a cron expression of five fields, in UTC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Schedule {
    text: String,
    cron: Box<croner::Cron>,
}

impl Schedule {
    /// `text` as a cron expression of five fields, minute to day of the
    /// week.
    ///
    /// # Errors
    ///
    /// The number of fields where it is not five, or else the parser's
    /// error.
    pub fn new(text: &str) -> Result<Schedule, String> {
        let fields = text.split_whitespace().count();
        if fields != 5 {
            return Err(format!(
                "it has {fields} fields, not the five of minute, hour, day of the month, month \
                 and day of the week"
            ));
        }
        let parser = croner::parser::CronParser::builder()
            .seconds(croner::parser::Seconds::Disallowed)
            .year(croner::parser::Year::Disallowed)
            .build();
        parser
            .parse(text)
            .map(|cron| Schedule {
                text: text.to_string(),
                cron: Box::new(cron),
            })
            .map_err(|e| e.to_string())
    }

    /// The expression as the file gives it.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cron(&self) -> &croner::Cron {
        &self.cron
    }
}
