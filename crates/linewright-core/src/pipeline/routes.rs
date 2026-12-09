//! Where each outcome of each stage leads, resolved from the draft of a
//! pipeline: the groups that it ends, the round of a loop that it starts
//! again and the groups that it enters on its way to an agent stage or a
//! wait. A run and the check of an entry's paths follow the same routes.

use std::collections::BTreeMap;

use super::walk::{KindDraft, StageDraft};
use super::{Arrival, Outcome, StageName, Then, Transition};

/// The routes of a checked pipeline: one for each outcome of each agent
/// stage and wait, and one into each stage from outside its groups.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Resolved {
    around: BTreeMap<StageName, Vec<StageName>>,
    follow: BTreeMap<(StageName, Outcome), Transition>,
    entering: BTreeMap<StageName, Arrival>,
}

impl Resolved {
    /// Every route of `stages`, those of a pipeline without problems;
    /// `None` where one does not resolve.
    pub(super) fn new(stages: &[StageDraft]) -> Option<Resolved> {
        let routes = Routes::new(stages);
        let mut resolved = Resolved::default();
        for (name, placed) in &routes.by_name {
            let name = StageName::new(name)?;
            let around = names(&placed.around)?;
            resolved.around.insert(name.clone(), around);
            resolved
                .entering
                .insert(name.clone(), routes.entering(name.as_str()).ok()?);
            if placed.stage.kind.is_group() {
                continue;
            }
            for (outcome, _) in placed.stage.kind.next() {
                let transition = routes.follow(name.as_str(), outcome)?.ok()?;
                resolved
                    .follow
                    .insert((name.clone(), outcome.clone()), transition);
            }
        }
        Some(resolved)
    }

    pub(super) fn around(&self, name: &StageName) -> &[StageName] {
        self.around.get(name).map_or(&[], Vec::as_slice)
    }

    pub(super) fn follow(&self, name: &StageName, outcome: &Outcome) -> Option<&Transition> {
        self.follow.get(&(name.clone(), outcome.clone()))
    }

    pub(super) fn entering(&self, name: &StageName) -> Option<&Arrival> {
        self.entering.get(name)
    }
}

/// The stages of a draft by name, the first of each name, each with the
/// groups around it.
pub(super) struct Routes<'a> {
    top: &'a [StageDraft],
    by_name: BTreeMap<&'a str, Placed<'a>>,
}

struct Placed<'a> {
    /// The groups around the stage, outermost first.
    around: Vec<&'a StageDraft>,
    stage: &'a StageDraft,
}

/// Why a route does not resolve.
pub(super) enum Stuck<'a> {
    /// It enters this group, which has no `start` among its stages.
    Group(&'a StageDraft),
    /// It leads to a stage that is not there, or whose name is no stage's.
    Lost,
}

impl<'a> Routes<'a> {
    pub(super) fn new(stages: &'a [StageDraft]) -> Routes<'a> {
        fn place<'a>(
            stages: &'a [StageDraft],
            around: &mut Vec<&'a StageDraft>,
            by_name: &mut BTreeMap<&'a str, Placed<'a>>,
        ) {
            for stage in stages {
                by_name.entry(stage.text.as_str()).or_insert(Placed {
                    around: around.clone(),
                    stage,
                });
                if let Some(inner) = stage.kind.stages() {
                    around.push(stage);
                    place(inner, around, by_name);
                    around.pop();
                }
            }
        }
        let mut by_name = BTreeMap::new();
        place(stages, &mut Vec::new(), &mut by_name);
        Routes {
            top: stages,
            by_name,
        }
    }

