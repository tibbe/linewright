//! The problems of a pipeline that no one place shows: names that more than
//! one stage has, workers and the stages that name them, where each `then`
//! leads, paths back to a stage outside a loop, and the operations and waits
//! that the starter of an entry of `on` rules out where its paths lead.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::operations::Operation;
use super::walk::{Draft, EntryDraft, FollowDraft, KindDraft, Scope, StageDraft};
use super::{StageName, Then, WorksOn};
use crate::store::filters::EventName;

/// The problems that no one place of `draft` shows, each a text.
pub(super) fn check(draft: &Draft) -> Vec<String> {
    let mut problems = Vec::new();
    let index = Index::new(&draft.stages);
    shared_names(&draft.stages, &mut problems);
    workers(draft, &mut problems);
    thens(&draft.stages, None, &index, &mut problems);
    for entry in &draft.on {
        if let Then::Stage(to) = &entry.follow.follow.then {
            lead(&entry.place(), to.as_str(), None, &index, &mut problems);
        }
    }
    cycles(&draft.stages, &index, &mut problems);
    for entry in &draft.on {
        starts(entry, &draft.stages, &mut problems);
    }
    problems
}

/// The scopes of the stages of each name, in the file's order.
struct Index<'a>(BTreeMap<&'a str, Vec<Scope<'a>>>);

impl<'a> Index<'a> {
    fn new(stages: &'a [StageDraft]) -> Index<'a> {
        let mut index: BTreeMap<&str, Vec<Scope<'_>>> = BTreeMap::new();
        each(stages, None, &mut |stage, scope| {
            index.entry(stage.text.as_str()).or_default().push(scope);
        });
        Index(index)
    }

    fn scopes(&self, name: &str) -> &[Scope<'a>] {
        self.0.get(name).map_or(&[], Vec::as_slice)
    }

    /// Whether a stage of `scope` has the name `name`.
    fn has(&self, name: &str, scope: Scope<'_>) -> bool {
        self.scopes(name).contains(&scope)
    }
}

/// Calls `f` on each stage, loops' own included, with its scope, in the
/// file's order.
fn each<'a>(
    stages: &'a [StageDraft],
    scope: Scope<'a>,
    f: &mut impl FnMut(&'a StageDraft, Scope<'a>),
) {
    for stage in stages {
        f(stage, scope);
        if let KindDraft::Loop { stages: inner, .. } = &stage.kind {
            each(inner, Some(&stage.text), f);
        }
    }
}

fn shared_names(stages: &[StageDraft], problems: &mut Vec<String>) {
    let mut seen = BTreeSet::new();
    each(stages, None, &mut |stage, _| {
        if !seen.insert(stage.text.as_str()) {
            problems.push(format!("two stages are named `{}`", stage.text));
        }
    });
}

fn workers(draft: &Draft, problems: &mut Vec<String>) {
    let mut named = BTreeSet::new();
    each(&draft.stages, None, &mut |stage, _| {
        if let KindDraft::Agent {
            worker: Some(worker),
            ..
        } = &stage.kind
        {
            named.insert(worker.text.as_str());
            if worker.has_shape && !draft.workers.iter().any(|given| given.text == worker.text) {
                problems.push(format!(
                    "the stage `{}` names the worker `{}`, which is not in `workers`",
                    stage.text, worker.text
                ));
            }
        }
    });
    for worker in &draft.workers {
        if !named.contains(worker.text.as_str()) {
            problems.push(format!("the worker `{}` is named by no stage", worker.text));
        }
    }
}

fn thens(stages: &[StageDraft], scope: Scope<'_>, index: &Index<'_>, problems: &mut Vec<String>) {
    for stage in stages {
        match &stage.kind {
            KindDraft::Agent { .. } | KindDraft::Wait { .. } => {
                for (outcome, follow) in stage.kind.next() {
                    if let Then::Stage(to) = &follow.follow.then {
                        let from = format!("the stage `{}`'s outcome `{outcome}`", stage.text);
                        lead(&from, to.as_str(), scope, index, problems);
                    }
                }
            }
            KindDraft::Loop {
                start,
                stages: inner,
                then,
                ..
            } => {
                if let Some(start) = start
                    && !inner.iter().any(|own| &own.text == start)
                {
                    problems.push(format!(
                        "the loop `{}` starts with `{start}`, which is not a stage of the loop",
                        stage.text
                    ));
                }
                if let Then::Stage(to) = then {
                    let from = format!("the loop `{}`", stage.text);
                    lead(&from, to.as_str(), scope, index, problems);
                }
                thens(inner, Some(&stage.text), index, problems);
            }
        }
    }
}

