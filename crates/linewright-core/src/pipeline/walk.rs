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
    Pipeline, Schedule, Stage, StageName, Stages, Then, Trigger, WaitFor, WaitStage, WorkerName,
    WorkerSettings, Workers,
};
use crate::config;
use crate::domain::{Login, Number};
use crate::prompts::listed;
use crate::settings_file::{self, Mapping, Value};
use crate::store::events::ItemState;
use crate::store::filters::{
    EventName, Filter, FilterKey, KeyMatcher, Matcher, PathGlob, SkipBots,
};
use crate::store::json::ReviewState;
use crate::work_settings::{Partial, SessionSetting};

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
    /// The event that it names, where it exists.
    pub(super) event: Option<EventName>,
    trigger: Option<Trigger>,
    overlap: Overlap,
    /// `None` where it gives none, or not a stage's name.
    pub(super) then: Option<StageName>,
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
                    trigger: entry.trigger?,
                    overlap: entry.overlap,
                    then: entry.then?,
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
        event: None,
        trigger: None,
        overlap: Overlap::default(),
        then: None,
    };
    let Value::Mapping(keys) = given_entry else {
        problems.push(not_a_mapping(&place));
        return entry;
    };
    let mut whole = true;
    let mut given: Vec<(String, Value)> = Vec::new();
    for (key, value) in keys {
        match key.as_str() {
            "event" | "filter" | "schedule" | "overlap" | "then" => given.push((key, value)),
            key => problems.push(format!(
                "{place} has the key `{key}`: an entry's keys are `event`, `filter`, \
                 `schedule`, `overlap` and `then`"
            )),
        }
    }
    let take = |name: &str, entries: &mut Vec<(String, Value)>| {
        let i = entries.iter().position(|(key, _)| key == name)?;
        Some(entries.remove(i).1)
    };
    let event_given = take("event", &mut given);
    let filter_given = take("filter", &mut given);
    let schedule_given = take("schedule", &mut given);
    let overlap_given = take("overlap", &mut given);
    let then_given = take("then", &mut given);

    match event_given {
        None => {
            problems.push(format!("{place} has no `event`"));
            whole = false;
        }
        Some(value) => match one(value, &format!("{place}'s `event`"), problems) {
            Some(name) => match EventName::from_name(&name) {
                Some(event) => entry.event = Some(event),
                None => {
                    problems.push(format!(
                        "{place} names the event `{name}`, which is not an event"
                    ));
                    whole = false;
                }
            },
            None => whole = false,
        },
    }
    let filter = match (filter_given, entry.event) {
        (Some(_), Some(EventName::CronFired)) => {
            problems.push(format!(
                "{place} has a `filter`, which `cron_fired` does not take"
            ));
            None
        }
        (Some(value), event) => walk_filter(&place, event, value, problems),
        (None, Some(event)) => Filter::new(event, Vec::new()).ok(),
        (None, None) => None,
    };
    let schedule = match (schedule_given, entry.event) {
        (None, Some(EventName::CronFired)) => {
            problems.push(format!(
                "{place} is for `cron_fired`, and has no `schedule`"
            ));
            None
        }
        (None, _) => None,
        (Some(_), Some(event)) if event != EventName::CronFired => {
            problems.push(format!(
                "{place} has a `schedule`, which only `cron_fired` takes"
            ));
            None
        }
        (Some(value), _) => walk_schedule(&place, value, problems),
    };
    if let Some(value) = overlap_given {
        let of = format!("{place}'s `overlap`");
        if let Some(text) = one(value, &of, problems) {
            match Overlap::from_name(&text) {
                Some(overlap) => entry.overlap = overlap,
                None => problems.push(format!(
                    "{of} is `{text}`: it is `queue`, `skip` or `cancel`"
                )),
            }
        }
    }
    match then_given.map(|value| walk_then(&place, value, problems)) {
        Some(Then::Stage(stage)) => entry.then = Some(stage),
        Some(Then::End) => problems.push(format!("{place} leads to `{END}`, which is not a stage")),
        None => problems.push(format!("{place} has no `then`")),
    }
    entry.trigger = match (entry.event, filter, schedule) {
        (Some(EventName::CronFired), _, Some(schedule)) if whole => Some(Trigger::Cron(schedule)),
        (Some(_), Some(filter), None) if whole => Some(Trigger::Event(filter)),
        _ => None,
    };
    entry
}

