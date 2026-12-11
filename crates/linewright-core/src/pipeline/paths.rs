//! The problems of a pipeline that no one place shows: names that more than
//! one stage has, workers and the stages that name them, where each `then`
//! leads, paths back to a stage in a list of stages other than a loop's,
//! and the outputs and waits that the event of an entry of `on` rules out
//! where its paths lead.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use super::routes::{Routes, Stuck};
use super::walk::{Draft, EntryDraft, KindDraft, StageDraft};
use super::{Arrival, Then};
use crate::outputs::Needs;
use crate::store::filters::{EventName, ItemOf};

/// The problems that no one place of `draft` shows, each a text.
pub(super) fn check(draft: &Draft) -> Vec<String> {
    let mut problems = Vec::new();
    let index = Index::new(&draft.stages);
    shared_names(&draft.stages, &mut problems);
    workers(draft, &mut problems);
    thens(&draft.stages, None, &index, &mut problems);
    for entry in &draft.on {
        if let Some(to) = &entry.then {
            lead(
                &entry.place(),
                to.as_str(),
                ThenIn::Entry,
                &index,
                &mut problems,
            );
        }
    }
    cycles(&draft.stages, &mut problems);
    let routes = Routes::new(&draft.stages);
    for entry in &draft.on {
        starts(entry, &routes, &mut problems);
    }
    problems
}

/// Where a stage is: outside every group, or directly in the group of this
/// name.
type Scope<'a> = Option<&'a str>;

/// Where a `then` is.
#[derive(Clone, Copy)]
enum ThenIn<'a> {
    /// In a stage of `scope`.
    Stage(Scope<'a>),
    /// In an entry of `on`, which may name a stage at any depth.
    Entry,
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

/// Calls `f` on each stage, groups' own included, with its scope, in the
/// file's order.
fn each<'a>(
    stages: &'a [StageDraft],
    scope: Scope<'a>,
    f: &mut impl FnMut(&'a StageDraft, Scope<'a>),
) {
    for stage in stages {
        f(stage, scope);
        if let Some(inner) = stage.kind.stages() {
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
                    "the stage `{}` uses the worker `{}`, which is not in `workers`",
                    stage.text, worker.text
                ));
            }
        }
    });
    for worker in &draft.workers {
        if !named.contains(worker.text.as_str()) {
            problems.push(format!("no stage uses the worker `{}`", worker.text));
        }
    }
}

fn thens(stages: &[StageDraft], scope: Scope<'_>, index: &Index<'_>, problems: &mut Vec<String>) {
    for stage in stages {
        if let KindDraft::Group {
            start: Some(start),
            stages: Some(inner),
            ..
        } = &stage.kind
            && !inner.iter().any(|own| &own.text == start)
        {
            problems.push(format!(
                "the group `{}` starts with `{start}`, which is not a stage of the group",
                stage.text
            ));
        }
        for (outcome, then) in stage.kind.next() {
            if let Then::Stage(to) = then {
                let from = format!("the stage `{}`'s outcome `{outcome}`", stage.text);
                lead(&from, to.as_str(), ThenIn::Stage(scope), index, problems);
            }
        }
        if let Some(inner) = stage.kind.stages() {
            thens(inner, Some(&stage.text), index, problems);
        }
    }
}

/// Adds the problem, if any, of `from`, a `then` in `at`, leading to the
/// stage `to`.
fn lead(from: &str, to: &str, at: ThenIn<'_>, index: &Index<'_>, problems: &mut Vec<String>) {
    let Some(first) = index.scopes(to).first() else {
        problems.push(format!("{from} leads to `{to}`, which is not a stage"));
        return;
    };
    let ThenIn::Stage(scope) = at else {
        return;
    };
    if index.has(to, scope) {
        return;
    }
    problems.push(match (scope, first) {
        (Some(within), _) => format!(
            "{from} leads to `{to}`, which is not a stage of the group `{within}`: a stage in a \
             group must lead to a stage of the same group, or `end`"
        ),
        (None, Some(within)) => format!(
            "{from} leads to `{to}`, which is a stage of the group `{within}`: a stage outside \
             a group must lead to the group"
        ),
        (None, None) => return,
    });
}