/// Adds the problem, if any, of `from`, in `scope`, leading to the stage
/// `to`.
fn lead(from: &str, to: &str, scope: Scope<'_>, index: &Index<'_>, problems: &mut Vec<String>) {
    if index.has(to, scope) {
        return;
    }
    problems.push(match (scope, index.scopes(to).first()) {
        (Some(within), _) => format!(
            "{from} leads to `{to}`, which is not a stage of the loop `{within}`: a stage of a \
             loop names a stage of the same loop, or `end`"
        ),
        (None, Some(Some(within))) => format!(
            "{from} leads to `{to}`, which is a stage of the loop `{within}`: a stage outside \
             a loop names the loop"
        ),
        (None, Some(None) | None) => format!("{from} leads to `{to}`, which is not a stage"),
    });
}

/// A problem for each path back to a stage outside a loop: the shortest
/// from each stage that is on one, but for a path through the same stages
/// as one already given.
fn cycles(stages: &[StageDraft], index: &Index<'_>, problems: &mut Vec<String>) {
    let by_name: BTreeMap<&str, &StageDraft> = stages
        .iter()
        .rev()
        .map(|stage| (stage.text.as_str(), stage))
        .collect();
    let mut given: Vec<BTreeSet<&str>> = Vec::new();
    for stage in stages {
        let name = stage.text.as_str();
        let Some(path) = path_back(name, &by_name, index) else {
            continue;
        };
        let through: BTreeSet<&str> = path.iter().copied().collect();
        if given.contains(&through) {
            continue;
        }
        given.push(through);
        problems.push(format!(
            "a path leads from the stage `{name}` back to it, by {}: only a loop repeats stages",
            listed(&path)
        ));
    }
}

/// The shortest path of `then` from the stage `name`, outside a loop, back
/// to it: its stages but for the first, the last being `name`.
fn path_back<'a>(
    name: &'a str,
    by_name: &BTreeMap<&'a str, &'a StageDraft>,
    index: &Index<'_>,
) -> Option<Vec<&'a str>> {
    let mut came_from: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue = VecDeque::from([name]);
    while let Some(at) = queue.pop_front() {
        let successors = by_name
            .get(at)?
            .kind
            .thens()
            .into_iter()
            .filter_map(|then| match then {
                Then::Stage(to) if index.has(to.as_str(), None) => Some(to.as_str()),
                Then::Stage(_) | Then::End => None,
            });
        for to in successors {
            if to == name {
                let mut path = vec![name];
                let mut back = at;
                while back != name {
                    path.push(back);
                    back = came_from[back];
                }
                path.reverse();
                return Some(path);
            }
            if by_name.contains_key(to) && !came_from.contains_key(to) {
                came_from.insert(to, at);
                queue.push_back(to);
            }
        }
    }
    None
}

/// Names as a list in a problem: "`a`, `b` and `c`".
fn listed(names: &[&str]) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

/// What starts a run of an entry of `on`.
#[derive(Clone, Copy)]
enum StartedBy {
    Event(EventName),
    Schedule,
}

/// What a run has from its start, by what started it.
struct Has {
    item: Option<ItemIs>,
    branch: bool,
    /// Whether it has a pull request, or may open one.
    pull: bool,
}

impl Has {
    const NOTHING: Has = Has {
        item: None,
        branch: false,
        pull: false,
    };
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemIs {
    Issue,
    Pull,
}

impl StartedBy {
    fn has(self) -> Has {
        let StartedBy::Event(event) = self else {
            return Has::NOTHING;
        };
        match event {
            EventName::WorkitemLabeled
            | EventName::WorkitemAssigned
            | EventName::WorkitemCommented => Has {
                item: Some(ItemIs::Issue),
                branch: true,
                pull: true,
            },
            EventName::PrMerged => Has {
                item: Some(ItemIs::Pull),
                branch: false,
                pull: true,
            },
            EventName::PrFeedback | EventName::PrConflict => Has {
                item: Some(ItemIs::Pull),
                branch: true,
                pull: true,
            },
            EventName::WorkflowRunCompleted => Has::NOTHING,
        }
    }

