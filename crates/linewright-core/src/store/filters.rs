//! The store's events by name, with the filter keys that each takes, and
//! whether an event fits an entry's filter.

use globset::{GlobBuilder, GlobMatcher};

use crate::domain::{Login, Number};
use crate::store::events::{ActorKind, EventFacts, ItemState};
use crate::store::json::{EventJson, NonEmpty, ReviewState, WorkflowRunJson};
use crate::workflow_run::AttemptConclusion;

/// An event of the store that starts runs, by its name in a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EventName {
    IssueCreated,
    IssueLabeled,
    IssueAssigned,
    IssueCommented,
    IssueClosed,
    PullRequestOpened,
    PullRequestClosed,
    PullRequestMerged,
    PullRequestConflicted,
    PullRequestCommented,
    PullRequestReviewSubmitted,
    WorkflowRunCompleted,
    CronFired,
}

/// What the run that an event starts has as its item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemOf {
    Issue,
    Pull,
    /// The pull request that the store links to it, where it links exactly
    /// one.
    LinkedPull,
    None,
}

impl EventName {
    pub const ALL: [EventName; 13] = [
        EventName::IssueCreated,
        EventName::IssueLabeled,
        EventName::IssueAssigned,
        EventName::IssueCommented,
        EventName::IssueClosed,
        EventName::PullRequestOpened,
        EventName::PullRequestClosed,
        EventName::PullRequestMerged,
        EventName::PullRequestConflicted,
        EventName::PullRequestCommented,
        EventName::PullRequestReviewSubmitted,
        EventName::WorkflowRunCompleted,
        EventName::CronFired,
    ];

    /// Its name, such as `issue_labeled`.
    pub fn name(self) -> &'static str {
        match self {
            EventName::IssueCreated => "issue_created",
            EventName::IssueLabeled => "issue_labeled",
            EventName::IssueAssigned => "issue_assigned",
            EventName::IssueCommented => "issue_commented",
            EventName::IssueClosed => "issue_closed",
            EventName::PullRequestOpened => "pull_request_opened",
            EventName::PullRequestClosed => "pull_request_closed",
            EventName::PullRequestMerged => "pull_request_merged",
            EventName::PullRequestConflicted => "pull_request_conflicted",
            EventName::PullRequestCommented => "pull_request_commented",
            EventName::PullRequestReviewSubmitted => "pull_request_review_submitted",
            EventName::WorkflowRunCompleted => "workflow_run_completed",
            EventName::CronFired => "cron_fired",
        }
    }

    /// The event named `name`, or `None` where no event has that name.
    pub fn from_name(name: &str) -> Option<EventName> {
        EventName::ALL
            .into_iter()
            .find(|event| event.name() == name)
    }

    /// The filter keys that the event takes, in the order of the store's
    /// table of events.
    pub fn keys(self) -> &'static [FilterKey] {
        use FilterKey::{
            Assignees, Authors, BaseBranches, Branches, Conclusions, Keywords, Labels, Mentioned,
            Paths, PrNumbers, ReviewStates, SkipBots, States, Workflows,
        };
        match self {
            EventName::IssueCreated => &[Labels, Assignees, Authors, Keywords, States, SkipBots],
            EventName::IssueLabeled | EventName::IssueAssigned | EventName::IssueClosed => {
                &[Labels, Assignees, Authors, States, SkipBots]
            }
            EventName::IssueCommented | EventName::PullRequestCommented => {
                &[Labels, Authors, Keywords, States, SkipBots]
            }
            EventName::PullRequestOpened => &[
                BaseBranches,
                PrNumbers,
                Paths,
                Assignees,
                Authors,
                Labels,
                Keywords,
                States,
                SkipBots,
            ],
            EventName::PullRequestClosed | EventName::PullRequestMerged => &[
                BaseBranches,
                PrNumbers,
                Paths,
                Assignees,
                Authors,
                Labels,
                States,
                SkipBots,
            ],
            EventName::PullRequestConflicted => &[
                BaseBranches,
                PrNumbers,
                Paths,
                Assignees,
                Authors,
                Labels,
                States,
            ],
            EventName::PullRequestReviewSubmitted => &[
                Mentioned,
                Labels,
                ReviewStates,
                Authors,
                Keywords,
                States,
                SkipBots,
            ],
            EventName::WorkflowRunCompleted => {
                &[Conclusions, Branches, Workflows, Labels, Authors, SkipBots]
            }
            EventName::CronFired => &[],
        }
    }

    /// What the run that it starts has as its item.
    pub fn item(self) -> ItemOf {
        match self {
            EventName::IssueCreated
            | EventName::IssueLabeled
            | EventName::IssueAssigned
            | EventName::IssueCommented
            | EventName::IssueClosed => ItemOf::Issue,
            EventName::PullRequestOpened
            | EventName::PullRequestClosed
            | EventName::PullRequestMerged
            | EventName::PullRequestConflicted
            | EventName::PullRequestCommented
            | EventName::PullRequestReviewSubmitted => ItemOf::Pull,
            EventName::WorkflowRunCompleted => ItemOf::LinkedPull,
            EventName::CronFired => ItemOf::None,
        }
    }

    /// The name of `event`.
    pub fn of(event: &EventJson) -> EventName {
        match event {
            EventJson::IssueCreated { .. } => EventName::IssueCreated,
            EventJson::IssueLabeled { .. } => EventName::IssueLabeled,
            EventJson::IssueAssigned { .. } => EventName::IssueAssigned,
            EventJson::IssueCommented { .. } => EventName::IssueCommented,
            EventJson::IssueClosed { .. } => EventName::IssueClosed,
            EventJson::PullRequestOpened { .. } => EventName::PullRequestOpened,
            EventJson::PullRequestClosed { .. } => EventName::PullRequestClosed,
            EventJson::PullRequestMerged { .. } => EventName::PullRequestMerged,
            EventJson::PullRequestConflicted => EventName::PullRequestConflicted,
            EventJson::PullRequestCommented { .. } => EventName::PullRequestCommented,
            EventJson::PullRequestReviewSubmitted { .. } => EventName::PullRequestReviewSubmitted,
            EventJson::WorkflowRunCompleted(_) => EventName::WorkflowRunCompleted,
            EventJson::CronFired { .. } => EventName::CronFired,
        }
    }
}