/// A problem for each path back to a stage in `stages`, and in the stages
/// of each group in them, but for those of a loop: the shortest from each
/// stage that is on one, but for a path through the same stages as one
/// already given.
fn cycles(stages: &[StageDraft], problems: &mut Vec<String>) {
    let by_name: BTreeMap<&str, &StageDraft> = stages
        .iter()
        .rev()
        .map(|stage| (stage.text.as_str(), stage))
        .collect();
    let mut given: Vec<BTreeSet<&str>> = Vec::new();
    for stage in stages {
        let name = stage.text.as_str();
        let Some(path) = path_back(name, &by_name) else {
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
    for stage in stages {
        if let Some(inner) = stage.kind.stages() {
            cycles_in(stage, inner, problems);
        }
    }
}

/// [`cycles`] of the group `group`, whose own stages are `stages`: those
/// of the groups in them, but for a loop's.
fn cycles_in(group: &StageDraft, stages: &[StageDraft], problems: &mut Vec<String>) {
    if group.kind.is_loop() {
        for own in stages {
            if let Some(deeper) = own.kind.stages() {
                cycles_in(own, deeper, problems);
            }
        }
    } else {
        cycles(stages, problems);
    }
}

/// The shortest path of `then` from the stage `name`, among the stages of
/// one list, `by_name`, back to it: its stages but for the first, the last
/// being `name`.
fn path_back<'a>(
    name: &'a str,
    by_name: &BTreeMap<&'a str, &'a StageDraft>,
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
                Then::Stage(to) if by_name.contains_key(to.as_str()) => Some(to.as_str()),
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
            if !came_from.contains_key(to) {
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

/// What a run has from its start, by the event that started it.
struct Has {
    item: Option<ItemIs>,
    branch: bool,
    /// Whether it has a pull request, or may open one.
    pull: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemIs {
    Issue,
    Pull,
}

/// What a run that `event` starts has. A run whose item the store may not
/// link has no item, as far as a check of the files goes.
fn has(event: EventName) -> Has {
    let closed = matches!(
        event,
        EventName::PullRequestMerged | EventName::PullRequestClosed
    );
    match event.item() {
        ItemOf::Issue => Has {
            item: Some(ItemIs::Issue),
            branch: true,
            pull: true,
        },
        ItemOf::Pull => Has {
            item: Some(ItemIs::Pull),
            branch: !closed,
            pull: true,
        },
        ItemOf::LinkedPull | ItemOf::None => Has {
            item: None,
            branch: false,
            pull: false,
        },
    }
}

/// Where a run that `event` starts lacks what an output that writes to
/// `need` needs, the words that say what the run lacks.
fn lack(event: EventName, need: Needs) -> Option<String> {
    let has = has(event);
    let lacks = |what: &str| Some(format!("a run that `{event}` starts has no {what}"));
    match need {
        Needs::Item | Needs::Issue if has.item.is_none() => lacks("item"),
        Needs::Issue if has.item == Some(ItemIs::Pull) => Some(format!(
            "the item of a run that `{event}` starts is a pull request, not an issue"
        )),
        Needs::Branch if !has.branch => lacks("branch"),
        Needs::Pull if !has.pull => lacks("pull request"),
        Needs::Item | Needs::Issue | Needs::Branch | Needs::Pull => None,
    }
}

fn starts(entry: &EntryDraft, routes: &Routes<'_>, problems: &mut Vec<String>) {
    let (Some(event), Some(then)) = (entry.event, &entry.then) else {
        return;
    };
    let reached = reach(routes, then.as_str());
    let number = entry.number;
    for stage in &reached {
        if let KindDraft::Wait {
            wait: Some(wait), ..
        } = &stage.kind
            && let Some(lack) = lack(event, Needs::Pull)
        {
            problems.push(format!(
                "the stage `{}` waits for `{wait}`, and entry {number} of `on` leads there: \
                 {lack}",
                stage.text
            ));
        }
        if let KindDraft::Agent { can, .. } = &stage.kind {
            for settings in can.iter() {
                let output = settings.output();
                if let Some(lack) = output.needs(settings).and_then(|need| lack(event, need)) {
                    problems.push(format!(
                        "the stage `{}` can ask for `{output}`, and entry {number} of `on` leads \
                         there: {lack}",
                        stage.text
                    ));
                }
            }
        }
    }
}

/// Each agent stage and wait that a run reaches from the stage `from`, at
/// any depth, by the routes of a run, in the order reached. A
/// group that it comes to leads on to each stage that follows the group,
/// as does a group that it cannot enter for want of a `start` among its
/// stages.
fn reach<'a>(routes: &Routes<'a>, from: &str) -> Vec<&'a StageDraft> {
    let mut walk = Reach {
        routes,
        queue: VecDeque::new(),
        left: BTreeSet::new(),
    };
    walk.arrive(routes.entering(from));
    let mut seen = BTreeSet::new();
    let mut reached = Vec::new();
    while let Some(stage) = walk.queue.pop_front() {
        if !seen.insert(stage.text.as_str()) {
            continue;
        }
        reached.push(stage);
        for (outcome, _) in stage.kind.next() {
            match routes.follow(&stage.text, outcome) {
                Some(Ok(transition)) => {
                    if let Some(to) = transition.to() {
                        walk.arrive(Ok(to.clone()));
                    }
                }
                Some(Err(stuck)) => walk.arrive(Err(stuck)),
                None => {}
            }
        }
    }
    reached
}

/// The stages that a reach has yet to go on from.
struct Reach<'r, 'a> {
    routes: &'r Routes<'a>,
    queue: VecDeque<&'a StageDraft>,
    /// The groups whose following stages it has gone on to, by name.
    left: BTreeSet<&'a str>,
}

impl<'a> Reach<'_, 'a> {
    fn arrive(&mut self, arrived: Result<Arrival, Stuck<'a>>) {
        match arrived {
            Ok(arrival) => {
                if let Some(stage) = self.routes.stage(arrival.stage().as_str()) {
                    self.queue.push_back(stage);
                }
            }
            Err(Stuck::Group(group)) => self.leave(group),
            Err(Stuck::Lost) => {}
        }
    }

    /// Goes on to each stage that follows `group`.
    fn leave(&mut self, group: &'a StageDraft) {
        if !self.left.insert(group.text.as_str()) {
            return;
        }
        for then in group.kind.thens() {
            if let Then::Stage(to) = then {
                let after = self.routes.arrive_after(group, to);
                self.arrive(after);
            }
        }
    }
}
