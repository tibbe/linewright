//! The pipeline file's tree of values as a draft of the pipeline, with a
//! problem for each place that does not fit. A draft holds what the file
//! gives of each place, problems and all, and becomes the pipeline only
//! where it has none.

use std::num::NonZeroU32;
use std::time::Duration;

use super::names::{END, shape};
use super::operations::{ActionFault, Operation, Settings};
use super::{
    Action, AgentStage, Entry, FilePath, Follow, Inner, LoopStage, Next, Outcome, Overlap,
    Pipeline, Schedule, Stage, StageName, Stages, Starter, Then, WaitFor, WaitStage, WorkerName,
    WorkerSettings, Workers,
};
use crate::config;
use crate::settings_file::{self, Mapping, Value};
use crate::store::filters::{EventFilter, EventName, FilterName, Filters, Globs};
use crate::store::json::NonEmpty;
use crate::work_settings::{Partial, SessionSetting};
use crate::workflow_run::Conclusion;

/// The pipeline as the file gives it, with what could be read of each
/// place.
pub(super) struct Draft {
    pub(super) workers: Vec<WorkerDraft>,
    pub(super) on: Vec<EntryDraft>,
    pub(super) stages: Vec<StageDraft>,
}

pub(super) struct WorkerDraft {
    pub(super) text: String,
    name: Option<WorkerName>,
    pub(super) settings: WorkerSettings,
}

pub(super) struct EntryDraft {
    /// Its number in `on`, from 1.
    pub(super) number: usize,
    /// The events that it names that exist.
    pub(super) events: Vec<EventName>,
    /// Whether it gives a schedule.
    pub(super) schedule: bool,
    starter: Option<Starter>,
    pub(super) follow: FollowDraft,
}

impl EntryDraft {
    /// "entry N of `on`".
    pub(super) fn place(&self) -> String {
        entry_place(self.number)
    }
}

fn entry_place(number: usize) -> String {
    format!("entry {number} of `on`")
}

/// What follows an outcome or starts a run, with each operation that its
/// `do` names, those of the actions with problems included.
pub(super) struct FollowDraft {
    pub(super) follow: Follow,
    pub(super) operations: Vec<Operation>,
}

/// What follows each outcome, in the file's order.
pub(super) type NextDraft = Vec<(Outcome, FollowDraft)>;

/// A stage's `worker`, as the file gives it.
pub(super) struct WorkerRef {
    pub(super) text: String,
    /// Whether it has the shape of a name.
    pub(super) has_shape: bool,
}

pub(super) struct StageDraft {
    pub(super) text: String,
    pub(super) name: Option<StageName>,
    pub(super) kind: KindDraft,
}

pub(super) enum KindDraft {
    Agent {
        worker: Option<WorkerRef>,
        prompt: Option<FilePath>,
        result: Option<FilePath>,
        next: Option<NextDraft>,
    },
    Wait {
        wait: Option<WaitFor>,
        deadline: Option<Duration>,
        next: Option<NextDraft>,
    },
    Loop {
        rounds: Option<NonZeroU32>,
        /// The `start`, where it has the shape of a name.
        start: Option<String>,
        stages: Vec<StageDraft>,
        then: Then,
    },
}

impl KindDraft {
    fn agent() -> KindDraft {
        KindDraft::Agent {
            worker: None,
            prompt: None,
            result: None,
            next: None,
        }
    }

    /// What follows each outcome, of an agent stage or a wait; none for a
    /// loop.
    pub(super) fn next(&self) -> impl Iterator<Item = (&Outcome, &FollowDraft)> {
        let next = match self {
            KindDraft::Agent { next, .. } | KindDraft::Wait { next, .. } => next.as_deref(),
            KindDraft::Loop { .. } => None,
        };
        next.unwrap_or_default()
            .iter()
            .map(|(outcome, follow)| (outcome, follow))
    }

    /// Each `then` of the stage: of each outcome, or the loop's own.
    pub(super) fn thens(&self) -> Vec<&Then> {
        match self {
            KindDraft::Agent { .. } | KindDraft::Wait { .. } => {
                self.next().map(|(_, follow)| &follow.follow.then).collect()
            }
            KindDraft::Loop { then, .. } => vec![then],
        }
    }
}