    /// The stage `name`, the first of that name.
    pub(super) fn stage(&self, name: &str) -> Option<&'a StageDraft> {
        self.by_name.get(name).map(|placed| placed.stage)
    }

    /// Where a run that comes to the stage `name` from outside every group
    /// around it arrives.
    pub(super) fn entering(&self, name: &str) -> Result<Arrival, Stuck<'a>> {
        let placed = self.by_name.get(name).ok_or(Stuck::Lost)?;
        let enters = names(&placed.around).ok_or(Stuck::Lost)?;
        descend(placed.stage, enters, None)
    }

    /// Where the outcome `outcome` of the agent stage or wait `name` leads:
    /// `None` where it is no such stage, the stage has no such outcome, or
    /// a group that it ends has none.
    pub(super) fn follow(
        &self,
        name: &str,
        outcome: &Outcome,
    ) -> Option<Result<Transition, Stuck<'a>>> {
        let placed = self.by_name.get(name)?;
        if placed.stage.kind.is_group() {
            return None;
        }
        let mut then = placed
            .stage
            .kind
            .next()
            .find_map(|(given, then)| (given == outcome).then_some(then))?;
        let mut around = placed.around.clone();
        let mut ends = Vec::new();
        loop {
            match then {
                Then::Stage(to) => {
                    return Some(self.arrive(&around, to).map(|arrival| Transition {
                        ends,
                        to: Some(arrival),
                    }));
                }
                Then::End => match around.pop() {
                    None => return Some(Ok(Transition { ends, to: None })),
                    Some(group) => {
                        let Some(ended) = group.name.clone() else {
                            return Some(Err(Stuck::Lost));
                        };
                        ends.push(ended);
                        then = group
                            .kind
                            .next()
                            .find_map(|(given, to)| (given == outcome).then_some(to))?;
                    }
                },
            }
        }
    }

    /// Where a run arrives that goes on to the stage `to` after the group
    /// `group`: a stage beside it.
    pub(super) fn arrive_after(
        &self,
        group: &'a StageDraft,
        to: &StageName,
    ) -> Result<Arrival, Stuck<'a>> {
        let placed = self.by_name.get(group.text.as_str()).ok_or(Stuck::Lost)?;
        self.arrive(&placed.around, to)
    }

    /// Where a run arrives that goes to the stage `to` from a stage in the
    /// groups `around`, outermost first: a stage of the innermost.
    fn arrive(&self, around: &[&'a StageDraft], to: &StageName) -> Result<Arrival, Stuck<'a>> {
        let (stages, new_round_of) = match around.last() {
            None => (self.top, None),
            Some(group) => {
                let again = match &group.kind {
                    KindDraft::Group {
                        rounds: Some(_),
                        start: Some(start),
                        ..
                    } if start == to.as_str() => group.name.clone(),
                    KindDraft::Agent { .. } | KindDraft::Wait { .. } | KindDraft::Group { .. } => {
                        None
                    }
                };
                (group.kind.stages().unwrap_or_default(), again)
            }
        };
        let stage = stages
            .iter()
            .find(|stage| stage.text == to.as_str())
            .ok_or(Stuck::Lost)?;
        descend(stage, Vec::new(), new_round_of)
    }
}

/// The names of `stages`; `None` where one has none.
fn names(stages: &[&StageDraft]) -> Option<Vec<StageName>> {
    stages.iter().map(|stage| stage.name.clone()).collect()
}

/// Where a run arrives that comes to `stage`, having entered the groups
/// `enters`, outermost first: at `stage` itself, or for a group, down
/// through each `start`.
fn descend(
    stage: &StageDraft,
    mut enters: Vec<StageName>,
    new_round_of: Option<StageName>,
) -> Result<Arrival, Stuck<'_>> {
    let name = stage.name.clone().ok_or(Stuck::Lost)?;
    match &stage.kind {
        KindDraft::Agent { .. } | KindDraft::Wait { .. } => Ok(Arrival {
            new_round_of,
            enters,
            stage: name,
        }),
        KindDraft::Group { start, .. } => {
            let stages = stage.kind.stages().unwrap_or_default();
            enters.push(name);
            let start = start
                .as_ref()
                .and_then(|start| stages.iter().find(|own| &own.text == start))
                .ok_or(Stuck::Group(stage))?;
            descend(start, enters, new_round_of)
        }
    }
}
