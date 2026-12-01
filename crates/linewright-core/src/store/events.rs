//! The store's events, derived from what changed in the store against what
//! Linewright last saw of it.

use std::collections::{BTreeMap, BTreeSet};

use chrono::TimeDelta;

use crate::domain::{Item, Login, Number, Timestamp};
use crate::store::changes::{Changes, Cursor, Happened, ItemRead, StoreIssue, StorePull};
use crate::store::filters::{EventName, Facts};
use crate::store::json::{
    CommentJson, EventJson, IssueState, NonEmpty, PullState, ReviewJson, ReviewState, ThreadJson,
    WorkflowRunJson,
};
use crate::workflow_run::{AttemptId, CompletedAttempt};

/// How far before a read the next read starts: the store may show a change a
/// while after it was made, and its clock may be behind Linewright's.
pub const OVERLAP: TimeDelta = TimeDelta::minutes(2);

/// How long before the cursor a workflow run's attempt that completed is
/// remembered once seen, so that one read again is not an event again.
pub const ATTEMPTS_KEPT: TimeDelta = TimeDelta::days(1);

/// How long after Linewright opened an issue a label of its own is one that
/// the issue was opened with: the store may stamp the labels a moment after
/// the issue.
pub const OPENED_WITH: TimeDelta = TimeDelta::seconds(10);

/// Who GitHub gives as the actor of what a deleted account did
/// (<https://docs.github.com/en/site-policy/other-site-policies/github-username-policy>).
pub const GHOST: &str = "ghost";

/// What Linewright last saw of the store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Observed {
    /// `None` before Linewright first saw the repository.
    pub sight: Option<Sight>,
    pub items: BTreeMap<Number, ItemObserved>,
    /// The attempts of workflow runs seen, by when they completed, those that
    /// completed within [`ATTEMPTS_KEPT`] of the cursor.
    pub attempts: BTreeMap<AttemptId, Timestamp>,
}

impl Observed {
    /// Where the next read of what changed starts: `None` before Linewright
    /// first saw the repository.
    pub fn cursor(&self) -> Option<Cursor> {
        self.sight.map(|sight| sight.cursor)
    }
}

/// When Linewright first saw the repository, and where its next read of what
/// changed starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sight {
    pub first_sight: Timestamp,
    pub cursor: Cursor,
}

/// What Linewright last saw of an item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemObserved {
    /// The time of the latest change to the item that Linewright saw: a change
    /// before it is no event.
    pub through: Timestamp,
    /// What tells apart each change made at `through` that Linewright saw:
    /// the store stamps changes to the second, so another can come at the
    /// same time.
    pub at_through: BTreeSet<String>,
    /// Whether it was in conflict with its base, for a pull request whose
    /// conflict the store had worked out.
    pub conflicting: Option<bool>,
}

/// The feedback that runs that ended done were given: for each pull request,
/// the time of the latest feedback given. Feedback up to it is not new.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answered(pub BTreeMap<Number, Timestamp>);

/// What [`observe`] derives events with, beside what it read.
#[derive(Clone, Copy, Debug)]
pub struct Observing<'a> {
    pub linewright: &'a Login,
    pub default_branch: &'a str,
    pub answered: &'a Answered,
    /// When the read of what changed began, by Linewright's clock.
    pub now: Timestamp,
    pub read: Read,
}

/// What a read of the store covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Read {
    /// Everything that changed since the cursor, as [`Store::changes`] reads
    /// it: the next read starts after it.
    ///
    /// [`Store::changes`]: crate::store::Store::changes
    SinceCursor,
    /// Some items or workflow runs alone: the next read starts where it would
    /// have.
    Named,
}

/// Something that happened in the store, which can start a run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The item that it is about: `None` for a workflow run.
    pub item: Option<Item>,
    /// When it happened, or for a conflict when Linewright saw it.
    pub at: Timestamp,
    pub json: EventJson,
    /// The labels of the issue that it is about.
    pub labels: Vec<String>,
    /// The paths of the files that the merged pull request changed.
    pub paths: Vec<String>,
}

impl Event {
    pub fn name(&self) -> EventName {
        EventName::of(&self.json).expect("an event of the store is no schedule")
    }

    /// What a filter reads of it.
    pub fn facts(&self) -> Facts<'_> {
        Facts {
            labels: &self.labels,
            changed: &self.paths,
        }
    }
}