impl Draft {
    /// The pipeline, where each place has all it needs.
    pub(super) fn finish(self) -> Option<Pipeline> {
        let workers = self
            .workers
            .into_iter()
            .map(|worker| Some((worker.name?, worker.settings)))
            .collect::<Option<_>>()?;
        let on = self
            .on
            .into_iter()
            .map(|entry| {
                Some(Entry {
                    starter: entry.starter?,
                    follow: entry.follow.follow,
                    overlap: Overlap::default(),
                })
            })
            .collect::<Option<_>>()?;
        let stages = self
            .stages
            .into_iter()
            .map(|stage| Some((stage.name?, finish_stage(stage.kind)?)))
            .collect::<Option<_>>()?;
        Some(Pipeline {
            workers: Workers(workers),
            on,
            stages: Stages(stages),
        })
    }
}

fn finish_stage(kind: KindDraft) -> Option<Stage> {
    Some(match kind {
        KindDraft::Loop {
            rounds,
            start,
            stages,
            then,
        } => Stage::Loop(LoopStage {
            rounds: rounds?,
            start: StageName::new(&start?)?,
            stages: Stages(
                stages
                    .into_iter()
                    .map(|stage| Some((stage.name?, finish_inner(stage.kind)?)))
                    .collect::<Option<_>>()?,
            ),
            then,
        }),
        kind @ (KindDraft::Agent { .. } | KindDraft::Wait { .. }) => match finish_inner(kind)? {
            Inner::Agent(stage) => Stage::Agent(stage),
            Inner::Wait(stage) => Stage::Wait(stage),
        },
    })
}

fn finish_inner(kind: KindDraft) -> Option<Inner> {
    Some(match kind {
        KindDraft::Agent {
            worker,
            prompt,
            result,
            next,
        } => Inner::Agent(AgentStage {
            worker: WorkerName::new(&worker?.text)?,
            prompt: prompt?,
            result: result?,
            next: finish_next(next?),
        }),
        KindDraft::Wait {
            wait,
            deadline,
            next,
        } => Inner::Wait(WaitStage {
            wait: wait?,
            deadline: deadline?,
            next: finish_next(next?),
        }),
        KindDraft::Loop { .. } => return None,
    })
}

fn finish_next(next: NextDraft) -> Next {
    Next(
        next.into_iter()
            .map(|(outcome, follow)| (outcome, follow.follow))
            .collect(),
    )
}

/// The problems of the walk, each a text.
type Problems = Vec<String>;

/// `text` as a draft, `None` where it does not parse, with the problem of
/// each place that does not fit.
pub(super) fn walk(text: &str) -> (Option<Draft>, Problems) {
    let mut problems = Vec::new();
    let top = match settings_file::parse(text) {
        Ok(top) => top,
        Err(error) => return (None, vec![format!("{error:#}")]),
    };
    let mut draft = Draft {
        workers: Vec::new(),
        on: Vec::new(),
        stages: Vec::new(),
    };
    for (key, value) in top {
        match key.as_str() {
            "workers" => match value {
                Value::Mapping(workers) => draft.workers = walk_workers(workers, &mut problems),
                Value::Scalar(_) | Value::List(_) => problems.push(not_a_mapping("`workers`")),
            },
            "on" => match value {
                Value::List(entries) => {
                    draft.on = entries
                        .into_iter()
                        .enumerate()
                        .map(|(i, entry)| walk_entry(i + 1, entry, &mut problems))
                        .collect();
                }
                Value::Scalar(_) | Value::Mapping(_) => {
                    problems.push("`on` is not a list of entries".into());
                }
            },
            "stages" => match value {
                Value::Mapping(stages) => {
                    draft.stages = walk_stages(stages, None, &mut problems);
                }
                Value::Scalar(_) | Value::List(_) => problems.push(not_a_mapping("`stages`")),
            },
            key => problems.push(format!(
                "`{key}` is not a key of a pipeline: its keys are `workers`, `on` and `stages`"
            )),
        }
    }
    (Some(draft), problems)
}

fn not_a_mapping(value: &str) -> String {
    format!("{value} is not a mapping")
}

fn not_one_value(value: &str) -> String {
    format!("{value} is not one value")
}

fn not_a_list(value: &str) -> String {
    format!("{value} is not a list")
}

