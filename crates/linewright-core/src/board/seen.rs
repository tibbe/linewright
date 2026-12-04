//! What Linewright last read of an item of its work, as the board and the
//! Item screen need it.

use serde::{Deserialize, Serialize};

use crate::domain::{
    Check, ClosingPull, Issue, IssueCloseReason, IssueEvent, Login, Mergeability, MergedPull,
    Number, Openness, Pull, PullState, ReviewDecision, Timestamp, UndoneCloses, label,
};
use crate::store::AnyItem;

/// An issue or a pull request, as last read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemSeen {
    Issue(IssueSeen),
    Pull(PullSeen),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueSeen {
    pub number: Number,
    pub title: String,
    pub author: Login,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub labels: Vec<String>,
    /// In GitHub's order.
    pub assignees: Vec<Login>,
    /// When it last got `ready-for-human`, while it has it.
    pub ready_for_human_since: Option<Timestamp>,
    pub open_blockers: Vec<Number>,
    pub parent: Option<Number>,
    pub sub_issues: Vec<SubIssueSeen>,
    /// The pull requests that close it.
    pub closed_by: Vec<ClosingSeen>,
    /// `None` while it is open.
    pub closed: Option<IssueClosed>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubIssueSeen {
    pub number: Number,
    pub open: bool,
}

/// A pull request that closes an issue, as the issue's read names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosingSeen {
    pub number: Number,
    pub author: Login,
    pub state: PullState,
}

/// How an issue closed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueClosed {
    /// When it closed, as GitHub gives it; `None` where it gave no time.
    pub at: Option<Timestamp>,
    /// The pull request whose merge closed it, where known.
    pub merged_in: Option<Number>,
    pub reason: Option<IssueCloseReason>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullSeen {
    pub number: Number,
    pub title: String,
    pub author: Login,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub labels: Vec<String>,
    pub assignees: Vec<Login>,
    /// When it last got `ready-for-human`, while it has it.
    pub ready_for_human_since: Option<Timestamp>,
    pub state: PullState,
    /// None in a record kept before Linewright read them.
    #[serde(default)]
    pub undone_closes: UndoneCloses,
    /// The issues that it closes.
    pub closes: Vec<Number>,
    pub checks: Vec<Check>,
    pub mergeability: Mergeability,
    pub review_decision: Option<ReviewDecision>,
    /// Whether GitHub requires a review that it has not had.
    pub review_required: bool,
    /// Those a review is requested of by name, and those who reviewed it.
    pub reviewers: Vec<Login>,
}

impl ItemSeen {
    /// The newer of `served`, what `serve` last read of an item, and `read`,
    /// the item as just read: `read` unless `served` was updated later.
    pub fn newer<'a>(served: Option<&'a ItemSeen>, read: &'a ItemSeen) -> &'a ItemSeen {
        match served {
            Some(served) if served.updated_at() > read.updated_at() => served,
            Some(_) | None => read,
        }
    }

    /// `read` as the board keeps it.
    pub fn of(read: &AnyItem) -> ItemSeen {
        match read {
            AnyItem::HeldIssue(issue) | AnyItem::LeftOutIssue(issue) => {
                ItemSeen::Issue(IssueSeen::of(issue, None))
            }
            AnyItem::ClosedIssue { issue, closing } => ItemSeen::Issue(IssueSeen::of(
                issue,
                Some(IssueClosed {
                    at: Some(closing.at),
                    merged_in: closing.merged_by,
                    reason: closing.reason,
                }),
            )),
            AnyItem::Pull(pull) => ItemSeen::Pull(PullSeen::of(pull)),
            AnyItem::Merged { pull, .. } => ItemSeen::Pull(PullSeen::merged(pull)),
        }
    }

    pub fn number(&self) -> Number {
        match self {
            ItemSeen::Issue(issue) => issue.number,
            ItemSeen::Pull(pull) => pull.number,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            ItemSeen::Issue(issue) => &issue.title,
            ItemSeen::Pull(pull) => &pull.title,
        }
    }

