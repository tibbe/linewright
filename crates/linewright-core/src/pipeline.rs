//! A repository's pipeline: its pipeline file, `.linewright/pipeline.yaml`,
//! and the other files under `.linewright/`, checked into one typed value,
//! or every problem that they have.

mod files;
mod names;
mod operations;
mod paths;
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
pub use operations::{Action, Labels, Operation, ResultKey, WorksOn};

use crate::session_env::PassEnv;
use crate::store::filters::{EventName, Filter, FilterKey, KeyMatcher};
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
/// stages, as a checked file gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pipeline {
    workers: Workers,
    on: Vec<Entry>,
    stages: Stages<Stage>,
}

impl Pipeline {
    pub fn workers(&self) -> &Workers {
        &self.workers
    }

    /// The entries of `on`, in the file's order.
    pub fn on(&self) -> &[Entry] {
        &self.on
    }

    /// The labels that the file names: those of its entries' `labels`
    /// filters, and those that its actions add or remove, each once, in
    /// order.
    pub fn labels(&self) -> Vec<String> {
        let mut labels: Vec<String> = Vec::new();
        let mut name = |label: &String| {
            if !labels.contains(label) {
                labels.push(label.clone());
            }
        };
        for entry in &self.on {
            if let Trigger::Event(filter) = &entry.trigger
                && let Some(KeyMatcher::Labels(matcher)) = filter.get(FilterKey::Labels)
            {
                matcher.r#in().iter().for_each(&mut name);
                matcher.not_in().iter().for_each(&mut name);
            }
        }
        let mut follows: Vec<&Follow> = Vec::new();
        for (_, stage) in self.stages.iter() {
            match stage {
                Stage::Agent(agent) => follows.extend(agent.next.iter().map(|(_, f)| f)),
                Stage::Wait(wait) => follows.extend(wait.next.iter().map(|(_, f)| f)),
                Stage::Loop(stage) => {
                    for (_, inner) in stage.stages.iter() {
                        match inner {
                            Inner::Agent(agent) => {
                                follows.extend(agent.next.iter().map(|(_, f)| f));
                            }
                            Inner::Wait(wait) => follows.extend(wait.next.iter().map(|(_, f)| f)),
                        }
                    }
                }
            }
        }
        for follow in follows {
            for action in &follow.actions {
                if let Action::LabelAdd(given) | Action::LabelRemove(given) = action {
                    given.iter().for_each(&mut name);
                }
            }
        }
        labels
    }

    /// The stages outside a loop, in the file's order.
    pub fn stages(&self) -> &Stages<Stage> {
        &self.stages
    }

    /// Every agent stage, those of loops among them, in the file's order.
    pub fn agent_stages(&self) -> Vec<(&StageName, &AgentStage)> {
        let mut agents = Vec::new();
        for (name, stage) in self.stages.iter() {
            match stage {
                Stage::Agent(agent) => agents.push((name, agent)),
                Stage::Wait(_) => {}
                Stage::Loop(stage) => {
                    for (inner_name, inner) in stage.stages.iter() {
                        if let Inner::Agent(agent) = inner {
                            agents.push((inner_name, agent));
                        }
                    }
                }
            }
        }
        agents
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

/// A stage outside a loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stage {
    Agent(AgentStage),
    Wait(WaitStage),
    Loop(LoopStage),
}

/// A stage of a loop: a loop holds no loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inner {
    Agent(AgentStage),
    Wait(WaitStage),
}

/// A stage at which a worker's session works.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentStage {
    worker: WorkerName,
    prompt: FilePath,
    result: FilePath,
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

/// A loop: its own stages, done one round after another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoopStage {
    rounds: NonZeroU32,
    start: StageName,
    stages: Stages<Inner>,
    then: Then,
}

impl LoopStage {
    /// The most rounds that it does.
    pub fn rounds(&self) -> NonZeroU32 {
        self.rounds
    }

    /// The stage that each round starts with, one of its own.
    pub fn start(&self) -> &StageName {
        &self.start
    }

    pub fn stages(&self) -> &Stages<Inner> {
        &self.stages
    }

    /// What follows the loop, as a stage outside it.
    pub fn then(&self) -> &Then {
        &self.then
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

/// What follows each outcome of a stage, in the file's order, each
/// outcome once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Next(Vec<(Outcome, Follow)>);

impl Next {
    pub fn iter(&self) -> impl Iterator<Item = (&Outcome, &Follow)> {
        self.0.iter().map(|(outcome, follow)| (outcome, follow))
    }

    pub fn get(&self, outcome: &str) -> Option<&Follow> {
        self.0
            .iter()
            .find_map(|(given, follow)| (given.as_str() == outcome).then_some(follow))
    }
}

/// The actions that follow an outcome, or start a run, and the stage after
/// them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Follow {
    actions: Vec<Action>,
    then: Then,
}

impl Follow {
    /// In the order to do them.
    pub fn actions(&self) -> &[Action] {
        &self.actions
    }

    /// A stage of the same scope as the place that it follows, or the end.
    pub fn then(&self) -> &Then {
        &self.then
    }
}

/// What follows: a stage, or the end of the run, or of the loop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Then {
    Stage(StageName),
    End,
}

/// An entry of `on`: what starts a run, what its event does on an item that
/// a run in flight holds, and the stage that the run starts at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    trigger: Trigger,
    overlap: Overlap,
    then: StageName,
}

impl Entry {
    pub fn trigger(&self) -> &Trigger {
        &self.trigger
    }

    pub fn overlap(&self) -> Overlap {
        self.overlap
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

/// What an entry's event does where the run that it would start finds its
/// item, or for a run without an item its entry, held by a run in flight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overlap {
    /// It waits until that run ends.
    #[default]
    Queue,
    /// It is dropped.
    Skip,
    /// It cancels that run, and starts its own.
    Cancel,
}

impl Overlap {
    pub fn from_name(name: &str) -> Option<Overlap> {
        match name {
            "queue" => Some(Overlap::Queue),
            "skip" => Some(Overlap::Skip),
            "cancel" => Some(Overlap::Cancel),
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