impl std::fmt::Display for EventName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A key of an entry's filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FilterKey {
    Labels,
    Assignees,
    Authors,
    Mentioned,
    Keywords,
    ReviewStates,
    BaseBranches,
    Branches,
    Paths,
    PrNumbers,
    Workflows,
    Conclusions,
    States,
    SkipBots,
}

impl FilterKey {
    pub const ALL: [FilterKey; 14] = [
        FilterKey::Labels,
        FilterKey::Assignees,
        FilterKey::Authors,
        FilterKey::Mentioned,
        FilterKey::Keywords,
        FilterKey::ReviewStates,
        FilterKey::BaseBranches,
        FilterKey::Branches,
        FilterKey::Paths,
        FilterKey::PrNumbers,
        FilterKey::Workflows,
        FilterKey::Conclusions,
        FilterKey::States,
        FilterKey::SkipBots,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FilterKey::Labels => "labels",
            FilterKey::Assignees => "assignees",
            FilterKey::Authors => "authors",
            FilterKey::Mentioned => "mentioned",
            FilterKey::Keywords => "keywords",
            FilterKey::ReviewStates => "review_states",
            FilterKey::BaseBranches => "base_branches",
            FilterKey::Branches => "branches",
            FilterKey::Paths => "paths",
            FilterKey::PrNumbers => "pr_numbers",
            FilterKey::Workflows => "workflows",
            FilterKey::Conclusions => "conclusions",
            FilterKey::States => "states",
            FilterKey::SkipBots => "skip_bots",
        }
    }

    /// The key named `name`, or `None` where no event takes one so named.
    pub fn from_name(name: &str) -> Option<FilterKey> {
        FilterKey::ALL.into_iter().find(|key| key.name() == name)
    }
}

impl std::fmt::Display for FilterKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// What a filter key must match: `in` where one of its values fits, and
/// `not_in` where none of its values fits. No value is in both. Both empty,
/// it matches everything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Matcher<T> {
    r#in: Vec<T>,
    not_in: Vec<T>,
}

