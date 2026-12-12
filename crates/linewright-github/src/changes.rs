//! What changed in the repository, as [`Store::changes`] and [`Store::item`]
//! read it from GitHub.
//!
//! [`Store::changes`]: linewright_core::store::Store::changes
//! [`Store::item`]: linewright_core::store::Store::item

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use anyhow::{Context, Result};
use futures_util::future::try_join_all;
use linewright_core::domain::{Check, Login, Number, Openness, Timestamp};
use linewright_core::store::Store as _;
use linewright_core::store::changes::{
    Approval, Changes, Cursor, Happened, ItemRead, MergeState, Mergeable, Merged, PushReads,
    Reviewer, StoreIssue, StorePull, ThreadIds, Watched,
};
use linewright_core::store::events::KEPT;
use linewright_core::store::json::{
    self, CommentJson, IssueJson, NonEmpty, PullJson, ReviewJson, ThreadJson,
};
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

use super::activity::{Head, HeadRepository, Pushed, add_head_pushes};
use super::{
    Actor, Fragment, GitHub, GqlAssigned, GqlLabeling, LoginNode, Name, Nodes, Page, RepoData,
    Rollup, assignee, every_page, login, query_time,
};

/// How many items a query reads, by aliases. Ten pull requests with their
/// threads' comments cost about ten points
/// (<https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api#calculating-a-rate-limit-score-before-running-the-call>).
const ITEMS_A_QUERY: usize = 10;

/// What a REST listing holds at most a page
/// (<https://docs.github.com/en/rest/using-the-rest-api/using-pagination-in-the-rest-api>).
const PER_PAGE: usize = 100;

const ITEM_FIELDS: Fragment = Fragment {
    name: "StoreItemFields",
    text: "fragment StoreItemFields on IssueOrPullRequest {
  __typename
  ... on Issue {
    number url state title body createdAt updatedAt closedAt
    author { __typename login }
    labels(first: 100) { nodes { name } }
    assignees(first: 100) { nodes { login } }
    parent { number }
    comments(last: 100) { nodes { id url author { __typename login } body createdAt publishedAt } }
    timelineItems(last: 100, itemTypes: [LABELED_EVENT, ASSIGNED_EVENT, CLOSED_EVENT]) {
      nodes {
        __typename
        ... on LabeledEvent { createdAt actor { __typename login } label { name } }
        ... on AssignedEvent { createdAt actor { __typename login } assignee { __typename ... on Actor { login } } }
        ... on ClosedEvent { createdAt actor { __typename login } }
      }
    }
  }
  ... on PullRequest {
    number url state isDraft title body createdAt updatedAt closedAt headRefName baseRefName mergedAt
    headRefOid baseRef { target { oid } }
    mergeable mergeStateStatus
    author { __typename login }
    labels(first: 100) { nodes { name } }
    assignees(first: 100) { nodes { login } }
    isCrossRepository
    headRepository { nameWithOwner }
    timelineItems(last: 100, itemTypes: [LABELED_EVENT, ASSIGNED_EVENT, CLOSED_EVENT, REOPENED_EVENT, READY_FOR_REVIEW_EVENT, REVIEW_REQUESTED_EVENT, ADDED_TO_MERGE_QUEUE_EVENT, REMOVED_FROM_MERGE_QUEUE_EVENT]) {
      nodes {
        __typename
        ... on LabeledEvent { createdAt actor { __typename login } label { name } }
        ... on AssignedEvent { createdAt actor { __typename login } assignee { __typename ... on Actor { login } } }
        ... on ClosedEvent { createdAt actor { __typename login } }
        ... on ReopenedEvent { createdAt actor { __typename login } }
        ... on ReadyForReviewEvent { createdAt actor { __typename login } }
        ... on ReviewRequestedEvent { createdAt actor { __typename login } requestedReviewer { __typename ... on Actor { login } } }
        ... on AddedToMergeQueueEvent { createdAt actor { __typename login } }
        ... on RemovedFromMergeQueueEvent { createdAt actor { __typename login } reason }
      }
    }
    reviewRequests(first: 100) { nodes { requestedReviewer { __typename ... on Actor { login } } } }
    mergedBy { __typename login }
    files(first: 100) { pageInfo { hasNextPage endCursor } nodes { path } }
    comments(last: 100) { nodes { id url author { __typename login } body createdAt publishedAt } }
    reviews(last: 100) { nodes { id author { __typename login } state body submittedAt commit { oid } } }
    reviewThreads(first: 100) {
      nodes { id path line isOutdated isResolved comments(first: 100) { nodes { id url author { __typename login } body createdAt publishedAt pullRequestReview { id } } } }
    }
    statusCheckRollup {
      contexts(first: 100) {
        nodes {
          __typename
          ... on CheckRun { name status conclusion }
          ... on StatusContext { context state }
        }
      }
    }
  }
}",
};

/// An issue or a pull request as [`ITEM_FIELDS`] reads it.
#[derive(Deserialize)]
#[serde(tag = "__typename")]
pub(super) enum GqlItem {
    Issue(Box<GqlStoreIssue>),
    PullRequest(Box<GqlStorePull>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GqlStoreIssue {
    number: u64,
    url: String,
    state: GqlIssueState,
    title: String,
    body: String,
    created_at: Timestamp,
    updated_at: Timestamp,
    closed_at: Option<Timestamp>,
    author: Option<Actor>,
    labels: Nodes<Name>,
    assignees: Nodes<LoginNode>,
    parent: Option<NumberOnly>,
    comments: Nodes<GqlStoreComment>,
    timeline_items: Nodes<GqlHappened>,
}

#[derive(Deserialize)]
struct NumberOnly {
    number: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlStoreComment {
    id: String,
    url: String,
    author: Option<Actor>,
    body: String,
    /// For a comment of a review, when it was drafted.
    created_at: Timestamp,
    /// `None` for a comment of a review not yet submitted.
    published_at: Option<Timestamp>,
    /// For a comment of a thread, the review that posted it: a reply in a
    /// thread is a review of its own
    /// (<https://docs.github.com/en/rest/pulls/comments#create-a-reply-for-a-review-comment>,
    /// whose answer gives the reply's `pull_request_review_id`). `None` for
    /// a comment outside a review.
    #[serde(default)]
    pull_request_review: Option<ReviewOfComment>,
}

#[derive(Deserialize)]
struct ReviewOfComment {
    id: String,
}

impl From<GqlStoreComment> for CommentJson {
    fn from(c: GqlStoreComment) -> CommentJson {
        CommentJson {
            id: c.id,
            url: c.url,
            author: login(c.author),
            body: c.body,
            created_at: c.published_at.unwrap_or(c.created_at),
        }
    }
}

/// <https://docs.github.com/en/graphql/reference/enums#issuestate>
#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GqlIssueState {
    Open,
    Closed,
}

/// <https://docs.github.com/en/graphql/reference/enums#pullrequeststate>
#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GqlPullState {
    Open,
    Closed,
    Merged,
}

/// <https://docs.github.com/en/graphql/reference/enums#mergeablestate>
#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GqlMergeable {
    Mergeable,
    Conflicting,
    #[serde(other)]
    Unknown,
}

/// <https://docs.github.com/en/graphql/reference/enums#mergestatestatus>
#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GqlMergeState {
    Behind,
    Blocked,
    Clean,
    Dirty,
    Draft,
    HasHooks,
    Unstable,
    #[serde(other)]
    Unknown,
}

/// <https://docs.github.com/en/graphql/reference/enums#pullrequestreviewstate>
#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GqlReviewState {
    Approved,
    ChangesRequested,
    Commented,
    /// Dismissed or pending, which no feedback is.
    #[serde(other)]
    Other,
}

/// `actor` as a login, or `None` where GitHub names no one.
fn actor_login(actor: Option<Actor>) -> Option<Login> {
    actor.map(|actor| login(Some(actor)))
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum GqlHappened {
    #[serde(rename = "LabeledEvent")]
    Labeled(GqlLabeling),
    #[serde(rename = "AssignedEvent")]
    Assigned(GqlAssigned),
    #[serde(rename = "ClosedEvent")]
    Closed(GqlActed),
    #[serde(rename = "ReopenedEvent")]
    Reopened(GqlActed),
    #[serde(rename = "ReadyForReviewEvent")]
    ReadyForReview(GqlActed),
    #[serde(rename = "ReviewRequestedEvent")]
    ReviewRequested(GqlRequested),
    #[serde(rename = "AddedToMergeQueueEvent")]
    Enqueued(GqlActed),
    #[serde(rename = "RemovedFromMergeQueueEvent")]
    Dequeued(GqlRemoved),
}

/// A pull request's removal from the merge queue
/// (<https://docs.github.com/en/graphql/reference/objects#removedfrommergequeueevent>).
#[derive(Deserialize)]
struct GqlRemoved {
    #[serde(flatten)]
    acted: GqlActed,
    /// Whether the merge queue removed it by merging it.
    #[serde(rename = "reason", deserialize_with = "by_the_merge")]
    by_the_merge: bool,
}

/// Whether a removal's `reason` is `merged`, whatever its case.
fn by_the_merge<'de, D: serde::Deserializer<'de>>(reason: D) -> Result<bool, D::Error> {
    let reason: Option<String> = Deserialize::deserialize(reason)?;
    Ok(reason.is_some_and(|reason| reason.eq_ignore_ascii_case("merged")))
}

/// What someone did to an item, and when.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlActed {
    created_at: Timestamp,
    actor: Option<Actor>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlRequested {
    created_at: Timestamp,
    actor: Option<Actor>,
    /// `None` for a team to a token that may not read the organization
    /// (<https://docs.github.com/en/graphql/reference/objects#team>), and for
    /// a deleted account.
    requested_reviewer: Option<GqlReviewer>,
}

/// An account or a team that a review is asked of, as `reviewRequests`
/// gives it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlReviewRequest {
    requested_reviewer: Option<GqlReviewer>,
}