/// The `schedule` of `place`, `None` where it has a problem.
fn walk_schedule(place: &str, value: Value, problems: &mut Problems) -> Option<Schedule> {
    let of = format!("{place}'s `schedule`");
    let Value::Mapping(keys) = value else {
        problems.push(not_a_mapping(&of));
        return None;
    };
    let mut schedule = None;
    let mut cron_given = false;
    let mut whole = true;
    for (key, given) in keys {
        if key != "cron" {
            problems.push(format!("{of} has the key `{key}`: its key is `cron`"));
            whole = false;
            continue;
        }
        cron_given = true;
        let of_cron = format!("{place}'s `cron`");
        if let Some(text) = one(given, &of_cron, problems) {
            match Schedule::new(&text) {
                Ok(read) => schedule = Some(read),
                Err(error) => problems.push(format!(
                    "{of_cron} is `{text}`, not a cron expression of five fields: {error}"
                )),
            }
        }
    }
    if !cron_given {
        problems.push(format!("{of} has no `cron`"));
    }
    schedule.filter(|_| whole)
}

/// The `filter` of `place`, for `event` where it names one that exists,
/// `None` where it has a problem.
fn walk_filter(
    place: &str,
    event: Option<EventName>,
    value: Value,
    problems: &mut Problems,
) -> Option<Filter> {
    let Value::Mapping(keys) = value else {
        problems.push(not_a_mapping(&format!("{place}'s `filter`")));
        return None;
    };
    let mut matchers = Vec::new();
    let mut whole = true;
    for (name, given) in keys {
        let key = FilterKey::from_name(&name);
        let taken = match (event, key) {
            (Some(event), Some(key)) => event.keys().contains(&key),
            (Some(_), None) => false,
            (None, _) => true,
        };
        if !taken {
            let event = event.expect("a key is refused for an event");
            let taken_keys: Vec<&str> = event.keys().iter().map(|k| k.name()).collect();
            problems.push(format!(
                "{place} has the filter key `{name}`, which `{event}` does not take: its keys \
                 are {}",
                listed(&taken_keys)
            ));
            whole = false;
            continue;
        }
        let Some(key) = key else {
            continue;
        };
        match walk_key(place, key, given, problems) {
            Some(matcher) => matchers.push(matcher),
            None => whole = false,
        }
    }
    let event = event?;
    if !whole {
        return None;
    }
    Filter::new(event, matchers).ok()
}