impl<T: PartialEq> Matcher<T> {
    /// The matcher of `in` and `not_in`.
    ///
    /// # Errors
    ///
    /// The first value of `in` that `not_in` also holds.
    pub fn new(r#in: Vec<T>, not_in: Vec<T>) -> Result<Matcher<T>, T> {
        if let Some(i) = r#in.iter().position(|value| not_in.contains(value)) {
            return Err(r#in.into_iter().nth(i).expect("the index is in the list"));
        }
        Ok(Matcher { r#in, not_in })
    }
}

impl<T> Matcher<T> {
    pub fn is_empty(&self) -> bool {
        self.r#in.is_empty() && self.not_in.is_empty()
    }

    pub fn r#in(&self) -> &[T] {
        &self.r#in
    }

    pub fn not_in(&self) -> &[T] {
        &self.not_in
    }

    /// Whether it matches, where `fits` says whether a value fits: `in` and
    /// `not_in` each against the same facts.
    fn matches(&self, fits: impl Fn(&T) -> bool) -> bool {
        self.matches_apart(&fits, &fits)
    }

    /// Whether it matches, `in` by `in_fits` and `not_in` by `not_in_fits`.
    fn matches_apart(
        &self,
        in_fits: impl Fn(&T) -> bool,
        not_in_fits: impl Fn(&T) -> bool,
    ) -> bool {
        (self.r#in.is_empty() || self.r#in.iter().any(in_fits))
            && !self.not_in.iter().any(not_in_fits)
    }

    /// Whether it matches facts that may be missing, where no value fits
    /// them.
    fn matches_some<F>(&self, facts: Option<F>, fits: impl Fn(&F, &T) -> bool) -> bool {
        match facts {
            None => self.r#in.is_empty(),
            Some(facts) => self.matches(|value| fits(&facts, value)),
        }
    }

    /// Whether it matches the facts of an item that may be missing: a
    /// matcher that is not empty matches nothing where it is.
    fn matches_of_item<F>(&self, facts: Option<F>, fits: impl Fn(&F, &T) -> bool) -> bool {
        match facts {
            None => self.is_empty(),
            Some(facts) => self.matches(|value| fits(&facts, value)),
        }
    }
}

/// A glob of paths in the repository, from its root, where `*` matches
/// within one part of a path and `**` across parts.
#[derive(Clone, Debug)]
pub struct PathGlob {
    pattern: String,
    matcher: GlobMatcher,
}

/// A pattern that is not a glob, with the parser's error.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{error}")]
pub struct GlobError {
    pub pattern: String,
    pub error: String,
}

impl PathGlob {
    /// The glob of `pattern`.
    ///
    /// # Errors
    ///
    /// Where `pattern` is not a glob.
    pub fn new(pattern: &str) -> Result<PathGlob, GlobError> {
        GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map(|glob| PathGlob {
                pattern: pattern.to_string(),
                matcher: glob.compile_matcher(),
            })
            .map_err(|e| GlobError {
                pattern: pattern.to_string(),
                error: e.kind().to_string(),
            })
    }

    pub fn pattern(&self) -> &str {
        &self.pattern
    }

    pub fn matches(&self, path: &str) -> bool {
        self.matcher.is_match(path)
    }
}

impl PartialEq for PathGlob {
    fn eq(&self, other: &PathGlob) -> bool {
        self.pattern == other.pattern
    }
}

impl Eq for PathGlob {}

/// Which events of bots `skip_bots` keeps from fitting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SkipBots {
    /// Those of a bot or of Linewright's own account.
    #[default]
    All,
    /// Those of Linewright's own account.
    OnlySelf,
    None,
}

impl SkipBots {
    pub fn from_name(name: &str) -> Option<SkipBots> {
        match name {
            "all" => Some(SkipBots::All),
            "self" => Some(SkipBots::OnlySelf),
            "none" => Some(SkipBots::None),
            _ => None,
        }
    }

    /// Whether an event that `by` caused fits: `None` for what no one did.
    fn fits(self, by: Option<ActorKind>) -> bool {
        match (self, by) {
            (SkipBots::None, _) | (_, None) => true,
            (SkipBots::All, Some(kind)) => kind == ActorKind::Person,
            (SkipBots::OnlySelf, Some(kind)) => kind != ActorKind::Linewright,
        }
    }
}

/// A filter key with what it must match.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyMatcher {
    Labels(Matcher<String>),
    Assignees(Matcher<Login>),
    Authors(Matcher<Login>),
    Mentioned(Matcher<String>),
    Keywords(Matcher<String>),
    ReviewStates(Matcher<ReviewState>),
    BaseBranches(Matcher<String>),
    Branches(Matcher<String>),
    Paths(Matcher<PathGlob>),
    PrNumbers(Matcher<Number>),
    Workflows(Matcher<String>),
    Conclusions(Matcher<String>),
    States(Matcher<ItemState>),
    SkipBots(SkipBots),
}

impl KeyMatcher {
    pub fn key(&self) -> FilterKey {
        match self {
            KeyMatcher::Labels(_) => FilterKey::Labels,
            KeyMatcher::Assignees(_) => FilterKey::Assignees,
            KeyMatcher::Authors(_) => FilterKey::Authors,
            KeyMatcher::Mentioned(_) => FilterKey::Mentioned,
            KeyMatcher::Keywords(_) => FilterKey::Keywords,
            KeyMatcher::ReviewStates(_) => FilterKey::ReviewStates,
            KeyMatcher::BaseBranches(_) => FilterKey::BaseBranches,
            KeyMatcher::Branches(_) => FilterKey::Branches,
            KeyMatcher::Paths(_) => FilterKey::Paths,
            KeyMatcher::PrNumbers(_) => FilterKey::PrNumbers,
            KeyMatcher::Workflows(_) => FilterKey::Workflows,
            KeyMatcher::Conclusions(_) => FilterKey::Conclusions,
            KeyMatcher::States(_) => FilterKey::States,
            KeyMatcher::SkipBots(_) => FilterKey::SkipBots,
        }
    }