/// Who a review is asked of, as `requestedReviewer { __typename ... on Actor
/// { login } }` reads it: a team has no login.
#[derive(Deserialize)]
struct GqlReviewer {
    #[serde(rename = "__typename")]
    typename: String,
    login: Option<String>,
}

impl GqlReviewer {
    /// The account, `None` for a team.
    fn account(self) -> Option<Login> {
        let login = self.login?;
        Some(super::login(Some(Actor {
            typename: self.typename,
            login,
        })))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NameWithOwner {
    name_with_owner: String,
}

impl GqlHappened {
    fn read(self) -> Option<Happened> {
        Some(match self {
            GqlHappened::Labeled(labeling) => Happened::Labeled {
                label: labeling.label.name,
                by: actor_login(labeling.actor),
                at: labeling.created_at,
            },
            GqlHappened::Assigned(assigned) => Happened::Assigned {
                assignee: assignee(assigned.assignee)?,
                by: actor_login(assigned.actor),
                at: assigned.created_at,
            },
            GqlHappened::Closed(acted) => Happened::Closed {
                by: actor_login(acted.actor),
                at: acted.created_at,
            },
            GqlHappened::Reopened(acted) => Happened::Reopened {
                by: actor_login(acted.actor),
                at: acted.created_at,
            },
            GqlHappened::ReadyForReview(acted) => Happened::ReadyForReview {
                by: actor_login(acted.actor),
                at: acted.created_at,
            },
            GqlHappened::ReviewRequested(requested) => Happened::ReviewRequested {
                reviewer: Reviewer::Account(requested.requested_reviewer?.account()?),
                by: actor_login(requested.actor),
                at: requested.created_at,
            },
            GqlHappened::Enqueued(acted) => Happened::Enqueued {
                by: actor_login(acted.actor),
                at: acted.created_at,
            },
            GqlHappened::Dequeued(removed) if removed.by_the_merge => return None,
            GqlHappened::Dequeued(GqlRemoved { acted, .. }) => Happened::Dequeued {
                by: actor_login(acted.actor),
                at: acted.created_at,
            },
        })
    }

    /// When a review was asked of a team, or perhaps of a deleted account,
    /// which GitHub does not name here.
    fn team_requested_at(&self) -> Option<Timestamp> {
        if let GqlHappened::ReviewRequested(GqlRequested {
            created_at,
            requested_reviewer,
            ..
        }) = self
            && requested_reviewer
                .as_ref()
                .is_none_or(|r| r.login.is_none())
        {
            Some(*created_at)
        } else {
            None
        }
    }
}

/// The oldest first of `nodes`.
fn timeline(nodes: Vec<GqlHappened>) -> Vec<Happened> {
    let mut timeline: Vec<Happened> = nodes.into_iter().filter_map(GqlHappened::read).collect();
    timeline.sort_by_key(Happened::at);
    timeline
}

#[derive(Deserialize)]
struct GqlRef {
    target: GqlTarget,
}

#[derive(Deserialize)]
struct GqlTarget {
    oid: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GqlStorePull {
    number: u64,
    url: String,
    state: GqlPullState,
    is_draft: bool,
    title: String,
    body: String,
    created_at: Timestamp,
    updated_at: Timestamp,
    closed_at: Option<Timestamp>,
    head_ref_name: String,
    base_ref_name: String,
    merged_at: Option<Timestamp>,
    head_ref_oid: String,
    /// `None` where the base branch is gone.
    base_ref: Option<GqlRef>,
    mergeable: GqlMergeable,
    merge_state_status: GqlMergeState,
    author: Option<Actor>,
    labels: Nodes<Name>,
    assignees: Nodes<LoginNode>,
    /// Whether its head is in a fork.
    #[serde(default)]
    is_cross_repository: bool,
    /// `None` where the fork is gone.
    #[serde(default)]
    head_repository: Option<NameWithOwner>,
    timeline_items: Nodes<GqlHappened>,
    #[serde(default)]
    review_requests: Option<Nodes<GqlReviewRequest>>,
    merged_by: Option<Actor>,
    files: Option<Page<PathNode>>,
    comments: Nodes<GqlStoreComment>,
    reviews: Nodes<GqlStoreReview>,
    review_threads: Nodes<GqlStoreThread>,
    status_check_rollup: Option<Rollup>,
}

#[derive(Deserialize)]
struct PathNode {
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlStoreReview {
    id: String,
    author: Option<Actor>,
    state: GqlReviewState,
    body: String,
    /// `None` for a review not yet submitted.
    submitted_at: Option<Timestamp>,
    /// The commit that it reviewed: `None` where it is gone, or not read.
    #[serde(default)]
    commit: Option<GqlTarget>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlStoreThread {
    id: String,
    path: String,
    line: Option<u32>,
    is_outdated: bool,
    is_resolved: bool,
    comments: Nodes<GqlStoreComment>,
}

impl GqlItem {
    /// The item, with the paths of a pull request's files those of the first
    /// page.
    ///
    /// # Errors
    ///
    /// When GitHub gives a closed item without when it closed.
    pub(super) fn read(self) -> Result<ItemRead> {
        Ok(match self {
            GqlItem::Issue(issue) => ItemRead::Issue(Box::new(issue.read()?)),
            GqlItem::PullRequest(pull) => ItemRead::Pull(Box::new(pull.read()?)),
        })
    }
}

impl GqlStoreIssue {
    fn read(self) -> Result<StoreIssue> {
        let openness = match self.state {
            GqlIssueState::Open => Openness::Open,
            GqlIssueState::Closed => Openness::Closed {
                at: self
                    .closed_at
                    .with_context(|| format!("#{} is closed at no time", self.number))?,
            },
        };
        let timeline = timeline(self.timeline_items.nodes);
        Ok(StoreIssue {
            json: IssueJson {
                number: Number(self.number),
                url: self.url,
                state: match self.state {
                    GqlIssueState::Open => json::IssueState::Open,
                    GqlIssueState::Closed => json::IssueState::Closed,
                },
                title: self.title,
                body: self.body,
                author: login(self.author),
                labels: self.labels.nodes.into_iter().map(|l| l.name).collect(),
                parent: self.parent.map(|p| Number(p.number)),
                comments: self.comments.nodes.into_iter().map(Into::into).collect(),
            },
            created_at: self.created_at,
            updated_at: self.updated_at,
            openness,
            assignees: self
                .assignees
                .nodes
                .into_iter()
                .map(|a| Login::new(a.login))
                .collect(),
            timeline,
        })
    }
}

impl GqlStorePull {
    /// The latest time at which a review was asked of a team, or perhaps of
    /// a deleted account, which this read does not name.
    fn team_requested_at(&self) -> Option<Timestamp> {
        self.timeline_items
            .nodes
            .iter()
            .filter_map(GqlHappened::team_requested_at)
            .max()
    }

    /// Where its head branch's pushes are: the repository, or a fork.
    fn head(&self) -> Head {
        let repository = match (&self.head_repository, self.is_cross_repository) {
            (_, false) => HeadRepository::Same,
            (Some(fork), true) => HeadRepository::Fork(fork.name_with_owner.clone()),
            (None, true) => HeadRepository::Gone,
        };
        Head {
            repository,
            branch: self.head_ref_name.clone(),
            created_at: self.created_at,
        }
    }

    /// The cursor of the next page of its files, if they have one.
    fn more_files(&self) -> Option<String> {
        let files = self.files.as_ref()?;
        files
            .page_info
            .has_next_page
            .then(|| files.page_info.end_cursor.clone())
            .flatten()
    }

    fn read(self) -> Result<StorePull> {
        let openness = match self.state {
            GqlPullState::Open => Openness::Open,
            GqlPullState::Merged | GqlPullState::Closed => Openness::Closed {
                at: self
                    .merged_at
                    .or(self.closed_at)
                    .with_context(|| format!("#{} is closed at no time", self.number))?,
            },
        };
        let state = match self.state {
            GqlPullState::Open => json::PullState::Open,
            GqlPullState::Merged => json::PullState::Merged,
            GqlPullState::Closed => json::PullState::Closed,
        };
        let paths = self
            .files
            .map(|files| files.nodes.into_iter().map(|f| f.path).collect())
            .unwrap_or_default();
        let merged = self.merged_at.map(|at| Merged {
            at,
            by: actor_login(self.merged_by),
        });
        let mergeable = match self.mergeable {
            GqlMergeable::Mergeable => Mergeable::Mergeable,
            GqlMergeable::Conflicting => Mergeable::Conflicting,
            GqlMergeable::Unknown => Mergeable::Unknown,
        };
        let merge_state = match self.merge_state_status {
            GqlMergeState::Behind => MergeState::Behind,
            GqlMergeState::Blocked => MergeState::Blocked,
            GqlMergeState::Clean => MergeState::Clean,
            GqlMergeState::Dirty => MergeState::Dirty,
            GqlMergeState::Draft => MergeState::Draft,
            GqlMergeState::HasHooks => MergeState::HasHooks,
            GqlMergeState::Unstable => MergeState::Unstable,
            GqlMergeState::Unknown => MergeState::Unknown,
        };
        let approvals = self
            .reviews
            .nodes
            .iter()
            .filter(|r| matches!(r.state, GqlReviewState::Approved) && r.submitted_at.is_some())
            .filter_map(|r| {
                Some(Approval {
                    by: login(r.author.clone()),
                    commit: r.commit.as_ref()?.oid.clone(),
                })
            })
            .collect();
        let reviews = self
            .reviews
            .nodes
            .into_iter()
            .filter_map(|r| {
                Some(ReviewJson {
                    id: r.id,
                    author: login(r.author),
                    state: match r.state {
                        GqlReviewState::Approved => json::ReviewState::Approved,
                        GqlReviewState::ChangesRequested => json::ReviewState::ChangesRequested,
                        GqlReviewState::Commented => json::ReviewState::Commented,
                        GqlReviewState::Other => return None,
                    },
                    body: r.body,
                    created_at: r.submitted_at?,
                })
            })
            .collect();
        let review_threads = self
            .review_threads
            .nodes
            .iter()
            .map(|t| ThreadIds {
                id: t.id.clone(),
                resolved: t.is_resolved,
                comments: t.comments.nodes.iter().map(|c| c.id.clone()).collect(),
            })
            .collect();
        let mut review_comments: BTreeMap<String, Vec<(Timestamp, String)>> = BTreeMap::new();
        for comment in self
            .review_threads
            .nodes
            .iter()
            .flat_map(|t| &t.comments.nodes)
        {
            if let Some(review) = &comment.pull_request_review {
                review_comments
                    .entry(review.id.clone())
                    .or_default()
                    .push((comment.created_at, comment.body.clone()));
            }
        }
        let review_comments = review_comments
            .into_iter()
            .map(|(review, mut comments)| {
                comments.sort_by_key(|(at, _)| *at);
                (review, comments.into_iter().map(|(_, body)| body).collect())
            })
            .collect();
        let threads = self
            .review_threads
            .nodes
            .into_iter()
            .filter(|t| !t.is_resolved)
            .filter_map(|t| {
                let comments = t.comments.nodes.into_iter().map(Into::into).collect();
                Some(ThreadJson {
                    id: t.id,
                    path: t.path,
                    line: t.line.and_then(NonZeroU32::new),
                    outdated: t.is_outdated,
                    comments: NonEmpty::from_vec(comments)?,
                })
            })
            .collect();
        let checks: Vec<Check> = self
            .status_check_rollup
            .map(|r| {
                r.contexts
                    .nodes
                    .iter()
                    .map(super::GqlContext::check)
                    .collect()
            })
            .unwrap_or_default();
        Ok(StorePull {
            json: PullJson {
                number: Number(self.number),
                url: self.url,
                state,
                is_draft: self.is_draft,
                title: self.title,
                body: self.body,
                author: login(self.author),
                head: self.head_ref_name,
                base: self.base_ref_name,
                comments: self.comments.nodes.into_iter().map(Into::into).collect(),
                reviews,
                threads,
            },
            created_at: self.created_at,
            updated_at: self.updated_at,
            openness,
            assignees: self
                .assignees
                .nodes
                .into_iter()
                .map(|a| Login::new(a.login))
                .collect(),
            labels: self.labels.nodes.into_iter().map(|l| l.name).collect(),
            head_commit: self.head_ref_oid,
            base_commit: self.base_ref.map(|r| r.target.oid),
            paths,
            timeline: timeline(self.timeline_items.nodes),
            requested: self
                .review_requests
                .map(|requests| {
                    requests
                        .nodes
                        .into_iter()
                        .filter_map(|r| Some(Reviewer::Account(r.requested_reviewer?.account()?)))
                        .collect()
                })
                .unwrap_or_default(),
            merged,
            mergeable,
            merge_state,
            checks,
            approvals,
            review_threads,
            review_comments,
        })
    }
}

/// An issue or pull request as `GET /repos/{owner}/{repo}/issues` lists it
/// (<https://docs.github.com/en/rest/issues/issues#list-repository-issues>).
#[derive(Deserialize)]
pub(super) struct ListedNumber {
    pub(super) number: Number,
}

/// A comment as `GET /repos/{owner}/{repo}/issues/comments` lists it
/// (<https://docs.github.com/en/rest/issues/comments#list-issue-comments-for-a-repository>).
#[derive(Deserialize)]
pub(super) struct ListedComment {
    issue_url: String,
}

impl ListedComment {
    /// The number of the issue or pull request that it is on, the last part
    /// of its `issue_url`.
    pub(super) fn number(&self) -> Result<Number> {
        let last = self.issue_url.rsplit('/').next().unwrap_or_default();
        Ok(Number(last.parse().with_context(|| {
            format!(
                "the comment's issue_url {} ends in no number",
                self.issue_url
            )
        })?))
    }
}

/// What a read of items reads of each pull request beside it.
#[derive(Clone, Copy)]
enum Reads<'a> {
    /// A read before Linewright first saw the repository, which reads
    /// neither pushes nor teams.
    FirstSight,
    /// A read of what changed since `since`, whose pushes to the repository's
    /// branches are `pushes`: `None` where it reads no push, not even of a
    /// fork's pull request.
    Since {
        since: Timestamp,
        pushes: Option<&'a [Pushed]>,
    },
    /// A read of items named.
    Named,
}

/// Where the pushes to a pull request's branch are read from.
#[derive(Debug, PartialEq, Eq)]
enum PushesFrom<'a> {
    Nowhere,
    /// Those that the read of what changed read.
    These(&'a [Pushed]),
    /// The activity of the repository, as OWNER/NAME, that holds the branch.
    Activity(&'a str),
}

impl<'a> Reads<'a> {
    /// Where the pushes to the branch `head` of a pull request, last updated
    /// at `updated_at`, of `repository`, as OWNER/NAME, are read from: a
    /// fork's activity only where the pull request was updated since, as a
    /// push to it updates it.
    fn pushes_from(
        &self,
        head: &'a Head,
        repository: &'a str,
        updated_at: Timestamp,
    ) -> PushesFrom<'a> {
        match (self, &head.repository) {
            (Reads::FirstSight | Reads::Since { pushes: None, .. }, _)
            | (_, HeadRepository::Gone) => PushesFrom::Nowhere,
            (
                Reads::Since {
                    pushes: Some(pushes),
                    ..
                },
                HeadRepository::Same,
            ) => PushesFrom::These(pushes),
            (Reads::Since { since, .. }, HeadRepository::Fork(_)) if updated_at < *since => {
                PushesFrom::Nowhere
            }
            (Reads::Since { .. } | Reads::Named, HeadRepository::Fork(fork)) => {
                PushesFrom::Activity(fork)
            }
            (Reads::Named, HeadRepository::Same) => PushesFrom::Activity(repository),
        }
    }

    /// Whether the teams that a review is asked of are read, for a pull
    /// request whose latest request of a team is at `team_requested_at`: only
    /// where it is new.
    fn reads_teams(&self, team_requested_at: Option<Timestamp>) -> bool {
        match (self, team_requested_at) {
            (Reads::FirstSight, _) | (_, None) => false,
            (Reads::Since { since, .. }, Some(at)) => at >= *since,
            (Reads::Named, Some(_)) => true,
        }
    }
}

impl GitHub {
    pub(super) async fn read_changes(
        &self,
        since: Option<Cursor>,
        watched: &Watched,
    ) -> Result<Changes> {
        let changed = async {
            match since {
                Some(since) => {
                    let (updated, commented) =
                        tokio::try_join!(self.updated_since(since), self.commented_since(since))?;
                    anyhow::Ok(updated.into_iter().chain(commented).collect())
                }
                None => Ok(BTreeSet::new()),
            }
        };
        let attempts = async {
            match since.filter(|_| watched.reads.attempts) {
                Some(since) => {
                    self.completed_attempts(since.0 - KEPT, &watched.attempts)
                        .await
                }
                None => anyhow::Ok(vec![]),
            }
        };
        let pushed = async {
            match since.filter(|_| watched.reads.pushes != PushReads::Skipped) {
                Some(since) => self.pushes_since(since).await,
                None => anyhow::Ok(vec![]),
            }
        };
        let (changed, linewrights, attempts, pushed): (BTreeSet<Number>, _, _, _) = tokio::try_join!(
            changed,
            self.open_pulls(Some(&self.viewer.login)),
            attempts,
            pushed,
        )?;
        let numbers: BTreeSet<Number> = changed
            .into_iter()
            .chain(linewrights)
            .chain(watched.pulls.iter().copied())
            .collect();
        let reads = match since {
            Some(since) => Reads::Since {
                since: since.0,
                pushes: (watched.reads.pushes != PushReads::Skipped).then_some(pushed.as_slice()),
            },
            None => Reads::FirstSight,
        };
        let compared = match watched.reads.pushes {
            PushReads::Compared => pushed.as_slice(),
            PushReads::Listed | PushReads::Skipped => &[],
        };
        let pushes = try_join_all(
            compared
                .iter()
                .cloned()
                .map(|push| self.push_read(push, &watched.pushes)),
        );
        let (items, pushes) = tokio::try_join!(self.items_read(&numbers, reads), pushes)?;
        Ok(Changes {
            items,
            pushes,
            suites: vec![],
            statuses: vec![],
            attempts,
        })
    }

    /// Every open pull request, each as [`GitHub::read_item`] reads it.
    pub(super) async fn read_open_pulls(&self) -> Result<Vec<ItemRead>> {
        let open = self.open_pulls(None).await?;
        self.items_read(&open, Reads::Named).await
    }

    pub(super) async fn read_item(&self, number: Number) -> Result<Option<ItemRead>> {
        Ok(self
            .items_read(&[number].into(), Reads::Named)
            .await?
            .into_iter()
            .next())
    }

    /// The issues and pull requests updated at or after `since`, newest
    /// first, so that an item updated while the pages are read moves to a
    /// page already read, and no item is skipped.
    async fn updated_since(&self, since: Cursor) -> Result<BTreeSet<Number>> {
        let since = query_time(since.0);
        let listed: Vec<ListedNumber> = every_page(PER_PAGE, |page| {
            let path = self.repo_path(&format!(
                "/issues?state=all&since={since}&sort=updated&direction=desc&per_page={PER_PAGE}&page={page}"
            ));
            async move { self.rest(Method::GET, &path, None).await }
        })
        .await?;
        Ok(listed.into_iter().map(|l| l.number).collect())
    }

    /// The issues and pull requests that a comment updated at or after
    /// `since` is on, newest first, as [`GitHub::updated_since`] reads them.
    async fn commented_since(&self, since: Cursor) -> Result<BTreeSet<Number>> {
        let since = query_time(since.0);
        let listed: Vec<ListedComment> = every_page(PER_PAGE, |page| {
            let path = self.repo_path(&format!(
                "/issues/comments?since={since}&sort=updated&direction=desc&per_page={PER_PAGE}&page={page}"
            ));
            async move { self.rest(Method::GET, &path, None).await }
        })
        .await?;
        listed.iter().map(ListedComment::number).collect()
    }

    /// The heads of the open pull requests, those from forks among them,
    /// which the repository holds too.
    pub(super) async fn read_open_heads(&self) -> Result<BTreeSet<String>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Heads {
            pull_requests: Page<HeadOid>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct HeadOid {
            head_ref_oid: String,
        }
        let query = "query($owner: String!, $name: String!, $after: String) {
          repository(owner: $owner, name: $name) {
            pullRequests(states: OPEN, first: 100, after: $after) {
              pageInfo { hasNextPage endCursor } nodes { headRefOid }
            }
          }
        }";
        let mut heads = BTreeSet::new();
        let mut after: Option<String> = None;
        loop {
            let read: RepoData<Heads> = self
                .graphql(
                    query,
                    json!({"owner": self.owner, "name": self.name, "after": after}),
                )
                .await?;
            let page = read.repository.pull_requests;
            heads.extend(page.nodes.into_iter().map(|node| node.head_ref_oid));
            match page.page_info.end_cursor {
                Some(cursor) if page.page_info.has_next_page => after = Some(cursor),
                _ => return Ok(heads),
            }
        }
    }

    /// The open pull requests, or those that `author` opened, by a search
    /// (<https://docs.github.com/en/search-github/searching-on-github/searching-issues-and-pull-requests>).
    async fn open_pulls(&self, author: Option<&str>) -> Result<BTreeSet<Number>> {
        #[derive(Deserialize)]
        struct Found {
            search: Page<Option<NumberOnly>>,
        }
        let query = "query($q: String!, $after: String) {
          search(query: $q, type: ISSUE, first: 100, after: $after) {
            pageInfo { hasNextPage endCursor } nodes { ... on PullRequest { number } }
          }
        }";
        let mut q = format!("repo:{}/{} is:pr is:open", self.owner, self.name);
        if let Some(author) = author {
            q.push_str(&format!(" author:{author}"));
        }
        let mut numbers = BTreeSet::new();
        let mut after: Option<String> = None;
        loop {
            let found: Found = self.graphql(query, json!({"q": q, "after": after})).await?;
            numbers.extend(
                found
                    .search
                    .nodes
                    .into_iter()
                    .flatten()
                    .map(|n| Number(n.number)),
            );
            match found.search.page_info.end_cursor {
                Some(cursor) if found.search.page_info.has_next_page => after = Some(cursor),
                _ => return Ok(numbers),
            }
        }
    }

    /// The items of `numbers` that GitHub has, with every path of a merged
    /// pull request's files, and the pushes to each pull request's branch
    /// and the teams that a review of it is asked of, as `reads` says.
    async fn items_read(
        &self,
        numbers: &BTreeSet<Number>,
        reads: Reads<'_>,
    ) -> Result<Vec<ItemRead>> {
        let items: Vec<GqlItem> = self
            .batched(numbers, ITEMS_A_QUERY, |batch| {
                super::numbered_query(batch, ITEM_FIELDS)
            })
            .await?;
        try_join_all(items.into_iter().map(|item| async move {
            let GqlItem::PullRequest(pull) = item else {
                return item.read();
            };
            let number = Number(pull.number);
            let more = pull.more_files();
            let teams = reads.reads_teams(pull.team_requested_at());
            let head = pull.head();
            let updated_at = pull.updated_at;
            let mut read = pull.read()?;
            let files = async {
                match more {
                    Some(after) => self.files_after(number, after).await,
                    None => anyhow::Ok(vec![]),
                }
            };
            let repository = format!("{}/{}", self.owner, self.name);
            let pushes = async {
                match reads.pushes_from(&head, &repository, updated_at) {
                    PushesFrom::Nowhere => anyhow::Ok(vec![]),
                    PushesFrom::These(pushes) => Ok(pushes.to_vec()),
                    PushesFrom::Activity(repository) => {
                        self.branch_pushes(repository, &head.branch).await
                    }
                }
            };
            let team_reviews = async {
                if teams {
                    self.team_reviews(number).await.map(Some)
                } else {
                    anyhow::Ok(None)
                }
            };
            let (files, pushes, team_reviews) = tokio::try_join!(files, pushes, team_reviews)?;
            read.paths.extend(files);
            add_head_pushes(&mut read.timeline, &head, &pushes);
            if let Some((requests, requested)) = team_reviews {
                read.timeline.extend(requests);
                read.timeline.sort_by_key(Happened::at);
                read.requested.extend(requested);
            }
            anyhow::Ok(ItemRead::Pull(Box::new(read)))
        }))
        .await
    }

    /// The paths of pull request #`number`'s files after the page that ends
    /// at `after`.
    async fn files_after(&self, number: Number, after: String) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Pull {
            pull_request: Files,
        }
        #[derive(Deserialize)]
        struct Files {
            files: Page<PathNode>,
        }
        let query = "query($owner: String!, $name: String!, $number: Int!, $after: String) {
          repository(owner: $owner, name: $name) {
            pullRequest(number: $number) {
              files(first: 100, after: $after) { pageInfo { hasNextPage endCursor } nodes { path } }
            }
          }
        }";
        let mut paths = vec![];
        let mut after = Some(after);
        while let Some(cursor) = after {
            let read: RepoData<Pull> = self
                .graphql(
                    query,
                    json!({"owner": self.owner, "name": self.name, "number": number.0, "after": cursor}),
                )
                .await?;
            let files = read.repository.pull_request.files;
            paths.extend(files.nodes.into_iter().map(|f| f.path));
            after = files
                .page_info
                .has_next_page
                .then_some(files.page_info.end_cursor)
                .flatten();
        }
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use linewright_core::domain::{CheckState, Openness};
    use linewright_core::store::changes::{Compared, PushId, PushRead, StoreReads};
    use serde_json::Value;

    use super::*;
    use crate::{GqlResponse, Viewer, found_of_numbered};

    fn at(time: &str) -> Timestamp {
        time.parse().unwrap()
    }

    /// The items `recorded`, a response GitHub gave to a query of
    /// [`ITEM_FIELDS`], by number.
    fn read(recorded: &str) -> BTreeMap<u64, ItemRead> {
        let response: GqlResponse<RepoData<BTreeMap<String, Option<GqlItem>>>> =
            serde_json::from_str(recorded).unwrap();
        found_of_numbered(response)
            .unwrap()
            .into_iter()
            .map(|item| item.read().unwrap())
            .map(|item| (item.number().0, item))
            .collect()
    }

    /// The item #`number` of `recorded`, as GitHub gave it.
    fn raw_item(recorded: &str, number: u64) -> GqlItem {
        let response: GqlResponse<RepoData<BTreeMap<String, Option<GqlItem>>>> =
            serde_json::from_str(recorded).unwrap();
        found_of_numbered(response)
            .unwrap()
            .into_iter()
            .find(|item| match item {
                GqlItem::Issue(issue) => issue.number == number,
                GqlItem::PullRequest(pull) => pull.number == number,
            })
            .unwrap()
    }

    fn issue(item: &ItemRead) -> &StoreIssue {
        match item {
            ItemRead::Issue(issue) => issue,
            ItemRead::Pull(_) => panic!("a pull request"),
        }
    }

    fn pull(item: &ItemRead) -> &StorePull {
        match item {
            ItemRead::Pull(pull) => pull,
            ItemRead::Issue(_) => panic!("an issue"),
        }
    }

    /// tibbe/linewright's #1804, #1805, #1808, #1811, #1812, #1827, #1830,
    /// #1837, #1841, #1843, #1844 and #1845 as GitHub gave them on 2026-12-01.
    const ITEMS: &str = include_str!("fixtures/changes-items.json");

    #[test_log::test]
    fn an_issue_is_read_with_its_labelings_and_assignments_oldest_first() {
        let items = read(ITEMS);

        let read = issue(&items[&1812]);

        assert_eq!(read.json.number, Number(1812));
        assert_eq!(
            read.json.url,
            "https://github.com/tibbe/linewright/issues/1812"
        );
        assert_eq!(read.json.state, json::IssueState::Open);
        assert_eq!(read.json.title, "Events from what changed in the store");
        assert_eq!(read.json.author, Login::new("tibbe-bot"));
        assert_eq!(read.json.labels, ["ready-for-agent", "linewright:designed"]);
        assert_eq!(read.json.parent, Some(Number(1805)));
        assert_eq!(read.created_at, at("2026-12-01T12:31:57Z"));
        assert_eq!(read.updated_at, at("2026-12-01T15:48:27Z"));
        assert_eq!(read.assignees, [Login::new("tibbe-bot")]);
        let bot = Some(Login::new("tibbe-bot"));
        assert_eq!(
            read.timeline,
            [
                Happened::Labeled {
                    label: "linewright:designed".into(),
                    by: bot.clone(),
                    at: at("2026-12-01T12:32:56Z"),
                },
                Happened::Labeled {
                    label: "ready-for-agent".into(),
                    by: bot.clone(),
                    at: at("2026-12-01T12:32:56Z"),
                },
                Happened::Assigned {
                    assignee: Login::new("tibbe-bot"),
                    by: bot,
                    at: at("2026-12-01T15:48:26Z"),
                },
            ]
        );
        let closed = issue(&items[&1808]);
        assert_eq!(closed.json.state, json::IssueState::Closed);
        assert_eq!(
            closed.timeline.last(),
            Some(&Happened::Closed {
                by: Some(Login::new("tibbe-bot")),
                at: at("2026-12-01T15:48:04Z"),
            })
        );
    }

    #[test_log::test]
    fn an_item_is_read_open_or_closed_at_its_close_and_a_pull_request_at_its_merge() {
        let items = read(ITEMS);
        let transitions = read(TRANSITIONS);

        assert_eq!(items[&1812].openness(), Openness::Open);
        assert_eq!(items[&1804].openness(), Openness::Open);
        assert_eq!(
            items[&1808].openness(),
            Openness::Closed {
                at: at("2026-12-01T15:48:03Z")
            },
            "a closed issue"
        );
        assert_eq!(
            items[&1841].openness(),
            Openness::Closed {
                at: at("2026-12-01T15:48:01Z")
            },
            "a merged pull request"
        );
        assert_eq!(
            transitions[&14973].openness(),
            Openness::Closed {
                at: at("2026-11-06T19:44:23Z")
            },
            "a pull request closed without a merge"
        );
    }

    #[test_log::test]
    fn a_closed_item_that_github_gives_no_close_time_is_not_read() {
        let mut recorded: Value = serde_json::from_str(ITEMS).unwrap();
        recorded["data"]["repository"]["i1808"]["closedAt"] = Value::Null;

        let item = raw_item(&recorded.to_string(), 1808);

        assert!(item.read().is_err());
    }

    #[test_log::test]
    fn an_issues_comment_is_read_with_its_id_and_link() {
        let items = read(ITEMS);

        let comments = &issue(&items[&1805]).json.comments;

        assert_eq!(comments.len(), 1);
        let comment = &comments[0];
        assert_eq!(comment.id, "IC_kwDOU_pihc8AAAABs8leUw");
        assert_eq!(
            comment.url,
            "https://github.com/tibbe/linewright/issues/1805#issuecomment-7311285843"
        );
        assert_eq!(comment.author, Login::new("tibbe-bot"));
        assert_eq!(comment.created_at, at("2026-12-01T12:32:41Z"));
        assert!(comment.body.starts_with("## Prior art"), "{}", comment.body);
    }

    #[test_log::test]
    fn a_merged_pull_request_is_read_with_who_merged_it_its_paths_and_its_reviews() {
        let items = read(ITEMS);

        let read = pull(&items[&1841]);

        assert_eq!(read.json.state, json::PullState::Merged);
        assert_eq!(read.assignees, [Login::new("tibbe-bot")]);
        assert_eq!(
            read.json.head,
            "1808-runs-by-number-and-the-record-of-their-s"
        );
        assert_eq!(read.json.base, "main");
        let merged = read.merged.as_ref().unwrap();
        assert_eq!(merged.at, at("2026-12-01T15:48:01Z"));
        assert_eq!(merged.by, Some(Login::new("tibbe-bot")));
        assert_eq!(read.paths.len(), 82);
        assert_eq!(
            read.paths[0],
            "crates/linewright-core/src/actions/capture.rs"
        );
        assert_eq!(read.head_commit, "778a8ac2480217b2b7a345024a077b2d2b29dc5f");
        assert_eq!(
            read.json.reviews,
            [ReviewJson {
                id: "PRR_kwDOU_pihc8AAAABbaimBA".into(),
                author: Login::new("tibbe"),
                state: json::ReviewState::Approved,
                body: String::new(),
                created_at: at("2026-12-01T15:47:50Z"),
            }]
        );
        assert_eq!(read.json.comments.len(), 2);
    }

    #[test_log::test]
    fn an_open_pull_request_is_read_with_its_mergeability_merge_state_and_checks() {
        let items = read(ITEMS);

        let read = pull(&items[&1804]);

        assert_eq!(read.json.state, json::PullState::Open);
        assert!(!read.json.is_draft);
        assert_eq!(read.json.author, Login::new("tibbe"));
        assert_eq!(read.merged, None);
        assert_eq!(read.mergeable, Mergeable::Unknown);
        assert_eq!(read.merge_state, MergeState::Unknown);
        assert_eq!(read.conflicting(), None);
        let checks: Vec<(&str, CheckState)> = read
            .checks
            .iter()
            .map(|c| (c.name.as_str(), c.state))
            .collect();
        assert_eq!(checks.len(), 14);
        assert_eq!(checks[0], ("markdown", CheckState::Passed));
        assert_eq!(checks[10], ("base-image", CheckState::Passed));
    }

    /// rust-lang/rust's #166923 as GitHub gave it on 2026-12-03.
    const APPROVED: &str = include_str!("fixtures/changes-items-approved.json");

    #[test_log::test]
    fn a_pull_request_is_read_with_the_commit_of_each_approval_and_every_thread() {
        let items = read(APPROVED);

        let read = pull(&items[&166_923]);

        let head = "c5a8f826858721561e47fb8027c2b2c8c7e5b8f5";
        assert_eq!(read.head_commit, head);
        assert_eq!(
            read.approvals,
            [
                Approval {
                    by: Login::new("Urgau"),
                    commit: head.into(),
                },
                Approval {
                    by: Login::new("weihanglo"),
                    commit: head.into(),
                },
            ]
        );
        assert_eq!(read.json.threads, [], "every thread is resolved");
        let threads: Vec<(&str, bool, usize)> = read
            .review_threads
            .iter()
            .map(|t| (t.id.as_str(), t.resolved, t.comments.len()))
            .collect();
        assert_eq!(
            threads,
            [
                ("PRRT_kwDOAAsO6M6-vr-s", true, 5),
                ("PRRT_kwDOAAsO6M6-0GCP", true, 5),
                ("PRRT_kwDOAAsO6M6-22MS", true, 2),
            ]
        );
        assert_eq!(
            read.review_threads[2].comments,
            ["PRRC_kwDOAAsO6M8AAAABHLWHog", "PRRC_kwDOAAsO6M8AAAABHLfz1g"]
        );
    }

    /// tibbe/linewright's #1862 as GitHub gave it on 2026-12-08: a review
    /// that opened a thread, a reply in it, and an approval.
    const REPLY: &str = include_str!("fixtures/changes-items-reply.json");

    #[test_log::test]
    fn a_reviews_comments_are_read_by_its_id_and_a_reply_in_a_thread_is_a_review_of_its_own() {
        let items = read(REPLY);

        let read = pull(&items[&1862]);

        let reviews: Vec<(&str, json::ReviewState)> = read
            .json
            .reviews
            .iter()
            .map(|r| (r.id.as_str(), r.state))
            .collect();
        assert_eq!(
            reviews,
            [
                (
                    "PRR_kwDOU_pihc8AAAABbkzdXA",
                    json::ReviewState::ChangesRequested
                ),
                ("PRR_kwDOU_pihc8AAAABbk2IgA", json::ReviewState::Commented),
                ("PRR_kwDOU_pihc8AAAABbk53dg", json::ReviewState::Approved),
            ]
        );
        let starts: Vec<(&str, Vec<&str>)> = read
            .review_comments
            .iter()
            .map(|(id, bodies)| (id.as_str(), bodies.iter().map(|b| &b[..20]).collect()))
            .collect();
        assert_eq!(
            starts,
            [
                ("PRR_kwDOU_pihc8AAAABbk2IgA", vec!["I removed the sectio"]),
                ("PRR_kwDOU_pihc8AAAABbkzdXA", vec!["This file doesn't ex"]),
            ],
            "the reply is the comment of its own review, the approval has none"
        );
    }

    #[test_log::test]
    fn a_pull_request_is_read_with_its_unresolved_threads_only() {
        let items = read(include_str!("fixtures/changes-items-threads.json"));

        let open = pull(&items[&151_515]);
        let resolved = pull(&items[&166_593]);

        let [thread] = &open.json.threads[..] else {
            panic!("{:?}", open.json.threads);
        };
        assert_eq!(thread.id, "PRRT_kwDOAAsO6M5qpf6j");
        assert_eq!(thread.path, "src/librustdoc/clean/mod.rs");
        assert_eq!(thread.line, NonZeroU32::new(228));
        assert!(!thread.outdated);
        let comments: Vec<&CommentJson> = thread.comments.iter().collect();
        let [comment] = &comments[..] else {
            panic!("{comments:?}");
        };
        assert_eq!(comment.id, "PRRC_kwDOAAsO6M6iEdzK");
        assert_eq!(
            comment.url,
            "https://github.com/rust-lang/rust/pull/151515#discussion_r2719079626"
        );
        assert_eq!(comment.author, Login::new("fmease"));
        assert!(
            comment.body.starts_with("The point still stands though"),
            "{}",
            comment.body
        );
        assert_eq!(
            comment.created_at,
            at("2026-01-22T23:54:36Z"),
            "when its review was submitted, not when it was drafted"
        );
        assert_eq!(open.merge_state, MergeState::Blocked);
        assert_eq!(open.mergeable, Mergeable::Mergeable);
        assert_eq!(
            open.labels,
            [
                "T-rustdoc",
                "S-waiting-on-author",
                "PG-const-traits",
                "T-rustdoc-frontend"
            ]
        );
        assert_eq!(resolved.json.threads, []);
        assert_eq!(
            resolved.json.reviews[0].state,
            json::ReviewState::ChangesRequested
        );
        assert_eq!(resolved.json.reviews[0].author, Login::new("maxdexh"));
        assert_eq!(resolved.merge_state, MergeState::Blocked);
    }

    #[test_log::test]
    fn a_pull_request_in_conflict_reads_conflicting_and_a_number_github_lacks_is_left_out() {
        let items = read(include_str!(
            "fixtures/changes-items-not-found-and-conflicting.json"
        ));

        assert_eq!(items.keys().copied().collect::<Vec<_>>(), [3416]);
        let read = pull(&items[&3416]);
        assert_eq!(read.json.state, json::PullState::Closed);
        assert_eq!(read.mergeable, Mergeable::Conflicting);
        assert_eq!(read.merge_state, MergeState::Dirty);
        assert_eq!(read.conflicting(), Some(true));
        assert_eq!(read.head_commit, "7ca5bba58cae78ce6fadec46d6bc7e0f0afbdab8");
        assert_eq!(
            read.base_commit.as_deref(),
            Some("68b749bdf65c7874f8fb0b18015c757ba3a43abb")
        );
        assert_eq!(
            read.timeline,
            [Happened::Closed {
                by: Some(Login::new("tibbe-bot")),
                at: at("2026-12-01T05:04:15Z"),
            }]
        );
    }

    /// cli/cli's #15175, #14973 and #13340 as GitHub gave them on 2026-12-03.
    const TRANSITIONS: &str = include_str!("fixtures/changes-items-transitions.json");

    #[test_log::test]
    fn a_pull_requests_assignments_review_requests_and_readiness_are_read_with_who_made_them() {
        let items = read(TRANSITIONS);

        let read = pull(&items[&15175]);

        let bagtoad = Some(Login::new("BagToad"));
        assert_eq!(
            read.timeline[..4],
            [
                Happened::Assigned {
                    assignee: Login::new("copilot-swe-agent[bot]"),
                    by: bagtoad.clone(),
                    at: at("2026-11-26T17:58:05Z"),
                },
                Happened::Assigned {
                    assignee: Login::new("BagToad"),
                    by: bagtoad.clone(),
                    at: at("2026-11-26T17:58:06Z"),
                },
                Happened::ReviewRequested {
                    reviewer: Reviewer::Account(Login::new("copilot-pull-request-reviewer[bot]")),
                    by: bagtoad.clone(),
                    at: at("2026-11-26T17:58:07Z"),
                },
                Happened::ReadyForReview {
                    by: bagtoad,
                    at: at("2026-11-26T18:13:49Z"),
                },
            ]
        );
        let requested: Vec<&Happened> = read
            .timeline
            .iter()
            .filter(|h| matches!(h, Happened::ReviewRequested { .. }))
            .collect();
        assert_eq!(
            requested.len(),
            3,
            "the two requests of teams, which GitHub does not name here, are left out"
        );
        assert_eq!(read.requested, [Reviewer::Account(Login::new("niik"))]);
        let GqlItem::PullRequest(raw) = raw_item(TRANSITIONS, 15175) else {
            panic!("a pull request");
        };
        assert_eq!(raw.team_requested_at(), Some(at("2026-11-26T18:13:50Z")));
    }

    #[test_log::test]
    fn a_pull_requests_reopening_and_labelings_are_read_and_its_fork_named() {
        let items = read(TRANSITIONS);

        let read = pull(&items[&13340]);

        assert!(read.timeline.contains(&Happened::Reopened {
            by: Some(Login::new("babakks")),
            at: at("2026-05-13T08:38:48Z"),
        }));
        assert!(read.timeline.contains(&Happened::Labeled {
            label: "external".into(),
            by: Some(Login::new("github-actions[bot]")),
            at: at("2026-05-04T05:10:11Z"),
        }));
        let GqlItem::PullRequest(raw) = raw_item(TRANSITIONS, 13340) else {
            panic!("a pull request");
        };
        let head = raw.head();
        assert_eq!(
            head.repository,
            HeadRepository::Fork("SebTardif/cli".to_string())
        );
        assert_eq!(head.branch, "fix/pr-files-commits-pagination");
    }

    /// bevyengine/bevy's #26748, removed from the merge queue by hand and
    /// later merged by it, and #26858, removed from it by failed checks, as
    /// GitHub gave them on 2026-12-08.
    const LEFT_THE_QUEUE: &str = include_str!("fixtures/changes-items-merge-queue-left.json");

    /// The merge queue entries and exits of `pull`.
    fn queue(pull: &StorePull) -> Vec<&Happened> {
        pull.timeline
            .iter()
            .filter(|h| matches!(h, Happened::Enqueued { .. } | Happened::Dequeued { .. }))
            .collect()
    }

    #[test_log::test]
    fn a_pull_requests_removals_from_the_merge_queue_unmerged_are_read() {
        let items = read(LEFT_THE_QUEUE);

        let by_hand = pull(&items[&26748]);
        let failed = pull(&items[&26858]);

        assert_eq!(
            queue(by_hand),
            [
                &Happened::Enqueued {
                    by: Some(Login::new("alice-i-cecile")),
                    at: at("2026-12-03T22:11:28Z"),
                },
                &Happened::Dequeued {
                    by: Some(Login::new("alice-i-cecile")),
                    at: at("2026-12-03T22:11:34Z"),
                },
                &Happened::Enqueued {
                    by: Some(Login::new("alice-i-cecile")),
                    at: at("2026-12-05T20:58:37Z"),
                },
            ],
            "the removal by the merge is left out"
        );
        assert_eq!(
            queue(failed),
            [
                &Happened::Enqueued {
                    by: Some(Login::new("alice-i-cecile")),
                    at: at("2026-12-08T01:11:29Z"),
                },
                &Happened::Dequeued {
                    by: Some(Login::new("github-merge-queue[bot]")),
                    at: at("2026-12-08T01:42:16Z"),
                },
            ]
        );
    }

    fn head(repository: HeadRepository) -> Head {
        Head {
            repository,
            branch: "fix/pr-files-commits-pagination".into(),
            created_at: at("2026-05-04T05:10:01Z"),
        }
    }

    #[test_log::test]
    fn a_pull_requests_pushes_come_from_the_poll_or_its_forks_activity_where_it_changed() {
        let pushes: Vec<super::Pushed> = vec![];
        let since = at("2026-12-01T10:00:00Z");
        let poll = Reads::Since {
            since,
            pushes: Some(&pushes),
        };
        let same = head(HeadRepository::Same);
        let fork = head(HeadRepository::Fork("SebTardif/cli".into()));
        let gone = head(HeadRepository::Gone);
        let before = at("2026-12-01T09:00:00Z");

        assert_eq!(
            poll.pushes_from(&same, "cli/cli", before),
            PushesFrom::These(&pushes)
        );
        assert_eq!(
            poll.pushes_from(&fork, "cli/cli", since),
            PushesFrom::Activity("SebTardif/cli")
        );
        assert_eq!(
            poll.pushes_from(&fork, "cli/cli", before),
            PushesFrom::Nowhere,
            "a pull request not updated since, which no push updated"
        );
        assert_eq!(
            poll.pushes_from(&gone, "cli/cli", since),
            PushesFrom::Nowhere
        );
        assert_eq!(
            Reads::Named.pushes_from(&same, "cli/cli", before),
            PushesFrom::Activity("cli/cli")
        );
        assert_eq!(
            Reads::FirstSight.pushes_from(&fork, "cli/cli", since),
            PushesFrom::Nowhere
        );
        let unlisted = Reads::Since {
            since,
            pushes: None,
        };
        assert_eq!(
            [
                unlisted.pushes_from(&same, "cli/cli", since),
                unlisted.pushes_from(&fork, "cli/cli", since),
            ],
            [PushesFrom::Nowhere, PushesFrom::Nowhere],
            "a read that reads no push"
        );
    }

    #[test_log::test]
    fn the_teams_a_review_is_asked_of_are_read_only_for_a_request_that_is_new() {
        let pushes: Vec<super::Pushed> = vec![];
        let since = at("2026-12-01T10:00:00Z");
        let poll = Reads::Since {
            since,
            pushes: Some(&pushes),
        };

        assert!(poll.reads_teams(Some(since)));
        assert!(!poll.reads_teams(Some(at("2026-12-01T09:59:59Z"))));
        assert!(!poll.reads_teams(None));
        assert!(Reads::Named.reads_teams(Some(at("2026-01-01T00:00:00Z"))));
        assert!(!Reads::FirstSight.reads_teams(Some(since)));
    }

    mod sent {
        use std::sync::Mutex;

        use serde_json::Value;

        /// The requests a fake GitHub was sent, as `METHOD PATH`, with their
        /// JSON bodies. It gives them back only in a fixed
        /// order, never in the order they arrived in.
        #[derive(Default)]
        pub(super) struct Sent(Mutex<Vec<(String, Value)>>);

        impl Sent {
            /// Records a request: its `METHOD PATH` and its JSON body, or
            /// `Null`.
            pub(super) fn record(&self, line: String, body: Value) {
                self.0.lock().unwrap().push((line, body));
            }

            /// Every request recorded, as many times as it was sent, sorted
            /// by its line, then by its body's JSON text.
            pub(super) fn requests(&self) -> Vec<(String, Value)> {
                let mut requests = self.0.lock().unwrap().clone();
                requests.sort_by_cached_key(|(line, body)| (line.clone(), body.to_string()));
                requests
            }
        }
    }

    use sent::Sent;

    /// The items of [`ITEMS`] that `query` asks for by their aliases, as
    /// GitHub answers it.
    fn asked_of(query: &str) -> String {
        let mut recorded: Value = serde_json::from_str(ITEMS).unwrap();
        let items = recorded["data"]["repository"].as_object_mut().unwrap();
        items.retain(|alias, _| query.contains(&format!("{alias}: ")));
        recorded.to_string()
    }

    /// A fake GitHub of tibbe/linewright that answers with the recorded
    /// payloads: the items updated and commented on since 2026-12-01, those
    /// items, no open pull request of tibbe-bot's, #1827's later pages of
    /// files, and no workflow run; with `with_pushes`, cli/cli's activity
    /// as the repository's, a comparison of four commits for every new
    /// branch and one of one commit for every other push, two commits'
    /// check suites for every read of them, and two pages of five open pull
    /// requests' heads, and otherwise no push and no open pull request.
    async fn recorded_github(sent: Arc<Sent>) -> GitHub {
        recorded_github_of(sent, false).await
    }

    async fn recorded_github_of(sent: Arc<Sent>, with_pushes: bool) -> GitHub {
        let app = axum::Router::new().fallback(
            move |method: axum::http::Method, uri: axum::http::Uri, body: String| {
                let sent = sent.clone();
                async move {
                    let request: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    sent.record(format!("{method} {}", uri.path()), request.clone());
                    let query = request["query"].as_str().unwrap_or_default();
                    let answer = match uri.path() {
                        "/repos/tibbe/linewright/issues" => {
                            include_str!("fixtures/changes-rest-issues-since.json")
                        }
                        "/repos/tibbe/linewright/issues/comments" => {
                            include_str!("fixtures/changes-rest-comments-since.json")
                        }
                        "/repos/tibbe/linewright/actions/runs" => {
                            r#"{"total_count": 0, "workflow_runs": []}"#
                        }
                        "/repos/tibbe/linewright/activity" if !with_pushes => "[]",
                        "/repos/tibbe/linewright/activity" => {
                            include_str!("fixtures/activity.json")
                        }
                        compare
                            if compare.starts_with("/repos/tibbe/linewright/compare/HEAD...") =>
                        {
                            include_str!("fixtures/compare-pushed-commits.json")
                        }
                        compare if compare.starts_with("/repos/tibbe/linewright/compare/") => {
                            include_str!("fixtures/compare-pushed.json")
                        }
                        "/graphql" if query.contains("CommitChecks") => {
                            include_str!("fixtures/commit-checks-suites.json")
                        }
                        "/graphql" if query.contains("search(") => {
                            include_str!("fixtures/changes-search-open.json")
                        }
                        "/graphql"
                            if query.contains("pullRequests(states: OPEN") && !with_pushes =>
                        {
                            include_str!("fixtures/open-pull-heads-none.json")
                        }
                        "/graphql" if query.contains("pullRequests(states: OPEN") => {
                            match request["variables"]["after"].as_str() {
                                None => include_str!("fixtures/open-pull-heads.json"),
                                Some(_) => include_str!("fixtures/open-pull-heads-page-2.json"),
                            }
                        }
                        "/graphql" if query.contains("after: $after") => {
                            match request["variables"]["after"].as_str() {
                                Some("MTAw") => {
                                    include_str!("fixtures/changes-files-1827-page-2.json")
                                }
                                Some("MjAw") => {
                                    include_str!("fixtures/changes-files-1827-page-3.json")
                                }
                                _ => include_str!("fixtures/changes-files-1827-page-4.json"),
                            }
                        }
                        "/graphql" => return (axum::http::StatusCode::OK, asked_of(query)),
                        other => panic!("asked for {other}"),
                    };
                    (axum::http::StatusCode::OK, answer.to_string())
                }
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        GitHub {
            http: reqwest::Client::new(),
            api: format!("http://{address}"),
            token: "token".into(),
            owner: "tibbe".into(),
            name: "linewright".into(),
            viewer: Viewer {
                login: "tibbe-bot".into(),
            },
            repository_id: Arc::default(),
            sending: Arc::default(),
            clock: Arc::new(linewright_core::clock::SystemClock),
            runs_listed: Arc::default(),
        }
    }

    #[test_log::test(tokio::test)]
    async fn a_read_of_what_changed_reads_what_changed_and_the_watched_and_no_more() {
        let sent = Arc::<Sent>::default();
        let github = recorded_github(sent.clone()).await;

        let changes = github
            .read_changes(
                Some(Cursor(at("2026-12-01T15:40:00Z"))),
                &Watched {
                    pulls: [Number(1804), Number(1827)].into(),
                    ..Watched::default()
                },
            )
            .await
            .unwrap();

        let numbers: Vec<u64> = changes.items.iter().map(|i| i.number().0).collect();
        assert_eq!(
            numbers,
            [1804, 1811, 1827, 1837, 1843, 1844, 1845],
            "the items updated, those commented on and the watched"
        );
        let merged_1827 = changes
            .items
            .iter()
            .find(|i| i.number() == Number(1827))
            .map(|i| pull(i).paths.clone())
            .unwrap();
        assert_eq!(merged_1827.len(), 307);
        assert_eq!(merged_1827.last().unwrap(), "linewright.yaml");
        assert_eq!(changes.attempts, []);
        let kinds: Vec<String> = sent.requests().into_iter().map(|(line, _)| line).collect();
        assert_eq!(
            kinds,
            [
                "GET /repos/tibbe/linewright/actions/runs",
                "GET /repos/tibbe/linewright/activity",
                "GET /repos/tibbe/linewright/issues",
                "GET /repos/tibbe/linewright/issues/comments",
                "POST /graphql",
                "POST /graphql",
                "POST /graphql",
                "POST /graphql",
                "POST /graphql",
            ],
            "a listing of each, a search, one query of the items and #1827's three later pages \
             of files, with no push and no open pull request"
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_read_of_what_changed_reads_the_pushes_since_the_cursor_and_no_ci() {
        let sent = Arc::<Sent>::default();
        let github = recorded_github_of(sent.clone(), true).await;

        let changes = github
            .read_changes(
                Some(Cursor(at("2026-12-01T19:36:45Z"))),
                &Watched {
                    pushes: [PushId {
                        branch: "trunk".into(),
                        before: Some("1509ff2cfd68e37315d6cc5999d9f5fbc6b4aceb".into()),
                        after: "9b4afd01ddcec8780174c33c2d0875860fe081ef".into(),
                    }]
                    .into(),
                    ..Watched::default()
                },
            )
            .await
            .unwrap();

        let pushes: Vec<String> = changes
            .pushes
            .iter()
            .map(|push| {
                let compared = match &push.compared {
                    Compared::New { paths, commits } => {
                        let commits: Vec<&str> =
                            commits.iter().map(|commit| &commit[..7]).collect();
                        format!("{} paths, {}", paths.len(), commits.join(" "))
                    }
                    Compared::Known => "known".into(),
                };
                format!("{} {}: {compared}", &push.id.after[..7], push.id.branch)
            })
            .collect();
        assert_eq!(
            pushes,
            [
                "9b4afd0 trunk: known",
                "88e8d7a trunk: 2 paths, 88e8d7a",
                "c75307c babakks/refresh-reject-warning: 14 paths, \
                 151cd6f daf6067 eeff197 73e7b01",
            ],
            "the pushes at or after the cursor, oldest first, but the deletions, each with \
             the paths and commits of its comparison but the one read before"
        );
        let requests = sent.requests();
        let compared: Vec<&str> = requests
            .iter()
            .filter_map(|(r, _)| r.strip_prefix("GET /repos/tibbe/linewright/compare/"))
            .collect();
        assert_eq!(
            compared,
            [
                "9b4afd01ddcec8780174c33c2d0875860fe081ef...88e8d7abc3e5b1429f05d6902e7da61b91f23f1b",
                "HEAD...c75307c6b7ec7b8dd090e7e0b4ab6d22cdb40192",
            ],
            "a new branch is compared with the default branch, and a push read before is not"
        );
        assert!(
            !requests.iter().any(|(_, body)| body["query"]
                .as_str()
                .is_some_and(|query| query.contains("CommitChecks")
                    || query.contains("pullRequests(states: OPEN"))),
            "no commit's CI and no open pull request's head is read"
        );
        assert_eq!((changes.suites, changes.statuses), (vec![], vec![]));
    }

    #[test_log::test(tokio::test)]
    async fn a_read_of_what_changed_that_needs_no_push_and_no_workflow_run_lists_neither() {
        let sent = Arc::<Sent>::default();
        let github = recorded_github(sent.clone()).await;

        let changes = github
            .read_changes(
                Some(Cursor(at("2026-12-01T15:40:00Z"))),
                &Watched {
                    pulls: [Number(1804), Number(1827)].into(),
                    reads: StoreReads {
                        pushes: PushReads::Skipped,
                        attempts: false,
                    },
                    ..Watched::default()
                },
            )
            .await
            .unwrap();

        let listed: Vec<String> = sent
            .requests()
            .into_iter()
            .map(|(line, _)| line)
            .filter(|line| line.starts_with("GET "))
            .collect();
        assert_eq!(
            listed,
            [
                "GET /repos/tibbe/linewright/issues",
                "GET /repos/tibbe/linewright/issues/comments",
            ],
            "no listing of the pushes or of the workflow runs"
        );
        assert_eq!(changes.items.len(), 7);
    }

    #[test_log::test(tokio::test)]
    async fn a_read_of_what_changed_that_lists_the_pushes_alone_compares_none() {
        let sent = Arc::<Sent>::default();
        let github = recorded_github_of(sent.clone(), true).await;

        let changes = github
            .read_changes(
                Some(Cursor(at("2026-12-01T19:36:45Z"))),
                &Watched {
                    reads: StoreReads {
                        pushes: PushReads::Listed,
                        attempts: true,
                    },
                    ..Watched::default()
                },
            )
            .await
            .unwrap();

        let requests: Vec<String> = sent.requests().into_iter().map(|(line, _)| line).collect();
        assert!(
            requests
                .iter()
                .any(|r| r.starts_with("GET /repos/tibbe/linewright/activity")),
            "{requests:?}"
        );
        assert!(
            !requests.iter().any(|r| r.contains("/compare/")),
            "{requests:?}"
        );
        assert_eq!(changes.pushes, []);
    }

    #[test_log::test(tokio::test)]
    async fn the_heads_of_the_open_pull_requests_are_read_a_page_at_a_time() {
        let github = recorded_github_of(Arc::default(), true).await;

        let heads = github.read_open_heads().await.unwrap();

        assert_eq!(
            heads,
            [
                "9d50cfc37de553870844565c204dd17b2476dae5",
                "f5b50e0660e26713cf66cbad775c45c8b3da07cf",
                "8107da8820b7263908ba2a05825c9cf709af8565",
                "dc16499be87ac81f8443f74d641150c4f14cf49c",
                "fdc6dfb42c8679677e6b0c1481ca796b8eb773f7",
                "dfef036ff9dbfcbcf04b6a4f05ce5a3318a882f9",
                "afd5c714767e551b09fabc8d7bc6638bcf75a41a",
                "887a69d5f789038a2ff18af755c304eb67ec3b57",
                "e7a8e4559c3cb60f2cd7e6208f01ea80df3d9e4f",
                "68d56144aa3d45e0263931407ee02bb7fb5c1853",
            ]
            .map(String::from)
            .into(),
            "both pages"
        );
    }

    #[test_log::test(tokio::test)]
    async fn the_ci_of_commits_is_read_twenty_commits_a_query() {
        let sent = Arc::<Sent>::default();
        let github = recorded_github(sent.clone()).await;
        let commits: BTreeSet<String> = (0..21).map(|n| format!("{n:040x}")).collect();

        github.read_commits_ci(&commits).await.unwrap();

        let requests = sent.requests();
        let mut asked: Vec<usize> = requests
            .iter()
            .filter_map(|(_, body)| body["query"].as_str())
            .map(|query| query.matches("object(oid: ").count())
            .collect();
        asked.sort_unstable();
        assert_eq!(asked, [1, 20]);
    }

    #[test_log::test(tokio::test)]
    async fn no_commits_read_no_ci_and_send_no_query() {
        let sent = Arc::<Sent>::default();
        let github = recorded_github(sent.clone()).await;

        let ci = github.read_commits_ci(&BTreeSet::new()).await.unwrap();

        assert_eq!(ci, []);
        assert_eq!(sent.requests().len(), 0);
    }

    /// The depth of the longest chain of answers a fake GitHub sent, each
    /// request chained after every answer sent before it arrived. It reads no
    /// clock.
    #[derive(Default)]
    struct Chained(Mutex<Depths>);

    #[derive(Default)]
    struct Depths {
        deepest_answer: usize,
        deepest_request: usize,
    }

    /// A request that reached the fake, at its depth in the chain, until it
    /// is answered.
    #[must_use]
    struct Arrival<'a> {
        chained: &'a Chained,
        depth: usize,
    }

    impl Chained {
        /// A request reached the fake: one deeper than the deepest answer sent.
        fn arrived(&self) -> Arrival<'_> {
            let mut depths = self.0.lock().unwrap();
            let depth = depths.deepest_answer + 1;
            depths.deepest_request = depths.deepest_request.max(depth);
            Arrival {
                chained: self,
                depth,
            }
        }

        /// The deepest request that reached the fake.
        fn longest(&self) -> usize {
            self.0.lock().unwrap().deepest_request
        }
    }

    impl Arrival<'_> {
        /// The request's answer is sent.
        fn answered(self) {
            let mut depths = self.chained.0.lock().unwrap();
            depths.deepest_answer = depths.deepest_answer.max(self.depth);
        }
    }

    /// A fake GitHub of tibbe/linewright that answers every request after
    /// `delay`, recording in the [`Chained`] it gives how deep its answers
    /// were chained, with the recorded payloads: `changed` items updated, on one
    /// page, each odd one as the issue #1812 and each even one as the pull
    /// request #1804, from SebTardif/cli's fork and branch of cli/cli #13340,
    /// opened when it was and updated on 2026-12-02, under its own number; the fork's activity as cli/cli #13340's; no
    /// comment, workflow run or open pull request of tibbe-bot's; cli/cli's
    /// activity as the repository's, one comparison for every push, two
    /// commits' check suites for every read of them, and two pages of five
    /// open pull requests' heads.
    ///
    /// `delay` is the margin against a false link in the chain: a request
    /// sent alongside others counts one deeper if it reaches the fake over
    /// one `delay` after them.
    #[expect(
        clippy::disallowed_methods,
        reason = "a fake GitHub's latency, which only real time gives requests sent together"
    )]
    async fn slow_github(delay: std::time::Duration, changed: u64) -> (GitHub, Arc<Chained>) {
        let chained = Arc::<Chained>::default();
        let answering = chained.clone();
        let listed: Vec<Value> =
            serde_json::from_str(include_str!("fixtures/changes-rest-issues-since.json")).unwrap();
        let listed: Vec<Value> = (1..=changed)
            .map(|n| {
                let mut entry = listed[0].clone();
                entry["number"] = n.into();
                entry
            })
            .collect();
        let listed = Value::Array(listed).to_string();
        let items: Value = serde_json::from_str(ITEMS).unwrap();
        let issue = items["data"]["repository"]["i1812"].clone();
        let mut pull = items["data"]["repository"]["i1804"].clone();
        pull["isCrossRepository"] = true.into();
        pull["headRepository"] = json!({"nameWithOwner": "SebTardif/cli"});
        pull["updatedAt"] = "2026-12-02T00:00:00Z".into();
        pull["createdAt"] = "2026-05-04T05:10:01Z".into();
        pull["headRefName"] = "fix/pr-files-commits-pagination".into();
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri, body: String| {
            let listed = listed.clone();
            let issue = issue.clone();
            let pull = pull.clone();
            let answering = answering.clone();
            async move {
                let arrival = answering.arrived();
                tokio::time::sleep(delay).await;
                let request: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let query = request["query"].as_str().unwrap_or_default();
                let answer = match uri.path() {
                    "/repos/tibbe/linewright/issues"
                        if uri.query().is_some_and(|q| q.contains("&page=1")) =>
                    {
                        listed
                    }
                    "/repos/tibbe/linewright/issues" => "[]".into(),
                    "/repos/tibbe/linewright/issues/comments" => "[]".into(),
                    "/repos/tibbe/linewright/actions/runs" => {
                        r#"{"total_count": 0, "workflow_runs": []}"#.into()
                    }
                    "/repos/tibbe/linewright/activity" => {
                        include_str!("fixtures/activity.json").into()
                    }
                    "/repos/SebTardif/cli/activity" => {
                        include_str!("fixtures/activity-fork-branch.json").into()
                    }
                    compare if compare.starts_with("/repos/tibbe/linewright/compare/") => {
                        include_str!("fixtures/compare-pushed.json").into()
                    }
                    "/graphql" if query.contains("search(") => {
                        include_str!("fixtures/changes-search-open.json").into()
                    }
                    "/graphql" if query.contains("pullRequests(states: OPEN") => {
                        match request["variables"]["after"].as_str() {
                            None => include_str!("fixtures/open-pull-heads.json").into(),
                            Some(_) => include_str!("fixtures/open-pull-heads-page-2.json").into(),
                        }
                    }
                    "/graphql" if query.contains("CommitChecks") => {
                        include_str!("fixtures/commit-checks-suites.json").into()
                    }
                    "/graphql" => {
                        let mut repository = serde_json::Map::new();
                        for part in query.split("issueOrPullRequest(number: ").skip(1) {
                            let n: u64 = part.split(')').next().unwrap().parse().unwrap();
                            let mut item = if n.is_multiple_of(2) {
                                pull.clone()
                            } else {
                                issue.clone()
                            };
                            item["number"] = n.into();
                            repository.insert(format!("i{n}"), item);
                        }
                        json!({"data": {"repository": repository}}).to_string()
                    }
                    other => panic!("asked for {other}"),
                };
                arrival.answered();
                (axum::http::StatusCode::OK, answer)
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        let github = GitHub {
            http: reqwest::Client::new(),
            api: format!("http://{address}"),
            token: "token".into(),
            owner: "tibbe".into(),
            name: "linewright".into(),
            viewer: Viewer {
                login: "tibbe-bot".into(),
            },
            repository_id: Arc::default(),
            sending: Arc::default(),
            clock: Arc::new(linewright_core::clock::SystemClock),
            runs_listed: Arc::default(),
        };
        (github, chained)
    }

    #[test_log::test(tokio::test)]
    async fn a_poll_of_100_changed_items_and_branches_reads_within_ten_answers_one_after_another() {
        let (github, chained) = slow_github(std::time::Duration::from_millis(200), 100).await;
        let watched_commits: BTreeSet<String> = (0..100).map(|n| format!("{n:040x}")).collect();
        let watched = Watched::default();
        let known = async {
            let heads = github.read_open_heads().await?;
            github
                .read_commits_ci(&watched_commits.iter().cloned().chain(heads).collect())
                .await
        };

        let (changes, _) = tokio::try_join!(
            github.read_changes(Some(Cursor(at("2026-12-01T19:36:45Z"))), &watched),
            known
        )
        .unwrap();
        let pushed: BTreeSet<String> = changes
            .pushes
            .iter()
            .flat_map(PushRead::commits)
            .cloned()
            .collect();
        github.read_commits_ci(&pushed).await.unwrap();

        assert_eq!(changes.items.len(), 100);
        assert_eq!(changes.pushes.len(), 3);
        let pushed_forks = changes
            .items
            .iter()
            .filter(|item| {
                matches!(item, ItemRead::Pull(pull)
                    if pull.timeline.iter().any(|h| matches!(h, Happened::HeadPushed { .. })))
            })
            .count();
        assert_eq!(pushed_forks, 50, "each fork's activity is read");
        let longest = chained.longest();
        assert!(
            longest < 10,
            "{longest} answers read one after another: at 1 s each, the poll would exceed the \
             10 s bound"
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_read_without_a_cursor_reads_only_the_watched_and_linewrights_open_pull_requests() {
        let sent = Arc::<Sent>::default();
        let github = recorded_github(sent.clone()).await;

        github
            .read_changes(None, &Watched::default())
            .await
            .unwrap();

        let requests = sent.requests();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(
            requests[0].1["query"].as_str().unwrap().contains("search("),
            "{requests:?}"
        );
    }
}