/// The matcher of the filter key `key` of `place`'s filter, `None` where it
/// has a problem.
fn walk_key(
    place: &str,
    key: FilterKey,
    value: Value,
    problems: &mut Problems,
) -> Option<KeyMatcher> {
    let of = format!("{place}'s `{key}`");
    if key == FilterKey::SkipBots {
        let text = one(value, &of, problems)?;
        return match SkipBots::from_name(&text) {
            Some(skip) => Some(KeyMatcher::SkipBots(skip)),
            None => {
                problems.push(format!("{of} is `{text}`: it is `all`, `self` or `none`"));
                None
            }
        };
    }
    let (in_texts, not_in_texts) = matcher_texts(&of, value, problems)?;
    if matches!(key, FilterKey::Labels | FilterKey::Keywords)
        && let Some(both) = in_texts.iter().find(|text| {
            not_in_texts
                .iter()
                .any(|not| not.eq_ignore_ascii_case(text))
        })
    {
        problems.push(format!("{of} has `{both}` in both `in` and `not_in`"));
        return None;
    }
    let texts = Sides {
        of: of.clone(),
        r#in: in_texts,
        not_in: not_in_texts,
    };
    let of = of.as_str();
    let takes = |what: &'static str| move |text: &str| format!("{of} holds `{text}`: {what}");
    Some(match key {
        FilterKey::Labels => KeyMatcher::Labels(texts.read(problems, |t| Ok(t.to_string()))?),
        FilterKey::Assignees => KeyMatcher::Assignees(texts.read(problems, |t| Ok(Login::new(t)))?),
        FilterKey::Authors => KeyMatcher::Authors(texts.read(problems, |t| Ok(Login::new(t)))?),
        FilterKey::Mentioned => KeyMatcher::Mentioned(texts.read(problems, |t| Ok(t.to_string()))?),
        FilterKey::Keywords => KeyMatcher::Keywords(texts.read(problems, |t| Ok(t.to_string()))?),
        FilterKey::BaseBranches => {
            KeyMatcher::BaseBranches(texts.read(problems, |t| Ok(t.to_string()))?)
        }
        FilterKey::Branches => KeyMatcher::Branches(texts.read(problems, |t| Ok(t.to_string()))?),
        FilterKey::Workflows => KeyMatcher::Workflows(texts.read(problems, |t| Ok(t.to_string()))?),
        FilterKey::Conclusions => {
            KeyMatcher::Conclusions(texts.read(problems, |t| Ok(t.to_string()))?)
        }
        FilterKey::ReviewStates => {
            let problem =
                takes("a review's state is `approved`, `changes_requested` or `commented`");
            KeyMatcher::ReviewStates(texts.read(problems, |t| {
                ReviewState::from_name(t).ok_or_else(|| problem(t))
            })?)
        }
        FilterKey::States => {
            let problem = takes("an item's state is `open` or `closed`");
            KeyMatcher::States(texts.read(problems, |t| {
                ItemState::from_name(t).ok_or_else(|| problem(t))
            })?)
        }
        FilterKey::PrNumbers => {
            let problem = takes("a pull request's number is a whole number");
            KeyMatcher::PrNumbers(
                texts.read(problems, |t| t.parse().map(Number).map_err(|_| problem(t)))?,
            )
        }
        FilterKey::Paths => KeyMatcher::Paths(texts.read(problems, |t| {
            PathGlob::new(t)
                .map_err(|error| format!("{of} holds `{t}`, which is not a glob: {error}"))
        })?),
        FilterKey::SkipBots => unreachable!("`skip_bots` is read above"),
    })
}

/// The texts of the `in` and `not_in` of the matcher `of`.
struct Sides {
    of: String,
    r#in: Vec<String>,
    not_in: Vec<String>,
}

impl Sides {
    /// The matcher of the values that `read` reads from the texts, `None`
    /// where it refuses one, with each refusal's problem, or where a value
    /// is in both `in` and `not_in`, with that problem.
    fn read<T: PartialEq>(
        &self,
        problems: &mut Problems,
        read: impl Fn(&str) -> Result<T, String>,
    ) -> Option<Matcher<T>> {
        let mut side = |texts: &[String]| {
            let mut values = Vec::new();
            let mut whole = true;
            for text in texts {
                match read(text) {
                    Ok(value) => values.push(value),
                    Err(problem) => {
                        problems.push(problem);
                        whole = false;
                    }
                }
            }
            whole.then_some(values)
        };
        let r#in = side(&self.r#in);
        let not_in = side(&self.not_in);
        let (r#in, not_in) = (r#in?, not_in?);
        let both = r#in.iter().position(|value| not_in.contains(value));
        if let Some(i) = both {
            problems.push(format!(
                "{} has `{}` in both `in` and `not_in`",
                self.of, self.r#in[i]
            ));
            return None;
        }
        Matcher::new(r#in, not_in).ok()
    }
}

/// The texts of `in` and `not_in` of the matcher `of`: a list is short for
/// `in`.
fn matcher_texts(
    of: &str,
    value: Value,
    problems: &mut Problems,
) -> Option<(Vec<String>, Vec<String>)> {
    let not_a_matcher = || format!("{of} is not a list, or a mapping with `in`, `not_in` or both");
    match value {
        list_value @ Value::List(_) => Some((list(list_value, of, problems)?, Vec::new())),
        Value::Mapping(keys) => {
            let mut r#in = Vec::new();
            let mut not_in = Vec::new();
            for (key, side_value) in keys {
                let side = match key.as_str() {
                    "in" => &mut r#in,
                    "not_in" => &mut not_in,
                    _ => {
                        problems.push(not_a_matcher());
                        return None;
                    }
                };
                let Value::List(_) = side_value else {
                    problems.push(not_a_matcher());
                    return None;
                };
                *side = list(side_value, &format!("{of}'s `{key}`"), problems)?;
            }
            Some((r#in, not_in))
        }
        Value::Scalar(_) => {
            problems.push(not_a_matcher());
            None
        }
    }
}