/// `value`, which should be one value, as its text.
fn one(value: Value, of: &str, problems: &mut Problems) -> Option<String> {
    match value {
        Value::Scalar(text) => Some(text),
        Value::List(_) | Value::Mapping(_) => {
            problems.push(not_one_value(of));
            None
        }
    }
}

/// `value`, which should be a list of single values, as their texts.
fn list(value: Value, of: &str, problems: &mut Problems) -> Option<Vec<String>> {
    let Value::List(entries) = value else {
        problems.push(not_a_list(of));
        return None;
    };
    let mut texts = Vec::new();
    let mut whole = true;
    for entry in entries {
        match entry {
            Value::Scalar(text) => texts.push(text),
            Value::List(_) | Value::Mapping(_) => {
                problems.push(not_one_value(&format!("an entry of {of}")));
                whole = false;
            }
        }
    }
    whole.then_some(texts)
}

/// Whether `text`, a name that `what` says where it is, has the shape of a
/// name, with its problem where it does not.
fn has_shape(text: &str, what: &str, problems: &mut Problems) -> bool {
    match shape(text) {
        Ok(()) => true,
        Err(fault) => {
            problems.push(fault.problem(what, text));
            false
        }
    }
}

fn walk_workers(workers: Mapping, problems: &mut Problems) -> Vec<WorkerDraft> {
    workers
        .into_iter()
        .map(|(text, value)| {
            let name = WorkerName::new(&text);
            if name.is_none() {
                problems.push(name_problem(&text, "the worker's name", "a worker's"));
            }
            let place = format!("the worker `{text}`");
            let settings = match value {
                Value::Mapping(settings) => worker_settings(&place, settings, problems),
                Value::Scalar(_) | Value::List(_) => {
                    problems.push(not_a_mapping(&place));
                    WorkerSettings::default()
                }
            };
            WorkerDraft {
                text,
                name,
                settings,
            }
        })
        .collect()
}

/// The problem of `text`, which names no stage or worker, where `what`
/// says where the name is, such as "the stage's name", and `whose` whose
/// name `end` is not, such as "a stage's".
fn name_problem(text: &str, what: &str, whose: &str) -> String {
    match shape(text) {
        Err(fault) => fault.problem(what, text),
        Ok(()) => format!("`{END}` is not {whose} name"),
    }
}

fn worker_settings(place: &str, given: Mapping, problems: &mut Problems) -> WorkerSettings {
    let mut settings = WorkerSettings::default();
    let mut session = Partial::default();
    for (key, value) in given {
        let Some(setting) = SessionSetting::named(&key) else {
            problems.push(format!(
                "{place} has the key `{key}`: a worker's keys are the session settings, \
                 `model`, `effort`, `session-timeout`, `session-env` and `session-pass-env`"
            ));
            continue;
        };
        let set =
            match setting {
                SessionSetting::Repository(setting) => {
                    config::set_session(&mut session, setting, value)
                }
                SessionSetting::SessionEnv => config::session_env_values(value)
                    .map(|values| settings.session_env = Some(values)),
                SessionSetting::SessionPassEnv => config::session_pass_env(value)
                    .map(|names| settings.session_pass_env = Some(names)),
            };
        if let Err(error) = set {
            problems.push(format!("{place}: {error:#}"));
        }
    }
    settings.settings = session;
    settings
}

/// Where a stage is: outside a loop, or in the loop of this name.
pub(super) type Scope<'a> = Option<&'a str>;

const AGENT_KEYS: [&str; 4] = ["worker", "prompt", "result", "next"];
const WAIT_KEYS: [&str; 3] = ["wait", "deadline", "next"];
const LOOP_KEYS: [&str; 4] = ["loop", "start", "stages", "then"];
const LOOP_REQUIRED_KEYS: [&str; 3] = ["loop", "start", "stages"];