    /// Where a run that it starts lacks what an operation that works on
    /// `need` needs, the words that say what the run lacks.
    fn lack(self, need: WorksOn) -> Option<String> {
        let has = self.has();
        let starter = match self {
            StartedBy::Event(event) => format!("`{event}`"),
            StartedBy::Schedule => "a schedule".to_string(),
        };
        let lacks = |what: &str| Some(format!("a run that {starter} starts has no {what}"));
        match need {
            WorksOn::Item | WorksOn::Issue if has.item.is_none() => lacks("item"),
            WorksOn::Issue if has.item == Some(ItemIs::Pull) => Some(format!(
                "the item of a run that {starter} starts is a pull request, not an issue"
            )),
            WorksOn::Branch if !has.branch => lacks("branch"),
            WorksOn::Pull if !has.pull => lacks("pull request"),
            WorksOn::Item | WorksOn::Issue | WorksOn::Branch | WorksOn::Pull => None,
        }
    }
}

fn starts(entry: &EntryDraft, stages: &[StageDraft], problems: &mut Vec<String>) {
    let started_by: Vec<StartedBy> = match (entry.schedule, entry.events.as_slice()) {
        (true, []) => vec![StartedBy::Schedule],
        (false, events) => events.iter().copied().map(StartedBy::Event).collect(),
        (true, _) => Vec::new(),
    };
    let mut reached = Vec::new();
    reach(&entry.follow.follow.then, stages, &mut reached);
    let number = entry.number;
    for starter in started_by {
        for (operation, lack) in lacks(&entry.follow, starter) {
            problems.push(format!("{} does `{operation}`: {lack}", entry.place()));
        }
        for stage in &reached {
            if let KindDraft::Wait {
                wait: Some(wait), ..
            } = &stage.kind
                && let Some(lack) = starter.lack(WorksOn::Pull)
            {
                problems.push(format!(
                    "the stage `{}` waits for `{wait}`, and entry {number} of `on` leads there: \
                     {lack}",
                    stage.text
                ));
            }
            for (outcome, follow) in stage.kind.next() {
                for (operation, lack) in lacks(follow, starter) {
                    problems.push(format!(
                        "the stage `{}`'s outcome `{outcome}` does `{operation}`, and entry \
                         {number} of `on` leads there: {lack}",
                        stage.text
                    ));
                }
            }
        }
    }
}

/// Each operation of `follow` that a run that `starter` starts cannot do,
/// with the words that say what the run lacks.
fn lacks(follow: &FollowDraft, starter: StartedBy) -> Vec<(Operation, String)> {
    follow
        .operations
        .iter()
        .filter_map(|&operation| Some((operation, starter.lack(operation.works_on()?)?)))
        .collect()
}

/// Adds to `reached` each stage that a path of `then` from `from` reaches
/// among `stages`, those of one scope, with the stages of each loop among
/// them from its `start`, in the order reached. A loop leads on to its
/// `then`.
fn reach<'a>(from: &Then, stages: &'a [StageDraft], reached: &mut Vec<&'a StageDraft>) {
    let mut queue = VecDeque::new();
    if let Then::Stage(to) = from {
        queue.push_back(to.as_str());
    }
    let mut seen = BTreeSet::new();
    while let Some(name) = queue.pop_front() {
        if !seen.insert(name) {
            continue;
        }
        let Some(stage) = stages.iter().find(|stage| stage.text == name) else {
            continue;
        };
        reached.push(stage);
        if let KindDraft::Loop {
            start: Some(start),
            stages: inner,
            ..
        } = &stage.kind
            && let Some(start) = StageName::new(start)
        {
            reach(&Then::Stage(start), inner, reached);
        }
        for then in stage.kind.thens() {
            if let Then::Stage(to) = then {
                queue.push_back(to.as_str());
            }
        }
    }
}