/// The events that `read`, what changed in the store, shows against `seen`,
/// what Linewright last saw of it, in the order in which they happened, and
/// what Linewright has seen of the store with `read`.
///
/// An event counts when it happened after Linewright last saw its item, and
/// what it did still holds: so what is there when Linewright first sees the
/// repository is no event, a change undone before the read is none, and a
/// change read twice is one. A change of Linewright's own, other than a merge
/// and the labels of an issue that it opened, is none. An event on a closed
/// item is none, other than a merge.
pub fn observe(seen: &Observed, read: Changes, observing: Observing<'_>) -> (Observed, Vec<Event>) {
    let sight = match (seen.sight, observing.read) {
        (Some(sight), Read::Named) => sight,
        (Some(sight), Read::SinceCursor) => Sight {
            cursor: Cursor(observing.now - OVERLAP),
            ..sight
        },
        (None, _) => Sight {
            first_sight: observing.now,
            cursor: Cursor(observing.now - OVERLAP),
        },
    };
    let mut observed = Observed {
        sight: Some(sight),
        items: seen.items.clone(),
        attempts: seen.attempts.clone(),
    };
    let mut events = vec![];
    for item in read.items {
        let before = seen.items.get(&item.number());
        let since = SeenItem {
            through: before.map_or(sight.first_sight, |b| b.through),
            at_through: before.map(|b| &b.at_through),
        };
        if seen.sight.is_some() {
            match &item {
                ItemRead::Issue(issue) => events.extend(issue_events(issue, &since, observing)),
                ItemRead::Pull(pull) => {
                    let was_conflicting = before
                        .and_then(|b| b.conflicting)
                        .or((pull.created_at > sight.first_sight).then_some(false));
                    events.extend(pull_events(pull, &since, was_conflicting, observing));
                }
            }
        }
        let after = seen_again(&item, &since, before);
        observed.items.insert(item.number(), after);
    }
    let remembered_since = sight.cursor.0 - ATTEMPTS_KEPT;
    for attempt in read.attempts {
        let is_new = seen.sight.is_some_and(|before| {
            !seen.attempts.contains_key(&attempt.id)
                && attempt.completed_at > before.first_sight
                && attempt.completed_at >= before.cursor.0 - ATTEMPTS_KEPT
        });
        if is_new {
            events.push(attempt_event(&attempt));
        }
        observed.attempts.insert(attempt.id, attempt.completed_at);
    }
    observed
        .attempts
        .retain(|_, completed_at| *completed_at >= remembered_since);
    events.sort_by_key(|event| (event.at, event.item.map(Item::number)));
    (observed, events)
}

/// What tells a change to an item apart from its other changes made at the
/// same time.
struct ChangeKey;

impl ChangeKey {
    fn labeled(label: &str) -> String {
        format!("labeled {label}")
    }

    fn assigned(assignee: &Login) -> String {
        format!("assigned {assignee}")
    }

    fn comment(comment: &CommentJson) -> String {
        format!("comment {}", comment.id)
    }

    fn review(review: &ReviewJson) -> String {
        format!("review {}", review.id)
    }

    const MERGED: &str = "merged";
}

/// What Linewright saw of an item up to the read, or for an item it never
/// read, up to when it first saw the repository.
struct SeenItem<'a> {
    through: Timestamp,
    at_through: Option<&'a BTreeSet<String>>,
}

impl SeenItem<'_> {
    /// Whether the change `key`, made at `at`, is one that Linewright has not
    /// seen.
    fn is_new(&self, at: Timestamp, key: &str) -> bool {
        at > self.through
            || at == self.through && self.at_through.is_some_and(|seen| !seen.contains(key))
    }
}

/// Each change that `item` shows, with when it was made.
fn changes(item: &ItemRead) -> Vec<(Timestamp, String)> {
    match item {
        ItemRead::Issue(issue) => issue
            .timeline
            .iter()
            .map(|happened| match happened {
                Happened::Labeled { label, at, .. } => (*at, ChangeKey::labeled(label)),
                Happened::Assigned { assignee, at, .. } => (*at, ChangeKey::assigned(assignee)),
            })
            .chain(
                issue
                    .json
                    .comments
                    .iter()
                    .map(|c| (c.created_at, ChangeKey::comment(c))),
            )
            .collect(),
        ItemRead::Pull(pull) => Feedback::all(pull)
            .changes()
            .chain(
                pull.merged
                    .as_ref()
                    .map(|m| (m.at, ChangeKey::MERGED.to_string())),
            )
            .collect(),
    }
}

/// What Linewright has seen of `item`, which it saw up to `since`, and last saw
/// as `before`.
fn seen_again(
    item: &ItemRead,
    since: &SeenItem<'_>,
    before: Option<&ItemObserved>,
) -> ItemObserved {
    let changes = changes(item);
    let through = changes
        .iter()
        .map(|(at, _)| *at)
        .chain([since.through])
        .max()
        .expect("there is the time seen through");
    let mut at_through: BTreeSet<String> = match since.at_through {
        Some(seen) if since.through == through => seen.clone(),
        Some(_) | None => BTreeSet::new(),
    };
    at_through.extend(
        changes
            .into_iter()
            .filter(|(at, _)| *at == through)
            .map(|(_, key)| key),
    );
    let conflicting = match item {
        ItemRead::Issue(_) => None,
        ItemRead::Pull(pull) => pull
            .conflicting()
            .or_else(|| before.and_then(|b| b.conflicting)),
    };
    ItemObserved {
        through,
        at_through,
        conflicting,
    }
}

fn actor(by: Option<&Login>) -> Login {
    by.cloned().unwrap_or_else(|| Login::new(GHOST))
}