    fn fits(&self, facts: &Facts<'_>) -> bool {
        let event = facts.event;
        let item = facts.item;
        match self {
            KeyMatcher::Labels(matcher) => {
                let item_labels = item.map(|item| item.labels);
                let has = |labels: &&[String], label: &String| {
                    labels.iter().any(|had| had.eq_ignore_ascii_case(label))
                };
                match added_label(facts.json) {
                    Some(added) => matcher.matches_apart(
                        |label| added.eq_ignore_ascii_case(label),
                        |label| item_labels.is_some_and(|labels| has(&labels, label)),
                    ),
                    None => matcher.matches_of_item(item_labels, has),
                }
            }
            KeyMatcher::Assignees(matcher) => matcher
                .matches_of_item(item.map(|item| item.assignees), |assignees, login| {
                    assignees.contains(login)
                }),
            KeyMatcher::Authors(matcher) => matcher
                .matches_of_item(item.map(|item| item.author), |author, login| {
                    *author == login
                }),
            KeyMatcher::Mentioned(matcher) => {
                let mentioned = event.new_text.as_deref().map(mentions);
                matcher.matches_some(mentioned, |mentioned, name| {
                    mentioned.iter().any(|m| m.eq_ignore_ascii_case(name))
                })
            }
            KeyMatcher::Keywords(matcher) => {
                let text = event.new_text.as_deref().map(str::to_lowercase);
                matcher.matches_some(text, |text, keyword| text.contains(&keyword.to_lowercase()))
            }
            KeyMatcher::ReviewStates(matcher) => {
                matcher.matches_some(event.review_state, |state, given| state == given)
            }
            KeyMatcher::BaseBranches(matcher) => {
                matcher.matches_some(event.base.as_ref(), |base, given| *base == given)
            }
            KeyMatcher::Branches(matcher) => {
                let branch = workflow_run(facts.json).and_then(|run| run.branch.as_ref());
                matcher.matches_some(branch, |branch, given| *branch == given)
            }
            KeyMatcher::Paths(matcher) => {
                matcher.matches(|glob| event.paths.iter().any(|path| glob.matches(path)))
            }
            KeyMatcher::PrNumbers(matcher) => {
                matcher.matches_of_item(item.map(|item| item.number), |n, given| n == given)
            }
            KeyMatcher::Workflows(matcher) => {
                let workflow = workflow_run(facts.json).map(|run| &run.workflow);
                matcher.matches_some(workflow, |workflow, given| *workflow == given)
            }
            KeyMatcher::Conclusions(matcher) => {
                let conclusion = workflow_run(facts.json).map(|run| match &run.conclusion {
                    AttemptConclusion::Known(known) => known.wire(),
                    AttemptConclusion::Other(other) => other.as_str(),
                });
                matcher.matches_some(conclusion, |conclusion, given| conclusion == given)
            }
            KeyMatcher::States(matcher) => {
                matcher.matches_some(event.state, |state, given| state == given)
            }
            KeyMatcher::SkipBots(skip) => {
                skip.fits(event.actor.as_ref().map(crate::store::events::Actor::kind))
            }
        }
    }
}

/// The label that a label event adds.
fn added_label(event: &EventJson) -> Option<&str> {
    if let EventJson::IssueLabeled { label, .. } = event {
        Some(label)
    } else {
        None
    }
}

/// The workflow run of `event`, where it is one's.
fn workflow_run(event: &EventJson) -> Option<&WorkflowRunJson> {
    if let EventJson::WorkflowRunCompleted(run) = event {
        Some(run)
    } else {
        None
    }
}

/// The accounts and teams that `text` mentions, as `login` or `org/team`.
fn mentions(text: &str) -> Vec<String> {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let mut found = Vec::new();
    let mut before: Option<char> = None;
    for (i, c) in text.char_indices() {
        if c == '@' && !before.is_some_and(|b| word(b) || b == '`') {
            let after = &text[i + 1..];
            let login_len = after
                .find(|after_c: char| !(after_c.is_ascii_alphanumeric() || after_c == '-'))
                .unwrap_or(after.len());
            if login_len > 0 {
                let mut name = after[..login_len].to_string();
                let tail = &after[login_len..];
                if let Some(team) = tail.strip_prefix('/') {
                    let team_len = team.find(|in_team| !word(in_team)).unwrap_or(team.len());
                    if team_len > 0 {
                        name = format!("{name}/{}", &team[..team_len]);
                    }
                }
                found.push(name);
            }
        }
        before = Some(c);
    }
    found
}