fn walk_stages(stages: Mapping, scope: Scope<'_>, problems: &mut Problems) -> Vec<StageDraft> {
    stages
        .into_iter()
        .map(|(text, value)| {
            let name = StageName::new(&text);
            if name.is_none() {
                problems.push(name_problem(&text, "the stage's name", "a stage's"));
            }
            let place = format!("the stage `{text}`");
            let kind = match value {
                Value::Mapping(keys) => walk_stage(&text, &place, keys, scope, problems),
                Value::Scalar(_) | Value::List(_) => {
                    problems.push(not_a_mapping(&place));
                    KindDraft::agent()
                }
            };
            StageDraft { text, name, kind }
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Agent,
    Wait,
    Loop,
}

/// The kind of a stage with `keys`: that of its first key that only one
/// kind takes, and an agent stage where none is.
fn kind_of(keys: &Mapping) -> Kind {
    keys.keys()
        .find_map(|key| match key {
            "worker" | "prompt" | "result" => Some(Kind::Agent),
            "wait" | "deadline" => Some(Kind::Wait),
            "loop" | "start" | "stages" => Some(Kind::Loop),
            _ => None,
        })
        .unwrap_or(Kind::Agent)
}

fn walk_stage(
    name: &str,
    place: &str,
    keys: Mapping,
    scope: Scope<'_>,
    problems: &mut Problems,
) -> KindDraft {
    let kind = kind_of(&keys);
    let (takes, words): (&[&str], &str) = match kind {
        Kind::Agent => (
            &AGENT_KEYS,
            "an agent stage's keys are `worker`, `prompt`, `result` and `next`",
        ),
        Kind::Wait => (
            &WAIT_KEYS,
            "a wait's keys are `wait`, `deadline` and `next`",
        ),
        Kind::Loop => (
            &LOOP_KEYS,
            "a loop's keys are `loop`, `start`, `stages` and `then`",
        ),
    };
    let required: &[&str] = match kind {
        Kind::Agent => &AGENT_KEYS,
        Kind::Wait => &WAIT_KEYS,
        Kind::Loop => &LOOP_REQUIRED_KEYS,
    };
    for key in required {
        if keys.get(key).is_none() {
            problems.push(format!("{place} has no `{key}`"));
        }
    }
    if kind == Kind::Loop
        && let Some(outer) = scope
    {
        problems.push(format!(
            "{place} is a loop in the loop `{outer}`: a loop holds no loop"
        ));
    }
    let mut draft = match kind {
        Kind::Agent => KindDraft::agent(),
        Kind::Wait => KindDraft::Wait {
            wait: None,
            deadline: None,
            next: None,
        },
        Kind::Loop => KindDraft::Loop {
            rounds: None,
            start: None,
            stages: Vec::new(),
            then: Then::End,
        },
    };

    for (key, value) in keys {
        if !takes.contains(&key.as_str()) {
            problems.push(format!("{place} has the key `{key}`: {words}"));
            continue;
        }
        let of = format!("{place}'s `{key}`");
        match (&mut draft, key.as_str()) {
            (KindDraft::Agent { worker, .. }, "worker") => {
                *worker = one(value, &of, problems).map(|text| WorkerRef {
                    has_shape: has_shape(&text, &format!("{place}'s worker"), problems),
                    text,
                });
            }
            (KindDraft::Agent { prompt, .. }, "prompt") => {
                *prompt = one(value, &of, problems).map(FilePath);
            }
            (KindDraft::Agent { result, .. }, "result") => {
                *result = one(value, &of, problems).map(FilePath);
            }
            (KindDraft::Agent { next, .. }, "next") => {
                *next = walk_next(name, value, None, problems);
            }
            (KindDraft::Wait { wait, .. }, "wait") => {
                if let Some(text) = one(value, &of, problems) {
                    *wait = WaitFor::from_name(&text);
                    if wait.is_none() {
                        problems.push(format!(
                            "{place} waits for `{text}`: a run can wait for `checks` or \
                             `merge-allowed`"
                        ));
                    }
                }
            }
            (KindDraft::Wait { deadline, .. }, "deadline") => {
                if let Some(text) = one(value, &of, problems) {
                    *deadline = humantime::parse_duration(&text).ok();
                    if deadline.is_none() {
                        problems.push(format!("{of} is `{text}`, not a duration such as `6h`"));
                    }
                }
            }
            (KindDraft::Wait { next, .. }, "next") => {
                *next = walk_next(name, value, Some("a wait has no result"), problems);
            }
            (KindDraft::Loop { rounds, .. }, "loop") => {
                if let Some(text) = one(value, &of, problems) {
                    *rounds = text.parse().ok();
                    if rounds.is_none() {
                        problems.push(format!(
                            "{of} is `{text}`, not a whole number of rounds, 1 or more"
                        ));
                    }
                }
            }
            (KindDraft::Loop { start, .. }, "start") => {
                *start = one(value, &of, problems).filter(|text| {
                    has_shape(text, &format!("the loop `{name}`'s `start`"), problems)
                });
            }
            (KindDraft::Loop { stages, .. }, "stages") => match value {
                Value::Mapping(inner) => *stages = walk_stages(inner, Some(name), problems),
                Value::Scalar(_) | Value::List(_) => problems.push(not_a_mapping(&of)),
            },
            (KindDraft::Loop { then, .. }, "then") => {
                *then = walk_then(place, value, problems);
            }
            (KindDraft::Agent { .. } | KindDraft::Wait { .. } | KindDraft::Loop { .. }, _) => {
                unreachable!("each key that a kind takes is walked")
            }
        }
    }
    if let KindDraft::Wait {
        wait: Some(wait),
        next: Some(next),
        ..
    } = &draft
    {
        let has = format!("a wait for `{wait}` has");
        for outcome in wait.outcomes() {
            if !next.iter().any(|(given, _)| given.as_str() == outcome) {
                problems.push(format!(
                    "{place}'s `next` has no entry for the outcome `{outcome}`, which {has}"
                ));
            }
        }
        for (outcome, _) in next {
            if !wait.outcomes().contains(&outcome.as_str()) {
                problems.push(format!(
                    "{place}'s `next` has an entry for `{outcome}`, which is not an outcome \
                     that {has}"
                ));
            }
        }
    }
    draft
}

/// The `next` of the stage `stage`, `None` where it is not a mapping.
/// `why`, for a stage without a result, is why an operation cannot read
/// one.
fn walk_next(
    stage: &str,
    value: Value,
    why: Option<&str>,
    problems: &mut Problems,
) -> Option<NextDraft> {
    let Value::Mapping(outcomes) = value else {
        problems.push(not_a_mapping(&format!("the stage `{stage}`'s `next`")));
        return None;
    };
    let mut next = Vec::new();
    for (outcome, given) in outcomes {
        let place = format!("the stage `{stage}`'s outcome `{outcome}`");
        let mut follow = FollowGiven::default();
        match given {
            Value::Mapping(keys) => {
                for (key, entry) in keys {
                    match key.as_str() {
                        "do" => follow.take_do(&place, entry, why, problems),
                        "then" => follow.take_then(&place, entry, problems),
                        _ => problems.push(format!(
                            "{place} has the key `{key}`: what follows an outcome is `do`, \
                             `then` or both"
                        )),
                    }
                }
            }
            Value::Scalar(_) | Value::List(_) => problems.push(not_a_mapping(&place)),
        }
        next.push((Outcome(outcome), follow.draft()));
    }
    Some(next)
}

/// `do` and `then`, as a place gives them.
#[derive(Default)]
struct FollowGiven {
    actions: Option<(Vec<Action>, Vec<Operation>)>,
    then: Option<Then>,
}

impl FollowGiven {
    /// `why`, for a place without a result, is why an operation cannot
    /// read one.
    fn take_do(&mut self, place: &str, value: Value, why: Option<&str>, problems: &mut Problems) {
        self.actions = Some(walk_actions(place, value, why, problems));
    }

    fn take_then(&mut self, place: &str, value: Value, problems: &mut Problems) {
        self.then = Some(walk_then(place, value, problems));
    }

    fn given(&self) -> bool {
        self.actions.is_some() || self.then.is_some()
    }

    fn draft(self) -> FollowDraft {
        let (actions, operations) = self.actions.unwrap_or_default();
        FollowDraft {
            follow: Follow {
                actions,
                then: self.then.unwrap_or(Then::End),
            },
            operations,
        }
    }
}

/// The `then` of `place`, the end where it has a problem.
fn walk_then(place: &str, value: Value, problems: &mut Problems) -> Then {
    let of = format!("{place}'s `then`");
    let Some(text) = one(value, &of, problems) else {
        return Then::End;
    };
    if text == END {
        return Then::End;
    }
    match shape(&text) {
        Ok(()) => Then::Stage(StageName::new(&text).expect("a name of a stage's shape but `end`")),
        Err(fault) => {
            problems.push(fault.problem(&of, &text));
            Then::End
        }
    }
}

fn walk_actions(
    place: &str,
    value: Value,
    why: Option<&str>,
    problems: &mut Problems,
) -> (Vec<Action>, Vec<Operation>) {
    let Value::List(entries) = value else {
        problems.push(format!("{place}'s `do` is not a list of actions"));
        return (Vec::new(), Vec::new());
    };
    let mut actions = Vec::new();
    let mut operations = Vec::new();
    for entry in entries {
        let (name, settings) = match entry {
            Value::Scalar(name) => (name, None),
            Value::Mapping(mapping) if mapping.len() == 1 => {
                let (name, settings) = mapping.into_iter().next().expect("it has one entry");
                (name, Some(settings))
            }
            Value::Mapping(_) | Value::List(_) => {
                problems.push(format!(
                    "{place} has an action that is not an operation's name, or the name with \
                     its settings"
                ));
                continue;
            }
        };
        let Some(operation) = Operation::from_name(&name) else {
            problems.push(format!("{place} does `{name}`, which is not an operation"));
            continue;
        };
        operations.push(operation);
        if let (Some(why), Some(key)) = (why, operation.reads()) {
            problems.push(format!(
                "{place} does `{operation}`, which reads `{}` from a result, and {why}",
                key.name()
            ));
        }
        let settings = match settings {
            None => Settings::None,
            Some(given) => settings_of(place, operation, given, problems),
        };
        match operation.action(&settings) {
            Ok(action) => actions.push(action),
            Err(ActionFault::TakesNone) => problems.push(format!(
                "{place} gives `{operation}` settings, and it takes none"
            )),
            Err(ActionFault::WithoutLabels) => {
                if !matches!(settings, Settings::Other) {
                    problems.push(format!(
                        "{place} does `{operation}` without its labels, such as \
                         `- {operation}: [ready-for-human]`"
                    ));
                }
            }
            Err(ActionFault::PrCreateSettings) => problems.push(format!(
                "{place} does `pr.create` with settings other than `draft`, which is `true` or \
                 `false`"
            )),
        }
    }
    (actions, operations)
}

/// The settings `value` that an action gives `operation`.
fn settings_of(
    place: &str,
    operation: Operation,
    value: Value,
    problems: &mut Problems,
) -> Settings {
    match operation {
        Operation::WorkitemLabelAdd | Operation::WorkitemLabelRemove => {
            match list(value, &format!("{place}'s `{operation}`"), problems) {
                Some(labels) => Settings::Labels(labels),
                None => Settings::Other,
            }
        }
        Operation::PrCreate => match value {
            Value::Mapping(settings) => {
                let mut draft = None;
                for (key, setting) in settings {
                    draft = match (key.as_str(), setting) {
                        ("draft", Value::Scalar(text)) if text == "true" => Some(true),
                        ("draft", Value::Scalar(text)) if text == "false" => Some(false),
                        _ => return Settings::Other,
                    };
                }
                draft.map_or(Settings::None, Settings::Draft)
            }
            Value::Scalar(_) | Value::List(_) => Settings::Other,
        },
        Operation::Comment
        | Operation::WorkitemCreate
        | Operation::WorkitemClose
        | Operation::WorkitemType
        | Operation::WorkitemAssign
        | Operation::BranchPush
        | Operation::PrEditBody
        | Operation::PrUpdateBranch
        | Operation::PrReady
        | Operation::PrMerge
        | Operation::PrClose
        | Operation::PrThreadReply
        | Operation::PrRequestReview => Settings::Other,
    }
}

fn walk_entry(number: usize, given_entry: Value, problems: &mut Problems) -> EntryDraft {
    let place = entry_place(number);
    let mut entry = EntryDraft {
        number,
        events: Vec::new(),
        schedule: false,
        starter: None,
        follow: FollowGiven::default().draft(),
    };
    let Value::Mapping(keys) = given_entry else {
        problems.push(not_a_mapping(&place));
        return entry;
    };
    let mut follow = FollowGiven::default();
    let mut event_given = false;
    let mut schedule = None;
    let mut filters = Filters::default();
    let mut given = Vec::new();
    let mut whole = true;
    for (key, value) in keys {
        let of = format!("{place}'s `{key}`");
        match key.as_str() {
            "do" => {
                follow.take_do(
                    &place,
                    value,
                    Some("an entry of `on` has no result"),
                    problems,
                );
                continue;
            }
            "then" => {
                follow.take_then(&place, value, problems);
                continue;
            }
            _ => {}
        }
        if let Some(filter) = FilterName::from_name(&key) {
            given.push(filter);
            whole &= walk_filter(&of, filter, value, &mut filters, problems);
            continue;
        }
        match key.as_str() {
            "event" => {
                event_given = true;
                let names = match value {
                    Value::Scalar(name) => Some(vec![name]),
                    list_value @ Value::List(_) => list(list_value, &of, problems),
                    Value::Mapping(_) => {
                        problems.push(not_a_list(&of));
                        None
                    }
                };
                let Some(names) = names else {
                    whole = false;
                    continue;
                };
                if names.is_empty() {
                    problems.push(format!("{place} names no event"));
                    whole = false;
                }
                for name in names {
                    match EventName::from_name(&name) {
                        Some(event) => entry.events.push(event),
                        None => {
                            problems.push(format!(
                                "{place} names the event `{name}`, which is not an event"
                            ));
                            whole = false;
                        }
                    }
                }
            }
            "schedule" => {
                entry.schedule = true;
                if let Some(text) = one(value, &of, problems) {
                    match Schedule::new(&text) {
                        Ok(read) => schedule = Some(read),
                        Err(error) => problems
                            .push(format!("{of} is `{text}`, not a cron expression: {error}")),
                    }
                }
            }
            key => problems.push(format!(
                "{place} has the key `{key}`: an entry's keys are `event` or `schedule`, the \
                 event's filters, `do` and `then`"
            )),
        }
    }
    if event_given && entry.schedule {
        problems.push(format!("{place} has both `event` and `schedule`"));
    } else if !event_given && !entry.schedule {
        problems.push(format!("{place} has neither `event` nor `schedule`"));
    }
    if entry.schedule && !event_given {
        for filter in &given {
            problems.push(format!(
                "{place} has the filter `{filter}`, which a schedule does not take"
            ));
        }
    }
    let mut events = Vec::new();
    for &event in &entry.events {
        for filter in FilterName::ALL {
            if given.contains(&filter) && !event.filters().contains(&filter) {
                problems.push(format!(
                    "{place} has the filter `{filter}`, which `{event}` does not take"
                ));
                whole = false;
            }
        }
        if let Ok(filter) = EventFilter::new(event, filters.clone()) {
            events.push(filter);
        }
    }
    if !follow.given() {
        problems.push(format!(
            "{place} starts nothing: it has neither `do` nor `then`"
        ));
    }
    entry.follow = follow.draft();
    entry.starter = match (event_given, schedule) {
        (false, Some(schedule)) => Some(Starter::Schedule(schedule)),
        (true, None) if whole => NonEmpty::from_vec(events).map(Starter::Events),
        (true | false, _) => None,
    };
    entry
}

/// Reads the filter `filter`, the value `of`, into `filters`,
/// and says whether it was read whole.
fn walk_filter(
    of: &str,
    filter: FilterName,
    value: Value,
    filters: &mut Filters,
    problems: &mut Problems,
) -> bool {
    let Some(values) = list(value, of, problems) else {
        return false;
    };
    match filter {
        FilterName::Labels => filters.labels = Some(values),
        FilterName::Workflows => filters.workflows = Some(values),
        FilterName::Branches => filters.branches = Some(values),
        FilterName::Paths => {
            let mut whole = true;
            for pattern in &values {
                if let Err(error) = Globs::new(vec![pattern.clone()]) {
                    problems.push(format!(
                        "{of} holds `{pattern}`, which is not a glob: {error}"
                    ));
                    whole = false;
                }
            }
            if !whole {
                return false;
            }
            filters.paths = Globs::new(values).ok();
            return filters.paths.is_some();
        }
        FilterName::Conclusions => {
            let mut conclusions = Vec::new();
            let mut whole = true;
            for text in values {
                match Conclusion::from_wire(&text) {
                    Some(conclusion) => conclusions.push(conclusion),
                    None => {
                        problems.push(format!(
                            "{of} holds `{text}`, which is not a conclusion that GitHub gives a \
                             workflow run"
                        ));
                        whole = false;
                    }
                }
            }
            if !whole {
                return false;
            }
            filters.conclusions = Some(conclusions);
        }
    }
    true
}