/// The latest of `timeline`'s changes that `matching` picks: who made it, and
/// when.
fn latest(
    timeline: &[Happened],
    matching: impl Fn(&Happened) -> bool,
) -> Option<(&Happened, Option<&Login>, Timestamp)> {
    timeline
        .iter()
        .rev()
        .find(|happened| matching(happened))
        .map(|happened| match happened {
            Happened::Labeled { by, at, .. } | Happened::Assigned { by, at, .. } => {
                (happened, by.as_ref(), *at)
            }
        })
}

fn issue_events(issue: &StoreIssue, since: &SeenItem<'_>, observing: Observing<'_>) -> Vec<Event> {
    let json = &issue.json;
    if json.state != IssueState::Open {
        return vec![];
    }
    let linewright = observing.linewright;
    let event = |at, event| Event {
        item: Some(Item::Issue(json.number)),
        at,
        json: event,
        labels: json.labels.clone(),
        paths: vec![],
    };
    let opened_by_linewright = json.author == *linewright;
    let mut events = vec![];
    for label in &json.labels {
        let labeling = latest(&issue.timeline, |happened| {
            matches!(happened, Happened::Labeled { label: given, .. }
                if given.eq_ignore_ascii_case(label))
        });
        let Some((Happened::Labeled { label: given, .. }, by, at)) = labeling else {
            continue;
        };
        let opened_with = opened_by_linewright && at <= issue.created_at + OPENED_WITH;
        let own = by == Some(linewright) && !opened_with;
        if since.is_new(at, &ChangeKey::labeled(given)) && !own {
            events.push(event(
                at,
                EventJson::WorkitemLabeled {
                    label: label.clone(),
                    actor: actor(by),
                },
            ));
        }
    }
    if issue.assignees.contains(linewright) {
        let assignment = latest(
            &issue.timeline,
            |happened| matches!(happened, Happened::Assigned { assignee, .. } if assignee == linewright),
        );
        if let Some((_, by, at)) = assignment
            && since.is_new(at, &ChangeKey::assigned(linewright))
            && by != Some(linewright)
        {
            events.push(event(at, EventJson::WorkitemAssigned { actor: actor(by) }));
        }
    }
    for comment in &json.comments {
        if since.is_new(comment.created_at, &ChangeKey::comment(comment))
            && comment.author != *linewright
        {
            events.push(event(
                comment.created_at,
                EventJson::WorkitemCommented {
                    comment: comment.clone(),
                },
            ));
        }
    }
    events
}

fn pull_events(
    pull: &StorePull,
    since: &SeenItem<'_>,
    was_conflicting: Option<bool>,
    observing: Observing<'_>,
) -> Vec<Event> {
    let json = &pull.json;
    let event = |at, event, paths| Event {
        item: Some(Item::Pull(json.number)),
        at,
        json: event,
        labels: vec![],
        paths,
    };
    if json.base != observing.default_branch {
        return vec![];
    }
    if let Some(merged) = &pull.merged {
        if since.is_new(merged.at, ChangeKey::MERGED) {
            return vec![event(
                merged.at,
                EventJson::PrMerged {
                    actor: actor(merged.by.as_ref()),
                },
                merged.paths.clone(),
            )];
        }
        return vec![];
    }
    if json.state != PullState::Open || json.author != *observing.linewright {
        return vec![];
    }
    let mut events = vec![];
    let feedback = Feedback::all(pull).retain(|author, _, _| author != observing.linewright);
    let latest_new = feedback
        .changes()
        .filter(|(at, key)| since.is_new(*at, key))
        .map(|(at, _)| at)
        .max();
    let answered = observing.answered.0.get(&json.number).copied();
    let new = feedback.retain(|_, at, _| answered.is_none_or(|answered| at > answered));
    if let Some(latest) = latest_new
        && !new.is_empty()
    {
        events.push(event(
            latest,
            EventJson::PrFeedback {
                comments: new.comments,
                reviews: new.reviews,
                threads: new.threads,
            },
            vec![],
        ));
    }
    if was_conflicting == Some(false) && pull.conflicting() == Some(true) {
        events.push(event(observing.now, EventJson::PrConflict, vec![]));
    }
    events
}

/// The comments, reviews and threads' comments of a pull request.
struct Feedback {
    comments: Vec<CommentJson>,
    reviews: Vec<ReviewJson>,
    threads: Vec<ThreadJson>,
}

impl Feedback {
    /// All of them, a review that only approves aside.
    fn all(pull: &StorePull) -> Feedback {
        let json = &pull.json;
        Feedback {
            comments: json.comments.clone(),
            reviews: json
                .reviews
                .iter()
                .filter(|r| !(r.state == ReviewState::Approved && r.body.trim().is_empty()))
                .cloned()
                .collect(),
            threads: json.threads.clone(),
        }
    }

    /// Those that `keep` keeps, given who wrote each and when, and its key:
    /// a thread with its comments that it keeps, if any.
    fn retain(self, keep: impl Fn(&Login, Timestamp, &str) -> bool) -> Feedback {
        let kept = |c: &CommentJson| keep(&c.author, c.created_at, &ChangeKey::comment(c));
        Feedback {
            comments: self.comments.into_iter().filter(|c| kept(c)).collect(),
            reviews: self
                .reviews
                .into_iter()
                .filter(|r| keep(&r.author, r.created_at, &ChangeKey::review(r)))
                .collect(),
            threads: self
                .threads
                .into_iter()
                .filter_map(|t| {
                    let comments = t.comments.iter().filter(|c| kept(c)).cloned().collect();
                    Some(ThreadJson {
                        comments: NonEmpty::from_vec(comments)?,
                        ..t
                    })
                })
                .collect(),
        }
    }