/// Why there is no filter of an event with keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterError {
    /// The event is `cron_fired`.
    CronFired,
    /// The event does not take these keys.
    Refused(NonEmpty<FilterKey>),
}

/// An entry's filter, for an event but `cron_fired`: the keys that its event
/// takes, each at most once.
/// `skip_bots` left out is `all`, for an event that takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    event: EventName,
    keys: Vec<KeyMatcher>,
}

impl Filter {
    /// The filter of `event` with `keys`, a later key in place of an earlier
    /// one of the same name.
    ///
    /// # Errors
    ///
    /// [`FilterError::CronFired`] for `cron_fired`, which a schedule starts
    /// and no filter fits, or else the keys given that `event` does not
    /// take, in the order given.
    pub fn new(event: EventName, keys: Vec<KeyMatcher>) -> Result<Filter, FilterError> {
        if event == EventName::CronFired {
            return Err(FilterError::CronFired);
        }
        let refused: Vec<FilterKey> = keys
            .iter()
            .map(KeyMatcher::key)
            .filter(|key| !event.keys().contains(key))
            .collect();
        if let Some(refused) = NonEmpty::from_vec(refused) {
            return Err(FilterError::Refused(refused));
        }
        let mut kept: Vec<KeyMatcher> = Vec::new();
        for key in keys {
            kept.retain(|had| had.key() != key.key());
            kept.push(key);
        }
        if event.keys().contains(&FilterKey::SkipBots)
            && !kept.iter().any(|key| key.key() == FilterKey::SkipBots)
        {
            kept.push(KeyMatcher::SkipBots(SkipBots::default()));
        }
        Ok(Filter { event, keys: kept })
    }

    pub fn event(&self) -> EventName {
        self.event
    }

    /// The matcher of `key`, where the filter has one.
    pub fn get(&self, key: FilterKey) -> Option<&KeyMatcher> {
        self.keys.iter().find(|matcher| matcher.key() == key)
    }

    /// Whether the event of `facts` is this filter's event, and every key
    /// matches it.
    pub fn fits(&self, facts: &Facts<'_>) -> bool {
        EventName::of(facts.json) == self.event && self.keys.iter().all(|key| key.fits(facts))
    }
}

/// What a filter reads: the event, and its item as the store shows it now.
#[derive(Clone, Copy, Debug)]
pub struct Facts<'a> {
    pub json: &'a EventJson,
    pub event: &'a EventFacts,
    /// `None` for an event without an item.
    pub item: Option<ItemFacts<'a>>,
}

