//! What changed in the repository, as [`Store::changes`] and [`Store::item`]
//! read it from GitHub.
//!
//! [`Store::changes`]: linewright_core::store::Store::changes
//! [`Store::item`]: linewright_core::store::Store::item

use std::collections::BTreeSet;
use std::num::NonZeroU32;

use anyhow::{Context, Result};
use futures_util::future::try_join_all;
use linewright_core::domain::{Check, Login, Number, Timestamp};
use linewright_core::store::Store as _;
use linewright_core::store::changes::{
    Approval, Changes, Cursor, Happened, ItemRead, MergeState, Mergeable, Merged, StoreIssue,
    StorePull, ThreadIds, Watched,
};
use linewright_core::store::events::ATTEMPTS_KEPT;
use linewright_core::store::json::{
    self, CommentJson, IssueJson, NonEmpty, PullJson, ReviewJson, ThreadJson,
};
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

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
    number url state title body createdAt updatedAt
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
    number url state isDraft title body createdAt updatedAt headRefName baseRefName mergedAt
    headRefOid baseRef { target { oid } }
    mergeable mergeStateStatus
    author { __typename login }
    labels(first: 100) { nodes { name } }
    assignees(first: 100) { nodes { login } }
    timelineItems(last: 100, itemTypes: [CLOSED_EVENT]) {
      nodes { __typename ... on ClosedEvent { createdAt actor { __typename login } } }
    }
    mergedBy { __typename login }
    files(first: 100) { pageInfo { hasNextPage endCursor } nodes { path } }
    comments(last: 100) { nodes { id url author { __typename login } body createdAt publishedAt } }
    reviews(last: 100) { nodes { id author { __typename login } state body submittedAt commit { oid } } }
    reviewThreads(first: 100) {
      nodes { id path line isOutdated isResolved comments(first: 100) { nodes { id url author { __typename login } body createdAt publishedAt } } }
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
    Closed(GqlClosed),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlClosed {
    created_at: Timestamp,
    actor: Option<Actor>,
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
            GqlHappened::Closed(closed) => Happened::Closed {
                by: actor_login(closed.actor),
                at: closed.created_at,
            },
        })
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
    timeline_items: Nodes<GqlHappened>,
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
    pub(super) fn read(self) -> ItemRead {
        match self {
            GqlItem::Issue(issue) => ItemRead::Issue(Box::new(issue.read())),
            GqlItem::PullRequest(pull) => ItemRead::Pull(Box::new(pull.read())),
        }
    }
}

impl GqlStoreIssue {
    fn read(self) -> StoreIssue {
        let timeline = timeline(self.timeline_items.nodes);
        StoreIssue {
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
            assignees: self
                .assignees
                .nodes
                .into_iter()
                .map(|a| Login::new(a.login))
                .collect(),
            timeline,
        }
    }
}

impl GqlStorePull {
    /// The cursor of the next page of its files, if they have one.
    fn more_files(&self) -> Option<String> {
        let files = self.files.as_ref()?;
        files
            .page_info
            .has_next_page
            .then(|| files.page_info.end_cursor.clone())
            .flatten()
    }