    pub fn is_pull(&self) -> bool {
        matches!(self, ItemSeen::Pull(_))
    }

    pub fn issue(&self) -> Option<&IssueSeen> {
        match self {
            ItemSeen::Issue(issue) => Some(issue),
            ItemSeen::Pull(_) => None,
        }
    }

    pub fn pull(&self) -> Option<&PullSeen> {
        match self {
            ItemSeen::Pull(pull) => Some(pull),
            ItemSeen::Issue(_) => None,
        }
    }

    /// Whether it is open.
    pub fn is_open(&self) -> bool {
        match self {
            ItemSeen::Issue(issue) => issue.closed.is_none(),
            ItemSeen::Pull(pull) => matches!(pull.state, PullState::Open { .. }),
        }
    }

    /// Whether it is open, or when it closed, as [`ItemRead::openness`]
    /// gives it for the same read; `None` for a closed issue whose read gave
    /// no time it closed.
    ///
    /// [`ItemRead::openness`]: crate::store::changes::ItemRead::openness
    pub fn openness(&self) -> Option<Openness> {
        match self {
            ItemSeen::Issue(issue) => match issue.closed {
                None => Some(Openness::Open),
                Some(closed) => closed.at.map(|at| Openness::Closed { at }),
            },
            ItemSeen::Pull(pull) => Some(pull.openness()),
        }
    }

    pub fn author(&self) -> &Login {
        match self {
            ItemSeen::Issue(issue) => &issue.author,
            ItemSeen::Pull(pull) => &pull.author,
        }
    }

    pub fn labels(&self) -> &[String] {
        match self {
            ItemSeen::Issue(issue) => &issue.labels,
            ItemSeen::Pull(pull) => &pull.labels,
        }
    }

    pub fn assignees(&self) -> &[Login] {
        match self {
            ItemSeen::Issue(issue) => &issue.assignees,
            ItemSeen::Pull(pull) => &pull.assignees,
        }
    }

    pub fn has_label(&self, name: &str) -> bool {
        self.labels().iter().any(|l| l == name)
    }

    pub fn created_at(&self) -> Timestamp {
        match self {
            ItemSeen::Issue(issue) => issue.created_at,
            ItemSeen::Pull(pull) => pull.created_at,
        }
    }

    pub fn updated_at(&self) -> Timestamp {
        match self {
            ItemSeen::Issue(issue) => issue.updated_at,
            ItemSeen::Pull(pull) => pull.updated_at,
        }
    }

    pub fn ready_for_human_since(&self) -> Option<Timestamp> {
        match self {
            ItemSeen::Issue(issue) => issue.ready_for_human_since,
            ItemSeen::Pull(pull) => pull.ready_for_human_since,
        }
    }

    /// When it closed or merged, while it is not open: for an issue whose
    /// read gave no time it closed, when it was created.
    pub fn ended_at(&self) -> Option<Timestamp> {
        match self {
            ItemSeen::Issue(issue) => issue.closed_at(),
            ItemSeen::Pull(pull) => match pull.openness() {
                Openness::Open => None,
                Openness::Closed { at } => Some(at),
            },
        }
    }
}

impl IssueSeen {
    /// When it closed, while it is closed: when it was created where its
    /// read gave no time it closed.
    pub fn closed_at(&self) -> Option<Timestamp> {
        self.closed
            .map(|closed| closed.at.unwrap_or(self.created_at))
    }

    /// The open pull request that closes it with the lowest number.
    pub fn open_closing(&self) -> Option<&ClosingSeen> {
        self.closed_by
            .iter()
            .filter(|pull| matches!(pull.state, PullState::Open { .. }))
            .min_by_key(|pull| pull.number)
    }