    /// Each comment and review, with when it was made.
    fn changes(&self) -> impl Iterator<Item = (Timestamp, String)> + '_ {
        let comment = |c: &CommentJson| (c.created_at, ChangeKey::comment(c));
        self.comments
            .iter()
            .map(comment)
            .chain(
                self.reviews
                    .iter()
                    .map(|r| (r.created_at, ChangeKey::review(r))),
            )
            .chain(
                self.threads
                    .iter()
                    .flat_map(move |t| t.comments.iter().map(comment)),
            )
    }

    fn is_empty(&self) -> bool {
        self.comments.is_empty() && self.reviews.is_empty() && self.threads.is_empty()
    }
}

fn attempt_event(attempt: &CompletedAttempt) -> Event {
    Event {
        item: None,
        at: attempt.completed_at,
        json: EventJson::WorkflowRunCompleted(WorkflowRunJson {
            workflow: attempt.workflow.clone(),
            attempt: attempt.id.attempt,
            conclusion: attempt.conclusion.clone(),
            commit: attempt.commit.clone(),
            url: attempt.link.clone(),
            branch: attempt.branch.clone(),
        }),
        labels: vec![],
        paths: vec![],
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use chrono::TimeZone as _;
    use serde_json::json;

    use super::*;
    use crate::domain::{Check, CheckState};
    use crate::store::changes::{MergeState, Mergeable, Merged};
    use crate::store::json::{IssueJson, PullJson, ReviewJson};
    use crate::store::schemas;
    use crate::workflow_run::{AttemptConclusion, Conclusion, WorkflowRunId};

    const LINEWRIGHT: &str = "linewright";

    fn at(hour: u32, minute: u32) -> Timestamp {
        chrono::Utc
            .with_ymd_and_hms(2026, 12, 1, hour, minute, 0)
            .unwrap()
    }

    fn login(name: &str) -> Login {
        Login::new(name)
    }

    fn comment(id: &str, author: &str, time: Timestamp) -> CommentJson {
        CommentJson {
            id: id.into(),
            url: format!("https://github.com/owner/widgets/issues/42#issuecomment-{id}"),
            author: login(author),
            body: format!("Comment {id}."),
            created_at: time,
        }
    }

    /// Issue #42, opened by alice at 8:00 and last updated then.
    fn issue() -> StoreIssue {
        StoreIssue {
            json: IssueJson {
                number: Number(42),
                url: "https://github.com/owner/widgets/issues/42".into(),
                state: IssueState::Open,
                title: "Export fails".into(),
                body: "Exporting a large report fails.".into(),
                author: login("alice"),
                labels: vec![],
                parent: None,
                comments: vec![],
            },
            created_at: at(8, 0),
            updated_at: at(8, 0),
            assignees: vec![],
            timeline: vec![],
        }
    }

    fn labeled(mut issue: StoreIssue, label: &str, by: &str, time: Timestamp) -> StoreIssue {
        issue.json.labels.push(label.into());
        issue.timeline.push(Happened::Labeled {
            label: label.into(),
            by: Some(login(by)),
            at: time,
        });
        issue.updated_at = issue.updated_at.max(time);
        issue
    }

    fn unlabeled(mut issue: StoreIssue, label: &str, time: Timestamp) -> StoreIssue {
        issue.json.labels.retain(|l| l != label);
        issue.updated_at = issue.updated_at.max(time);
        issue
    }

    fn assigned(mut issue: StoreIssue, assignee: &str, by: &str, time: Timestamp) -> StoreIssue {
        issue.assignees.push(login(assignee));
        issue.timeline.push(Happened::Assigned {
            assignee: login(assignee),
            by: Some(login(by)),
            at: time,
        });
        issue.updated_at = issue.updated_at.max(time);
        issue
    }

    fn commented(mut issue: StoreIssue, id: &str, by: &str, time: Timestamp) -> StoreIssue {
        issue.json.comments.push(comment(id, by, time));
        issue.updated_at = issue.updated_at.max(time);
        issue
    }

    /// Linewright's pull request #50, opened at 9:00, open and mergeable.
    fn pull() -> StorePull {
        StorePull {
            json: PullJson {
                number: Number(50),
                url: "https://github.com/owner/widgets/pull/50".into(),
                state: PullState::Open,
                is_draft: false,
                title: "Stream the export".into(),
                body: "It streams the report.".into(),
                author: login(LINEWRIGHT),
                head: "linewright/42-export-fails".into(),
                base: "main".into(),
                comments: vec![],
                reviews: vec![],
                threads: vec![],
            },
            created_at: at(9, 0),
            updated_at: at(9, 0),
            assignees: vec![login(LINEWRIGHT)],
            merged: None,
            mergeable: Mergeable::Mergeable,
            merge_state: MergeState::Clean,
            checks: vec![Check {
                name: "ci".into(),
                state: CheckState::Passed,
            }],
        }
    }

    fn review(id: &str, by: &str, state: ReviewState, body: &str, time: Timestamp) -> ReviewJson {
        ReviewJson {
            id: id.into(),
            author: login(by),
            state,
            body: body.into(),
            created_at: time,
        }
    }

    fn thread(id: &str, comments: Vec<CommentJson>) -> ThreadJson {
        ThreadJson {
            id: id.into(),
            path: "src/export.rs".into(),
            line: NonZeroU32::new(12),
            outdated: false,
            comments: NonEmpty::from_vec(comments).unwrap(),
        }
    }

    fn conflicting(mut pull: StorePull) -> StorePull {
        pull.mergeable = Mergeable::Conflicting;
        pull.merge_state = MergeState::Dirty;
        pull
    }

    fn issue_read(issue: StoreIssue) -> ItemRead {
        ItemRead::Issue(Box::new(issue))
    }

    fn pull_read(pull: StorePull) -> ItemRead {
        ItemRead::Pull(Box::new(pull))
    }

    fn items(items: Vec<ItemRead>) -> Changes {
        Changes {
            items,
            attempts: vec![],
        }
    }

    fn attempt(run: u64, attempt: u32, completed_at: Timestamp) -> CompletedAttempt {
        CompletedAttempt {
            id: AttemptId {
                run: WorkflowRunId(run),
                attempt: NonZeroU32::new(attempt).unwrap(),
            },
            workflow: "CI".into(),
            run_created_at: at(8, 0),
            completed_at,
            conclusion: AttemptConclusion::Known(Conclusion::Failure),
            branch: Some("main".into()),
            commit: "5ff00348cb5a392276a772be09ca518186fc4e3e".into(),
            link: format!("https://github.com/owner/widgets/actions/runs/{run}/attempts/{attempt}"),
        }
    }

    /// Linewright and what it has seen, which polls the store one read after
    /// another.
    struct Linewright {
        seen: Observed,
        answered: Answered,
    }

    impl Linewright {
        fn new() -> Linewright {
            Linewright {
                seen: Observed::default(),
                answered: Answered::default(),
            }
        }

        /// The first poll, which reads `read` at 10:00.
        fn first_sight(read: Changes) -> Linewright {
            let mut linewright = Linewright::new();
            let events = linewright.poll(at(10, 0), read);
            assert_eq!(events, [], "first sight gives no event");
            linewright
        }

        fn poll(&mut self, now: Timestamp, read: Changes) -> Vec<Event> {
            let linewright = login(LINEWRIGHT);
            let (seen, events) = observe(
                &self.seen,
                read,
                Observing {
                    linewright: &linewright,
                    default_branch: "main",
                    answered: &self.answered,
                    now,
                    read: Read::SinceCursor,
                },
            );
            self.seen = seen;
            for event in &events {
                assert_valid(&event.json);
            }
            events
        }
    }

    /// Asserts that `event` matches `store/event.schema.json`.
    fn assert_valid(event: &EventJson) {
        let validator = schemas::validator(&json!({"$ref": "linewright:event"})).unwrap();
        let value = serde_json::to_value(event).unwrap();
        let errors: Vec<String> = validator
            .iter_errors(&value)
            .map(|e| e.to_string())
            .collect();
        assert!(errors.is_empty(), "{errors:?}\n{value}");
    }

    fn jsons(events: &[Event]) -> Vec<serde_json::Value> {
        events
            .iter()
            .map(|e| serde_json::to_value(&e.json).unwrap())
            .collect()
    }

    #[test_log::test]
    fn what_is_there_at_first_sight_is_no_event() {
        let there = labeled(issue(), "ready-for-agent", "alice", at(9, 0));
        let there = commented(there, "1", "bob", at(9, 30));
        let mut linewright = Linewright::first_sight(items(vec![issue_read(there.clone())]));

        let events = linewright.poll(at(10, 5), items(vec![issue_read(there)]));

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn a_label_given_after_first_sight_is_workitem_labeled_with_its_label_and_actor() {
        let mut linewright = Linewright::first_sight(items(vec![issue_read(issue())]));
        let read = labeled(issue(), "ready-for-agent", "alice", at(10, 2));

        let events = linewright.poll(at(10, 5), items(vec![issue_read(read)]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "workitem.labeled", "label": "ready-for-agent", "actor": "alice"})]
        );
        assert_eq!(events[0].item, Some(Item::Issue(Number(42))));
        assert_eq!(events[0].at, at(10, 2));
        assert_eq!(events[0].labels, ["ready-for-agent"]);
    }

    #[test_log::test]
    fn a_label_added_and_removed_between_polls_is_no_event() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let read = unlabeled(
            labeled(issue(), "ready-for-agent", "alice", at(10, 2)),
            "ready-for-agent",
            at(10, 3),
        );

        let events = linewright.poll(at(10, 5), items(vec![issue_read(read)]));

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn the_same_change_read_twice_is_one_event() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let read = labeled(issue(), "ready-for-agent", "alice", at(10, 2));

        let first = linewright.poll(at(10, 5), items(vec![issue_read(read.clone())]));
        let again = linewright.poll(at(10, 6), items(vec![issue_read(read)]));

        assert_eq!(
            jsons(&first),
            [json!({"event": "workitem.labeled", "label": "ready-for-agent", "actor": "alice"})]
        );
        assert_eq!(again, []);
    }

    #[test_log::test]
    fn a_change_during_downtime_that_still_holds_is_an_event_at_the_next_poll() {
        let mut linewright = Linewright::first_sight(items(vec![issue_read(issue())]));
        linewright.poll(at(10, 5), items(vec![]));
        let before_restart = linewright.seen.clone();
        let during_downtime = labeled(issue(), "needs-triage", "alice", at(13, 0));

        let mut restarted = Linewright {
            seen: before_restart,
            answered: Answered::default(),
        };
        let events = restarted.poll(at(15, 0), items(vec![issue_read(during_downtime)]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "workitem.labeled", "label": "needs-triage", "actor": "alice"})]
        );
    }

    #[test_log::test]
    fn a_label_given_again_after_its_removal_is_an_event_again() {
        let had = labeled(issue(), "ready-for-agent", "alice", at(9, 0));
        let mut linewright = Linewright::first_sight(items(vec![issue_read(had.clone())]));
        let again = labeled(
            unlabeled(had, "ready-for-agent", at(10, 1)),
            "ready-for-agent",
            "bob",
            at(10, 2),
        );

        let events = linewright.poll(at(10, 5), items(vec![issue_read(again)]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "workitem.labeled", "label": "ready-for-agent", "actor": "bob"})]
        );
    }

    #[test_log::test]
    fn linewrights_own_label_is_no_event_but_those_an_issue_it_opened_was_opened_with_are() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let labeled_by_linewright = labeled(issue(), "ready-for-human", LINEWRIGHT, at(10, 2));
        let mut filed = issue();
        filed.json.number = Number(43);
        filed.json.author = login(LINEWRIGHT);
        filed.created_at = at(10, 3);
        let filed = labeled(
            filed,
            "ready-for-agent",
            LINEWRIGHT,
            at(10, 3) + TimeDelta::seconds(2),
        );
        let mut later = issue();
        later.json.number = Number(44);
        later.json.author = login(LINEWRIGHT);
        later.created_at = at(10, 1);
        let later = labeled(later, "ready-for-human", LINEWRIGHT, at(10, 3));

        let events = linewright.poll(
            at(10, 5),
            items(vec![
                issue_read(labeled_by_linewright),
                issue_read(filed),
                issue_read(later),
            ]),
        );

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "workitem.labeled", "label": "ready-for-agent", "actor": "linewright"})
            ]
        );
        assert_eq!(events[0].item, Some(Item::Issue(Number(43))));
    }

    #[test_log::test]
    fn linewright_assigned_by_a_person_is_workitem_assigned_and_by_itself_is_none() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let by_alice = assigned(issue(), LINEWRIGHT, "alice", at(10, 2));
        let mut by_itself = assigned(issue(), LINEWRIGHT, LINEWRIGHT, at(10, 2));
        by_itself.json.number = Number(43);
        let mut someone_else = assigned(issue(), "bob", "alice", at(10, 2));
        someone_else.json.number = Number(44);

        let events = linewright.poll(
            at(10, 5),
            items(vec![
                issue_read(by_alice),
                issue_read(by_itself),
                issue_read(someone_else),
            ]),
        );

        assert_eq!(
            jsons(&events),
            [json!({"event": "workitem.assigned", "actor": "alice"})]
        );
        assert_eq!(events[0].item, Some(Item::Issue(Number(42))));
    }

    #[test_log::test]
    fn an_assignment_undone_before_the_poll_is_no_event() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let mut undone = assigned(issue(), LINEWRIGHT, "alice", at(10, 2));
        undone.assignees.clear();

        let events = linewright.poll(at(10, 5), items(vec![issue_read(undone)]));

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn each_new_comment_of_a_person_is_workitem_commented_and_linewrights_is_none() {
        let old = commented(issue(), "1", "bob", at(9, 0));
        let mut linewright = Linewright::first_sight(items(vec![issue_read(old.clone())]));
        let read = commented(old, "2", LINEWRIGHT, at(10, 1));
        let read = commented(read, "3", "carol", at(10, 2));

        let events = linewright.poll(at(10, 5), items(vec![issue_read(read)]));

        assert_eq!(
            jsons(&events),
            [json!({"event": "workitem.commented", "comment": {
                "id": "3",
                "url": "https://github.com/owner/widgets/issues/42#issuecomment-3",
                "author": "carol",
                "body": "Comment 3.",
                "created_at": "2026-12-01T10:02:00Z",
            }})]
        );
    }

    #[test_log::test]
    fn a_change_to_a_closed_issue_is_no_event() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let mut closed = commented(issue(), "1", "bob", at(10, 2));
        closed.json.state = IssueState::Closed;
        let closed = labeled(closed, "ready-for-agent", "alice", at(10, 3));

        let events = linewright.poll(at(10, 5), items(vec![issue_read(closed)]));

        assert_eq!(events, []);
    }

    fn merged(mut pull: StorePull, by: &str, time: Timestamp) -> StorePull {
        pull.json.state = PullState::Merged;
        pull.merged = Some(Merged {
            at: time,
            by: Some(login(by)),
            paths: vec!["docs/specs/store.md".into(), "src/export.rs".into()],
        });
        pull.updated_at = time;
        pull
    }

    #[test_log::test]
    fn a_merge_into_the_default_branch_is_pr_merged_with_its_paths_also_linewrights() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut peoples = merged(pull(), "alice", at(10, 2));
        peoples.json.number = Number(51);
        peoples.json.author = login("alice");
        let mut elsewhere = merged(pull(), "alice", at(10, 2));
        elsewhere.json.number = Number(52);
        elsewhere.json.base = "release".into();

        let events = linewright.poll(
            at(10, 5),
            items(vec![
                pull_read(merged(pull(), LINEWRIGHT, at(10, 1))),
                pull_read(peoples),
                pull_read(elsewhere),
            ]),
        );

        assert_eq!(
            jsons(&events),
            [
                json!({"event": "pr.merged", "actor": "linewright"}),
                json!({"event": "pr.merged", "actor": "alice"}),
            ]
        );
        assert_eq!(events[0].item, Some(Item::Pull(Number(50))));
        assert_eq!(events[1].paths, ["docs/specs/store.md", "src/export.rs"]);
    }

    #[test_log::test]
    fn new_feedback_on_linewrights_pull_request_is_pr_feedback_with_what_is_new() {
        let mut before = pull();
        before.json.comments = vec![comment("1", "bob", at(9, 30))];
        let mut linewright = Linewright::first_sight(items(vec![pull_read(before.clone())]));
        linewright.answered.0.insert(Number(50), at(9, 30));
        let mut read = before;
        read.json.comments.push(comment("2", LINEWRIGHT, at(10, 1)));
        read.json.comments.push(comment("3", "bob", at(10, 2)));
        read.json.reviews = vec![
            review(
                "R1",
                "carol",
                ReviewState::ChangesRequested,
                "A few things.",
                at(10, 3),
            ),
            review("R2", "dave", ReviewState::Approved, "", at(10, 3)),
        ];
        read.json.threads = vec![thread(
            "T1",
            vec![
                comment("4", "carol", at(10, 3)),
                comment("5", LINEWRIGHT, at(10, 4)),
            ],
        )];
        read.updated_at = at(10, 4);

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read)]));

        assert_eq!(
            jsons(&events),
            [json!({
                "event": "pr.feedback",
                "comments": [{
                    "id": "3",
                    "url": "https://github.com/owner/widgets/issues/42#issuecomment-3",
                    "author": "bob",
                    "body": "Comment 3.",
                    "created_at": "2026-12-01T10:02:00Z",
                }],
                "reviews": [{
                    "id": "R1",
                    "author": "carol",
                    "state": "changes_requested",
                    "body": "A few things.",
                    "created_at": "2026-12-01T10:03:00Z",
                }],
                "threads": [{
                    "id": "T1",
                    "path": "src/export.rs",
                    "line": 12,
                    "outdated": false,
                    "comments": [{
                        "id": "4",
                        "url": "https://github.com/owner/widgets/issues/42#issuecomment-4",
                        "author": "carol",
                        "body": "Comment 4.",
                        "created_at": "2026-12-01T10:03:00Z",
                    }],
                }],
            })]
        );
        assert_eq!(events[0].item, Some(Item::Pull(Number(50))));
    }

    #[test_log::test]
    fn feedback_carries_what_no_run_that_ended_done_was_given_though_it_came_earlier() {
        let mut before = pull();
        before.json.comments = vec![comment("1", "bob", at(9, 30))];
        let mut linewright = Linewright::first_sight(items(vec![pull_read(before.clone())]));
        let mut read = before;
        read.json.comments.push(comment("2", "bob", at(10, 2)));

        let events = linewright.poll(at(10, 5), items(vec![pull_read(read)]));

        let EventJson::PrFeedback { comments, .. } = &events[0].json else {
            panic!("{events:?}");
        };
        let ids: Vec<&str> = comments.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["1", "2"]);
    }

    #[test_log::test]
    fn an_approval_alone_and_feedback_on_someone_elses_pull_request_are_no_event() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let mut approved = pull();
        approved.json.reviews = vec![review("R1", "carol", ReviewState::Approved, "", at(10, 2))];
        let mut peoples = pull();
        peoples.json.number = Number(51);
        peoples.json.author = login("alice");
        peoples.json.comments = vec![comment("1", "bob", at(10, 2))];

        let events = linewright.poll(
            at(10, 5),
            items(vec![pull_read(approved), pull_read(peoples)]),
        );

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn a_pull_request_that_comes_to_conflict_is_pr_conflict_though_it_was_not_updated() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(pull())]));
        let mut unknown = pull();
        unknown.mergeable = Mergeable::Unknown;
        unknown.merge_state = MergeState::Unknown;
        assert_eq!(
            linewright.poll(at(10, 5), items(vec![pull_read(unknown)])),
            []
        );

        let events = linewright.poll(at(10, 6), items(vec![pull_read(conflicting(pull()))]));
        let again = linewright.poll(at(10, 7), items(vec![pull_read(conflicting(pull()))]));

        assert_eq!(jsons(&events), [json!({"event": "pr.conflict"})]);
        assert_eq!(events[0].item, Some(Item::Pull(Number(50))));
        assert_eq!(events[0].at, at(10, 6));
        assert_eq!(again, []);
    }

    #[test_log::test]
    fn a_pull_request_in_conflict_at_first_sight_is_no_event() {
        let mut linewright = Linewright::first_sight(items(vec![pull_read(conflicting(pull()))]));

        let events = linewright.poll(at(10, 6), items(vec![pull_read(conflicting(pull()))]));

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn a_completed_attempt_is_workflow_run_completed_with_its_attempt_and_branch_once() {
        let mut linewright = Linewright::first_sight(Changes {
            items: vec![],
            attempts: vec![attempt(7, 1, at(9, 0))],
        });
        let read = Changes {
            items: vec![],
            attempts: vec![attempt(7, 1, at(9, 0)), attempt(7, 2, at(10, 2))],
        };

        let events = linewright.poll(at(10, 5), read.clone());
        let again = linewright.poll(at(10, 6), read);

        assert_eq!(
            jsons(&events),
            [json!({
                "event": "workflow-run.completed",
                "workflow": "CI",
                "attempt": 2,
                "conclusion": "failure",
                "commit": "5ff00348cb5a392276a772be09ca518186fc4e3e",
                "url": "https://github.com/owner/widgets/actions/runs/7/attempts/2",
                "branch": "main",
            })]
        );
        assert_eq!(events[0].item, None);
        assert_eq!(again, []);
    }

    #[test_log::test]
    fn a_change_read_after_another_made_in_the_same_second_is_an_event() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let first = commented(issue(), "1", "bob", at(10, 2));
        linewright.poll(at(10, 3), items(vec![issue_read(first.clone())]));
        let second = commented(first, "2", "carol", at(10, 2));

        let events = linewright.poll(at(10, 4), items(vec![issue_read(second.clone())]));
        let again = linewright.poll(at(10, 5), items(vec![issue_read(second)]));

        let EventJson::WorkitemCommented { comment } = &events[0].json else {
            panic!("{events:?}");
        };
        assert_eq!((events.len(), comment.id.as_str()), (1, "2"));
        assert_eq!(again, []);
    }

    #[test_log::test]
    fn a_new_pull_request_whose_conflict_was_unknown_at_first_gives_pr_conflict_when_it_conflicts()
    {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let mut opened = pull();
        opened.created_at = at(10, 1);
        let mut unknown = opened.clone();
        unknown.mergeable = Mergeable::Unknown;
        unknown.merge_state = MergeState::Unknown;
        linewright.poll(at(10, 2), items(vec![pull_read(unknown)]));

        let events = linewright.poll(at(10, 3), items(vec![pull_read(conflicting(opened))]));

        assert_eq!(jsons(&events), [json!({"event": "pr.conflict"})]);
    }

    #[test_log::test]
    fn a_pull_request_into_another_branch_than_the_default_gives_no_pr_conflict() {
        let mut elsewhere = pull();
        elsewhere.json.base = "release".into();
        let mut linewright = Linewright::first_sight(items(vec![pull_read(elsewhere.clone())]));

        let events = linewright.poll(at(10, 6), items(vec![pull_read(conflicting(elsewhere))]));

        assert_eq!(events, []);
    }

    #[test_log::test]
    fn a_read_of_some_items_alone_leaves_the_cursor_where_it_was() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let cursor = linewright.seen.cursor();
        let linewright_login = login(LINEWRIGHT);

        let (seen, events) = observe(
            &linewright.seen,
            items(vec![issue_read(labeled(
                issue(),
                "needs-triage",
                "alice",
                at(10, 2),
            ))]),
            Observing {
                linewright: &linewright_login,
                default_branch: "main",
                answered: &linewright.answered,
                now: at(10, 5),
                read: Read::Named,
            },
        );
        linewright.seen = seen;

        assert_eq!(events.len(), 1);
        assert_eq!(linewright.seen.cursor(), cursor);
    }

    #[test_log::test]
    fn events_come_in_the_order_in_which_they_happened() {
        let mut linewright = Linewright::first_sight(items(vec![]));
        let later = commented(issue(), "1", "bob", at(10, 3));
        let mut earlier = labeled(issue(), "needs-triage", "alice", at(10, 1));
        earlier.json.number = Number(43);

        let events = linewright.poll(
            at(10, 5),
            items(vec![issue_read(later), issue_read(earlier)]),
        );

        let names: Vec<EventName> = events.iter().map(Event::name).collect();
        assert_eq!(
            names,
            [EventName::WorkitemLabeled, EventName::WorkitemCommented]
        );
    }
}