    fn read(self) -> StorePull {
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
        StorePull {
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
            merged,
            mergeable,
            merge_state,
            checks,
            approvals,
            review_threads,
        }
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
            match since {
                Some(since) => {
                    self.completed_attempts(since.0 - ATTEMPTS_KEPT, &watched.attempts)
                        .await
                }
                None => anyhow::Ok(vec![]),
            }
        };
        let (changed, linewrights, attempts): (BTreeSet<Number>, _, _) =
            tokio::try_join!(changed, self.linewrights_open_pulls(), attempts)?;
        let numbers: BTreeSet<Number> = changed
            .into_iter()
            .chain(linewrights)
            .chain(watched.pulls.iter().copied())
            .collect();
        Ok(Changes {
            items: self.items_read(&numbers).await?,
            attempts,
        })
    }

    pub(super) async fn read_item(&self, number: Number) -> Result<Option<ItemRead>> {
        Ok(self.items_read(&[number].into()).await?.into_iter().next())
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

    /// The pull requests that Linewright opened and that are open, by a
    /// search
    /// (<https://docs.github.com/en/search-github/searching-on-github/searching-issues-and-pull-requests>).
    async fn linewrights_open_pulls(&self) -> Result<BTreeSet<Number>> {
        #[derive(Deserialize)]
        struct Found {
            search: Page<Option<NumberOnly>>,
        }
        let query = "query($q: String!, $after: String) {
          search(query: $q, type: ISSUE, first: 100, after: $after) {
            pageInfo { hasNextPage endCursor } nodes { ... on PullRequest { number } }
          }
        }";
        let q = format!(
            "repo:{}/{} is:pr is:open author:{}",
            self.owner, self.name, self.viewer.login
        );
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
    /// pull request's files.
    async fn items_read(&self, numbers: &BTreeSet<Number>) -> Result<Vec<ItemRead>> {
        let items: Vec<GqlItem> = self
            .batched(numbers, ITEMS_A_QUERY, |batch| {
                super::numbered_query(batch, ITEM_FIELDS)
            })
            .await?;
        try_join_all(items.into_iter().map(|item| async move {
            let more = match &item {
                GqlItem::PullRequest(pull) => {
                    pull.more_files().map(|after| (Number(pull.number), after))
                }
                GqlItem::Issue(_) => None,
            };
            let mut read = item.read();
            if let (Some((number, after)), ItemRead::Pull(pull)) = (more, &mut read) {
                pull.paths.extend(self.files_after(number, after).await?);
            }
            anyhow::Ok(read)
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
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use linewright_core::domain::CheckState;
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
            .map(GqlItem::read)
            .map(|item| (item.number().0, item))
            .collect()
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

    #[test_log::test]
    fn the_rest_listings_name_the_items_updated_and_those_commented_on() {
        let updated: Vec<ListedNumber> =
            serde_json::from_str(include_str!("fixtures/changes-rest-issues-since.json")).unwrap();
        let commented: Vec<ListedComment> =
            serde_json::from_str(include_str!("fixtures/changes-rest-comments-since.json"))
                .unwrap();

        let updated: Vec<u64> = updated.iter().map(|l| l.number.0).collect();
        let commented: Vec<u64> = commented.iter().map(|c| c.number().unwrap().0).collect();

        assert_eq!(updated, [1845, 1811, 1844, 1843]);
        assert_eq!(commented, [1845, 1843, 1837]);
    }

    /// The requests a fake GitHub was sent, as `METHOD PATH`, with the
    /// GraphQL queries' bodies.
    #[derive(Default)]
    struct Sent(Mutex<Vec<(String, Value)>>);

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
    /// files, and no workflow run.
    async fn recorded_github(sent: Arc<Sent>) -> GitHub {
        let app = axum::Router::new().fallback(
            move |method: axum::http::Method, uri: axum::http::Uri, body: String| {
                let sent = sent.clone();
                async move {
                    let request: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    sent.0
                        .lock()
                        .unwrap()
                        .push((format!("{method} {}", uri.path()), request.clone()));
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
                        "/graphql" if query.contains("search(") => {
                            include_str!("fixtures/changes-search-open.json")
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
            timer: Arc::new(crate::timer::Tokio),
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
                    attempts: BTreeSet::new(),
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
        let mut kinds: Vec<String> = sent
            .0
            .lock()
            .unwrap()
            .iter()
            .map(|(r, _)| r.clone())
            .collect();
        kinds.sort();
        assert_eq!(
            kinds,
            [
                "GET /repos/tibbe/linewright/actions/runs",
                "GET /repos/tibbe/linewright/issues",
                "GET /repos/tibbe/linewright/issues/comments",
                "POST /graphql",
                "POST /graphql",
                "POST /graphql",
                "POST /graphql",
                "POST /graphql",
            ],
            "a listing of each, a search, one query of the items and #1827's three later pages \
             of files"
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

        let requests: Vec<(String, Value)> = sent.0.lock().unwrap().clone();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(
            requests[0].1["query"].as_str().unwrap().contains("search("),
            "{requests:?}"
        );
    }
}