    fn of(issue: &Issue, closed: Option<IssueClosed>) -> IssueSeen {
        IssueSeen {
            number: issue.number,
            title: issue.title.clone(),
            author: issue.author.clone(),
            created_at: issue.created_at,
            updated_at: issue.updated_at,
            labels: issue.labels.clone(),
            assignees: issue.assignees.clone(),
            ready_for_human_since: ready_for_human_since(&issue.labels, &issue.events),
            open_blockers: issue.open_blockers(),
            parent: issue.parent.map(|parent| parent.number),
            sub_issues: issue
                .sub_issues
                .iter()
                .map(|sub| SubIssueSeen {
                    number: sub.number,
                    open: sub.is_open(),
                })
                .collect(),
            closed_by: issue.closed_by.iter().map(ClosingSeen::of).collect(),
            closed: closed.or_else(|| {
                (!issue.open).then_some(IssueClosed {
                    at: None,
                    merged_in: None,
                    reason: None,
                })
            }),
        }
    }
}

impl ClosingSeen {
    fn of(pull: &ClosingPull) -> ClosingSeen {
        ClosingSeen {
            number: pull.number,
            author: pull.author.clone(),
            state: pull.state,
        }
    }
}

impl PullSeen {
    /// Whether it is open, or when it merged, else when it closed.
    pub fn openness(&self) -> Openness {
        match self.state {
            PullState::Open { .. } => Openness::Open,
            PullState::Merged { at } | PullState::Closed { at } => Openness::Closed { at },
        }
    }

    /// Whether it was closed or merged at `at`.
    pub fn stood_closed(&self, at: Timestamp) -> bool {
        let closed_now = match self.openness() {
            Openness::Open => false,
            Openness::Closed { at: closed } => closed <= at,
        };
        closed_now || self.undone_closes.spans(at)
    }

    fn of(pull: &Pull) -> PullSeen {
        let labelings: Vec<IssueEvent> = pull
            .labelings
            .iter()
            .map(|labeling| IssueEvent::Labeled {
                label: labeling.label.clone(),
                by: labeling.by.clone(),
                at: labeling.at,
            })
            .collect();
        let reviewers = reviewers(
            &pull.review_requests,
            pull.reviews.iter().map(|review| &review.author),
        );
        PullSeen {
            number: pull.number,
            title: pull.title.clone(),
            author: pull.author.clone(),
            created_at: pull.created_at,
            updated_at: pull.updated_at,
            labels: pull.labels.clone(),
            assignees: pull.assignees.clone(),
            ready_for_human_since: ready_for_human_since(&pull.labels, &labelings),
            state: pull.state,
            undone_closes: pull.undone_closes.clone(),
            closes: pull.closes.clone(),
            checks: pull.checks.clone(),
            mergeability: pull.mergeability.clone(),
            review_decision: pull.review_decision,
            review_required: pull.review_required(),
            reviewers,
        }
    }

    fn merged(pull: &MergedPull) -> PullSeen {
        let reviewers = reviewers(&pull.review_requests, &pull.reviewers);
        PullSeen {
            number: pull.number,
            title: pull.title.clone(),
            author: pull.author.clone(),
            created_at: pull.merged_at,
            updated_at: pull.updated_at,
            labels: pull.labels.clone(),
            assignees: pull.assignees.clone(),
            ready_for_human_since: ready_for_human_since(&pull.labels, &pull.events),
            state: PullState::Merged { at: pull.merged_at },
            undone_closes: pull.undone_closes.clone(),
            closes: pull.closes.clone(),
            checks: vec![],
            mergeability: Mergeability::Clean,
            review_decision: None,
            review_required: false,
            reviewers,
        }
    }
}

/// Those `requested` by name and those who `reviewed`, by login, each once.
fn reviewers<'a>(requested: &[Login], reviewed: impl IntoIterator<Item = &'a Login>) -> Vec<Login> {
    let mut reviewers: Vec<Login> = requested.to_vec();
    reviewers.extend(reviewed.into_iter().cloned());
    reviewers.sort();
    reviewers.dedup();
    reviewers
}