/// What the store shows of an event's item that a filter reads.
#[derive(Clone, Copy, Debug)]
pub struct ItemFacts<'a> {
    pub number: Number,
    pub labels: &'a [String],
    pub assignees: &'a [Login],
    /// Who opened it.
    pub author: &'a Login,
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;
    use crate::store::events::Actor;
    use crate::store::json::WorkflowRunJson;
    use crate::workflow_run::Conclusion;

    const LINEWRIGHT: &str = "linewright";

    fn texts(values: &[&str]) -> Vec<String> {
        values.iter().map(ToString::to_string).collect()
    }

    fn matcher(r#in: &[&str], not_in: &[&str]) -> Matcher<String> {
        Matcher::new(texts(r#in), texts(not_in)).unwrap()
    }

    fn by(login: &str) -> Actor {
        Actor::of(Login::new(login), &Login::new(LINEWRIGHT))
    }

    /// An event by `actor` on an item left open.
    fn facts(actor: &str) -> EventFacts {
        EventFacts {
            actor: Some(by(actor)),
            state: Some(ItemState::Open),
            ..EventFacts::default()
        }
    }

    /// Issue #42, opened by alice, with `labels`.
    struct Item {
        labels: Vec<String>,
        assignees: Vec<Login>,
        author: Login,
    }

    fn item(labels: &[&str]) -> Item {
        Item {
            labels: texts(labels),
            assignees: vec![Login::new("bob")],
            author: Login::new("alice"),
        }
    }

    fn fits(filter: &Filter, json: &EventJson, event: &EventFacts, item: Option<&Item>) -> bool {
        filter.fits(&Facts {
            json,
            event,
            item: item.map(|item| ItemFacts {
                number: Number(42),
                labels: &item.labels,
                assignees: &item.assignees,
                author: &item.author,
            }),
        })
    }

    fn filter(event: EventName, keys: Vec<KeyMatcher>) -> Filter {
        Filter::new(event, keys).unwrap()
    }

    fn labeled(label: &str) -> EventJson {
        EventJson::IssueLabeled {
            label: label.into(),
            actor: Login::new("alice"),
        }
    }

    fn commented() -> EventJson {
        EventJson::IssueCommented {
            actor: Login::new("alice"),
        }
    }

    #[test_log::test]
    fn the_events_are_known_by_their_names_and_no_other_name_is_an_event() {
        let names: Vec<&str> = EventName::ALL.iter().map(|e| e.name()).collect();
        assert_eq!(
            names,
            [
                "issue_created",
                "issue_labeled",
                "issue_assigned",
                "issue_commented",
                "issue_closed",
                "pull_request_opened",
                "pull_request_closed",
                "pull_request_merged",
                "pull_request_conflicted",
                "pull_request_commented",
                "pull_request_review_submitted",
                "workflow_run_completed",
                "cron_fired",
            ]
        );
        for name in names {
            assert_eq!(EventName::from_name(name).unwrap().name(), name);
        }
        for other in [
            "issue_mentioned",
            "pull_request_labeled",
            "push",
            "commit_status",
        ] {
            assert_eq!(EventName::from_name(other), None, "{other}");
        }
    }

    #[test_log::test]
    fn an_event_takes_the_keys_of_its_row_and_no_other() {
        assert_eq!(
            Filter::new(
                EventName::PullRequestConflicted,
                vec![
                    KeyMatcher::Keywords(matcher(&["x"], &[])),
                    KeyMatcher::SkipBots(SkipBots::None),
                    KeyMatcher::Labels(matcher(&["x"], &[])),
                ]
            ),
            Err(FilterError::Refused(NonEmpty::new(
                FilterKey::Keywords,
                vec![FilterKey::SkipBots]
            )))
        );
        assert_eq!(
            Filter::new(EventName::CronFired, vec![]),
            Err(FilterError::CronFired)
        );
        assert_eq!(
            EventName::IssueCommented.keys(),
            [
                FilterKey::Labels,
                FilterKey::Authors,
                FilterKey::Keywords,
                FilterKey::States,
                FilterKey::SkipBots
            ]
        );
        assert_eq!(EventName::CronFired.keys(), []);
    }

    #[test_log::test]
    fn a_value_in_both_in_and_not_in_is_refused() {
        assert_eq!(
            Matcher::new(texts(&["a", "b"]), texts(&["c", "b"])),
            Err("b".to_string())
        );
    }

    #[test_log::test]
    fn in_fits_where_one_value_fits_and_not_in_where_none_does() {
        let any_of = filter(
            EventName::IssueCommented,
            vec![KeyMatcher::Labels(matcher(&["bug", "needs-info"], &[]))],
        );
        let none_of = filter(
            EventName::IssueCommented,
            vec![KeyMatcher::Labels(matcher(&[], &["wontfix", "duplicate"]))],
        );
        let event = facts("alice");

        assert!(fits(
            &any_of,
            &commented(),
            &event,
            Some(&item(&["needs-info"]))
        ));
        assert!(!fits(
            &any_of,
            &commented(),
            &event,
            Some(&item(&["question"]))
        ));
        assert!(fits(&none_of, &commented(), &event, Some(&item(&["bug"]))));
        assert!(!fits(
            &none_of,
            &commented(),
            &event,
            Some(&item(&["bug", "Duplicate"]))
        ));
    }

    #[test_log::test]
    fn a_key_left_out_or_empty_fits_everything() {
        let empty = filter(
            EventName::IssueCommented,
            vec![
                KeyMatcher::Labels(matcher(&[], &[])),
                KeyMatcher::Keywords(matcher(&[], &[])),
            ],
        );

        assert!(fits(
            &empty,
            &commented(),
            &facts("alice"),
            Some(&item(&[]))
        ));
        assert!(fits(
            &filter(EventName::IssueCommented, vec![]),
            &commented(),
            &facts("alice"),
            Some(&item(&["anything"]))
        ));
    }

    #[test_log::test]
    fn on_a_label_event_in_fits_the_label_added_and_not_in_the_items_labels() {
        let entry = filter(
            EventName::IssueLabeled,
            vec![KeyMatcher::Labels(matcher(
                &["ready-for-agent"],
                &["linewright:designed"],
            ))],
        );
        let event = facts("alice");

        assert!(fits(
            &entry,
            &labeled("Ready-For-Agent"),
            &event,
            Some(&item(&["bug", "ready-for-agent"]))
        ));
        assert!(
            !fits(
                &entry,
                &labeled("bug"),
                &event,
                Some(&item(&["bug", "ready-for-agent"]))
            ),
            "the item has `ready-for-agent`, but `bug` is the label added"
        );
        assert!(!fits(
            &entry,
            &labeled("ready-for-agent"),
            &event,
            Some(&item(&["ready-for-agent", "linewright:designed"]))
        ));
    }

    #[test_log::test]
    fn skip_bots_is_all_by_default_and_self_or_none_lets_more_through() {
        let skip = |given: Option<SkipBots>| {
            filter(
                EventName::IssueLabeled,
                given.map(KeyMatcher::SkipBots).into_iter().collect(),
            )
        };
        let has = item(&["ready-for-agent"]);
        let fit = |entry: &Filter, actor: &str| {
            fits(
                entry,
                &labeled("ready-for-agent"),
                &facts(actor),
                Some(&has),
            )
        };

        let all = skip(None);
        assert!(fit(&all, "alice"));
        assert!(!fit(&all, "renovate[bot]"));
        assert!(!fit(&all, LINEWRIGHT), "a label that Linewright adds");
        let only_self = skip(Some(SkipBots::OnlySelf));
        assert!(fit(&only_self, "renovate[bot]"));
        assert!(!fit(&only_self, LINEWRIGHT));
        let none = skip(Some(SkipBots::None));
        assert!(fit(&none, LINEWRIGHT));
        assert!(fit(&none, "renovate[bot]"));
    }

    #[test_log::test]
    fn an_event_that_no_one_caused_fits_whatever_skip_bots() {
        let entry = filter(EventName::PullRequestConflicted, vec![]);

        assert!(fits(
            &entry,
            &EventJson::PullRequestConflicted,
            &EventFacts::default(),
            Some(&item(&[]))
        ));
    }

    #[test_log::test]
    fn states_fits_the_items_state_after_the_event() {
        let open_only = filter(
            EventName::IssueClosed,
            vec![KeyMatcher::States(
                Matcher::new(vec![ItemState::Open], vec![]).unwrap(),
            )],
        );
        let closed_only = filter(
            EventName::IssueClosed,
            vec![KeyMatcher::States(
                Matcher::new(vec![ItemState::Closed], vec![]).unwrap(),
            )],
        );
        let closing = EventJson::IssueClosed {
            actor: Login::new("alice"),
        };
        let closed = EventFacts {
            state: Some(ItemState::Closed),
            ..facts("alice")
        };

        assert!(!fits(&open_only, &closing, &closed, Some(&item(&[]))));
        assert!(fits(&closed_only, &closing, &closed, Some(&item(&[]))));
        assert!(
            fits(
                &filter(EventName::IssueClosed, vec![]),
                &closing,
                &closed,
                Some(&item(&[]))
            ),
            "a closed issue starts a run where `states` is left out"
        );
    }

    #[test_log::test]
    fn keywords_fit_the_new_text_whatever_its_case_and_mentioned_its_mentions() {
        let keywords = filter(
            EventName::IssueCommented,
            vec![KeyMatcher::Keywords(matcher(&["Stack Trace"], &[]))],
        );
        let mentioned = filter(
            EventName::PullRequestReviewSubmitted,
            vec![KeyMatcher::Mentioned(matcher(
                &["linewright", "acme/Reviewers"],
                &[],
            ))],
        );
        let saying = |text: &str| EventFacts {
            new_text: Some(text.into()),
            ..facts("alice")
        };
        let review = EventJson::PullRequestReviewSubmitted {
            actor: Login::new("alice"),
        };
        let has = item(&[]);

        assert!(fits(
            &keywords,
            &commented(),
            &saying("Here is the STACK TRACE."),
            Some(&has)
        ));
        assert!(!fits(
            &keywords,
            &commented(),
            &saying("It crashes."),
            Some(&has)
        ));
        assert!(fits(
            &mentioned,
            &review,
            &saying("Over to @Linewright."),
            Some(&has)
        ));
        assert!(fits(
            &mentioned,
            &review,
            &saying("cc @acme/reviewers, please"),
            Some(&has)
        ));
        assert!(!fits(
            &mentioned,
            &review,
            &saying("mail me@linewright.dev"),
            Some(&has)
        ));
        assert!(!fits(
            &mentioned,
            &review,
            &saying("@linewright-bot"),
            Some(&has)
        ));
    }

    #[test_log::test]
    fn the_keys_of_a_pull_request_fit_its_base_number_paths_and_review() {
        let entry = filter(
            EventName::PullRequestReviewSubmitted,
            vec![KeyMatcher::ReviewStates(
                Matcher::new(vec![], vec![ReviewState::Approved]).unwrap(),
            )],
        );
        let review = EventJson::PullRequestReviewSubmitted {
            actor: Login::new("alice"),
        };
        let reviewed = |state| EventFacts {
            review_state: Some(state),
            ..facts("alice")
        };
        let has = item(&[]);
        assert!(fits(
            &entry,
            &review,
            &reviewed(ReviewState::Commented),
            Some(&has)
        ));
        assert!(!fits(
            &entry,
            &review,
            &reviewed(ReviewState::Approved),
            Some(&has)
        ));

        let opened = EventJson::PullRequestOpened {
            actor: Login::new("alice"),
        };
        let into_main = filter(
            EventName::PullRequestOpened,
            vec![
                KeyMatcher::BaseBranches(matcher(&["main"], &[])),
                KeyMatcher::PrNumbers(Matcher::new(vec![Number(42)], vec![]).unwrap()),
                KeyMatcher::Paths(
                    Matcher::new(
                        vec![PathGlob::new("docs/**").unwrap()],
                        vec![PathGlob::new("docs/drafts/*").unwrap()],
                    )
                    .unwrap(),
                ),
            ],
        );
        let into = |base: &str, paths: &[&str]| EventFacts {
            base: Some(base.into()),
            paths: texts(paths),
            ..facts("alice")
        };
        assert!(fits(
            &into_main,
            &opened,
            &into("main", &["docs/specs/store.md"]),
            Some(&has)
        ));
        assert!(!fits(
            &into_main,
            &opened,
            &into("release", &["docs/a.md"]),
            Some(&has)
        ));
        assert!(!fits(
            &into_main,
            &opened,
            &into("main", &["src/main.rs"]),
            Some(&has)
        ));
        assert!(!fits(
            &into_main,
            &opened,
            &into("main", &["docs/a.md", "docs/drafts/b.md"]),
            Some(&has)
        ));
    }

    fn completed(branch: Option<&str>, conclusion: AttemptConclusion) -> EventJson {
        EventJson::WorkflowRunCompleted(WorkflowRunJson {
            workflow: "CI".into(),
            attempt: NonZeroU32::MIN,
            conclusion,
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            url: "https://github.com/owner/widgets/actions/runs/1/attempts/1".into(),
            branch: branch.map(str::to_string),
            actor: Login::new("alice"),
        })
    }

    #[test_log::test]
    fn a_workflow_run_fits_its_workflow_branch_and_conclusion_and_its_pull_requests_labels() {
        let entry = filter(
            EventName::WorkflowRunCompleted,
            vec![
                KeyMatcher::Workflows(matcher(&["CI"], &[])),
                KeyMatcher::Branches(matcher(&[], &["release"])),
                KeyMatcher::Conclusions(matcher(&["failure", "deferred"], &[])),
            ],
        );
        let failure = AttemptConclusion::Known(Conclusion::Failure);
        let event = facts("alice");

        assert!(fits(
            &entry,
            &completed(Some("main"), failure.clone()),
            &event,
            None
        ));
        assert!(fits(
            &entry,
            &completed(None, AttemptConclusion::Other("deferred".into())),
            &event,
            None
        ));
        assert!(!fits(
            &entry,
            &completed(Some("release"), failure.clone()),
            &event,
            None
        ));
        assert!(!fits(
            &entry,
            &completed(Some("main"), AttemptConclusion::Known(Conclusion::Success)),
            &event,
            None
        ));

        let labeled_pull = filter(
            EventName::WorkflowRunCompleted,
            vec![KeyMatcher::Labels(matcher(&[], &["skip-ci-agent"]))],
        );
        let run = completed(Some("main"), failure);
        assert!(fits(&labeled_pull, &run, &event, Some(&item(&["bug"]))));
        assert!(!fits(
            &labeled_pull,
            &run,
            &event,
            Some(&item(&["skip-ci-agent"]))
        ));
        assert!(
            !fits(&labeled_pull, &run, &event, None),
            "without a pull request, `labels` matches nothing"
        );
    }

    #[test_log::test]
    fn an_event_fits_no_filter_of_another_event() {
        let entry = filter(EventName::IssueAssigned, vec![]);

        assert!(!fits(
            &entry,
            &labeled("bug"),
            &facts("alice"),
            Some(&item(&[]))
        ));
    }

    #[test_log::test]
    fn a_pattern_that_is_not_a_glob_is_refused_with_the_parsers_error() {
        let error = PathGlob::new("src/[a-").unwrap_err();

        assert_eq!(error.pattern, "src/[a-");
        assert!(
            error.error.contains("unclosed character class"),
            "{error:?}"
        );
    }
}