/// When `ready-for-human` was last added, by `events`, while `labels` hold
/// it.
fn ready_for_human_since(labels: &[String], events: &[IssueEvent]) -> Option<Timestamp> {
    if !labels.iter().any(|l| l == label::READY_FOR_HUMAN) {
        return None;
    }
    events
        .iter()
        .filter_map(|event| match event {
            IssueEvent::Labeled {
                label: name, at, ..
            } if name == label::READY_FOR_HUMAN => Some(*at),
            IssueEvent::Labeled { .. }
            | IssueEvent::Unlabeled { .. }
            | IssueEvent::Reopened { .. }
            | IssueEvent::Commented { .. }
            | IssueEvent::Assignment(_) => None,
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::OpenChange;
    use crate::testing::{at, merged_pull, open_pull};

    /// Closed at 10:00 and reopened at 11:00, standing in `state` now.
    fn reopened_once(state: PullState) -> UndoneCloses {
        UndoneCloses::of(
            [
                OpenChange::Closed {
                    at: at("2026-10-01T10:00:00Z"),
                },
                OpenChange::Reopened {
                    at: at("2026-10-01T11:00:00Z"),
                },
            ],
            state,
        )
    }

    fn seen(read: &AnyItem) -> PullSeen {
        ItemSeen::of(read).pull().cloned().unwrap()
    }

    fn stood_closed(pull: &PullSeen, times: &[&str]) -> Vec<bool> {
        times
            .iter()
            .map(|time| pull.stood_closed(at(time)))
            .collect()
    }

    #[test_log::test]
    fn a_pull_request_closed_again_stood_closed_within_its_undone_close_and_from_its_close_now() {
        let state = PullState::Closed {
            at: at("2026-10-01T12:00:00Z"),
        };
        let pull = seen(&AnyItem::Pull(Box::new(Pull {
            state,
            undone_closes: reopened_once(state),
            ..open_pull(42, "factory", &[1], &[])
        })));

        assert_eq!(
            stood_closed(
                &pull,
                &[
                    "2026-10-01T09:59:59Z",
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T10:59:59Z",
                    "2026-10-01T11:00:00Z",
                    "2026-10-01T11:59:59Z",
                    "2026-10-01T12:00:00Z",
                    "2026-10-02T12:00:00Z",
                ]
            ),
            [false, true, true, false, false, true, true]
        );
    }

    #[test_log::test]
    fn a_merged_pull_request_stood_closed_within_its_undone_close_and_from_its_merge() {
        let merged = merged_pull(42, "factory", &[1]);
        let pull = seen(&AnyItem::Merged {
            pull: Box::new(MergedPull {
                merged_at: at("2026-10-01T12:00:00Z"),
                undone_closes: reopened_once(PullState::Merged {
                    at: at("2026-10-01T12:00:00Z"),
                }),
                ..merged
            }),
            spec_change_issues: vec![],
        });

        assert_eq!(
            stood_closed(
                &pull,
                &[
                    "2026-10-01T09:59:59Z",
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T11:00:00Z",
                    "2026-10-01T11:59:59Z",
                    "2026-10-01T12:00:00Z",
                ]
            ),
            [false, true, false, false, true]
        );
    }

    #[test_log::test]
    fn an_open_pull_request_reopened_stood_closed_only_within_its_undone_close() {
        let state = PullState::Open { draft: false };
        let pull = seen(&AnyItem::Pull(Box::new(Pull {
            undone_closes: reopened_once(state),
            ..open_pull(42, "factory", &[1], &[])
        })));

        assert_eq!(
            stood_closed(
                &pull,
                &[
                    "2026-10-01T09:59:59Z",
                    "2026-10-01T10:00:00Z",
                    "2026-10-01T11:00:00Z",
                    "2026-10-02T12:00:00Z",
                ]
            ),
            [false, true, false, false]
        );
    }

    #[test_log::test]
    fn a_pull_request_kept_before_its_closes_were_read_has_none_undone() {
        let pull = seen(&AnyItem::Pull(Box::new(open_pull(
            42,
            "factory",
            &[1],
            &[],
        ))));
        let mut kept = serde_json::to_value(&pull).unwrap();
        kept.as_object_mut().unwrap().remove("undone_closes");

        let read: PullSeen = serde_json::from_value(kept).unwrap();

        assert_eq!(read.undone_closes, UndoneCloses::default());
    }
}
