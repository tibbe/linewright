use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use base64::Engine;
use futures_util::future::try_join_all;
use linewright_core::store::changes::{Changes, CommitCi, Cursor, ItemRead, Watched};
use linewright_core::store::{
    API_VERSION, AnyItem, AttachError, Blob, BranchUpdate, FailedBy, HideReason, IssueChange,
    IssueDetails, IssueFieldDefinition, IssueRead, IssueStatus, Milestone, MilestoneChange,
    NewIssue, NewPull, NewReview, PeoplesPullRead, PostedReview, Property, PushError, PushMode,
    RecordedItem, RecordedProperties, RequestFailed, Resource, Store, ThreadShown, holds, hour_of,
    properties,
};
use reqwest::{Method, StatusCode};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

mod activity;
mod changes;
#[cfg(test)]
mod check_answers_tests;
mod head_checks;
pub mod rate_limit;
#[cfg(test)]
mod skipping;
pub mod webhook;
use linewright_core::checks::{CheckAnswers, CheckResource, CommitChecks, JobId};
use linewright_core::clock::{Clock, SystemClock};
use linewright_core::domain::{
    Assignment, ChecksRead, CloseAs, ClosedItem, ClosedKind, ClosingPull, Comment, CommentId,
    Filed, Issue, IssueCloseReason, IssueEvent, Labeling, Linked, Login, ManagedFacts, MergeMethod,
    Mergeability, MergedPull, Number, OpenChange, Parent, Pull, PullHeld, PullSigns, PullState,
    Push, Rebaseability, Repo, Requirement, Review, ReviewDecision, ReviewState, SubIssue,
    SubIssueState, Thread, Timestamp, UndoneCloses, UpdateMethod, Windows, WorkFacts, label,
};
use linewright_core::git;
use linewright_core::http::{client_builder_trusting_the_host_store_alone, next_link};
use linewright_core::outputs::IssueField;
use linewright_core::workflow_run::{
    AttemptConclusion, AttemptId, CompletedAttempt, WorkflowRunId,
};

const API: &str = "https://api.github.com";

/// The version of GitHub's REST API that gives issue statuses, which are in
/// public preview, as gh-aw reads them
/// (<https://github.com/github/gh-aw/blob/main/actions/setup/js/planning_status.cjs>).
const STATUSES_API_VERSION: &str = "2026-03-10";

/// Where attachments are uploaded, as gh uploads them (`internal/attachments`
/// in <https://github.com/cli/cli>).
const ATTACHMENTS: &str = "https://uploads.github.com/user-attachments/assets";

#[derive(Clone)]
pub struct GitHub {
    http: reqwest::Client,
    /// Where its API answers: [`API`], but for a test's server.
    api: String,
    token: String,
    owner: String,
    name: String,
    viewer: Viewer,
    /// The repository's numeric id, read once.
    repository_id: Arc<tokio::sync::OnceCell<u64>>,
    sending: Arc<Sending>,
    /// What every wait of the store waits by.
    clock: Arc<dyn Clock>,
    runs_listed: Arc<KeptPages>,
    /// The pages of the check runs and the statuses of commits read.
    checks_read: Arc<KeptPages>,
}

/// How long a request to the API waits for GitHub to connect, or to answer
/// it whole, before GitHub has failed it. GitHub ends a request that takes
/// it longer than 10 seconds
/// (<https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api#timeouts>),
/// so the rest is for the network. An upload of an attachment, whose time
/// grows with its size, waits only to connect.
const NO_ANSWER: std::time::Duration = std::time::Duration::from_secs(60);

/// The most requests in flight at once. GitHub takes at most 100 and asks
/// clients to keep fewer
/// (<https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#about-secondary-rate-limits>).
const IN_FLIGHT: usize = 16;

/// How a store's requests are sent ([`answer_once`]): at most
/// [`IN_FLIGHT`] at once, and none while a rate limit GitHub gave one of
/// them is in force, since GitHub may ban an integration that keeps sending
/// then
/// (<https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#exceeding-the-rate-limit>).
struct Sending {
    in_flight: tokio::sync::Semaphore,
    limited_until: std::sync::Mutex<Option<tokio::time::Instant>>,
}

impl Default for Sending {
    fn default() -> Self {
        Sending {
            in_flight: tokio::sync::Semaphore::new(IN_FLIGHT),
            limited_until: std::sync::Mutex::default(),
        }
    }
}

impl Sending {
    /// Holds back every request for `wait` from now, by `clock`, or longer
    /// when a limit given before lasts longer.
    fn limit_for(&self, clock: &dyn Clock, wait: std::time::Duration) {
        let until = clock.instant() + wait;
        let mut limited = self
            .limited_until
            .lock()
            .expect("the rate limit is readable");
        *limited = Some(limited.map_or(until, |before| before.max(until)));
    }

    /// Once the rate limits given so far are waited out, by `clock`, with
    /// those given while waiting.
    async fn limits_waited_out(&self, clock: &dyn Clock) {
        loop {
            let until = *self
                .limited_until
                .lock()
                .expect("the rate limit is readable");
            match until {
                Some(until) if clock.instant() < until => clock.sleep_until_instant(until).await,
                _ => return,
            }
        }
    }
}

/// The rules of each branch, read at most once for all the pull requests
/// read with it, unless the read fails.
#[derive(Default)]
struct RulesRead(std::sync::Mutex<BTreeMap<String, Arc<tokio::sync::OnceCell<Arc<BranchRules>>>>>);

impl RulesRead {
    fn of(&self, branch: &str) -> Arc<tokio::sync::OnceCell<Arc<BranchRules>>> {
        self.0
            .lock()
            .expect("the rules read are readable")
            .entry(branch.to_string())
            .or_default()
            .clone()
    }
}

macro_rules! closes_field {
    () => {
        "closingIssuesReferences(first: 20) { nodes { number } }"
    };
}

/// A pull request's latest hundred closes and reopenings, read as
/// [`GqlOpenChange`]s.
macro_rules! open_changes_field {
    () => {
        "openChanges: timelineItems(last: 100, itemTypes: [CLOSED_EVENT, REOPENED_EVENT]) {
    nodes { __typename ... on ClosedEvent { createdAt } ... on ReopenedEvent { createdAt } }
  }"
    };
}

/// The reviews requested, read as [`GqlReviewRequest`]s.
macro_rules! review_requests_field {
    () => {
        "reviewRequests(first: 20) {
    nodes { asCodeOwner requestedReviewer { __typename ... on User { login } } }
  }"
    };
}

/// The reviews requested and who reviewed, read as [`GqlReviewRequest`]s
/// and [`GqlReviewAuthor`]s.
macro_rules! reviewing_fields {
    () => {
        concat!(
            review_requests_field!(),
            "
  reviews(last: 100) { nodes { author { __typename login } submittedAt } }"
        )
    };
}

macro_rules! assignment_fields {
    () => {
        "... on AssignedEvent {
        createdAt
        actor { __typename login }
        assignee { __typename ... on Actor { login } }
      }
      ... on UnassignedEvent {
        createdAt
        actor { __typename login }
        assignee { __typename ... on Actor { login } }
      }"
    };
}

macro_rules! labeling_fields {
    () => {
        "createdAt actor { __typename login } label { name }"
    };
}

/// A comment as a timeline item, read as a [`GqlEvent`].
macro_rules! comment_fields {
    () => {
        "... on IssueComment { createdAt author { __typename login } }"
    };
}

/// Who added each sub-issue ([`SubIssue::added_by`]), read as
/// [`GqlSubIssueAdded`]s. GitHub writes an add a moment after the sub-issue,
/// so a read in between has no adder.
macro_rules! sub_issue_adds {
    () => {
        "subIssueAdds: timelineItems(last: 100, itemTypes: [SUB_ISSUE_ADDED_EVENT]) { nodes { ... on SubIssueAddedEvent { actor { __typename login } subIssue { number } } } }"
    };
}

/// A pull request's labelings and assignments, which tell whether
/// Linewright worked it ([`PullSigns`]), and its comments, read as
/// [`GqlEvent`]s.
macro_rules! work_timeline {
    () => {
        concat!(
            "timelineItems(last: 100, itemTypes: [LABELED_EVENT, ASSIGNED_EVENT, ISSUE_COMMENT]) {
    nodes {
      __typename
      ... on LabeledEvent { ",
            labeling_fields!(),
            " }
      ",
            assignment_fields!(),
            "
      ",
            comment_fields!(),
            "
    }
  }"
        )
    };
}

/// GitHub's failure of a request, or its refusal of it, as GitHub answered.
#[derive(Debug)]
struct ErrorResponse {
    request: String,
    status: StatusCode,
    body: String,
    fault: Fault,
    /// Whose fault it was, and what GitHub gave: the status and the body.
    failed: RequestFailed,
}

/// Why GitHub did not do what a request asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// GitHub refused the request, and would refuse it again.
    Refused,
    /// GitHub limited the rate of requests, and every request is held back
    /// until the limit is waited out ([`Sending`]).
    RateLimited,
    /// GitHub failed otherwise, as with a server error.
    GitHub,
}

impl Fault {
    fn by(self) -> FailedBy {
        match self {
            Fault::Refused => FailedBy::Request,
            Fault::RateLimited | Fault::GitHub => FailedBy::GitHub,
        }
    }
}

impl ErrorResponse {
    fn message(&self) -> String {
        #[derive(Deserialize)]
        struct Body {
            message: String,
        }
        serde_json::from_str::<Body>(&self.body)
            .map(|b| b.message)
            .unwrap_or_else(|_| format!("{}: {}", self.status, self.body))
    }

    /// The message, followed by each of the errors it lists
    /// (<https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api>).
    fn reasons(&self) -> String {
        #[derive(Deserialize)]
        struct Body {
            message: String,
            #[serde(default)]
            errors: Vec<Cause>,
        }
        #[derive(Deserialize)]
        struct Cause {
            message: Option<String>,
            resource: Option<String>,
            field: Option<String>,
            code: Option<String>,
        }
        let Ok(body) = serde_json::from_str::<Body>(&self.body) else {
            return self.message();
        };
        let causes = body.errors.into_iter().filter_map(|cause| match cause {
            Cause {
                message: Some(message),
                ..
            } => Some(message),
            Cause {
                resource: Some(resource),
                field: Some(field),
                code: Some(code),
                ..
            } => Some(format!("{resource}.{field} is {code}")),
            Cause { code, .. } => code,
        });
        std::iter::once(body.message)
            .chain(causes)
            .collect::<Vec<_>>()
            .join("; ")
    }
}

impl std::fmt::Display for ErrorResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.request)
    }
}

impl std::error::Error for ErrorResponse {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.failed)
    }
}

/// One answer GitHub gave to `request`.
struct Answer {
    request: String,
    status: StatusCode,
    headers: reqwest::header::HeaderMap,
    body: String,
}

impl Answer {
    /// GitHub's refusal of the request, which this answer gives.
    fn refusal(self) -> ErrorResponse {
        self.failing(Fault::Refused)
    }

    /// GitHub's refusal of the request, which this answer gives, as an
    /// error of `doing` what it says.
    fn refusal_in(self, doing: String) -> anyhow::Error {
        anyhow::Error::from(self.refusal()).context(doing)
    }

    /// The failure of the request this answer gives, by `fault`.
    fn failing(self, fault: Fault) -> ErrorResponse {
        let failed = RequestFailed {
            by: fault.by(),
            error: format!("{}: {}", self.status, self.body),
        };
        ErrorResponse {
            request: self.request,
            status: self.status,
            body: self.body,
            fault,
            failed,
        }
    }

    async fn read(request: &str, response: reqwest::Response) -> Result<Answer, reqwest::Error> {
        Ok(Answer {
            request: request.to_string(),
            status: response.status(),
            headers: response.headers().clone(),
            body: response.text().await?,
        })
    }
}

/// `request` that got no answer, as `error` says: GitHub's failure, unless
/// the request could not be built.
fn unanswered(request: &str, error: &reqwest::Error) -> anyhow::Error {
    let mut causes = vec![error.to_string()];
    let mut cause = std::error::Error::source(error);
    while let Some(next) = cause {
        causes.push(next.to_string());
        cause = next.source();
    }
    let failed = RequestFailed {
        by: if error.is_builder() {
            FailedBy::Request
        } else {
            FailedBy::GitHub
        },
        error: causes.join(": "),
    };
    anyhow::Error::new(failed).context(request.to_string())
}

/// The answer to `request`, which `send` sends once, as `sending` lets it:
/// an error where GitHub fails it or refuses it for the rate limit. Where
/// the answer shows the rate limit is reached, refused or not, every
/// request of `sending` is held back until the limit is waited out by
/// `clock`. Any other answer, another refusal among them, is given as it
/// is.
async fn answer_once<F, Fut>(
    request: &str,
    sending: &Sending,
    clock: &dyn Clock,
    send: F,
) -> Result<Answer>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<reqwest::Response, reqwest::Error>>,
{
    let answer = {
        let _in_flight = sending.in_flight.acquire().await?;
        sending.limits_waited_out(clock).await;
        match send().await {
            Ok(response) => Answer::read(request, response).await,
            Err(error) => Err(error),
        }
    };
    let answer = answer.map_err(|error| unanswered(request, &error))?;
    let limit = rate_limit::wait(
        answer.status,
        &answer.headers,
        &answer.body,
        SystemTime::from(clock.now()),
    );
    if let Some(limit) = limit {
        let wait = limit.lasts();
        let refused = matches!(limit, rate_limit::Limit::Refused(_));
        if refused || !wait.is_zero() {
            tracing::warn!(request, refused, wait = %humantime::format_duration(wait), "rate limit reached");
            sending.limit_for(clock, wait);
        }
        if refused {
            return Err(answer.failing(Fault::RateLimited).into());
        }
    }
    if answer.status.is_server_error() {
        return Err(answer.failing(Fault::GitHub).into());
    }
    Ok(answer)
}

/// How long a request that GitHub failed other than by a rate limit waits
/// before it is made again: GitHub asks for at least a second between writes
/// (<https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#pause-between-mutative-requests>).
const RETRY_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// How far before a write was sent [`retried_once`]'s look reaches back,
/// for the difference between this host's clock and GitHub's.
const CLOCK_SKEW: chrono::TimeDelta = chrono::TimeDelta::minutes(1);

/// Whether GitHub failed the request of `error`, so that a retry could end
/// it differently.
fn githubs_failure(error: &anyhow::Error) -> bool {
    RequestFailed::in_chain(error).is_some_and(|failed| failed.by == FailedBy::GitHub)
}

/// Whether GitHub limited the rate of the request of `error`.
fn rate_limited(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<ErrorResponse>()
            .is_some_and(|r| r.fault == Fault::RateLimited)
    })
}

/// What `attempt`, one request of `request`, gives, attempted once more
/// where GitHub failed it ([`githubs_failure`]): after a rate limit, once
/// the limit is waited out, however long that is; after any other failure,
/// [`RETRY_WAIT`] by `clock` later. GitHub may have made what a write asked
/// for though its answer was lost, so before the second attempt `look`
/// looks for it, and what it finds stands in for that attempt. A refusal is
/// not attempted again.
async fn retried_once<T, A, AFut, L, LFut>(
    request: &str,
    clock: &dyn Clock,
    mut attempt: A,
    look: L,
) -> Result<T>
where
    A: FnMut() -> AFut,
    AFut: Future<Output = Result<T>>,
    L: FnOnce() -> LFut,
    LFut: Future<Output = Result<Option<T>>>,
{
    let first = match attempt().await {
        Err(e) if githubs_failure(&e) => e,
        done => return done,
    };
    tracing::warn!(request, error = format!("{first:#}"), "retrying");
    if !rate_limited(&first) {
        clock.sleep(RETRY_WAIT).await;
    }
    let found = look().await.with_context(|| {
        format!("{request} failed ({first:#}), and looking for what it made failed")
    })?;
    if let Some(found) = found {
        return Ok(found);
    }
    attempt()
        .await
        .with_context(|| format!("{request} failed twice, first with {first:#}, then"))
}

/// When a write about to be sent now by `clock` may have been made, by
/// GitHub's clock.
fn since_sent(clock: &dyn Clock) -> Timestamp {
    clock.now() - CLOCK_SKEW
}

/// `time` as GitHub takes it in a query: `YYYY-MM-DDTHH:MM:SSZ`.
fn query_time(time: Timestamp) -> String {
    time.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The look of a request that makes nothing, which finds nothing.
async fn finds_nothing<T>() -> Result<Option<T>> {
    Ok(None)
}

/// The URL of the attachment GitHub gave `answer` to `request`, an upload.
/// GitHub answers a token that cannot write to the
/// repository with 404, as gh says (`uploadPermissions` in
/// `internal/attachments` of <https://github.com/cli/cli>).
fn attached(request: &str, answer: Answer) -> Result<String, AttachError> {
    #[derive(Deserialize)]
    struct Uploaded {
        url: String,
    }
    if answer.status.is_success() {
        let uploaded: Uploaded =
            serde_json::from_str(&answer.body).with_context(|| format!("decoding {request}"))?;
        return Ok(uploaded.url);
    }
    let refusal = answer.refusal();
    match refusal.status {
        StatusCode::UNPROCESSABLE_ENTITY => Err(AttachError::RefusedFile {
            reason: refusal.reasons(),
        }),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => {
            Err(AttachError::RefusedToken {
                reason: refusal.message(),
            })
        }
        _ => Err(AttachError::Failed(refusal.into())),
    }
}

/// An issue or pull request as GitHub lists it
/// (<https://docs.github.com/en/rest/issues/issues#list-repository-issues>).
#[derive(Deserialize)]
struct ListedIssue {
    number: u64,
    title: String,
    body: Option<String>,
    user: RestUser,
    created_at: Timestamp,
    /// Present on a pull request only.
    pull_request: Option<Value>,
}

/// <https://docs.github.com/en/rest/issues/comments#list-issue-comments>
#[derive(Deserialize)]
struct ListedComment {
    node_id: String,
    body: Option<String>,
    user: RestUser,
    created_at: Timestamp,
}

/// The reviews of a pull request, as the query of
/// [`Store::linewright_reviews`] reads them.
#[derive(Deserialize)]
struct ReviewsData {
    repository: ReviewsRepository,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewsRepository {
    pull_request: ReviewsPull,
}

#[derive(Deserialize)]
struct ReviewsPull {
    reviews: Nodes<ListedReview>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedReview {
    /// `None` for an account that is gone.
    author: Option<Actor>,
    body: String,
    /// `None` for a review not yet submitted.
    submitted_at: Option<Timestamp>,
    comments: Nodes<ListedReviewComment>,
}

#[derive(Deserialize)]
struct ListedReviewComment {
    body: String,
}

/// The reviews among `listed` that `linewright` submitted at or after
/// `since`, in their order.
fn reviews_since(
    listed: Vec<ListedReview>,
    linewright: &Login,
    since: Timestamp,
) -> Vec<PostedReview> {
    listed
        .into_iter()
        .filter(|review| {
            review
                .author
                .as_ref()
                .is_some_and(|author| Login::new(author.login.as_str()) == *linewright)
                && review.submitted_at.is_some_and(|at| at >= since)
        })
        .map(|review| PostedReview {
            body: review.body,
            comments: review.comments.nodes.into_iter().map(|c| c.body).collect(),
        })
        .collect()
}

/// What GitHub takes to create `review`
/// (<https://docs.github.com/en/rest/pulls/reviews#create-a-review-for-a-pull-request>).
fn review_request(review: &NewReview) -> Value {
    let comments: Vec<Value> = review
        .comments
        .iter()
        .map(|comment| {
            let mut posted = json!({
                "path": comment.path,
                "line": comment.line,
                "side": comment.side,
                "body": comment.body,
            });
            if let Some(start) = comment.start_line {
                posted["start_line"] = json!(start);
                posted["start_side"] = json!(comment.side);
            }
            posted
        })
        .collect();
    let mut request = json!({"event": review.event, "comments": comments});
    if !review.body.is_empty() {
        request["body"] = json!(review.body);
    }
    request
}

/// <https://docs.github.com/en/rest/pulls/pulls#list-pull-requests>
#[derive(Deserialize)]
struct ListedPull {
    number: u64,
    user: RestUser,
}

/// What GitHub answers a `POST` that made an issue or a pull request with.
#[derive(Deserialize)]
struct Made {
    number: Number,
}

/// An issue a link names, as GitHub lists sub-issues and blocking issues.
#[derive(Deserialize)]
struct ListedIssueId {
    id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadComment {
    author: Option<Actor>,
    body: String,
    created_at: Timestamp,
}

#[derive(Deserialize)]
struct ThreadData {
    node: ThreadNode,
}

#[derive(Deserialize)]
struct ThreadNode {
    comments: Nodes<ThreadComment>,
}

#[derive(Deserialize)]
struct ReviewThreadData {
    node: Option<ReviewThreadNode>,
}

/// A node as the query of [`GitHub::review_thread`] reads it: with its
/// fields where it is a review thread, and without them otherwise.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewThreadNode {
    is_resolved: Option<bool>,
    pull_request: Option<ThreadPull>,
}

#[derive(Deserialize)]
struct ThreadPull {
    number: u64,
    repository: ThreadRepository,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThreadRepository {
    database_id: u64,
}

/// The review thread that `node` reads, where it is one of a pull request
/// of the repository whose numeric id is `repository_id`.
fn thread_shown(node: Option<ReviewThreadNode>, repository_id: u64) -> Option<ThreadShown> {
    let node = node?;
    let pull = node.pull_request?;
    (pull.repository.database_id == repository_id).then_some(ThreadShown {
        pull: Number(pull.number),
        resolved: node.is_resolved?,
    })
}

/// The issue among `listed` that `linewright` opened as `issue` since
/// `since`: what a `create_issue` whose answer was lost made.
fn issue_made(
    listed: Vec<ListedIssue>,
    linewright: &Login,
    issue: &NewIssue,
    since: Timestamp,
) -> Option<Number> {
    listed
        .into_iter()
        .find(|listed| {
            listed.pull_request.is_none()
                && Login::new(listed.user.login.as_str()) == *linewright
                && listed.created_at >= since
                && listed.title == issue.title
                && listed.body.as_deref().unwrap_or_default() == issue.body
        })
        .map(|listed| Number(listed.number))
}

/// The issues among `listed`, newest first, titled `title` that
/// `linewright` opened since `since`, oldest first.
fn issues_titled(
    listed: Vec<ListedIssue>,
    linewright: &Login,
    title: &str,
    since: Timestamp,
) -> Vec<Number> {
    let mut titled: Vec<Number> = listed
        .into_iter()
        .filter(|listed| {
            listed.pull_request.is_none()
                && Login::new(listed.user.login.as_str()) == *linewright
                && listed.created_at >= since
                && listed.title == title
        })
        .map(|listed| Number(listed.number))
        .collect();
    titled.reverse();
    titled
}

/// The open pull request among `listed`, those from one branch.
fn open_of(listed: &[ListedPull]) -> Option<Number> {
    listed.first().map(|pull| Number(pull.number))
}

/// The bodies of the comments among `listed` that `linewright` posted since
/// `since`, in their order.
fn comments_since(listed: Vec<ListedComment>, linewright: &Login, since: Timestamp) -> Vec<String> {
    listed
        .into_iter()
        .filter(|comment| {
            Login::new(comment.user.login.as_str()) == *linewright && comment.created_at >= since
        })
        .map(|comment| comment.body.unwrap_or_default())
        .collect()
}

/// The ID of the latest comment among `listed` that `linewright` commented
/// `body` with since `since`: `None` where it has not.
fn posted_comment(
    listed: Vec<ListedComment>,
    linewright: &Login,
    body: &str,
    since: Timestamp,
) -> Option<CommentId> {
    listed
        .into_iter()
        .rev()
        .find(|comment| {
            Login::new(comment.user.login.as_str()) == *linewright
                && comment.created_at >= since
                && comment.body.as_deref().unwrap_or_default() == body
        })
        .map(|comment| CommentId(comment.node_id))
}

/// What GitHub answers a `POST` that made a comment with
/// (<https://docs.github.com/en/rest/issues/comments#create-an-issue-comment>).
#[derive(Deserialize)]
struct PostedComment {
    node_id: String,
}

/// The latest comments of an issue or a pull request, as the query of
/// [`Store::latest_linewright_comment`] reads them.
#[derive(Deserialize)]
struct LatestCommentsData {
    repository: LatestCommentsRepository,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LatestCommentsRepository {
    /// `None` where the repository has no such item.
    issue_or_pull_request: Option<LatestCommentsItem>,
}

#[derive(Deserialize)]
struct LatestCommentsItem {
    comments: Nodes<LatestComment>,
}

#[derive(Deserialize)]
struct LatestComment {
    id: String,
    /// `None` for an account that is gone.
    author: Option<Actor>,
}

/// The ID of the latest of `comments`, oldest first, that `linewright`
/// posted, its author's login read as the item's JSON reads it: `None`
/// where it posted none of them.
fn latest_by(comments: Vec<LatestComment>, linewright: &Login) -> Option<CommentId> {
    comments
        .into_iter()
        .rev()
        .find(|comment| login(comment.author.clone()) == *linewright)
        .map(|comment| CommentId(comment.id))
}

/// The pull request among `listed`, all from one head, that `linewright`
/// opened.
fn pull_made(listed: Vec<ListedPull>, linewright: &Login) -> Option<Number> {
    listed
        .into_iter()
        .find(|pull| Login::new(pull.user.login.as_str()) == *linewright)
        .map(|pull| Number(pull.number))
}

/// The bodies of the comments of a thread, `comments`, that `linewright`
/// posted since `since`, in their order.
fn replies_since(
    comments: Vec<ThreadComment>,
    linewright: &Login,
    since: Timestamp,
) -> Vec<String> {
    comments
        .into_iter()
        .filter(|comment| {
            comment
                .author
                .as_ref()
                .is_some_and(|a| Login::new(a.login.as_str()) == *linewright)
                && comment.created_at >= since
        })
        .map(|comment| comment.body)
        .collect()
}

/// Whether `linewright` replied `body` in the thread of `comments` since
/// `since`.
fn replied(comments: Vec<ThreadComment>, linewright: &Login, body: &str, since: Timestamp) -> bool {
    replies_since(comments, linewright, since)
        .iter()
        .any(|posted| posted == body)
}

/// How a branch compares with another
/// (<https://docs.github.com/en/rest/commits/commits#compare-two-commits>).
#[derive(Deserialize)]
struct Compared {
    behind_by: u64,
}

impl Compared {
    /// Whether the head compared holds every commit of the base.
    fn holds_the_base(&self) -> bool {
        self.behind_by == 0
    }
}

/// How often [`head_once_moved_from`] reads a pull request's head.
const UPDATE_READ_EVERY: std::time::Duration = std::time::Duration::from_secs(1);

/// How long [`head_once_moved_from`] waits for a pull request's head to move.
const UPDATE_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// The head of pull request `pr` once it is no longer `from`, as `read`
/// gives it about every [`UPDATE_READ_EVERY`] by `clock`. GitHub updates a pull
/// request's branch in the background, and answers the update with the head
/// before it lands
/// (<https://docs.github.com/en/rest/pulls/pulls#update-a-pull-request-branch>
/// answers 202 Accepted; <https://github.com/cli/cli/issues/8953>). Fails
/// where `read` fails, or where the head is still `from` after
/// [`UPDATE_WAIT`].
async fn head_once_moved_from<R, RFut>(
    pr: Number,
    from: &git::CommitId,
    clock: &dyn Clock,
    mut read: R,
) -> Result<git::CommitId>
where
    R: FnMut() -> RFut,
    RFut: Future<Output = Result<git::CommitId>>,
{
    let start = clock.instant();
    loop {
        clock.sleep(UPDATE_READ_EVERY).await;
        let head = read().await?;
        if head != *from {
            return Ok(head);
        }
        if clock.instant() - start >= UPDATE_WAIT {
            bail!(
                "GitHub did not move the head of #{} from {from} within {}s",
                pr.0,
                UPDATE_WAIT.as_secs()
            );
        }
    }
}

/// A pull request's branches, as GitHub gives them
/// (<https://docs.github.com/en/graphql/reference/objects#pullrequest>).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PullBranches {
    id: String,
    base_ref_name: String,
    head_ref_name: String,
    head_ref_oid: git::CommitId,
}

/// Whether `listed` holds the issue whose id is `id`.
fn linked_already(listed: &[ListedIssueId], id: u64) -> bool {
    listed.iter().any(|issue| issue.id == id)
}

/// GitHub's refusal of a GraphQL request that it answered with `errors`.
fn graphql_refused(errors: Vec<Value>) -> anyhow::Error {
    RequestFailed::refused(format!("GraphQL errors: {}", Value::Array(errors))).into()
}

fn gql_data<T>(response: GqlResponse<T>) -> Result<T> {
    if !response.errors.is_empty() {
        return Err(graphql_refused(response.errors));
    }
    response.data.context("GraphQL returned no data")
}

#[derive(Clone, Deserialize)]
struct Viewer {
    login: String,
}

/// The fields of a pull request that [`GqlPull`] reads, asking whether a
/// check is required of the pull request `$number`.
macro_rules! pull_fields {
    () => {
        concat!(
    "{
  number title body createdAt updatedAt baseRefName headRefName headRefOid isCrossRepository isDraft state mergedAt closedAt
  mergeable mergeStateStatus canBeRebased reviewDecision
  author { __typename login }
  ",
    closes_field!(),
    "
  ",
    open_changes_field!(),
    "
  labels(first: 50) { nodes { name } }
  assignees(first: 20) { nodes { login } }
  timelineItems(last: 100, itemTypes: [LABELED_EVENT, ASSIGNED_EVENT, UNASSIGNED_EVENT]) {
    nodes {
      __typename
      ... on LabeledEvent { ",
    labeling_fields!(),
    " }
      ",
    assignment_fields!(),
    "
    }
  }
  comments(last: 100) { nodes { author { __typename login } body createdAt } }
  reviews(last: 100) { nodes { author { __typename login } state body submittedAt } }
  ",
    review_requests_field!(),
    "
  reviewThreads(first: 100) {
    nodes { id path isResolved comments(first: 100) { nodes { author { __typename login } body createdAt } } }
  }
  statusCheckRollup {
    contexts(first: 100) {
      nodes {
        __typename
        ... on CheckRun { name isRequired(pullRequestNumber: $number) }
        ... on StatusContext { context isRequired(pullRequestNumber: $number) }
      }
    }
  }
}"
        )
    };
}

impl GitHub {
    pub async fn connect(repo: &Repo, token: String) -> Result<GitHub> {
        let http = client_builder_trusting_the_host_store_alone()
            .user_agent("linewright")
            .connect_timeout(NO_ANSWER)
            .build()?;
        let mut github = GitHub {
            http,
            api: API.into(),
            token,
            owner: repo.owner().into(),
            name: repo.name().into(),
            viewer: Viewer {
                login: String::new(),
            },
            repository_id: Arc::default(),
            sending: Arc::default(),
            clock: Arc::new(SystemClock),
            runs_listed: Arc::default(),
            checks_read: Arc::default(),
        };
        github.viewer = github
            .rest(Method::GET, "/user", None)
            .await
            .context("reading the token's user")?;
        Ok(github)
    }

    /// GitHub's answer to a REST request of `method` to `path` under the
    /// repository, such as `/issues`, sending `body`, if any, sent again
    /// once where GitHub fails it, as a request that makes nothing is.
    pub async fn repo_request(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value> {
        self.rest(method, &self.repo_path(path), body).await
    }

    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }

    pub fn linewright(&self) -> Login {
        Login::new(&self.viewer.login)
    }

    fn by_linewright(&self, author: Option<&Actor>) -> bool {
        author.is_some_and(|a| a.login == self.viewer.login && a.typename != "Bot")
    }

    fn repo_path(&self, rest: &str) -> String {
        format!("/repos/{}/{}{rest}", self.owner, self.name)
    }

    /// Every issue and pull request that Linewright's account opened and
    /// that was updated at or after `since`, newest first.
    /// <https://docs.github.com/en/rest/issues/issues#list-repository-issues>
    async fn listed_since(&self, since: Timestamp) -> Result<Vec<ListedIssue>> {
        let path = self.repo_path("/issues");
        every_page(100, |page| {
            let path = format!(
                "{path}?creator={}&state=all&sort=created&direction=desc&since={}&per_page=100&page={page}",
                percent_encode(&self.viewer.login),
                query_time(since)
            );
            async move { self.rest(Method::GET, &path, None).await }
        })
        .await
    }

    /// A request to `path`, under the API unless it is a full URL, sending
    /// `body`, if any.
    fn request(&self, method: Method, path: &str, body: Option<&Value>) -> reqwest::RequestBuilder {
        self.request_of(method, path, body, API_VERSION)
    }

    /// A request as [`GitHub::request`] makes it, of the API's `version`.
    fn request_of(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        version: &str,
    ) -> reqwest::RequestBuilder {
        let url = if path.starts_with("http") {
            path.to_string()
        } else {
            format!("{}{path}", self.api)
        };
        let request = self
            .http
            .request(method, &url)
            .timeout(NO_ANSWER)
            .bearer_auth(&self.token)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", version);
        match body {
            Some(body) => request.json(body),
            None => request,
        }
    }

    /// The answer to `request`, which `build` builds, sent once
    /// ([`answer_once`]).
    async fn answer_to(
        &self,
        request: &str,
        build: impl FnOnce() -> reqwest::RequestBuilder,
    ) -> Result<Answer> {
        answer_once(request, &self.sending, &*self.clock, || build().send()).await
    }

    /// The answer to the request, of the API's `version`, sent once.
    async fn answer_of(
        &self,
        method: &Method,
        path: &str,
        body: Option<&Value>,
        version: &str,
    ) -> Result<Answer> {
        self.answer_to(&format!("{method} {path}"), || {
            self.request_of(method.clone(), path, body, version)
        })
        .await
    }

    /// The answer to `request`, which `build` builds and which makes
    /// nothing, sent again once where GitHub fails it ([`retried_once`]).
    /// A refusal is given as GitHub answered it.
    async fn answer_retried_to(
        &self,
        request: &str,
        build: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<Answer> {
        retried_once(
            request,
            &*self.clock,
            || self.answer_to(request, &build),
            finds_nothing,
        )
        .await
    }

    /// The answer to a request that makes nothing, as
    /// [`GitHub::answer_retried_to`] gives it.
    async fn answer_retried(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Answer> {
        self.answer_retried_to(&format!("{method} {path}"), || {
            self.request(method.clone(), path, body.as_ref())
        })
        .await
    }

    /// The request, made again once where GitHub fails it
    /// ([`retried_once`]); not for a request that makes something.
    async fn rest<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T> {
        self.rest_of(method, path, body, API_VERSION).await
    }

    /// A page that `path`, or a URL GitHub gave, lists, with the URL of the
    /// next page, if any
    /// (<https://docs.github.com/en/rest/using-the-rest-api/using-pagination-in-the-rest-api#using-link-headers>).
    async fn rest_page<T: DeserializeOwned>(&self, path: &str) -> Result<(Vec<T>, Option<String>)> {
        let request = format!("GET {path}");
        let answer = self.answer_retried(Method::GET, path, None).await?;
        if !answer.status.is_success() {
            return Err(answer.refusal().into());
        }
        let next = header(&answer.headers, "link").and_then(|link| next_link(&link));
        let page =
            serde_json::from_str(&answer.body).with_context(|| format!("decoding {request}"))?;
        Ok((page, next))
    }

    /// As [`GitHub::rest`], of the API's `version`.
    async fn rest_of<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        version: &str,
    ) -> Result<T> {
        retried_once(
            &format!("{method} {path}"),
            &*self.clock,
            || self.rest_once_of(method.clone(), path, body.clone(), version),
            finds_nothing,
        )
        .await
    }

    async fn rest_once<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<T> {
        self.rest_once_of(method, path, body, API_VERSION).await
    }

    async fn rest_once_of<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
        version: &str,
    ) -> Result<T> {
        let answer = self
            .answer_of(&method, path, body.as_ref(), version)
            .await?;
        if !answer.status.is_success() {
            return Err(answer.refusal().into());
        }
        let text = if answer.body.is_empty() {
            "null"
        } else {
            &answer.body
        };
        serde_json::from_str(text).with_context(|| format!("decoding {method} {path}"))
    }

    /// Adds (`POST`) or removes (`DELETE`) `people` as the issue's assignees,
    /// at most ten a request, as GitHub takes them
    /// (<https://docs.github.com/en/rest/issues/assignees>), and returns the
    /// issue's assignees after.
    async fn change_assignees(
        &self,
        method: Method,
        issue: Number,
        people: &[Login],
    ) -> Result<Vec<Login>> {
        const MAX_PER_REQUEST: usize = 10;
        #[derive(Deserialize)]
        struct Assignees {
            assignees: Vec<RestUser>,
        }
        let mut assignees = vec![];
        for batch in people.chunks(MAX_PER_REQUEST) {
            let changed: Assignees = self
                .rest(
                    method.clone(),
                    &self.repo_path(&format!("/issues/{}/assignees", issue.0)),
                    Some(json!({"assignees": batch})),
                )
                .await?;
            assignees = changed
                .assignees
                .into_iter()
                .map(|a| Login::new(a.login))
                .collect();
        }
        Ok(assignees)
    }

    /// GitHub's answer to a `GET` of `path` under the repository, such as
    /// `issues/7`, `None` when GitHub finds nothing there.
    async fn found(&self, path: &str) -> Result<Option<Value>> {
        let path = self.repo_path(&format!("/{path}"));
        let request = format!("GET {path}");
        let answer = self.answer_retried(Method::GET, &path, None).await?;
        if answer.status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !answer.status.is_success() {
            return Err(answer.refusal().into());
        }
        let found =
            serde_json::from_str(&answer.body).with_context(|| format!("decoding {request}"))?;
        Ok(Some(found))
    }

    /// Every page of the REST listing at `path` under the repository, such
    /// as `issues/7/comments`, joined.
    async fn listed(&self, path: &str) -> Result<Value> {
        const PER_PAGE: usize = 100;
        let listed: Vec<Value> = every_page(PER_PAGE, |page| async move {
            let path = self.repo_path(&format!("/{path}?per_page={PER_PAGE}&page={page}"));
            self.rest(Method::GET, &path, None).await
        })
        .await?;
        Ok(Value::Array(listed))
    }

    /// Issue or pull request #`number` as GitHub's REST API gives it.
    async fn record_item(&self, number: Number) -> Result<RecordedItem> {
        let path = |resource: Resource| resource.path(number);
        let issue = self
            .found(&path(Resource::Issue))
            .await?
            .with_context(|| format!("GitHub has no issue or pull request {number}"))?;
        // The issues API gives a pull request a `pull_request` field
        // (<https://docs.github.com/en/rest/issues/issues#get-an-issue>).
        let is_pull = issue.get("pull_request").is_some();
        let mut resources = BTreeMap::from([(path(Resource::Issue), issue)]);
        for listing in [Resource::Comments, Resource::BlockedBy] {
            resources.insert(path(listing), self.listed(&path(listing)).await?);
        }
        if let Some(parent) = self.found(&path(Resource::Parent)).await? {
            resources.insert(path(Resource::Parent), parent);
        }
        if is_pull {
            let pull = self
                .found(&path(Resource::Pull))
                .await?
                .with_context(|| format!("GitHub has no pull request {number}"))?;
            let head = pull["head"]["sha"]
                .as_str()
                .map(git::CommitId::from)
                .with_context(|| format!("GitHub gives pull request {number} no head commit"))?;
            resources.insert(path(Resource::Pull), pull);
            let CheckAnswered {
                check_runs,
                status,
                workflow_runs,
            } = self.check_answers(&head).await?;
            resources.insert(CheckResource::CheckRuns.path(&head), check_runs);
            resources.insert(CheckResource::Status.path(&head), status);
            resources.insert(CheckResource::WorkflowRuns.path(&head), workflow_runs);
        }
        Ok(RecordedItem { number, resources })
    }

    async fn rest_ok(&self, method: Method, path: &str, body: Option<Value>) -> Result<()> {
        self.rest::<Value>(method, path, body).await.map(|_| ())
    }

    /// The organization's issue fields
    /// (<https://docs.github.com/en/rest/orgs/issue-fields#list-issue-fields-for-an-organization>),
    /// none for a repository of a person, for which GitHub finds no
    /// organization.
    async fn org_issue_fields<T: DeserializeOwned>(&self) -> Result<Vec<T>> {
        const PER_PAGE: usize = 100;
        every_page(PER_PAGE, |page| async move {
            let path = format!(
                "/orgs/{}/issue-fields?per_page={PER_PAGE}&page={page}",
                self.owner
            );
            let answer = self.answer_retried(Method::GET, &path, None).await?;
            if answer.status == StatusCode::NOT_FOUND {
                return Ok(vec![]);
            }
            if !answer.status.is_success() {
                return Err(answer.refusal().into());
            }
            serde_json::from_str(&answer.body).with_context(|| format!("decoding GET {path}"))
        })
        .await
    }

    /// The node ID of the issue #`number`.
    async fn issue_node_id(&self, number: Number) -> Result<String> {
        #[derive(Deserialize)]
        struct Node {
            node_id: String,
        }
        let node: Node = self
            .rest(
                Method::GET,
                &self.repo_path(&format!("/issues/{}", number.0)),
                None,
            )
            .await?;
        Ok(node.node_id)
    }

    /// The data GitHub's GraphQL API answers `query` with, given
    /// `variables`, asked again once where GitHub fails it; not for a
    /// mutation that makes something.
    pub async fn graphql<T: DeserializeOwned>(&self, query: &str, variables: Value) -> Result<T> {
        gql_data(self.graphql_response(query, variables).await?)
    }

    /// The answer to a mutation that makes something, sent once.
    async fn graphql_once<T: DeserializeOwned>(&self, query: &str, variables: Value) -> Result<T> {
        gql_data(
            self.rest_once(
                Method::POST,
                "/graphql",
                Some(json!({"query": query, "variables": variables})),
            )
            .await?,
        )
    }

    /// `None` when GitHub resolves nothing the query names, such as a deleted
    /// issue (<https://docs.github.com/en/graphql/guides/forming-calls-with-graphql>).
    async fn graphql_found<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
    ) -> Result<Option<T>> {
        let response: GqlResponse<Value> = self.graphql_response(query, variables).await?;
        let not_found = |e: &Value| e["type"] == "NOT_FOUND";
        if !response.errors.is_empty() && response.errors.iter().all(not_found) {
            return Ok(None);
        }
        if !response.errors.is_empty() {
            return Err(graphql_refused(response.errors));
        }
        let data = response.data.context("GraphQL returned no data")?;
        Ok(Some(serde_json::from_value(data)?))
    }

    async fn graphql_response<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
    ) -> Result<GqlResponse<T>> {
        self.rest(
            Method::POST,
            "/graphql",
            Some(json!({"query": query, "variables": variables})),
        )
        .await
    }

    fn clone_url(&self) -> String {
        format!("https://github.com/{}/{}.git", self.owner, self.name)
    }

    /// The environment that has git authenticate to GitHub with the token,
    /// which no clone's configuration holds.
    fn git_env(&self) -> Vec<(String, String)> {
        let basic = base64::engine::general_purpose::STANDARD
            .encode(format!("x-access-token:{}", self.token));
        vec![
            ("GIT_CONFIG_COUNT".into(), "1".into()),
            (
                "GIT_CONFIG_KEY_0".into(),
                "http.https://github.com/.extraheader".into(),
            ),
            (
                "GIT_CONFIG_VALUE_0".into(),
                format!("AUTHORIZATION: basic {basic}"),
            ),
        ]
    }

    async fn issue_id(&self, number: Number) -> Result<u64> {
        #[derive(Deserialize)]
        struct Id {
            id: u64,
        }
        let issue: Id = self
            .rest(
                Method::GET,
                &self.repo_path(&format!("/issues/{}", number.0)),
                None,
            )
            .await?;
        Ok(issue.id)
    }

    /// What a `POST` of `body` to `path` makes, made at most once: where
    /// GitHub fails it, `look` finds what it may have made before it is sent
    /// again ([`retried_once`]).
    async fn make<T, L, LFut>(&self, path: &str, body: Value, look: L) -> Result<T>
    where
        T: DeserializeOwned,
        L: FnOnce() -> LFut,
        LFut: Future<Output = Result<Option<T>>>,
    {
        retried_once(
            &format!("POST {path}"),
            &*self.clock,
            || self.rest_once(Method::POST, path, Some(body.clone())),
            look,
        )
        .await
    }

    /// Links the issue whose id is `id` by a `POST` of `body` to
    /// `list_path`, a path under the repository that lists the issues linked
    /// so.
    ///
    /// GitHub refuses a link that is already there with 422
    /// (<https://docs.github.com/en/rest/issues/sub-issues#add-sub-issue>,
    /// <https://docs.github.com/en/rest/issues/issue-dependencies#add-a-dependency-an-issue-is-blocked-by>),
    /// which is then the link made.
    async fn link(&self, list_path: &str, body: Value, id: u64) -> Result<()> {
        let path = self.repo_path(list_path);
        let linked = || async {
            let listed: Vec<ListedIssueId> = self
                .rest(Method::GET, &format!("{path}?per_page=100"), None)
                .await?;
            Ok(linked_already(&listed, id).then_some(IgnoredAny))
        };
        match self.make(&path, body, linked).await {
            Ok(IgnoredAny) => Ok(()),
            Err(error)
                if error
                    .downcast_ref::<ErrorResponse>()
                    .is_some_and(|r| r.status == StatusCode::UNPROCESSABLE_ENTITY) =>
            {
                match linked().await? {
                    Some(IgnoredAny) => Ok(()),
                    None => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    /// The last hundred comments of the review thread whose ID is `thread`.
    async fn thread_comments(&self, thread: &str) -> Result<Vec<ThreadComment>> {
        let data: ThreadData = self
            .graphql(
                "query($thread: ID!) {
                  node(id: $thread) {
                    ... on PullRequestReviewThread {
                      comments(last: 100) { nodes { author { __typename login } body createdAt } }
                    }
                  }
                }",
                json!({"thread": thread}),
            )
            .await?;
        Ok(data.node.comments.nodes)
    }

    /// The repository's numeric id.
    async fn repository_id(&self) -> Result<u64> {
        #[derive(Deserialize)]
        struct Id {
            id: u64,
        }
        self.repository_id
            .get_or_try_init(|| async {
                let repo: Id = self.rest(Method::GET, &self.repo_path(""), None).await?;
                Ok(repo.id)
            })
            .await
            .copied()
    }

    /// The upload of `bytes` as an attachment named `name`, as gh makes it,
    /// with `token` and not `Bearer` (<https://github.com/cli/cli/pull/14495>).
    fn attach_request(
        &self,
        repository_id: u64,
        name: &str,
        content_type: &str,
        bytes: Vec<u8>,
    ) -> reqwest::RequestBuilder {
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("content_type", content_type)
            .append_pair("name", name)
            .append_pair("repository_id", &repository_id.to_string())
            .finish();
        self.http
            .post(format!("{ATTACHMENTS}?{query}"))
            .header("Authorization", format!("token {}", self.token))
            .header("Accept", "application/vnd.github+json")
            .header("Content-Type", "application/octet-stream")
            .body(bytes)
    }

    /// The items of `numbers` that GitHub has, `size` to a query that
    /// `query` makes of them, which reads each under the alias `i` and its
    /// number.
    async fn batched<T: DeserializeOwned>(
        &self,
        numbers: &BTreeSet<Number>,
        size: usize,
        query: impl Fn(&[Number]) -> String,
    ) -> Result<Vec<T>> {
        let numbers: Vec<Number> = numbers.iter().copied().collect();
        let batches = try_join_all(numbers.chunks(size).map(|batch| async {
            let response = self
                .graphql_response(
                    &query(batch),
                    json!({"owner": self.owner, "name": self.name}),
                )
                .await?;
            found_of_numbered(response)
        }))
        .await?;
        Ok(batches.into_iter().flatten().collect())
    }

    async fn all_files(&self, pr: u64) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct File {
            filename: String,
        }
        let mut paths = vec![];
        for page in 1..=30 {
            let files: Vec<File> = self
                .rest(
                    Method::GET,
                    &self.repo_path(&format!("/pulls/{pr}/files?per_page=100&page={page}")),
                    None,
                )
                .await?;
            let done = files.len() < 100;
            paths.extend(files.into_iter().map(|f| f.filename));
            if done {
                break;
            }
        }
        Ok(paths)
    }

    async fn merged_view(
        &self,
        pr: GqlMerged,
        base: &str,
        windows: Windows,
    ) -> Result<Option<MergedPull>> {
        match pr.held_merged_at(base, windows) {
            Some(merged_at) => Ok(Some(self.merged_of(pr, merged_at).await?)),
            None => Ok(None),
        }
    }

    async fn merged_of(&self, mut pr: GqlMerged, merged_at: Timestamp) -> Result<MergedPull> {
        let files = match pr.files.take() {
            Some(files) if !files.page_info.has_next_page => {
                files.nodes.into_iter().map(|f| f.path).collect()
            }
            _ => self.all_files(pr.number).await?,
        };
        Ok(pr.into_merged(merged_at, files))
    }

    /// The pushes to `branch`, oldest first, read from its activity
    /// (<https://docs.github.com/en/rest/repos/repos#list-repository-activities>).
    async fn pushes(&self, branch: &str) -> Result<Vec<Push>> {
        #[derive(Deserialize)]
        struct Activity {
            timestamp: Timestamp,
            #[serde(rename = "activity_type")]
            kind: String,
            actor: Option<RestUser>,
        }
        let path = self.repo_path(&format!("/activity?ref=refs/heads/{branch}&per_page=30"));
        let activity: Vec<Activity> = self.rest(Method::GET, &path, None).await?;
        let mut pushes: Vec<Push> = activity
            .into_iter()
            .filter(|a| matches!(a.kind.as_str(), "push" | "force_push" | "branch_creation"))
            .filter_map(|a| {
                Some(Push {
                    by: Login::new(a.actor?.login),
                    at: a.timestamp,
                })
            })
            .collect();
        pushes.reverse();
        Ok(pushes)
    }

    async fn gql_pull(&self, number: Number) -> Result<Option<GqlPull>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct One {
            pull_request: GqlPull,
        }
        let query = format!(
            "query($owner: String!, $name: String!, $number: Int!) {{
              repository(owner: $owner, name: $name) {{ pullRequest(number: $number) {{ ...PullFields }} }}
            }}
            {PULL_FIELDS}"
        );
        let data: Option<RepoData<One>> = self
            .graphql_found(
                &query,
                json!({"owner": self.owner, "name": self.name, "number": number.0}),
            )
            .await?;
        Ok(data.map(|d| d.repository.pull_request))
    }

    /// The pull request's branches, with the head [`Store::pull`] gives.
    async fn pull_branches(&self, number: Number) -> Result<PullBranches> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct OfPull {
            pull_request: PullBranches,
        }
        let data: RepoData<OfPull> = self
            .graphql(
                "query($owner: String!, $name: String!, $number: Int!) {
                  repository(owner: $owner, name: $name) {
                    pullRequest(number: $number) { id baseRefName headRefName headRefOid }
                  }
                }",
                json!({"owner": self.owner, "name": self.name, "number": number.0}),
            )
            .await?;
        Ok(data.repository.pull_request)
    }

    async fn gql_merged(&self, number: Number) -> Result<Option<GqlMerged>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct One {
            pull_request: GqlMerged,
        }
        let query = format!(
            "query($owner: String!, $name: String!, $number: Int!) {{
              repository(owner: $owner, name: $name) {{ pullRequest(number: $number) {{ ...MergedFields }} }}
            }}
            {MERGED_FIELDS}"
        );
        let data: Option<RepoData<One>> = self
            .graphql_found(
                &query,
                json!({"owner": self.owner, "name": self.name, "number": number.0}),
            )
            .await?;
        Ok(data.map(|d| d.repository.pull_request))
    }

    async fn spec_change_issues_of(&self, spec_change: Number) -> Result<Vec<Number>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct References {
            timeline_items: Nodes<CrossReference>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct One {
            pull_request: References,
        }
        let query = format!(
            "query($owner: String!, $name: String!, $number: Int!) {{
              repository(owner: $owner, name: $name) {{ pullRequest(number: $number) {{
                {CROSS_REFERENCES_FIELD}
              }} }}
            }}"
        );
        let data: RepoData<One> = self
            .graphql(
                &query,
                json!({"owner": self.owner, "name": self.name, "number": spec_change.0}),
            )
            .await?;
        let references = data.repository.pull_request.timeline_items;
        Ok(spec_change_issues_among(
            references,
            spec_change,
            &self.linewright(),
        ))
    }

    async fn gql_issue(&self, number: Number) -> Result<Option<GqlIssue>> {
        self.issue_with(number, ISSUE_FIELDS).await
    }

    /// Issue #`number`, read with `fields`.
    async fn issue_with<T: DeserializeOwned>(
        &self,
        number: Number,
        fields: Fragment,
    ) -> Result<Option<T>> {
        #[derive(Deserialize)]
        struct One<T> {
            issue: T,
        }
        let Fragment { name, text } = fields;
        let query = format!(
            "query($owner: String!, $name: String!, $number: Int!) {{
              repository(owner: $owner, name: $name) {{ issue(number: $number) {{ ...{name} }} }}
            }}
            {text}"
        );
        let data: Option<RepoData<One<T>>> = self
            .graphql_found(
                &query,
                json!({"owner": self.owner, "name": self.name, "number": number.0}),
            )
            .await?;
        Ok(data.map(|d| d.repository.issue))
    }

    /// `pr`, with its pushes, the checks on its head and, when it reads as
    /// blocked, the rules of the branch it merges into, read once in
    /// `rules`.
    async fn pull_view(&self, pr: GqlPull, rules: &RulesRead) -> Result<Pull> {
        let pushes = async {
            if pr.pushes_readable() {
                self.pushes(&pr.head_ref_name).await
            } else {
                Ok(vec![])
            }
        };
        let branch_rules = async {
            if pr.merge_state_status == "BLOCKED" && pr.draft_mergeability().is_none() {
                Ok(self.branch_rules(&pr.base_ref_name, rules).await)
            } else {
                Ok(Arc::default())
            }
        };
        let head = git::CommitId::from(pr.head_ref_oid.as_str());
        let checks = self.commit_checks(&head);
        let (pushes, branch_rules, checks) = tokio::try_join!(pushes, branch_rules, checks)?;
        Ok(pr.into_pull(pushes, &branch_rules, checks))
    }

    /// The rules GitHub applies to `branch`
    /// (<https://docs.github.com/en/rest/repos/rules#get-rules-for-a-branch>),
    /// `None` when GitHub refuses them for the repository's plan, as it does
    /// for a private repository on a free plan
    /// (<https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/about-rulesets>).
    /// An error on any other answer, GitHub's [`ErrorResponse`] among them.
    async fn rules(&self, branch: &str) -> Result<Option<Vec<Value>>> {
        let rules = self
            .rest(
                Method::GET,
                &self.repo_path(&format!("/rules/branches/{}", percent_encode(branch))),
                None,
            )
            .await;
        match rules {
            Ok(rules) => Ok(Some(rules)),
            Err(e) => match e.downcast_ref::<ErrorResponse>() {
                Some(refusal)
                    if refusal.status == StatusCode::FORBIDDEN
                        && refused_for_the_plan(&refusal.message()) =>
                {
                    Ok(None)
                }
                _ => Err(e),
            },
        }
    }

    /// What the rulesets on `branch` require: nothing when GitHub does not
    /// give them. They are read unless `rules` holds them.
    async fn branch_rules(&self, branch: &str, rules: &RulesRead) -> Arc<BranchRules> {
        let cell = rules.of(branch);
        let read = cell
            .get_or_try_init(|| async {
                let given = self.rules(branch).await?;
                anyhow::Ok(Arc::new(BranchRules::from_rules(
                    &given.unwrap_or_default(),
                )))
            })
            .await;
        match read {
            Ok(read) => read.clone(),
            Err(e) => {
                tracing::warn!(
                    branch,
                    error = format!("{e:#}"),
                    "reading the branch's rules"
                );
                Arc::default()
            }
        }
    }

    async fn pull_node_id(&self, pr: Number) -> Result<String> {
        #[derive(Deserialize)]
        struct Node {
            node_id: String,
        }
        let node: Node = self
            .rest(
                Method::GET,
                &self.repo_path(&format!("/pulls/{}", pr.0)),
                None,
            )
            .await?;
        Ok(node.node_id)
    }

    /// The page GitHub answers at `url`, read again only when it changed:
    /// GitHub answers 304 to the `ETag` of the page `pages` keeps for `url`
    /// (<https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#use-conditional-requests-if-appropriate>),
    /// and `pages` then keeps the page it answered.
    async fn kept_page(&self, url: &str, pages: &KeptPages) -> Result<KeptPage> {
        let kept = pages.kept(url);
        let request = format!("GET {url}");
        let answer = self
            .answer_retried_to(&request, || {
                let sent = self.request(Method::GET, url, None);
                match kept.as_ref().and_then(|kept| kept.etag.as_deref()) {
                    Some(etag) => sent.header("If-None-Match", etag),
                    None => sent,
                }
            })
            .await?;
        let page = match (answer.status, kept) {
            (StatusCode::NOT_MODIFIED, Some(kept)) => kept,
            (status, _) if status.is_success() => KeptPage {
                etag: header(&answer.headers, "etag"),
                next: header(&answer.headers, "link").and_then(|link| next_link(&link)),
                body: answer.body,
            },
            _ => return Err(answer.refusal().into()),
        };
        pages.keep(url, page.clone());
        Ok(page)
    }

    /// GitHub's answers about the checks on `commit`, each as
    /// [`GitHub::check_answer`] gives it. The workflow runs are read once
    /// the check runs have been, so that the workflow run of each check run
    /// read is among them: GitHub Actions adds a job's check run to the
    /// check suite of a workflow run it has already made
    /// (<https://docs.github.com/en/rest/guides/using-the-rest-api-to-interact-with-checks#about-check-suites>).
    async fn check_answers(&self, commit: &git::CommitId) -> Result<CheckAnswered> {
        let ((check_runs, workflow_runs), status) = tokio::try_join!(
            async {
                let check_runs = self.check_answer(commit, CheckResource::CheckRuns).await?;
                let workflow_runs = self
                    .check_answer(commit, CheckResource::WorkflowRuns)
                    .await?;
                Ok::<_, anyhow::Error>((check_runs, workflow_runs))
            },
            self.check_answer(commit, CheckResource::Status),
        )?;
        Ok(CheckAnswered {
            check_runs,
            status,
            workflow_runs,
        })
    }

    /// GitHub's answer `resource` about `commit`, with the items of its list
    /// on every page joined: the first page's answer, listing them all.
    /// Each page is read as [`GitHub::kept_page`] reads it, following each
    /// page's link to the next.
    async fn check_answer(&self, commit: &git::CommitId, resource: CheckResource) -> Result<Value> {
        let list = resource.list();
        let path = resource.path(commit);
        let separator = if path.contains('?') { '&' } else { '?' };
        let first = self.repo_path(&format!("/{path}{separator}per_page=100"));
        let mut answer: Option<Value> = None;
        let mut items = vec![];
        let mut url = Some(first);
        while let Some(at) = url {
            let page = self.kept_page(&at, &self.checks_read).await?;
            let mut body: Value =
                serde_json::from_str(&page.body).with_context(|| format!("decoding GET {at}"))?;
            match body.get_mut(list).map(Value::take) {
                Some(Value::Array(listed)) => items.extend(listed),
                _ => bail!("GET {at} gives no list of {list}"),
            }
            answer.get_or_insert(body);
            url = page.next;
        }
        let mut answer = answer.context("a read of a commit's checks reads a page")?;
        answer[list] = Value::Array(items);
        Ok(answer)
    }

    /// Every run GitHub lists as created within `window`, with the URL of
    /// each page read. A range GitHub counts more than [`RUNS_LISTED_AT_MOST`]
    /// runs in is read in halves.
    async fn runs_created(
        &self,
        window: Created,
    ) -> Result<(Vec<RestWorkflowRun>, BTreeSet<String>)> {
        let now = self.clock.now();
        let mut ranges = vec![window];
        let mut runs = vec![];
        let mut read = BTreeSet::new();
        while let Some(range) = ranges.pop() {
            let query: String = form_urlencoded::Serializer::new(String::new())
                .append_pair("created", &range.query())
                .append_pair("per_page", &RUNS_PER_PAGE.to_string())
                .finish();
            let mut url = Some(self.repo_path(&format!("/actions/runs?{query}")));
            let mut first = true;
            while let Some(at) = url {
                let page = self.kept_page(&at, &self.runs_listed).await?;
                let listed: RunsListing = serde_json::from_str(&page.body)
                    .with_context(|| format!("decoding GET {at}"))?;
                read.insert(at);
                if first && listed.total_count > RUNS_LISTED_AT_MOST {
                    if let Some((earlier, later)) = range.halves(now) {
                        ranges.extend([earlier, later]);
                        break;
                    }
                    tracing::warn!(
                        created = range.query(),
                        runs = listed.total_count,
                        "GitHub lists only {RUNS_LISTED_AT_MOST} of the runs created in a second"
                    );
                }
                first = false;
                runs.extend(listed.workflow_runs);
                url = page.next;
            }
        }
        Ok((runs, read))
    }

    /// Attempt `id` of `run`, if it has completed: `None` too when GitHub no
    /// longer has it, as after the run is deleted.
    async fn earlier_attempt(
        &self,
        run: &RestWorkflowRun,
        id: AttemptId,
    ) -> Result<Option<CompletedAttempt>> {
        let path = format!("actions/runs/{}/attempts/{}", id.run, id.attempt);
        let Some(attempt) = self.found(&path).await? else {
            return Ok(None);
        };
        let attempt: RestWorkflowRun = serde_json::from_value(attempt)
            .with_context(|| format!("decoding GET {}", self.repo_path(&format!("/{path}"))))?;
        Ok(attempt.completed(run))
    }
}

/// How the message of GitHub's refusal of a feature for the repository's plan
/// begins, such as "Upgrade to GitHub Pro or make this repository public to
/// enable this feature.": GitHub documents no other mark of it.
const PLAN_REFUSAL: &str = "Upgrade to GitHub";

/// Whether GitHub's `message` refuses a feature for the repository's plan.
fn refused_for_the_plan(message: &str) -> bool {
    message.starts_with(PLAN_REFUSAL)
}

/// What the rulesets on a branch require that GitHub does not always report
/// elsewhere.
#[derive(Debug, Default, PartialEq)]
struct BranchRules {
    /// Reported or not.
    checks: Vec<String>,
    code_owner_review: bool,
}

impl BranchRules {
    fn from_rules(rules: &[Value]) -> Self {
        let of_kind = |kind: &'static str| {
            rules
                .iter()
                .filter(move |r| r["type"] == kind)
                .map(|r| &r["parameters"])
        };
        BranchRules {
            checks: of_kind("required_status_checks")
                .filter_map(|p| p["required_status_checks"].as_array())
                .flatten()
                .filter_map(|c| c["context"].as_str().map(String::from))
                .collect(),
            code_owner_review: of_kind("pull_request")
                .any(|p| p["require_code_owner_review"] == json!(true)),
        }
    }
}

/// The most runs GitHub lists for one filter
/// (<https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-repository>).
const RUNS_LISTED_AT_MOST: u64 = 1000;

/// How many runs a page of a listing of them holds, the most GitHub gives.
const RUNS_PER_PAGE: u64 = 100;

/// A page as GitHub answered it at a URL, with its `ETag`, if GitHub gave
/// one, and the URL of the next page.
#[derive(Clone)]
struct KeptPage {
    etag: Option<String>,
    body: String,
    next: Option<String>,
}

/// GitHub's answers about the checks on one commit, each with the items of
/// its list on every page joined.
struct CheckAnswered {
    check_runs: Value,
    status: Value,
    workflow_runs: Value,
}

/// The most pages a [`KeptPages`] keeps.
const PAGES_KEPT_AT_MOST: usize = 256;

/// The page last answered at each URL read, of the
/// [`PAGES_KEPT_AT_MOST`] URLs read last.
#[derive(Default)]
struct KeptPages(std::sync::Mutex<KeptByUrl>);

#[derive(Default)]
struct KeptByUrl {
    /// Each page, with the number of pages kept before it.
    pages: BTreeMap<String, (u64, KeptPage)>,
    /// How many pages have been kept.
    keeps: u64,
}

impl KeptPages {
    fn pages(&self) -> std::sync::MutexGuard<'_, KeptByUrl> {
        self.0.lock().expect("the pages kept are readable")
    }

    fn kept(&self, url: &str) -> Option<KeptPage> {
        self.pages().pages.get(url).map(|(_, page)| page.clone())
    }

    /// Keeps `page` for `url`, forgetting the page kept longest ago when
    /// it keeps too many.
    fn keep(&self, url: &str, page: KeptPage) {
        let mut kept = self.pages();
        let order = kept.keeps;
        kept.keeps += 1;
        kept.pages.insert(url.to_string(), (order, page));
        if kept.pages.len() > PAGES_KEPT_AT_MOST {
            let oldest = kept
                .pages
                .iter()
                .min_by_key(|(_, (kept_at, _))| *kept_at)
                .map(|(kept_url, _)| kept_url.clone());
            if let Some(oldest) = oldest {
                kept.pages.remove(&oldest);
            }
        }
    }

    /// Forgets every page but those of `urls`.
    fn keep_only(&self, urls: &BTreeSet<String>) {
        self.pages().pages.retain(|url, _| urls.contains(url));
    }
}

/// A range of the times GitHub created runs at, as its `created` filter
/// takes it
/// (<https://docs.github.com/en/search-github/getting-started-with-searching-on-github/understanding-the-search-syntax#query-for-dates>).
#[derive(Clone, Copy, Debug)]
struct Created {
    /// The first time in it, a whole second.
    from: Timestamp,
    /// The last time in it, inclusive and a whole second; none for every
    /// time from `from` on.
    to: Option<Timestamp>,
}

impl Created {
    fn query(self) -> String {
        match self.to {
            None => format!(">={}", query_time(self.from)),
            Some(to) => format!("{}..{}", query_time(self.from), query_time(to)),
        }
    }

    /// The range split in two at a time after `from`, taking `now` as the
    /// end of a range with none: at the hour of its middle when that is
    /// after `from`, and else at its middle. None for a range of one second.
    fn halves(self, now: Timestamp) -> Option<(Created, Created)> {
        use chrono::DurationRound as _;
        let second = chrono::TimeDelta::seconds(1);
        let end = self.to.unwrap_or(now);
        if end - self.from < second {
            return None;
        }
        let middle = (self.from + (end - self.from) / 2)
            .duration_trunc(second)
            .ok()?;
        let middle = Some(hour_of(middle))
            .filter(|hour| *hour > self.from)
            .unwrap_or(middle)
            .max(self.from + second);
        Some((
            Created {
                from: self.from,
                to: Some(middle - second),
            },
            Created {
                from: middle,
                to: self.to,
            },
        ))
    }
}

/// <https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-repository>
#[derive(Deserialize)]
struct RunsListing {
    total_count: u64,
    workflow_runs: Vec<RestWorkflowRun>,
}

/// A run at its latest attempt, or one of its attempts
/// (<https://docs.github.com/en/rest/actions/workflow-runs#get-a-workflow-run-attempt>).
#[derive(Deserialize)]
struct RestWorkflowRun {
    id: WorkflowRunId,
    name: Option<String>,
    run_attempt: std::num::NonZeroU32,
    status: Option<RunStatus>,
    conclusion: Option<AttemptConclusion>,
    /// When GitHub created the run, for the run; when it created the
    /// attempt, for an attempt.
    created_at: Timestamp,
    updated_at: Timestamp,
    head_branch: Option<String>,
    head_sha: String,
    /// The repository the run is of.
    repository: RestRepository,
    /// The repository of the commit it ran on: another for a fork's.
    head_repository: Option<RestRepository>,
    /// Who caused this attempt.
    triggering_actor: Option<RestUser>,
    /// Who caused the first attempt.
    actor: Option<RestUser>,
    /// The pull requests whose head the run ran on, those of other
    /// repositories among them.
    #[serde(default)]
    pull_requests: Vec<RestRunPull>,
}

/// A pull request that GitHub links to a workflow run
/// (<https://docs.github.com/en/rest/actions/workflow-runs#get-a-workflow-run>).
#[derive(Deserialize)]
struct RestRunPull {
    number: u64,
    base: RestRunPullBase,
}

#[derive(Deserialize)]
struct RestRunPullBase {
    repo: RestRepositoryId,
}

#[derive(Deserialize)]
struct RestRepositoryId {
    id: u64,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum RunStatus {
    Completed,
    #[serde(other)]
    NotCompleted,
}

#[derive(Deserialize, PartialEq)]
struct RestRepository {
    id: u64,
    full_name: String,
}

impl RestWorkflowRun {
    fn id(&self) -> AttemptId {
        AttemptId {
            run: self.id,
            attempt: self.run_attempt,
        }
    }

    /// The ids of the attempts before this one, leaving out those `known`.
    fn earlier(&self, known: &BTreeSet<AttemptId>) -> Vec<AttemptId> {
        (1..self.run_attempt.get())
            .filter_map(std::num::NonZeroU32::new)
            .map(|attempt| AttemptId {
                run: self.id,
                attempt,
            })
            .filter(|id| !known.contains(id))
            .collect()
    }

    /// This attempt of `run`, as listed, if it has completed.
    fn completed(&self, run: &RestWorkflowRun) -> Option<CompletedAttempt> {
        if self.status != Some(RunStatus::Completed) {
            return None;
        }
        let id = self.id();
        let ours = self.head_repository.as_ref() == Some(&self.repository);
        Some(CompletedAttempt {
            id,
            workflow: run.name.clone().unwrap_or_default(),
            run_created_at: run.created_at,
            completed_at: self.updated_at,
            conclusion: self.conclusion.clone()?,
            branch: self.head_branch.clone().filter(|_| ours),
            commit: self.head_sha.clone(),
            link: format!(
                "https://github.com/{}/actions/runs/{}/attempts/{}",
                self.repository.full_name, id.run, id.attempt
            ),
            actor: Login::new(
                self.triggering_actor
                    .as_ref()
                    .or(self.actor.as_ref())
                    .map_or(linewright_core::store::events::GHOST, |actor| {
                        actor.login.as_str()
                    }),
            ),
            pulls: run
                .pull_requests
                .iter()
                .filter(|pull| pull.base.repo.id == run.repository.id)
                .map(|pull| Number(pull.number))
                .collect(),
        })
    }
}

/// The latest attempt of each of `runs`, which may list a run twice as a
/// new run shifts the pages read.
fn latest_attempts(runs: Vec<RestWorkflowRun>) -> Vec<RestWorkflowRun> {
    let mut latest: BTreeMap<WorkflowRunId, RestWorkflowRun> = BTreeMap::new();
    for run in runs {
        if latest
            .get(&run.id)
            .is_none_or(|kept| kept.run_attempt < run.run_attempt)
        {
            latest.insert(run.id, run);
        }
    }
    latest.into_values().collect()
}

/// The value of the header `name`, if it is text.
fn header(headers: &reqwest::header::HeaderMap, name: &str) -> Option<String> {
    Some(headers.get(name)?.to_str().ok()?.to_string())
}

#[derive(Deserialize)]
struct RestUser {
    login: String,
}

#[derive(Deserialize)]
struct GqlResponse<T> {
    data: Option<T>,
    #[serde(default)]
    errors: Vec<Value>,
}

/// An object as `files_query` reads it: an object that is not a blob, such
/// as a directory, has none of its fields.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlObject {
    text: Option<String>,
    #[serde(default)]
    is_binary: Option<bool>,
    #[serde(default)]
    is_truncated: Option<bool>,
}

impl GqlObject {
    /// The file this object is, or `None` when it is not a blob.
    fn blob(self) -> Option<Blob> {
        match self {
            GqlObject {
                is_truncated: Some(true),
                ..
            } => Some(Blob::TooLarge),
            GqlObject {
                is_binary: Some(true),
                ..
            } => Some(Blob::Binary),
            GqlObject {
                text: Some(text), ..
            } => Some(Blob::Text(text)),
            GqlObject {
                is_binary: Some(false),
                ..
            } => Some(Blob::TooLarge),
            GqlObject { .. } => None,
        }
    }
}

const BLOB_FIELDS: &str = "... on Blob { text isBinary isTruncated }";

/// The query that reads the files of `paths` at the head of `branch` at
/// once, the one at `paths[i]` under the alias `fi`, and its variables.
fn files_query(owner: &str, name: &str, branch: &str, paths: &[String]) -> (String, Value) {
    let aliases: Vec<String> = (0..paths.len()).map(|i| format!("f{i}")).collect();
    let declared: String = aliases
        .iter()
        .map(|alias| format!(", ${alias}: String!"))
        .collect();
    let objects: String = aliases
        .iter()
        .map(|alias| format!("\n    {alias}: object(expression: ${alias}) {{ {BLOB_FIELDS} }}"))
        .collect();
    let query = format!(
        "query($owner: String!, $name: String!{declared}) {{\n  repository(owner: $owner, name: $name) {{{objects}\n  }}\n}}"
    );
    let mut variables = json!({"owner": owner, "name": name});
    for (alias, path) in aliases.iter().zip(paths) {
        variables[alias] = json!(format!("{branch}:{path}"));
    }
    (query, variables)
}

/// The files `files_query` read for `paths`, by path.
fn files_read(
    mut objects: BTreeMap<String, Option<GqlObject>>,
    paths: &[String],
) -> BTreeMap<String, Blob> {
    paths
        .iter()
        .enumerate()
        .filter_map(|(i, path)| {
            let blob = objects.remove(&format!("f{i}")).flatten()?.blob()?;
            Some((path.clone(), blob))
        })
        .collect()
}

#[derive(Deserialize)]
struct RepoData<T> {
    repository: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    page_info: PageInfo,
    nodes: Vec<T>,
}

#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Vec<T>,
}

/// What tells among which pull requests a snapshot holds an open one.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlPullSigns {
    author: Option<Actor>,
    assignees: Nodes<LoginNode>,
    timeline_items: Nodes<GqlEvent>,
}

impl GqlPullSigns {
    /// Among which pull requests the snapshot holds it ([`PullSigns::held`]).
    fn held(self, linewright: &Login) -> Option<PullHeld> {
        PullSigns {
            author: &login(self.author),
            assignees: &logins(self.assignees),
            events: &events(self.timeline_items.nodes),
        }
        .held(linewright)
    }
}

/// What tells whether to read a pull request in full among the people's
/// ([`Store::peoples_pull`]): its [`GqlPullSigns`], with its state and the
/// issues it closes. Its three connections cost 1 point.
const PEOPLES_PULL_FIELDS: &str = concat!(
    "fragment PeoplesPullFields on PullRequest {
  number state author { __typename login }
  assignees(first: 20) { nodes { login } }
  ",
    closes_field!(),
    "
  ",
    work_timeline!(),
    "
}"
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlPeoplesPull {
    state: GqlPullState,
    closing_issues_references: Option<Nodes<NumberNode>>,
    #[serde(flatten)]
    signs: GqlPullSigns,
}

impl GqlPeoplesPull {
    /// The issues it closes while it is open, and whether to read it in
    /// full: while it is open, among the people's pull requests.
    fn read(self, linewright: &Login) -> (Vec<Number>, bool) {
        if self.state != GqlPullState::Open {
            return (vec![], false);
        }
        let peoples = self.signs.held(linewright) == Some(PullHeld::Peoples);
        (closes(self.closing_issues_references), peoples)
    }
}

#[derive(Clone, Deserialize)]
struct Actor {
    #[serde(rename = "__typename")]
    typename: String,
    login: String,
}

/// The path, under the repository, of every entry under `dir` at the head of
/// `branch` (<https://docs.github.com/en/rest/git/trees#get-a-tree>), the
/// tree named in git's `<rev>:<path>` form.
fn tree_path(branch: &str, dir: &str) -> String {
    format!(
        "/git/trees/{}?recursive=1",
        percent_encode(&format!("{branch}:{dir}"))
    )
}

#[derive(Deserialize)]
struct GitTree {
    tree: Vec<GitTreeEntry>,
    truncated: bool,
}

#[derive(Deserialize)]
struct GitTreeEntry {
    path: String,
    #[serde(rename = "type")]
    kind: TreeEntryKind,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum TreeEntryKind {
    Blob,
    /// A tree or a submodule's commit.
    #[serde(other)]
    Other,
}

/// The path of each file in `tree`. A truncated tree is an error, not a
/// partial list.
fn files_listed(tree: GitTree) -> Result<Vec<String>> {
    if tree.truncated {
        bail!("the tree is too large for GitHub to list whole");
    }
    Ok(tree
        .tree
        .into_iter()
        .filter(|e| e.kind == TreeEntryKind::Blob)
        .map(|e| e.path)
        .collect())
}

/// A branch GitHub does not have is deleted already; GitHub answers 422 for
/// it, as it does for a branch it refuses to delete
/// (<https://docs.github.com/en/rest/git/refs#delete-a-reference>).
fn branch_deleted(branch: &str, answer: Answer) -> Result<()> {
    #[derive(Deserialize)]
    struct Error {
        message: String,
    }
    let missing = || {
        serde_json::from_str::<Error>(&answer.body)
            .is_ok_and(|e| e.message == "Reference does not exist")
    };
    if answer.status.is_success()
        || (answer.status == StatusCode::UNPROCESSABLE_ENTITY && missing())
    {
        Ok(())
    } else {
        Err(answer.refusal_in(format!("deleting branch {branch}")))
    }
}

/// `text` as one segment of a URL's path or a query value.
fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The path, under the repository, of the label `name`
/// (<https://docs.github.com/en/rest/issues/labels>).
fn label_path(name: &str) -> String {
    format!("/labels/{}", percent_encode(name))
}

/// The method, path under the repository and body of the request that sets
/// the description of the label `name`
/// (<https://docs.github.com/en/rest/issues/labels#update-a-label>).
fn describe_label_request(name: &str, description: &str) -> (Method, String, Value) {
    (
        Method::PATCH,
        label_path(name),
        json!({"description": description}),
    )
}

/// A login as REST spells it: GraphQL leaves the `[bot]` suffix off bots.
fn login(actor: Option<Actor>) -> Login {
    match actor {
        Some(actor) if actor.typename == "Bot" => Login::new(format!("{}[bot]", actor.login)),
        Some(actor) => Login::new(actor.login),
        None => Login::new("ghost"),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlComment {
    author: Option<Actor>,
    body: String,
    created_at: Timestamp,
}

impl From<GqlComment> for Comment {
    fn from(c: GqlComment) -> Comment {
        Comment {
            author: login(c.author),
            body: c.body,
            created_at: c.created_at,
        }
    }
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

/// A label as GitHub's REST API returns it
/// (<https://docs.github.com/en/rest/issues/labels>).
#[derive(Clone, Deserialize)]
struct RestLabel {
    name: String,
    description: Option<String>,
}

impl From<RestLabel> for label::RepoLabel {
    fn from(label: RestLabel) -> label::RepoLabel {
        label::RepoLabel {
            name: label.name,
            description: label.description,
        }
    }
}

/// Every item of a REST listing GitHub pages by `per_page` and `page`
/// (<https://docs.github.com/en/rest/using-the-rest-api/using-pagination-in-the-rest-api>),
/// fetching `page(n)` from the first page until one comes back short.
async fn every_page<T, F, Fut>(per_page: usize, mut page: F) -> Result<Vec<T>>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = Result<Vec<T>>>,
{
    let mut items = vec![];
    for n in 1.. {
        let got = page(n).await?;
        let done = got.len() < per_page;
        items.extend(got);
        if done {
            break;
        }
    }
    Ok(items)
}

#[derive(Deserialize)]
struct LoginNode {
    login: String,
}

#[derive(Deserialize)]
struct LinkedNode {
    number: u64,
    state: String,
}

fn linked(nodes: Option<Nodes<LinkedNode>>) -> Vec<Linked> {
    nodes
        .map(|n| n.nodes)
        .unwrap_or_default()
        .into_iter()
        .map(|node| linked_of(&node))
        .collect()
}

fn linked_of(node: &LinkedNode) -> Linked {
    Linked {
        number: Number(node.number),
        open: node.state == "OPEN",
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubIssueNode {
    #[serde(flatten)]
    linked: LinkedNode,
    author: Option<Actor>,
    closed_at: Option<Timestamp>,
}

/// The sub-issues of `nodes`, each with who last added it among `adds`, the
/// additions their parent's timeline holds: none where it holds none.
fn sub_issues(
    nodes: Option<Nodes<SubIssueNode>>,
    adds: Option<Nodes<GqlSubIssueAdded>>,
) -> Vec<SubIssue> {
    let nodes = nodes.map(|n| n.nodes).unwrap_or_default();
    let adds = adds.map(|a| a.nodes).unwrap_or_default();
    nodes
        .into_iter()
        .map(|n| SubIssue {
            number: Number(n.linked.number),
            author: login(n.author),
            added_by: added_by(&adds, n.linked.number),
            state: if linked_of(&n.linked).open {
                SubIssueState::Open
            } else {
                SubIssueState::Closed { at: n.closed_at }
            },
        })
        .collect()
}

/// Who last added sub-issue #`number` among `adds`, oldest first.
fn added_by(adds: &[GqlSubIssueAdded], number: u64) -> Option<Login> {
    adds.iter()
        .rev()
        .find(|add| add.sub_issue.as_ref().is_some_and(|s| s.number == number))
        .map(|add| login(add.actor.clone()))
}

#[derive(Deserialize)]
struct LinkedIssueNode {
    number: u64,
    title: String,
    body: String,
    author: Option<Actor>,
}

impl LinkedIssueNode {
    fn number_and_filed(self, linewright: &Login) -> (Number, Option<Filed>) {
        let filed = Filed::read(&login(self.author), &self.title, &self.body, linewright);
        (Number(self.number), filed)
    }

    fn into_parent(self, linewright: &Login) -> Parent {
        let (number, filed) = self.number_and_filed(linewright);
        Parent::new(number, filed)
    }
}

const CROSS_REFERENCES_FIELD: &str =
    "timelineItems(last: 100, itemTypes: [CROSS_REFERENCED_EVENT]) {
    nodes {
      ... on CrossReferencedEvent {
        isCrossRepository
        source { __typename ... on Issue { number title body author { __typename login } } }
      }
    }
  }";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CrossReference {
    is_cross_repository: bool,
    source: ReferenceSource,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum ReferenceSource {
    Issue(LinkedIssueNode),
    PullRequest,
}

fn spec_change_issues_among(
    references: Nodes<CrossReference>,
    spec_change: Number,
    linewright: &Login,
) -> Vec<Number> {
    references
        .nodes
        .into_iter()
        .filter(|reference| !reference.is_cross_repository)
        .filter_map(|reference| match reference.source {
            ReferenceSource::Issue(issue) => Some(issue.number_and_filed(linewright)),
            ReferenceSource::PullRequest => None,
        })
        .filter(|(_, filed)| filed.and_then(Filed::spec_change) == Some(spec_change))
        .map(|(number, _)| number)
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlLabeling {
    created_at: Timestamp,
    actor: Option<Actor>,
    label: Name,
}

/// An issue's or pull request's labelings, assignments and reopenings, and
/// with `unlabelings` its unlabelings too, or with `comments` its comments
/// too, read as [`GqlEvent`]s.
macro_rules! assignment_timeline {
    (comments) => {
        assignment_timeline!(@ ", ISSUE_COMMENT",
            "
      ",
            comment_fields!(),
        )
    };
    (unlabelings) => {
        assignment_timeline!(@ ", UNLABELED_EVENT",
            "
      ... on UnlabeledEvent { ",
            labeling_fields!(),
            " }",
        )
    };
    (@ $types:literal, $($fragments:tt)*) => {
        concat!(
            "timelineItems(last: 100, itemTypes: [LABELED_EVENT, ASSIGNED_EVENT, UNASSIGNED_EVENT, REOPENED_EVENT",
            $types,
            "]) {
    nodes {
      __typename
      ... on LabeledEvent { ",
            labeling_fields!(),
            " }",
            $($fragments)*
            "
      ... on ReopenedEvent { createdAt }
      ",
            assignment_fields!(),
            "
    }
  }"
        )
    };
}

/// A GraphQL fragment: its name, and the text that defines it.
#[derive(Clone, Copy)]
struct Fragment {
    name: &'static str,
    text: &'static str,
}

// `orderByState` lists the open pull requests that close an issue before the
// closed and merged ones:
// <https://docs.github.com/en/graphql/reference/objects#issue>
const ISSUE_FIELDS: Fragment = Fragment {
    name: "IssueFields",
    text: concat!(
        "fragment IssueFields on Issue {
  number title body createdAt updatedAt state
  author { __typename login }
  labels(first: 50) { nodes { name } }
  assignees(first: 20) { nodes { login } }
  comments(last: 100) { nodes { author { __typename login } body createdAt } }
  subIssues(first: 100) { nodes { number state closedAt author { __typename login } } }
  parent { number title body author { __typename login } }
  blockedBy(first: 50) { nodes { number state } }
  closedByPullRequestsReferences(first: 20, includeClosedPrs: true, orderByState: true) { nodes { number state isDraft mergedAt closedAt updatedAt baseRefName author { __typename login } } }
  ",
    assignment_timeline!(unlabelings),
    "
  ",
    sub_issue_adds!(),
    "
}"
    ),
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlIssue {
    number: u64,
    title: String,
    body: String,
    created_at: Timestamp,
    updated_at: Timestamp,
    state: IssueState,
    author: Option<Actor>,
    labels: Nodes<Name>,
    assignees: Nodes<LoginNode>,
    comments: Nodes<GqlComment>,
    sub_issues: Option<Nodes<SubIssueNode>>,
    parent: Option<LinkedIssueNode>,
    blocked_by: Option<Nodes<LinkedNode>>,
    closed_by_pull_requests_references: Option<Nodes<GqlClosingPull>>,
    timeline_items: Nodes<GqlEvent>,
    /// `None` in a payload recorded before Linewright read it.
    #[serde(default)]
    sub_issue_adds: Option<Nodes<GqlSubIssueAdded>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlClosingPull {
    number: u64,
    state: String,
    #[serde(default)]
    is_draft: bool,
    merged_at: Option<Timestamp>,
    closed_at: Option<Timestamp>,
    updated_at: Timestamp,
    /// Empty, as not known, in a payload recorded before Linewright read it.
    #[serde(default)]
    base_ref_name: String,
    author: Option<Actor>,
}

/// What a closed issue carries, with the closer of its
/// latest closing: the pull request whose merge closed it, a commit, or none
/// when a person closed it
/// (<https://docs.github.com/en/graphql/reference/objects#closedevent>).
/// With its assignees, labelings, assignments, comments and the pull
/// requests closing it, which tell whether Linewright worked it, its
/// reopenings, which with those pull requests' merges tell when it entered
/// Done, and who added its sub-issues. Fifteen issues with the seven
/// connections each cost 106 requests, which rounds to 1 point
/// (<https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api#calculating-a-rate-limit-score-before-running-the-call>).
const CLOSED_ISSUE_FIELDS: Fragment = Fragment {
    name: "ClosedIssueFields",
    text: concat!(
        "fragment ClosedIssueFields on Issue {
  number title body closedAt updatedAt stateReason
  author { __typename login }
  labels(first: 50) { nodes { name } }
  assignees(first: 20) { nodes { login } }
  subIssues(first: 100) { nodes { number state closedAt author { __typename login } } }
  parent { number title body author { __typename login } }
  closedByPullRequestsReferences(first: 20, includeClosedPrs: true) { nodes { number state isDraft mergedAt closedAt updatedAt baseRefName author { __typename login } } }
  timelineItems(last: 1, itemTypes: [CLOSED_EVENT]) { nodes { ... on ClosedEvent { closer { __typename ... on PullRequest { number } } } } }
  assignments: timelineItems(last: 100, itemTypes: [LABELED_EVENT, ASSIGNED_EVENT, UNASSIGNED_EVENT, REOPENED_EVENT, ISSUE_COMMENT]) {
    nodes {
      __typename
      ... on LabeledEvent { ",
        labeling_fields!(),
        " }
      ... on ReopenedEvent { createdAt }
      ",
        assignment_fields!(),
        "
      ",
        comment_fields!(),
        "
    }
  }
  ",
        sub_issue_adds!(),
        "
}"
    ),
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlClosedIssue {
    number: u64,
    title: String,
    body: String,
    closed_at: Option<Timestamp>,
    updated_at: Timestamp,
    state_reason: Option<GqlStateReason>,
    author: Option<Actor>,
    labels: Nodes<Name>,
    assignees: Nodes<LoginNode>,
    sub_issues: Option<Nodes<SubIssueNode>>,
    parent: Option<LinkedIssueNode>,
    closed_by_pull_requests_references: Option<Nodes<GqlClosingPull>>,
    timeline_items: Nodes<GqlClosedEvent>,
    assignments: Nodes<GqlEvent>,
    /// As [`GqlIssue::sub_issue_adds`].
    #[serde(default)]
    sub_issue_adds: Option<Nodes<GqlSubIssueAdded>>,
}

#[derive(Deserialize)]
struct GqlClosedEvent {
    closer: Option<GqlCloser>,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum GqlCloser {
    PullRequest {
        number: u64,
    },
    #[serde(other)]
    Other,
}

impl GqlClosedIssue {
    /// `None` when GitHub gives no time it closed.
    fn into_closed(self, linewright: &Login) -> Option<ClosedItem> {
        let closed_at = self.closed_at?;
        let author = login(self.author);
        let merged_by = self
            .timeline_items
            .nodes
            .into_iter()
            .last()
            .and_then(|event| match event.closer? {
                GqlCloser::PullRequest { number } => Some(Number(number)),
                GqlCloser::Other => None,
            });
        Some(ClosedItem {
            number: Number(self.number),
            closed_at,
            updated_at: self.updated_at,
            kind: ClosedKind::Issue {
                parent: self.parent.map(|p| p.into_parent(linewright)),
                facts: ManagedFacts {
                    filed: Filed::read(&author, &self.title, &self.body, linewright),
                    sub_issues: sub_issues(self.sub_issues, self.sub_issue_adds),
                    labels: self.labels.nodes.into_iter().map(|l| l.name).collect(),
                    work: WorkFacts {
                        author: Some(author),
                        assignees: logins(self.assignees),
                        events: events(self.assignments.nodes),
                        closed_by: closing_pulls(self.closed_by_pull_requests_references),
                    },
                },
                merged_by,
                reason: self.state_reason.and_then(GqlStateReason::reason),
            },
            title: self.title,
        })
    }
}

/// A query for the issues or pull requests `numbers`, each read with
/// `fields` under the alias `i` and its number
/// (<https://docs.github.com/en/graphql/guides/using-the-explorer#aliases>).
fn numbered_query(numbers: &[Number], fields: Fragment) -> String {
    let Fragment { name, text } = fields;
    let items: String = numbers
        .iter()
        .map(|Number(n)| format!("i{n}: issueOrPullRequest(number: {n}) {{ ...{name} }} "))
        .collect();
    format!(
        "query($owner: String!, $name: String!) {{
          repository(owner: $owner, name: $name) {{ {items}}}
        }}
        {text}"
    )
}

/// The items `response` to a [`numbered_query`] holds. GitHub resolves a
/// deleted one to null, with an error saying so.
fn found_of_numbered<T>(
    response: GqlResponse<RepoData<BTreeMap<String, Option<T>>>>,
) -> Result<Vec<T>> {
    if !response.errors.iter().all(|e| e["type"] == "NOT_FOUND") {
        return Err(graphql_refused(response.errors));
    }
    let items = response.data.context("GraphQL returned no data")?;
    Ok(items.repository.into_values().flatten().collect())
}

/// <https://docs.github.com/en/graphql/reference/enums#pullrequeststate>
#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GqlPullState {
    Open,
    Closed,
    Merged,
}

/// <https://docs.github.com/en/graphql/reference/enums#issuestatereason>
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GqlStateReason {
    Completed,
    NotPlanned,
    Duplicate,
    /// `REOPENED`, which an open issue carries, or one added since.
    #[serde(other)]
    Other,
}

impl GqlStateReason {
    fn reason(self) -> Option<IssueCloseReason> {
        match self {
            GqlStateReason::Completed => Some(IssueCloseReason::Completed),
            GqlStateReason::NotPlanned => Some(IssueCloseReason::NotPlanned),
            GqlStateReason::Duplicate => Some(IssueCloseReason::Duplicate),
            GqlStateReason::Other => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum GqlEvent {
    #[serde(rename = "LabeledEvent")]
    Labeled(GqlLabeling),
    #[serde(rename = "UnlabeledEvent")]
    Unlabeled(GqlLabeling),
    #[serde(rename = "ReopenedEvent", rename_all = "camelCase")]
    Reopened { created_at: Timestamp },
    #[serde(rename = "IssueComment", rename_all = "camelCase")]
    Commented {
        created_at: Timestamp,
        author: Option<Actor>,
    },
    #[serde(untagged)]
    Assignment(GqlAssignment),
}

/// A sub-issue added to an issue, by `actor`
/// (<https://docs.github.com/en/graphql/reference/objects#subissueaddedevent>).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlSubIssueAdded {
    actor: Option<Actor>,
    /// `None` where the reader may not see the sub-issue.
    sub_issue: Option<SubIssueNumber>,
}

#[derive(Deserialize)]
struct SubIssueNumber {
    number: u64,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum GqlAssignment {
    #[serde(rename = "AssignedEvent")]
    Assigned(GqlAssigned),
    #[serde(rename = "UnassignedEvent")]
    Unassigned(GqlUnassigned),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlAssigned {
    created_at: Timestamp,
    actor: Option<Actor>,
    assignee: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlUnassigned {
    created_at: Timestamp,
    actor: Option<Actor>,
    assignee: Option<Value>,
}

/// `None` for an assignee with no login, such as a team.
fn assignee(value: Option<Value>) -> Option<Login> {
    let actor: Actor = serde_json::from_value(value?).ok()?;
    Some(login(Some(actor)))
}

impl GqlAssignment {
    fn read(self) -> Option<Assignment> {
        Some(match self {
            GqlAssignment::Assigned(e) => Assignment::Assigned {
                assignee: assignee(e.assignee)?,
                actor: login(e.actor),
                at: e.created_at,
            },
            GqlAssignment::Unassigned(e) => Assignment::Unassigned {
                assignee: assignee(e.assignee)?,
                actor: login(e.actor),
                at: e.created_at,
            },
        })
    }
}

/// <https://docs.github.com/en/graphql/reference/enums#issuestate>
#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum IssueState {
    Open,
    Closed,
}

impl GqlIssue {
    fn into_issue(self, linewright: &Login) -> Issue {
        let i = self;
        let author = login(i.author);
        let filed = Filed::read(&author, &i.title, &i.body, linewright);
        let sub_issues = sub_issues(i.sub_issues, i.sub_issue_adds);
        let events = events(i.timeline_items.nodes);
        Issue {
            number: Number(i.number),
            title: i.title,
            body: i.body,
            author,
            open: i.state == IssueState::Open,
            created_at: i.created_at,
            updated_at: i.updated_at,
            labels: i.labels.nodes.into_iter().map(|l| l.name).collect(),
            assignees: logins(i.assignees),
            comments: i.comments.nodes.into_iter().map(Comment::from).collect(),
            blocked_by: linked(i.blocked_by),
            sub_issues,
            parent: i.parent.map(|p| p.into_parent(linewright)),
            events,
            filed,
            closed_by: closing_pulls(i.closed_by_pull_requests_references),
        }
    }
}

fn closing_pulls(nodes: Option<Nodes<GqlClosingPull>>) -> Vec<ClosingPull> {
    nodes
        .map(|n| n.nodes)
        .unwrap_or_default()
        .into_iter()
        .map(|p| ClosingPull {
            number: Number(p.number),
            state: pull_state(&p.state, p.is_draft, p.merged_at, p.closed_at),
            author: login(p.author),
            updated_at: p.updated_at,
            base_ref: p.base_ref_name,
        })
        .collect()
}

fn events(nodes: Vec<GqlEvent>) -> Vec<IssueEvent> {
    nodes
        .into_iter()
        .filter_map(|e| match e {
            GqlEvent::Labeled(labeling) => Some(IssueEvent::Labeled {
                label: labeling.label.name,
                by: labeling.actor.map(|actor| login(Some(actor))),
                at: labeling.created_at,
            }),
            GqlEvent::Unlabeled(labeling) => Some(IssueEvent::Unlabeled {
                label: labeling.label.name,
                at: labeling.created_at,
            }),
            GqlEvent::Reopened { created_at } => Some(IssueEvent::Reopened { at: created_at }),
            GqlEvent::Commented { created_at, author } => Some(IssueEvent::Commented {
                by: login(author),
                at: created_at,
            }),
            GqlEvent::Assignment(assignment) => assignment.read().map(IssueEvent::Assignment),
        })
        .collect()
}

fn logins(nodes: Nodes<LoginNode>) -> Vec<Login> {
    nodes
        .nodes
        .into_iter()
        .map(|a| Login::new(a.login))
        .collect()
}

fn pull_state(
    state: &str,
    is_draft: bool,
    merged_at: Option<Timestamp>,
    closed_at: Option<Timestamp>,
) -> PullState {
    match (state, merged_at, closed_at) {
        ("MERGED", Some(at), _) => PullState::Merged { at },
        ("CLOSED", _, Some(at)) => PullState::Closed { at },
        _ => PullState::Open { draft: is_draft },
    }
}

const PULL_FIELDS: &str = concat!("fragment PullFields on PullRequest ", pull_fields!());

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlPull {
    number: u64,
    title: String,
    body: String,
    created_at: Timestamp,
    updated_at: Timestamp,
    base_ref_name: String,
    head_ref_name: String,
    head_ref_oid: String,
    /// Whether its head is in another repository, such as a fork; `false`
    /// in a payload recorded before Linewright read it.
    #[serde(default)]
    is_cross_repository: bool,
    is_draft: bool,
    state: String,
    merged_at: Option<Timestamp>,
    closed_at: Option<Timestamp>,
    mergeable: String,
    merge_state_status: String,
    can_be_rebased: bool,
    review_decision: Option<GqlReviewDecision>,
    author: Option<Actor>,
    closing_issues_references: Option<Nodes<NumberNode>>,
    comments: Nodes<GqlComment>,
    reviews: Nodes<GqlReview>,
    review_requests: Nodes<GqlReviewRequest>,
    review_threads: Nodes<GqlThread>,
    status_check_rollup: Option<Rollup>,
    labels: Nodes<Name>,
    assignees: Nodes<LoginNode>,
    timeline_items: Nodes<GqlEvent>,
    /// Empty in a payload recorded before Linewright read them.
    #[serde(default = "no_nodes")]
    open_changes: Nodes<GqlOpenChange>,
}

/// A close or a reopening of a pull request
/// (<https://docs.github.com/en/graphql/reference/objects#closedevent>,
/// <https://docs.github.com/en/graphql/reference/objects#reopenedevent>).
#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum GqlOpenChange {
    #[serde(rename = "ClosedEvent", rename_all = "camelCase")]
    Closed { created_at: Timestamp },
    #[serde(rename = "ReopenedEvent", rename_all = "camelCase")]
    Reopened { created_at: Timestamp },
}

fn undone_closes(changes: Nodes<GqlOpenChange>, state: PullState) -> UndoneCloses {
    let changes = changes.nodes.into_iter().map(|change| match change {
        GqlOpenChange::Closed { created_at } => OpenChange::Closed { at: created_at },
        GqlOpenChange::Reopened { created_at } => OpenChange::Reopened { at: created_at },
    });
    UndoneCloses::of(changes, state)
}

/// <https://docs.github.com/en/graphql/reference/enums#pullrequestreviewdecision>
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum GqlReviewDecision {
    ChangesRequested,
    ReviewRequired,
    Approved,
    /// One added since.
    #[serde(other)]
    Other,
}

impl GqlReviewDecision {
    fn decision(self) -> Option<ReviewDecision> {
        match self {
            GqlReviewDecision::ChangesRequested => Some(ReviewDecision::ChangesRequested),
            GqlReviewDecision::ReviewRequired => Some(ReviewDecision::ReviewRequired),
            GqlReviewDecision::Approved => Some(ReviewDecision::Approved),
            GqlReviewDecision::Other => None,
        }
    }
}

#[derive(Deserialize)]
struct NumberNode {
    number: u64,
}

fn closes(references: Option<Nodes<NumberNode>>) -> Vec<Number> {
    references
        .map(|n| n.nodes.into_iter().map(|n| Number(n.number)).collect())
        .unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlReview {
    author: Option<Actor>,
    state: String,
    body: String,
    submitted_at: Option<Timestamp>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlReviewRequest {
    as_code_owner: bool,
    requested_reviewer: Option<GqlReviewer>,
}

/// A team is not named: its fields need the `read:org` scope, beyond the
/// token's (<https://docs.github.com/en/graphql/reference/objects#team>).
#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum GqlReviewer {
    User {
        login: String,
    },
    Team,
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlThread {
    id: String,
    path: String,
    is_resolved: bool,
    comments: Nodes<GqlComment>,
}

#[derive(Deserialize)]
struct Rollup {
    contexts: Nodes<GqlContext>,
}

/// A check that GitHub's rollup lists, with whether the pull request
/// requires it
/// (<https://docs.github.com/en/graphql/reference/unions#statuscheckrollupcontext>).
#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum GqlContext {
    #[serde(rename_all = "camelCase")]
    CheckRun {
        name: String,
        #[serde(default)]
        is_required: bool,
    },
    #[serde(rename_all = "camelCase")]
    StatusContext {
        context: String,
        #[serde(default)]
        is_required: bool,
    },
}

impl GqlContext {
    fn name(&self) -> &str {
        match self {
            GqlContext::CheckRun { name, .. } => name,
            GqlContext::StatusContext { context, .. } => context,
        }
    }

    fn is_required(&self) -> bool {
        match self {
            GqlContext::CheckRun { is_required, .. }
            | GqlContext::StatusContext { is_required, .. } => *is_required,
        }
    }
}

impl GqlPull {
    /// Whether its pushes are read: while it is open, from a branch of this
    /// repository, whose activity holds the pushes to its own branches
    /// alone, not a fork's.
    fn pushes_readable(&self) -> bool {
        self.state == "OPEN" && !self.is_cross_repository
    }

    /// Whether it merges, while it is an open draft: conflicting where GitHub
    /// says so, unknown while GitHub has not worked out whether it
    /// conflicts, and otherwise a draft, whatever else its merge state says.
    /// None while it is no open draft. GitHub reports a draft's real merge
    /// state, since `DRAFT` is deprecated: "Use PullRequest.isDraft instead"
    /// (<https://docs.github.com/en/graphql/overview/breaking-changes>).
    fn draft_mergeability(&self) -> Option<Mergeability> {
        let state = pull_state(&self.state, self.is_draft, self.merged_at, self.closed_at);
        if !matches!(state, PullState::Open { draft: true }) {
            return None;
        }
        Some(
            match (self.mergeable.as_str(), self.merge_state_status.as_str()) {
                ("CONFLICTING", _) | (_, "DIRTY") => Mergeability::Conflicting,
                ("UNKNOWN", _) => Mergeability::Unknown,
                _ => Mergeability::Draft,
            },
        )
    }

    /// What merging the pull request still requires under `rules`: the code
    /// owners' review where it is requested and GitHub decides a review is
    /// required or `rules` require it, otherwise an approval where GitHub
    /// decides a review is required or changes were requested; and each
    /// required check that has not passed among `checks`.
    fn requirements(&self, rules: &BranchRules, checks: &CommitChecks) -> Vec<Requirement> {
        let mut requires = vec![];
        match (self.review_decision, self.code_owner_review()) {
            (Some(GqlReviewDecision::ReviewRequired), Some(review)) => requires.push(review),
            (_, Some(review)) if rules.code_owner_review => requires.push(review),
            (Some(GqlReviewDecision::ReviewRequired | GqlReviewDecision::ChangesRequested), _) => {
                requires.push(Requirement::Approval);
            }
            _ => {}
        }
        let contexts = self
            .status_check_rollup
            .as_ref()
            .map_or(&[][..], |r| &r.contexts.nodes[..]);
        let mut missing: Vec<String> = contexts
            .iter()
            .filter(|c| c.is_required())
            .map(|c| c.name().to_string())
            .chain(rules.checks.iter().cloned())
            .filter(|name| !checks.passed(name))
            .collect();
        missing.sort();
        missing.dedup();
        requires.extend(missing.into_iter().map(|name| Requirement::Check { name }));
        requires
    }

    /// The code owners' review requested, if any, naming the code owners
    /// only when they are all users.
    fn code_owner_review(&self) -> Option<Requirement> {
        let code_owners: Vec<Option<String>> = self
            .review_requests
            .nodes
            .iter()
            .filter(|r| r.as_code_owner)
            .filter_map(|r| match r.requested_reviewer.as_ref()? {
                GqlReviewer::User { login } => Some(Some(login.clone())),
                GqlReviewer::Team => Some(None),
                GqlReviewer::Other => None,
            })
            .collect();
        if code_owners.is_empty() {
            return None;
        }
        let users: Option<Vec<String>> = code_owners.into_iter().collect();
        Some(Requirement::CodeOwnerReview {
            owners: users.unwrap_or_default(),
        })
    }

    /// It as a [`Pull`], with `pushes`, the rules of its base branch and
    /// the `checks` on its head.
    fn into_pull(self, pushes: Vec<Push>, rules: &BranchRules, checks: CommitChecks) -> Pull {
        let state = pull_state(&self.state, self.is_draft, self.merged_at, self.closed_at);
        let mergeability = self.draft_mergeability().unwrap_or_else(|| {
            match (self.mergeable.as_str(), self.merge_state_status.as_str()) {
                ("CONFLICTING", _) | (_, "DIRTY") => Mergeability::Conflicting,
                (_, "BEHIND") => Mergeability::Behind,
                (_, "BLOCKED") => Mergeability::Blocked {
                    requires: self.requirements(rules, &checks),
                },
                ("UNKNOWN", _) | (_, "UNKNOWN") => Mergeability::Unknown,
                _ => Mergeability::Clean,
            }
        });
        // `canBeRebased` is never null, so it is taken as not computed while
        // whether the pull request merges is not computed either
        // (<https://docs.github.com/en/graphql/reference/objects#pullrequest>).
        let rebaseability = match (self.mergeable.as_str(), self.can_be_rebased) {
            ("UNKNOWN", _) => Rebaseability::Unknown,
            (_, true) => Rebaseability::Rebaseable,
            (_, false) => Rebaseability::NotRebaseable,
        };
        let review_decision = self.review_decision.and_then(GqlReviewDecision::decision);
        let review_requests = requested_users(&self.review_requests.nodes);
        let (mut labelings, mut assignments) = (vec![], vec![]);
        for event in events(self.timeline_items.nodes) {
            match event {
                IssueEvent::Labeled { label, by, at } => {
                    labelings.push(Labeling { label, by, at });
                }
                IssueEvent::Assignment(assignment) => assignments.push(assignment),
                IssueEvent::Unlabeled { .. }
                | IssueEvent::Reopened { .. }
                | IssueEvent::Commented { .. } => {}
            }
        }
        Pull {
            number: Number(self.number),
            title: self.title,
            body: self.body,
            author: login(self.author),
            created_at: self.created_at,
            updated_at: self.updated_at,
            base_ref: self.base_ref_name,
            head_ref: self.head_ref_name,
            head_sha: self.head_ref_oid,
            state,
            undone_closes: undone_closes(self.open_changes, state),
            closes: closes(self.closing_issues_references),
            pushes,
            mergeability,
            rebaseability,
            checks: checks.into_checks(),
            comments: self.comments.nodes.into_iter().map(Comment::from).collect(),
            reviews: self
                .reviews
                .nodes
                .into_iter()
                .filter_map(|r| {
                    Some(Review {
                        author: login(r.author),
                        state: match r.state.as_str() {
                            "APPROVED" => ReviewState::Approved,
                            "CHANGES_REQUESTED" => ReviewState::ChangesRequested,
                            "COMMENTED" => ReviewState::Commented,
                            "DISMISSED" => ReviewState::Dismissed,
                            _ => return None,
                        },
                        body: r.body,
                        submitted_at: r.submitted_at?,
                    })
                })
                .collect(),
            threads: self
                .review_threads
                .nodes
                .into_iter()
                .map(|t| Thread {
                    id: t.id,
                    path: t.path,
                    resolved: t.is_resolved,
                    comments: t.comments.nodes.into_iter().map(Comment::from).collect(),
                })
                .collect(),
            review_decision,
            labels: self.labels.nodes.into_iter().map(|l| l.name).collect(),
            labelings,
            assignees: self
                .assignees
                .nodes
                .into_iter()
                .map(|a| Login::new(a.login))
                .collect(),
            assignments,
            review_requests,
        }
    }
}

/// The users of `requests` a review is requested of by name: a team is
/// left out.
fn requested_users(requests: &[GqlReviewRequest]) -> Vec<Login> {
    requests
        .iter()
        .filter_map(|request| match request.requested_reviewer.as_ref()? {
            GqlReviewer::User { login } => Some(Login::new(login)),
            GqlReviewer::Team | GqlReviewer::Other => None,
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlReviewAuthor {
    author: Option<Actor>,
    /// `None` for a pending review, which only its author sees.
    submitted_at: Option<Timestamp>,
}

/// The authors of the submitted `reviews`, each once, by login.
fn reviewers(reviews: Vec<GqlReviewAuthor>) -> Vec<Login> {
    let reviewers: BTreeSet<Login> = reviews
        .into_iter()
        .filter(|review| review.submitted_at.is_some())
        .map(|review| login(review.author))
        .collect();
    reviewers.into_iter().collect()
}

const MERGED_FIELDS: &str = concat!(
    "fragment MergedFields on PullRequest {
  number title body mergedAt updatedAt baseRefName
  author { __typename login }
  ",
    closes_field!(),
    "
  ",
    open_changes_field!(),
    "
  labels(first: 50) { nodes { name } }
  assignees(first: 20) { nodes { login } }
  files(first: 100) { pageInfo { hasNextPage } nodes { path } }
  ",
    reviewing_fields!(),
    "
  ",
    assignment_timeline!(comments),
    "
}"
);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlMerged {
    number: u64,
    title: String,
    body: String,
    merged_at: Option<Timestamp>,
    updated_at: Timestamp,
    base_ref_name: String,
    author: Option<Actor>,
    labels: Nodes<Name>,
    closing_issues_references: Option<Nodes<NumberNode>>,
    assignees: Nodes<LoginNode>,
    files: Option<FilesPage>,
    timeline_items: Nodes<GqlEvent>,
    /// As [`GqlPull::open_changes`].
    #[serde(default = "no_nodes")]
    open_changes: Nodes<GqlOpenChange>,
    /// Empty in a payload recorded before Linewright read them, as are its
    /// reviews.
    #[serde(default = "no_nodes")]
    review_requests: Nodes<GqlReviewRequest>,
    #[serde(default = "no_nodes")]
    reviews: Nodes<GqlReviewAuthor>,
}

fn no_nodes<T>() -> Nodes<T> {
    Nodes { nodes: vec![] }
}

impl GqlMerged {
    /// When it merged, if a snapshot over `windows` holds it among the pull
    /// requests merged into `base`.
    fn held_merged_at(&self, base: &str, windows: Windows) -> Option<Timestamp> {
        self.merged_at
            .filter(|at| windows.holds_merged(*at, self.updated_at))
            .filter(|_| self.base_ref_name == base)
    }

    fn into_merged(self, merged_at: Timestamp, files: Vec<String>) -> MergedPull {
        MergedPull {
            number: Number(self.number),
            title: self.title,
            body: self.body,
            author: login(self.author),
            merged_at,
            undone_closes: undone_closes(self.open_changes, PullState::Merged { at: merged_at }),
            updated_at: self.updated_at,
            base_ref: self.base_ref_name,
            labels: self.labels.nodes.into_iter().map(|l| l.name).collect(),
            closes: closes(self.closing_issues_references),
            files,
            assignees: logins(self.assignees),
            events: events(self.timeline_items.nodes),
            review_requests: requested_users(&self.review_requests.nodes),
            reviewers: reviewers(self.reviews.nodes),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilesPage {
    page_info: FilesPageInfo,
    nodes: Vec<Path_>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilesPageInfo {
    has_next_page: bool,
}

#[derive(Deserialize)]
struct Path_ {
    path: String,
}

#[async_trait]
impl Store for GitHub {
    /// GitHub answers a token that cannot see a private repository as if
    /// it did not exist (<https://docs.github.com/en/rest/repos/repos#get-a-repository>).
    async fn check_reads(&self, token: &str) -> Result<()> {
        let reader = GitHub {
            token: token.to_string(),
            ..self.clone()
        };
        match reader.rest_ok(Method::GET, &self.repo_path(""), None).await {
            Ok(()) => Ok(()),
            Err(e) => match e.downcast_ref::<ErrorResponse>() {
                Some(response)
                    if response.fault == Fault::Refused
                        && [
                            StatusCode::UNAUTHORIZED,
                            StatusCode::FORBIDDEN,
                            StatusCode::NOT_FOUND,
                        ]
                        .contains(&response.status) =>
                {
                    Err(RequestFailed::refused(format!(
                        "the token cannot read {}/{}: it needs read access to the repository \
                         ({})",
                        self.owner,
                        self.name,
                        response.message()
                    ))
                    .into())
                }
                _ => Err(e),
            },
        }
    }

    async fn record_properties(&self) -> Result<RecordedProperties> {
        let repository: Value = self.rest(Method::GET, &self.repo_path(""), None).await?;
        let account: Value = self.rest(Method::GET, "/user", None).await?;
        let settings: Value = self
            .graphql(
                properties::ISSUE_TYPES_AND_MERGE_METHODS_QUERY,
                json!({"owner": self.owner, "name": self.name}),
            )
            .await?;
        let branch = repository["default_branch"]
            .as_str()
            .context("GitHub gave the repository no default branch")?;
        let rules = match self.rules(branch).await? {
            Some(rules) => Value::Array(rules),
            None => {
                tracing::debug!(branch, "GitHub refuses the branch's rules for the plan");
                Value::Null
            }
        };
        // Classic branch protection is readable by admins only:
        // <https://docs.github.com/en/rest/branches/branch-protection#get-branch-protection>
        let protection = self
            .rest::<Value>(
                Method::GET,
                &self.repo_path(&format!("/branches/{branch}/protection")),
                None,
            )
            .await
            .unwrap_or(Value::Null);
        Ok([
            (Property::Repository, repository),
            (Property::Account, account),
            (Property::IssueTypesAndMergeMethods, settings),
            (Property::Rules, rules),
            (Property::Protection, protection),
        ]
        .into_iter()
        .collect())
    }

    async fn label_exists(&self, name: &str) -> Result<bool> {
        let path = self.repo_path(&label_path(name));
        let answer = self.answer_retried(Method::GET, &path, None).await?;
        match answer.status {
            s if s.is_success() => Ok(true),
            StatusCode::NOT_FOUND => Ok(false),
            _ => Err(answer.refusal_in(format!("looking up label {name}"))),
        }
    }

    async fn labels(&self) -> Result<Vec<label::RepoLabel>> {
        const PER_PAGE: usize = 100;
        let labels: Vec<RestLabel> = every_page(PER_PAGE, |page| async move {
            let path = self.repo_path(&format!("/labels?per_page={PER_PAGE}&page={page}"));
            self.rest(Method::GET, &path, None).await
        })
        .await?;
        Ok(labels.into_iter().map(label::RepoLabel::from).collect())
    }

    async fn create_label(&self, label: &label::Label) -> Result<()> {
        self.rest_ok(
            Method::POST,
            &self.repo_path("/labels"),
            Some(json!({"name": label.name, "description": label.description, "color": "ededed"})),
        )
        .await
    }

    async fn describe_label(&self, name: &str, description: &str) -> Result<()> {
        let (method, path, body) = describe_label_request(name, description);
        self.rest_ok(method, &self.repo_path(&path), Some(body))
            .await
    }

    async fn changes(&self, since: Option<Cursor>, watched: &Watched) -> Result<Changes> {
        self.read_changes(since, watched).await
    }

    async fn open_heads(&self) -> Result<BTreeMap<Number, String>> {
        self.read_open_heads().await
    }

    async fn commits_ci(&self, commits: &BTreeSet<String>) -> Result<Vec<CommitCi>> {
        self.read_commits_ci(commits).await
    }

    async fn open_pulls(&self) -> Result<Vec<ItemRead>> {
        self.read_open_pulls().await
    }

    async fn compare_push(
        &self,
        before: Option<&str>,
        after: &str,
    ) -> Result<linewright_core::store::changes::Compared> {
        self.compare_heads(before, after).await
    }

    async fn item(&self, number: Number) -> Result<Option<ItemRead>> {
        self.read_item(number).await
    }

    async fn pull(&self, number: Number) -> Result<Pull> {
        let pr = self.gql_pull(number).await?;
        self.pull_view(
            pr.with_context(|| format!("there is no pull request {number}"))?,
            &RulesRead::default(),
        )
        .await
    }

    async fn any_item(&self, number: Number) -> Result<Option<AnyItem>> {
        if let Some(issue) = self.gql_issue(number).await? {
            let linewright = self.linewright();
            let open = issue.state == IssueState::Open;
            let issue = issue.into_issue(&linewright);
            if !open {
                let closed: Option<GqlClosedIssue> =
                    self.issue_with(number, CLOSED_ISSUE_FIELDS).await?;
                let closing = closed
                    .and_then(|i| i.into_closed(&linewright))
                    .and_then(|closed| closed.issue_closing());
                if let Some(closing) = closing {
                    return Ok(Some(AnyItem::ClosedIssue {
                        issue: Box::new(issue),
                        closing,
                    }));
                }
            }
            return Ok(Some(AnyItem::issue(issue, &linewright)));
        }
        let Some(pr) = self.gql_pull(number).await? else {
            return Ok(None);
        };
        if pr.state != "MERGED" {
            return Ok(Some(AnyItem::Pull(Box::new(
                self.pull_view(pr, &RulesRead::default()).await?,
            ))));
        }
        let merged = self
            .gql_merged(number)
            .await?
            .with_context(|| format!("there is no pull request {number}"))?;
        let merged_at = merged
            .merged_at
            .with_context(|| format!("GitHub gives merged pull request {number} no merge time"))?;
        Ok(Some(AnyItem::Merged {
            pull: Box::new(self.merged_of(merged, merged_at).await?),
            spec_change_issues: self.spec_change_issues_of(number).await?,
        }))
    }

    async fn linewright_pull(&self, number: Number) -> Result<Option<Pull>> {
        let Some(pr) = self.gql_pull(number).await? else {
            return Ok(None);
        };
        if !self.by_linewright(pr.author.as_ref()) {
            return Ok(None);
        }
        let mut held = pr.state == "OPEN";
        let closes: Vec<u64> = pr
            .closing_issues_references
            .iter()
            .flat_map(|n| &n.nodes)
            .map(|n| n.number)
            .collect();
        for issue in closes {
            if held {
                break;
            }
            let linewright = self.linewright();
            let issue = self.gql_issue(Number(issue)).await?;
            held = issue.is_some_and(|i| holds(&i.into_issue(&linewright), &linewright));
        }
        if !held {
            return Ok(None);
        }
        Ok(Some(self.pull_view(pr, &RulesRead::default()).await?))
    }

    async fn peoples_pull(&self, number: Number) -> Result<PeoplesPullRead> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct One {
            pull_request: GqlPeoplesPull,
        }
        let query = format!(
            "query($owner: String!, $name: String!, $number: Int!) {{
              repository(owner: $owner, name: $name) {{ pullRequest(number: $number) {{ ...PeoplesPullFields }} }}
            }}
            {PEOPLES_PULL_FIELDS}"
        );
        let data: Option<RepoData<One>> = self
            .graphql_found(
                &query,
                json!({"owner": self.owner, "name": self.name, "number": number.0}),
            )
            .await?;
        let Some(pr) = data.map(|d| d.repository.pull_request) else {
            return Ok(PeoplesPullRead::default());
        };
        let (closes, peoples) = pr.read(&self.linewright());
        let pull = if peoples {
            Some(self.pull(number).await?)
        } else {
            None
        };
        Ok(PeoplesPullRead { closes, pull })
    }

    async fn issue(&self, number: Number) -> Result<IssueRead> {
        let Some(issue) = self.gql_issue(number).await? else {
            return Ok(IssueRead::Gone);
        };
        let linewright = self.linewright();
        if issue.state != IssueState::Open {
            let closed: Option<GqlClosedIssue> =
                self.issue_with(number, CLOSED_ISSUE_FIELDS).await?;
            return Ok(
                match closed
                    .and_then(|i| i.into_closed(&linewright))
                    .filter(|closed| closed.candidate(&linewright))
                {
                    Some(closed) => IssueRead::Closed(Box::new(closed)),
                    None => IssueRead::LeftOut { open: false },
                },
            );
        }
        let issue = issue.into_issue(&linewright);
        if !holds(&issue, &linewright) {
            return Ok(IssueRead::LeftOut { open: true });
        }
        let mut pulls = vec![];
        for pr in issue.closed_by.iter().filter(|p| p.author == linewright) {
            pulls.push(self.pull(pr.number).await?);
        }
        Ok(IssueRead::Held {
            issue: Box::new(issue),
            pulls,
        })
    }

    async fn merged_pull(&self, number: Number, windows: Windows) -> Result<Option<MergedPull>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct One {
            default_branch_ref: Name,
            pull_request: GqlMerged,
        }
        let query = format!(
            "query($owner: String!, $name: String!, $number: Int!) {{
              repository(owner: $owner, name: $name) {{
                defaultBranchRef {{ name }}
                pullRequest(number: $number) {{ ...MergedFields }}
              }}
            }}
            {MERGED_FIELDS}"
        );
        let Some(data): Option<RepoData<One>> = self
            .graphql_found(
                &query,
                json!({"owner": self.owner, "name": self.name, "number": number.0}),
            )
            .await?
        else {
            return Ok(None);
        };
        let One {
            default_branch_ref,
            pull_request,
        } = data.repository;
        self.merged_view(pull_request, &default_branch_ref.name, windows)
            .await
    }

    async fn diff(&self, pr: Number, paths: &[String]) -> Result<String> {
        #[derive(Deserialize)]
        struct File {
            filename: String,
            status: String,
            patch: Option<String>,
        }
        let mut diff = String::new();
        for page in 1..=30 {
            let files: Vec<File> = self
                .rest(
                    Method::GET,
                    &self.repo_path(&format!("/pulls/{}/files?per_page=100&page={page}", pr.0)),
                    None,
                )
                .await?;
            let done = files.len() < 100;
            for file in files.into_iter().filter(|f| paths.contains(&f.filename)) {
                let name = &file.filename;
                diff.push_str(&format!(
                    "diff --git a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n"
                ));
                match file.patch {
                    Some(patch) => diff.push_str(&format!("{patch}\n")),
                    None => diff.push_str(&format!(
                        "({} file, patch too large to show)\n",
                        file.status
                    )),
                }
            }
            if done {
                break;
            }
        }
        Ok(diff)
    }

    async fn completed_attempts(
        &self,
        created_since: Timestamp,
        known: &BTreeSet<AttemptId>,
    ) -> Result<Vec<CompletedAttempt>> {
        let window = Created {
            from: hour_of(created_since),
            to: None,
        };
        let (runs, read) = self.runs_created(window).await?;
        self.runs_listed.keep_only(&read);
        let runs = latest_attempts(runs);
        let earlier = try_join_all(runs.iter().flat_map(|run| {
            run.earlier(known)
                .into_iter()
                .map(move |id| self.earlier_attempt(run, id))
        }))
        .await?;
        let latest = runs.iter().filter_map(|run| run.completed(run));
        Ok(earlier.into_iter().flatten().chain(latest).collect())
    }

    async fn read_file(&self, branch: &str, path: &str) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Contents {
            content: String,
            encoding: String,
        }
        let path_segments: Vec<String> = path.split('/').map(percent_encode).collect();
        let resource = self.repo_path(&format!(
            "/contents/{}?ref={}",
            path_segments.join("/"),
            percent_encode(branch)
        ));
        let answer = self.answer_retried(Method::GET, &resource, None).await?;
        let status = answer.status;
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(answer.refusal_in(format!("reading {path} on {branch}")));
        }
        let contents: Contents = serde_json::from_str(&answer.body)
            .with_context(|| format!("reading {path} on {branch}: not a file"))?;
        if contents.encoding != "base64" {
            bail!(
                "reading {path} on {branch}: the file comes as {:?}, not base64",
                contents.encoding
            );
        }
        let encoded: String = contents.content.split_whitespace().collect();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .with_context(|| format!("decoding {path} on {branch}"))?;
        String::from_utf8(bytes)
            .map(Some)
            .with_context(|| format!("{path} on {branch} is not UTF-8"))
    }

    async fn read_files(&self, branch: &str, paths: &[String]) -> Result<BTreeMap<String, Blob>> {
        if paths.is_empty() {
            return Ok(BTreeMap::new());
        }
        let (query, variables) = files_query(&self.owner, &self.name, branch, paths);
        let data: RepoData<BTreeMap<String, Option<GqlObject>>> =
            self.graphql(&query, variables).await?;
        Ok(files_read(data.repository, paths))
    }

    async fn list_files(&self, branch: &str, dir: &str) -> Result<Vec<String>> {
        let resource = self.repo_path(&tree_path(branch, dir));
        let answer = self.answer_retried(Method::GET, &resource, None).await?;
        let status = answer.status;
        // GitHub answers 404 for a branch or path it does not have, and 422
        // for a path that is not a tree:
        // <https://docs.github.com/en/rest/git/trees#get-a-tree>
        if status == StatusCode::NOT_FOUND || status == StatusCode::UNPROCESSABLE_ENTITY {
            return Ok(vec![]);
        }
        if !status.is_success() {
            return Err(answer.refusal_in(format!("listing {dir} on {branch}")));
        }
        let tree = serde_json::from_str(&answer.body)
            .with_context(|| format!("listing {dir} on {branch}: not a tree"))?;
        files_listed(tree).with_context(|| format!("listing {dir} on {branch}"))
    }

    async fn clone_repo(&self, dir: &Path, branch: &str, config: &[(&str, &str)]) -> Result<()> {
        git::clone(&self.clone_url(), dir, branch, config, &self.git_env()).await
    }

    async fn fetch(&self, dir: &Path) -> Result<()> {
        git::fetch(dir, &self.git_env()).await
    }

    async fn fetch_commits(
        &self,
        bare: &Path,
        heads: &BTreeMap<String, git::CommitId>,
    ) -> Result<()> {
        git::fetch_commits(&self.clone_url(), bare, heads, &self.git_env()).await
    }

    async fn push(
        &self,
        dir: &Path,
        commit: &git::CommitId,
        branch: &str,
        mode: PushMode,
    ) -> Result<(), PushError> {
        let refspec = format!("{commit}:refs/heads/{branch}");
        let lease = match &mode {
            PushMode::Replace => "--force".to_string(),
            PushMode::Lease { expected } => {
                format!("--force-with-lease=refs/heads/{branch}:{expected}")
            }
        };
        git::git_with(
            dir,
            &["push", "--quiet", "origin", &refspec, &lease],
            &self.git_env(),
        )
        .await
        .map_err(PushError::from_git)?;
        Ok(())
    }

    async fn attach(
        &self,
        file: &Path,
        name: &str,
        content_type: &str,
    ) -> Result<String, AttachError> {
        let repository_id = self.repository_id().await?;
        let bytes = tokio::fs::read(file)
            .await
            .with_context(|| format!("reading {}", file.display()))?;
        let request = format!("POST {ATTACHMENTS}");
        let answer = retried_once(
            &request,
            &*self.clock,
            || {
                self.answer_to(&request, || {
                    self.attach_request(repository_id, name, content_type, bytes.clone())
                })
            },
            finds_nothing,
        )
        .await?;
        attached(&request, answer)
    }

    async fn heads(&self, branches: &[String]) -> Result<BTreeMap<String, git::CommitId>> {
        #[derive(Deserialize)]
        struct Ref {
            object: RefObject,
        }
        #[derive(Deserialize)]
        struct RefObject {
            sha: String,
        }
        let mut heads = BTreeMap::new();
        for branch in branches {
            // <https://docs.github.com/en/rest/git/refs#get-a-reference>
            let path = format!("git/ref/heads/{}", percent_encode(branch));
            if let Some(found) = self.found(&path).await? {
                let found: Ref = serde_json::from_value(found)
                    .with_context(|| format!("decoding GET {path}"))?;
                heads.insert(
                    branch.clone(),
                    git::CommitId::from(found.object.sha.as_str()),
                );
            }
        }
        Ok(heads)
    }

    async fn delete_branch(&self, branch: &str) -> Result<()> {
        let path = self.repo_path(&format!("/git/refs/heads/{}", percent_encode(branch)));
        let answer = self.answer_retried(Method::DELETE, &path, None).await?;
        branch_deleted(branch, answer)
    }

    async fn add_label(&self, number: Number, label: &str) -> Result<()> {
        self.rest_ok(
            Method::POST,
            &self.repo_path(&format!("/issues/{}/labels", number.0)),
            Some(json!({"labels": [label]})),
        )
        .await
    }

    async fn remove_label(&self, number: Number, label: &str) -> Result<()> {
        let path = self.repo_path(&format!(
            "/issues/{}/labels/{}",
            number.0,
            percent_encode(label)
        ));
        let answer = self.answer_retried(Method::DELETE, &path, None).await?;
        match answer.status {
            s if s.is_success() || s == StatusCode::NOT_FOUND => Ok(()),
            _ => Err(answer.refusal_in(format!("removing {label} from {number}"))),
        }
    }

    /// A pull request is an issue to the assignees API
    /// (<https://docs.github.com/en/rest/issues/assignees>).
    async fn assign(&self, number: Number) -> Result<()> {
        self.rest_ok(
            Method::POST,
            &self.repo_path(&format!("/issues/{}/assignees", number.0)),
            Some(json!({"assignees": [self.viewer.login]})),
        )
        .await
    }

    async fn unassign(&self, number: Number) -> Result<()> {
        self.rest_ok(
            Method::DELETE,
            &self.repo_path(&format!("/issues/{}/assignees", number.0)),
            Some(json!({"assignees": [self.viewer.login]})),
        )
        .await
    }

    async fn assign_people(&self, issue: Number, people: &[Login]) -> Result<Vec<Login>> {
        let mut refused = vec![];
        // GitHub leaves out anyone it cannot assign, without an error, or
        // refuses the whole request as invalid:
        // <https://docs.github.com/en/rest/issues/assignees#add-assignees-to-an-issue>
        for person in people {
            let assigned = match self
                .change_assignees(Method::POST, issue, std::slice::from_ref(person))
                .await
            {
                Ok(assignees) => assignees.contains(person),
                Err(e) => match e.downcast_ref::<ErrorResponse>() {
                    Some(response)
                        if matches!(
                            response.status,
                            StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY
                        ) =>
                    {
                        false
                    }
                    _ => return Err(e),
                },
            };
            if !assigned {
                refused.push(person.clone());
            }
        }
        Ok(refused)
    }

    async fn unassign_people(&self, issue: Number, people: &[Login]) -> Result<()> {
        self.change_assignees(Method::DELETE, issue, people)
            .await
            .map(|_| ())
    }

    async fn comment(&self, number: Number, body: &str) -> Result<CommentId> {
        let path = self.repo_path(&format!("/issues/{}/comments", number.0));
        let since = since_sent(&*self.clock);
        let posted: PostedComment = self
            .make(&path, json!({"body": body}), || async {
                let listed: Vec<ListedComment> = self
                    .rest(
                        Method::GET,
                        &format!("{path}?since={}&per_page=100", query_time(since)),
                        None,
                    )
                    .await?;
                let found = posted_comment(listed, &self.linewright(), body, since);
                Ok(found.map(|CommentId(node_id)| PostedComment { node_id }))
            })
            .await?;
        Ok(CommentId(posted.node_id))
    }

    async fn create_issue(&self, issue: NewIssue) -> Result<Number> {
        let path = self.repo_path("/issues");
        let since = since_sent(&*self.clock);
        let body = json!({"title": issue.title, "body": issue.body, "labels": issue.labels});
        let made: Made = self
            .make(&path, body, || async {
                let listed: Vec<ListedIssue> = self
                    .rest(
                        Method::GET,
                        &format!(
                            "{path}?creator={}&state=all&sort=created&direction=desc&since={}&per_page=100",
                            percent_encode(&self.viewer.login),
                            query_time(since)
                        ),
                        None,
                    )
                    .await?;
                let number = issue_made(listed, &self.linewright(), &issue, since);
                Ok(number.map(|number| Made { number }))
            })
            .await?;
        Ok(made.number)
    }

    async fn edit_body(&self, number: Number, body: &str) -> Result<()> {
        self.rest_ok(
            Method::PATCH,
            &self.repo_path(&format!("/issues/{}", number.0)),
            Some(json!({"body": body})),
        )
        .await
    }

    /// <https://docs.github.com/en/rest/pulls/pulls#update-a-pull-request>
    async fn edit_title(&self, pr: Number, title: &str) -> Result<()> {
        self.rest_ok(
            Method::PATCH,
            &self.repo_path(&format!("/pulls/{}", pr.0)),
            Some(json!({"title": title})),
        )
        .await
    }

    /// <https://docs.github.com/en/rest/issues/issues#update-an-issue>, or,
    /// for a duplicate of a given issue,
    /// <https://docs.github.com/en/graphql/reference/mutations#closeissue>,
    /// whose `duplicateIssueId` names the issue it duplicates.
    async fn close_issue(&self, issue: Number, close_as: CloseAs) -> Result<()> {
        if let Some(of) = close_as.duplicate_of() {
            let duplicate = self.issue_node_id(issue).await?;
            let original = self.issue_node_id(of).await?;
            let _: Value = self
                .graphql(
                    "mutation($duplicate: ID!, $original: ID!) {
                        closeIssue(input: {
                            issueId: $duplicate,
                            stateReason: DUPLICATE,
                            duplicateIssueId: $original
                        }) {
                            issue { id }
                        }
                    }",
                    json!({"duplicate": duplicate, "original": original}),
                )
                .await?;
            return Ok(());
        }
        let reason = match close_as.reason() {
            IssueCloseReason::Completed => "completed",
            IssueCloseReason::NotPlanned => "not_planned",
            IssueCloseReason::Duplicate => "duplicate",
        };
        self.rest_ok(
            Method::PATCH,
            &self.repo_path(&format!("/issues/{}", issue.0)),
            Some(json!({"state": "closed", "state_reason": reason})),
        )
        .await
    }

    /// <https://docs.github.com/en/graphql/reference/mutations#updateissuecomment>
    async fn edit_comment(&self, id: &str, body: &str) -> Result<()> {
        let _: Value = self
            .graphql(
                "mutation($id: ID!, $body: String!) {
                    updateIssueComment(input: {id: $id, body: $body}) { issueComment { id } }
                }",
                json!({"id": id, "body": body}),
            )
            .await?;
        Ok(())
    }

    /// The organization's issue fields
    /// (<https://docs.github.com/en/rest/orgs/issue-fields#list-issue-fields-for-an-organization>),
    /// none for a repository of a person, then the issue's values
    /// (<https://docs.github.com/en/rest/issues/issue-field-values#add-issue-field-values-to-an-issue>).
    async fn set_issue_fields(&self, issue: Number, fields: &[IssueField]) -> Result<()> {
        #[derive(Deserialize)]
        struct Field {
            id: u64,
            name: String,
        }
        let known: Vec<Field> = self.org_issue_fields().await?;
        let mut values = Vec::new();
        for field in fields {
            let Some(found) = known.iter().find(|known| known.name == field.name) else {
                bail!("the repository has no issue field `{}`", field.name);
            };
            values.push(json!({"field_id": found.id, "value": field.value}));
        }
        self.rest_ok(
            Method::POST,
            &self.repo_path(&format!("/issues/{}/issue-field-values", issue.0)),
            Some(json!({"issue_field_values": values})),
        )
        .await
    }

    /// <https://docs.github.com/en/rest/issues/issues#update-an-issue>,
    /// whose `type` is null for none.
    async fn set_issue_type(&self, issue: Number, issue_type: Option<&str>) -> Result<()> {
        self.rest_ok(
            Method::PATCH,
            &self.repo_path(&format!("/issues/{}", issue.0)),
            Some(json!({"type": issue_type})),
        )
        .await
    }

    /// <https://docs.github.com/en/rest/issues/issues#update-an-issue>,
    /// which puts `labels` and `assignees` in place of the issue's.
    async fn update_issue(&self, issue: Number, change: &IssueChange) -> Result<()> {
        let IssueChange {
            title,
            body,
            state,
            labels,
            assignees,
            milestone,
        } = change;
        let mut fields = serde_json::Map::new();
        if let Some(title) = title {
            fields.insert("title".into(), json!(title));
        }
        if let Some(body) = body {
            fields.insert("body".into(), json!(body));
        }
        match state {
            Some(linewright_core::store::json::IssueState::Closed) => {
                fields.insert("state".into(), json!("closed"));
            }
            Some(linewright_core::store::json::IssueState::Open) => {
                fields.insert("state".into(), json!("open"));
            }
            None => {}
        }
        if let Some(labels) = labels {
            fields.insert("labels".into(), json!(labels));
        }
        if let Some(assignees) = assignees {
            fields.insert("assignees".into(), json!(assignees));
        }
        match milestone {
            Some(MilestoneChange::Set(milestone)) => {
                fields.insert("milestone".into(), json!(milestone.0));
            }
            Some(MilestoneChange::Remove) => {
                fields.insert("milestone".into(), Value::Null);
            }
            None => {}
        }
        if fields.is_empty() {
            return Ok(());
        }
        self.rest_ok(
            Method::PATCH,
            &self.repo_path(&format!("/issues/{}", issue.0)),
            Some(Value::Object(fields)),
        )
        .await
    }

    /// <https://docs.github.com/en/graphql/reference/mutations#minimizecomment>,
    /// whose classifier is the reason's name.
    async fn hide_comment(&self, id: &str, reason: HideReason) -> Result<()> {
        let _: Value = self
            .graphql(
                "mutation($id: ID!, $classifier: ReportedContentClassifiers!) {
                    minimizeComment(input: {subjectId: $id, classifier: $classifier}) {
                        minimizedComment { isMinimized }
                    }
                }",
                json!({"id": id, "classifier": reason.name()}),
            )
            .await?;
        Ok(())
    }

    /// <https://docs.github.com/en/rest/issues/milestones#list-milestones>
    async fn milestones(&self) -> Result<Vec<Milestone>> {
        const PER_PAGE: usize = 100;
        every_page(PER_PAGE, |page| async move {
            let path = self.repo_path(&format!(
                "/milestones?state=all&per_page={PER_PAGE}&page={page}"
            ));
            self.rest(Method::GET, &path, None).await
        })
        .await
    }

    /// The repository's issue statuses, in their public preview's version
    /// of the API, which gh-aw reads them with
    /// (<https://github.com/github/gh-aw/blob/main/actions/setup/js/planning_status.cjs>).
    async fn issue_statuses(&self) -> Result<Vec<IssueStatus>> {
        self.rest_of(
            Method::GET,
            &self.repo_path("/planning-statuses"),
            None,
            STATUSES_API_VERSION,
        )
        .await
    }

    /// An update of the issue's `status`, by its name, with the issue it
    /// duplicates by its `id`, as gh-aw sets it
    /// (<https://github.com/github/gh-aw/blob/main/actions/setup/js/set_issue_status.cjs>).
    async fn set_issue_status(
        &self,
        issue: Number,
        status: &str,
        duplicate_of: Option<Number>,
    ) -> Result<()> {
        let mut body = json!({"status": status});
        if let Some(of) = duplicate_of {
            body["duplicate_issue_id"] = json!(self.issue_id(of).await?);
        }
        self.rest_of::<Value>(
            Method::PATCH,
            &self.repo_path(&format!("/issues/{}", issue.0)),
            Some(body),
            STATUSES_API_VERSION,
        )
        .await
        .map(|_| ())
    }

    async fn issue_fields(&self) -> Result<Vec<IssueFieldDefinition>> {
        self.org_issue_fields().await
    }

    /// The issue's milestone, type and hidden comments, by GraphQL, and its
    /// status, which only the REST API of the statuses' version gives.
    async fn issue_details(&self, number: Number) -> Result<IssueDetails> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Details {
            milestone: Option<Numbered>,
            issue_type: Option<Named>,
            duplicate_of: Option<Numbered>,
            comments: Nodes<CommentShown>,
        }
        #[derive(Deserialize)]
        struct Numbered {
            number: u64,
        }
        #[derive(Deserialize)]
        struct Named {
            name: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct CommentShown {
            id: String,
            is_minimized: bool,
            minimized_reason: Option<String>,
        }
        #[derive(Deserialize)]
        struct Rest {
            #[serde(default)]
            status: Option<Named>,
        }
        let details: Details = self
            .issue_with(
                number,
                Fragment {
                    name: "Details",
                    text: "fragment Details on Issue {
                        milestone { number }
                        issueType { name }
                        duplicateOf { number }
                        comments(last: 100) { nodes { id isMinimized minimizedReason } }
                    }",
                },
            )
            .await?
            .with_context(|| format!("GitHub has no issue {number}"))?;
        let rest: Rest = self
            .rest_of(
                Method::GET,
                &self.repo_path(&format!("/issues/{}", number.0)),
                None,
                STATUSES_API_VERSION,
            )
            .await?;
        Ok(IssueDetails {
            milestone: details.milestone.map(|m| Number(m.number)),
            issue_type: details.issue_type.map(|t| t.name),
            status: rest.status.map(|s| s.name),
            duplicate_of: details.duplicate_of.map(|d| Number(d.number)),
            hidden: details
                .comments
                .nodes
                .into_iter()
                .filter(|comment| comment.is_minimized)
                // GitHub gives the reason in lower case, with `-` for `_`
                // (<https://docs.github.com/en/graphql/reference/objects#issuecomment>).
                .filter_map(|comment| {
                    let reason = comment.minimized_reason?;
                    let reason = HideReason::from_name(&reason.to_uppercase().replace('-', "_"))?;
                    Some((comment.id, reason))
                })
                .collect(),
        })
    }

    async fn add_sub_issue(&self, parent: Number, child: Number) -> Result<()> {
        let id = self.issue_id(child).await?;
        self.link(
            &format!("/issues/{}/sub_issues", parent.0),
            json!({"sub_issue_id": id}),
            id,
        )
        .await
    }

    /// <https://docs.github.com/en/rest/issues/sub-issues#remove-sub-issue>
    async fn remove_sub_issue(&self, parent: Number, child: Number) -> Result<()> {
        let id = self.issue_id(child).await?;
        self.rest_ok(
            Method::DELETE,
            &self.repo_path(&format!("/issues/{}/sub_issue", parent.0)),
            Some(json!({"sub_issue_id": id})),
        )
        .await
    }

    async fn add_blocked_by(&self, issue: Number, blocker: Number) -> Result<()> {
        let id = self.issue_id(blocker).await?;
        self.link(
            &format!("/issues/{}/dependencies/blocked_by", issue.0),
            json!({"issue_id": id}),
            id,
        )
        .await
    }

    async fn open_pull(&self, pull: NewPull) -> Result<Number> {
        let base: Value = self.rest(Method::GET, &self.repo_path(""), None).await?;
        let path = self.repo_path("/pulls");
        let body = json!({
            "head": pull.head,
            "base": base["default_branch"],
            "title": pull.title,
            "body": pull.body,
            "draft": true,
        });
        let made: Made = self
            .make(&path, body, || async {
                let head = format!("{}:{}", self.owner, pull.head);
                let listed: Vec<ListedPull> = self
                    .rest(
                        Method::GET,
                        &format!("{path}?head={}&state=open", percent_encode(&head)),
                        None,
                    )
                    .await?;
                let number = pull_made(listed, &self.linewright());
                Ok(number.map(|number| Made { number }))
            })
            .await?;
        Ok(made.number)
    }

    async fn mark_ready(&self, pr: Number) -> Result<()> {
        let id = self.pull_node_id(pr).await?;
        let _: Value = self
            .graphql(
                "mutation($id: ID!) { markPullRequestReadyForReview(input: {pullRequestId: $id}) { clientMutationId } }",
                json!({"id": id}),
            )
            .await?;
        Ok(())
    }

    // https://docs.github.com/en/rest/pulls/pulls#update-a-pull-request
    async fn close_pull(&self, pr: Number) -> Result<()> {
        self.rest_ok(
            Method::PATCH,
            &self.repo_path(&format!("/pulls/{}", pr.0)),
            Some(json!({"state": "closed"})),
        )
        .await
    }

    async fn request_review(
        &self,
        pr: Number,
        reviewers: &[Login],
        teams: &[String],
    ) -> Result<()> {
        let path = self.repo_path(&format!("/pulls/{}/requested_reviewers", pr.0));
        let answer = self
            .answer_retried(
                Method::POST,
                &path,
                Some(json!({"reviewers": reviewers, "team_reviewers": teams})),
            )
            .await?;
        // A reviewer who is not a collaborator cannot be requested:
        // <https://docs.github.com/en/rest/pulls/review-requests#request-reviewers-for-a-pull-request>
        if answer.status == StatusCode::UNPROCESSABLE_ENTITY {
            tracing::warn!(pr = pr.0, body = answer.body, "review request refused");
            return Ok(());
        }
        if !answer.status.is_success() {
            return Err(answer.refusal_in(format!("requesting review on {pr}")));
        }
        Ok(())
    }

    /// <https://docs.github.com/en/rest/pulls/reviews#create-a-review-for-a-pull-request>
    async fn submit_review(&self, pr: Number, review: &NewReview) -> Result<()> {
        let path = self.repo_path(&format!("/pulls/{}/reviews", pr.0));
        let since = since_sent(&*self.clock);
        let IgnoredAny = self
            .make(&path, review_request(review), || async {
                let posted = self.linewright_reviews(pr, since).await?;
                Ok(posted
                    .iter()
                    .any(|posted| posted.is(review))
                    .then_some(IgnoredAny))
            })
            .await?;
        Ok(())
    }

    async fn linewright_reviews(&self, pr: Number, since: Timestamp) -> Result<Vec<PostedReview>> {
        let data: ReviewsData = self
            .graphql(
                "query($owner: String!, $name: String!, $number: Int!) {
                  repository(owner: $owner, name: $name) {
                    pullRequest(number: $number) {
                      reviews(last: 100) {
                        nodes { author { __typename login } body submittedAt comments(first: 100) { nodes { body } } }
                      }
                    }
                  }
                }",
                json!({"owner": self.owner, "name": self.name, "number": pr.0}),
            )
            .await?;
        Ok(reviews_since(
            data.repository.pull_request.reviews.nodes,
            &self.linewright(),
            since,
        ))
    }

    async fn merge(&self, pr: Number, head: &str, method: MergeMethod) -> Result<()> {
        #[derive(Deserialize)]
        struct Merged {
            merged: bool,
        }
        let path = self.repo_path(&format!("/pulls/{}/merge", pr.0));
        retried_once(
            &format!("PUT {path}"),
            &*self.clock,
            || async {
                let merged = self
                    .rest_once::<IgnoredAny>(
                        Method::PUT,
                        &path,
                        Some(json!({"sha": head, "merge_method": method})),
                    )
                    .await;
                merged.map_err(|e| match e.downcast_ref::<ErrorResponse>() {
                    Some(refused) if refused.fault == Fault::Refused => {
                        RequestFailed::refused(refused.message()).into()
                    }
                    _ => e,
                })
            },
            // <https://docs.github.com/en/rest/pulls/pulls#get-a-pull-request>
            || async {
                let pull = self.found(&format!("pulls/{}", pr.0)).await?;
                let merged = pull
                    .map(serde_json::from_value::<Merged>)
                    .transpose()
                    .with_context(|| {
                        format!(
                            "decoding GET {}",
                            self.repo_path(&format!("/pulls/{}", pr.0))
                        )
                    })?;
                Ok(merged.is_some_and(|read| read.merged).then_some(IgnoredAny))
            },
        )
        .await
        .map(|IgnoredAny| ())
    }

    async fn reply_in_thread(&self, _pr: Number, thread: &str, body: &str) -> Result<()> {
        let since = since_sent(&*self.clock);
        retried_once(
            "POST /graphql addPullRequestReviewThreadReply",
            &*self.clock,
            || async {
                self.graphql_once::<Value>(
                    "mutation($thread: ID!, $body: String!) {
                      addPullRequestReviewThreadReply(input: {pullRequestReviewThreadId: $thread, body: $body}) { clientMutationId }
                    }",
                    json!({"thread": thread, "body": body}),
                )
                .await
                .map(|_| ())
            },
            || async {
                let comments = self.thread_comments(thread).await?;
                Ok(replied(comments, &self.linewright(), body, since).then_some(()))
            },
        )
        .await
    }

    /// <https://docs.github.com/en/graphql/reference/mutations#updatepullrequestbranch>
    async fn update_branch(&self, pr: Number, method: UpdateMethod) -> Result<BranchUpdate> {
        let pull = self.pull_branches(pr).await?;
        let compared: Compared = self
            .rest(
                Method::GET,
                &self.repo_path(&format!(
                    "/compare/{}...{}",
                    percent_encode(&pull.base_ref_name),
                    pull.head_ref_oid
                )),
                None,
            )
            .await?;
        if compared.holds_the_base() {
            return Ok(BranchUpdate::Current(pull.head_ref_oid));
        }
        let method = match method {
            UpdateMethod::Rebase => "REBASE",
            UpdateMethod::Merge => "MERGE",
        };
        retried_once(
            "POST /graphql updatePullRequestBranch",
            &*self.clock,
            || {
                self.graphql_once::<Value>(
                    "mutation($id: ID!, $head: GitObjectID!, $method: PullRequestBranchUpdateMethod!) {
                      updatePullRequestBranch(input: {pullRequestId: $id, expectedHeadOid: $head, updateMethod: $method}) {
                        clientMutationId
                      }
                    }",
                    json!({"id": pull.id, "head": pull.head_ref_oid, "method": method}),
                )
            },
            || async {
                let head = self.pull_branches(pr).await?.head_ref_oid;
                Ok((head != pull.head_ref_oid).then_some(Value::Null))
            },
        )
        .await?;
        let head = head_once_moved_from(pr, &pull.head_ref_oid, &*self.clock, || async {
            Ok(self.pull_branches(pr).await?.head_ref_oid)
        })
        .await?;
        tracing::debug!(pr = pr.0, branch = pull.head_ref_name, %head, "branch updated");
        Ok(BranchUpdate::Updated(head))
    }

    /// <https://docs.github.com/en/graphql/reference/objects#statuscheckrollup>,
    /// <https://docs.github.com/en/graphql/reference/objects#checksuite> and
    /// <https://docs.github.com/en/graphql/reference/objects#ref>
    async fn head_checks(&self, number: Number) -> Result<ChecksRead> {
        let (owner, name) = (&self.owner, &self.name);
        let first = self
            .graphql_response(
                head_checks::HEAD_CHECKS,
                json!({"owner": owner, "name": name, "number": number.0}),
            )
            .await?;
        let head = head_checks::read(first, |head, more| {
            let mut variables = more.variables();
            variables["owner"] = json!(owner);
            variables["name"] = json!(name);
            variables["number"] = json!(number.0);
            variables["head"] = json!(head);
            self.graphql_response(head_checks::COMMIT_CHECKS, variables)
        })
        .await?;
        Ok(ChecksRead {
            checks: self.commit_checks(&head.head).await?,
            required: head.required,
            unfinished: head.unfinished,
        })
    }

    /// <https://docs.github.com/en/rest/actions/workflow-jobs#download-job-logs-for-a-workflow-run>,
    /// whose answer redirects to the log. GitHub answers 404 for a job it
    /// does not have, and 410 for one whose log it no longer keeps.
    async fn job_log_excerpt(&self, job: JobId) -> Result<Option<String>> {
        let path = self.repo_path(&format!("/actions/jobs/{}/logs", job.0));
        let answer = self.answer_retried(Method::GET, &path, None).await?;
        if matches!(answer.status, StatusCode::NOT_FOUND | StatusCode::GONE) {
            return Ok(None);
        }
        if !answer.status.is_success() {
            return Err(answer.refusal().into());
        }
        Ok(Some(linewright_core::checks::job_log_excerpt(&answer.body)))
    }

    /// <https://docs.github.com/en/rest/checks/runs#list-check-runs-for-a-git-reference>
    /// and
    /// <https://docs.github.com/en/rest/commits/statuses#get-the-combined-status-for-a-specific-reference>
    /// and
    /// <https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-repository>
    async fn commit_check_answers(&self, commit: &git::CommitId) -> Result<CheckAnswers> {
        let answered = self.check_answers(commit).await?;
        CheckAnswers::of(
            &answered.check_runs,
            &answered.status,
            Some(&answered.workflow_runs),
        )
        .map_err(anyhow::Error::msg)
    }

    /// <https://docs.github.com/en/rest/pulls/pulls#list-pull-requests>
    async fn open_pull_of(&self, branch: &str) -> Result<Option<Number>> {
        let head = format!("{}:{branch}", self.owner);
        let listed: Vec<ListedPull> = self
            .rest(
                Method::GET,
                &self.repo_path(&format!("/pulls?head={}&state=open", percent_encode(&head))),
                None,
            )
            .await?;
        Ok(open_of(&listed))
    }

    /// <https://docs.github.com/en/rest/issues/comments#list-issue-comments>
    async fn linewright_comments(&self, number: Number, since: Timestamp) -> Result<Vec<String>> {
        let path = self.repo_path(&format!("/issues/{}/comments", number.0));
        let listed: Vec<ListedComment> = every_page(100, |page| {
            let path = format!(
                "{path}?since={}&per_page=100&page={page}",
                query_time(since)
            );
            async move { self.rest(Method::GET, &path, None).await }
        })
        .await?;
        Ok(comments_since(listed, &self.linewright(), since))
    }

    async fn latest_linewright_comment(&self, number: Number) -> Result<Option<CommentId>> {
        let data: LatestCommentsData = self
            .graphql(
                "query($owner: String!, $name: String!, $number: Int!) {
                  repository(owner: $owner, name: $name) {
                    issueOrPullRequest(number: $number) {
                      ... on Issue { comments(last: 100) { nodes { id author { __typename login } } } }
                      ... on PullRequest { comments(last: 100) { nodes { id author { __typename login } } } }
                    }
                  }
                }",
                json!({"owner": self.owner, "name": self.name, "number": number.0}),
            )
            .await?;
        let item = data
            .repository
            .issue_or_pull_request
            .with_context(|| format!("no issue or pull request {number}"))?;
        Ok(latest_by(item.comments.nodes, &self.linewright()))
    }

    async fn linewright_issues(&self, title: &str, since: Timestamp) -> Result<Vec<Number>> {
        let listed = self.listed_since(since).await?;
        Ok(issues_titled(listed, &self.linewright(), title, since))
    }

    async fn linewright_replies(
        &self,
        _pr: Number,
        thread: &str,
        since: Timestamp,
    ) -> Result<Vec<String>> {
        let comments = self.thread_comments(thread).await?;
        Ok(replies_since(comments, &self.linewright(), since))
    }

    /// The node whose ID is `id`, compared by its repository, as GitHub
    /// resolves the ID of a node of any repository
    /// (<https://docs.github.com/en/graphql/reference/queries#node>).
    async fn review_thread(&self, id: &str) -> Result<Option<ThreadShown>> {
        let data: Option<ReviewThreadData> = self
            .graphql_found(
                "query($thread: ID!) {
                  node(id: $thread) {
                    ... on PullRequestReviewThread {
                      isResolved
                      pullRequest { number repository { databaseId } }
                    }
                  }
                }",
                json!({"thread": id}),
            )
            .await?;
        let node = data.and_then(|data| data.node);
        Ok(thread_shown(node, self.repository_id().await?))
    }

    async fn resolve_thread(&self, _pr: Number, thread: &str) -> Result<()> {
        let _: Value = self
            .graphql(
                "mutation($thread: ID!) { resolveReviewThread(input: {threadId: $thread}) { clientMutationId } }",
                json!({"thread": thread}),
            )
            .await?;
        Ok(())
    }

    async fn record_items(&self, numbers: &BTreeSet<Number>) -> Result<Vec<RecordedItem>> {
        let mut items = vec![];
        for &number in numbers {
            items.push(self.record_item(number).await?);
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {

    use chrono::TimeDelta;

    use linewright_core::domain::CheckState;
    use linewright_core::testing::{FakeClock, checks_on, no_app_check, status_check, statuses_on};

    use super::*;

    fn review_required(requests: &Value) -> GqlPull {
        serde_json::from_value(json!({
            "number": 20, "title": "Do the ticket", "body": "",
            "createdAt": "2026-10-09T12:00:00Z", "updatedAt": "2026-10-09T12:00:00Z",
            "baseRefName": "main",
            "headRefName": "20-do-the-ticket", "headRefOid": "abc", "isDraft": false,
            "state": "OPEN", "mergedAt": null, "closedAt": null,
            "mergeable": "MERGEABLE", "mergeStateStatus": "BLOCKED", "canBeRebased": true,
            "reviewDecision": "REVIEW_REQUIRED",
            "author": {"__typename": "User", "login": "linewright"},
            "closingIssuesReferences": {"nodes": []},
            "comments": {"nodes": []},
            "reviews": {"nodes": []},
            "reviewRequests": {"nodes": requests},
            "reviewThreads": {"nodes": []},
            "statusCheckRollup": null,
            "labels": {"nodes": []},
            "assignees": {"nodes": []},
            "timelineItems": {"nodes": []},
        }))
        .unwrap()
    }

    /// An open draft that GitHub reports `mergeable` and `merge_state`.
    fn draft(mergeable: &str, merge_state: &str) -> GqlPull {
        let mut pr = review_required(&json!([]));
        pr.is_draft = true;
        pr.mergeable = mergeable.to_owned();
        pr.merge_state_status = merge_state.to_owned();
        pr
    }

    #[test_log::test]
    fn a_draft_that_github_reports_clean_reads_as_a_draft() {
        let pull =
            draft("MERGEABLE", "CLEAN").into_pull(vec![], &BranchRules::default(), no_checks());

        assert_eq!(pull.mergeability, Mergeability::Draft);
    }

    #[test_log::test]
    fn a_draft_that_github_reports_blocked_reads_as_a_draft() {
        let pull =
            draft("MERGEABLE", "BLOCKED").into_pull(vec![], &BranchRules::default(), no_checks());

        assert_eq!(pull.mergeability, Mergeability::Draft);
    }

    #[test_log::test]
    fn a_conflicting_draft_reads_as_conflicting() {
        let pull =
            draft("CONFLICTING", "DIRTY").into_pull(vec![], &BranchRules::default(), no_checks());

        assert_eq!(pull.mergeability, Mergeability::Conflicting);
    }

    #[test_log::test]
    fn a_draft_whose_merge_github_has_not_computed_reads_as_unknown() {
        let pull =
            draft("UNKNOWN", "UNKNOWN").into_pull(vec![], &BranchRules::default(), no_checks());

        assert_eq!(pull.mergeability, Mergeability::Unknown);
    }

    #[test_log::test]
    fn a_blocked_draft_whose_merge_github_has_not_computed_reads_as_unknown() {
        let pull =
            draft("UNKNOWN", "BLOCKED").into_pull(vec![], &BranchRules::default(), no_checks());

        assert_eq!(pull.mergeability, Mergeability::Unknown);
    }

    #[test_log::test]
    fn a_pull_request_lists_its_assignees_and_who_assigned_and_unassigned_whom_when() {
        let mut pr = review_required(&json!([]));
        pr.assignees = serde_json::from_value(json!({"nodes": [{"login": "factory"}]})).unwrap();
        pr.timeline_items = serde_json::from_value(json!({"nodes": [
            {"__typename": "AssignedEvent", "createdAt": "2026-10-09T12:05:00Z", "actor": {"__typename": "User", "login": "maintainer"}, "assignee": {"__typename": "User", "login": "factory"}},
            {"__typename": "UnassignedEvent", "createdAt": "2026-10-09T12:10:00Z", "actor": {"__typename": "User", "login": "maintainer"}, "assignee": {"__typename": "User", "login": "factory"}},
            {"__typename": "AssignedEvent", "createdAt": "2026-10-09T12:15:00Z", "actor": {"__typename": "User", "login": "factory"}, "assignee": {"__typename": "User", "login": "factory"}},
            {"__typename": "AssignedEvent", "createdAt": "2026-10-09T12:16:00Z", "assignee": {"__typename": "Team"}},
        ]}))
        .unwrap();

        let pull = pr.into_pull(vec![], &BranchRules::default(), no_checks());

        assert_eq!(pull.assignees, [Login::new("factory")]);
        let at = |t: &str| t.parse::<Timestamp>().unwrap();
        assert_eq!(
            pull.assignments,
            [
                Assignment::Assigned {
                    assignee: Login::new("factory"),
                    actor: Login::new("maintainer"),
                    at: at("2026-10-09T12:05:00Z"),
                },
                Assignment::Unassigned {
                    assignee: Login::new("factory"),
                    actor: Login::new("maintainer"),
                    at: at("2026-10-09T12:10:00Z"),
                },
                Assignment::Assigned {
                    assignee: Login::new("factory"),
                    actor: Login::new("factory"),
                    at: at("2026-10-09T12:15:00Z"),
                },
            ]
        );
    }

    fn code_owner(reviewer: &Value) -> Value {
        json!({"asCodeOwner": true, "requestedReviewer": reviewer})
    }

    fn displayed(requires: &[Requirement]) -> Vec<String> {
        requires.iter().map(Requirement::to_string).collect()
    }

    #[test_log::test]
    fn users_requested_as_code_owners_are_named() {
        let pr = review_required(&json!([
            code_owner(&json!({"__typename": "User", "login": "alice"})),
            code_owner(&json!({"__typename": "User", "login": "bob"})),
        ]));

        assert_eq!(
            displayed(&pr.requirements(&BranchRules::default(), &no_checks())),
            ["a code owner's review (@alice or @bob)"]
        );
    }

    #[test_log::test]
    fn a_user_requested_as_code_owner_with_a_team_is_not_named_alone() {
        let pr = review_required(&json!([
            code_owner(&json!({"__typename": "User", "login": "alice"})),
            code_owner(&json!({"__typename": "Team"})),
        ]));

        assert_eq!(
            displayed(&pr.requirements(&BranchRules::default(), &no_checks())),
            ["a code owner's review"]
        );
    }

    #[test_log::test]
    fn a_review_required_without_code_owners_requested_requires_an_approval() {
        let pr = review_required(&json!([{
            "asCodeOwner": false,
            "requestedReviewer": {"__typename": "User", "login": "alice"},
        }]));

        assert_eq!(
            pr.requirements(&BranchRules::default(), &no_checks()),
            [Requirement::Approval]
        );
    }

    /// `fixtures/pull-changes-requested.json` is `PullFields` as GitHub
    /// returned it for <https://github.com/tibbe/linewright/pull/16>, on
    /// which its maintainer requested changes. The other decisions are
    /// GitHub's documented values
    /// (<https://docs.github.com/en/graphql/reference/enums#pullrequestreviewdecision>).
    #[test_log::test]
    fn a_pull_request_is_held_with_githubs_review_decision_and_none_where_github_gives_none() {
        let decision = |review_decision: Option<Value>| {
            let mut pr: Value =
                serde_json::from_str(include_str!("fixtures/pull-changes-requested.json")).unwrap();
            if let Some(review_decision) = review_decision {
                pr["reviewDecision"] = review_decision;
            }
            let pr: GqlPull = serde_json::from_value(pr).unwrap();
            pr.into_pull(vec![], &BranchRules::default(), no_checks())
                .review_decision
        };

        assert_eq!(decision(None), Some(ReviewDecision::ChangesRequested));
        assert_eq!(
            decision(Some(json!("REVIEW_REQUIRED"))),
            Some(ReviewDecision::ReviewRequired)
        );
        assert_eq!(
            decision(Some(json!("APPROVED"))),
            Some(ReviewDecision::Approved)
        );
        assert_eq!(decision(Some(json!(null))), None);
    }

    /// The checks on no commit, for a pull request whose checks are not
    /// what is tested.
    fn no_checks() -> CommitChecks {
        statuses_on("0000000000000000000000000000000000000000", &[])
    }

    /// `fixtures/pull-check-run-concluded-in-progress.json` is `PullFields`
    /// as GitHub returned it for <https://github.com/tibbe/linewright/pull/543>,
    /// whose rollup marks `ci` required.
    #[test_log::test]
    fn a_required_check_is_missing_until_it_has_passed_among_the_checks_on_the_head() {
        let pr: GqlPull = serde_json::from_str(include_str!(
            "fixtures/pull-check-run-concluded-in-progress.json"
        ))
        .unwrap();
        let rules = BranchRules {
            checks: vec!["css".into(), "lint".into()],
            ..BranchRules::default()
        };
        let checks = statuses_on(
            &pr.head_ref_oid,
            &[("ci", CheckState::Failed), ("css", CheckState::Passed)],
        );

        assert_eq!(
            pr.requirements(&rules, &checks),
            [
                Requirement::Check { name: "ci".into() },
                Requirement::Check {
                    name: "lint".into()
                },
            ]
        );
    }

    #[test_log::test]
    fn a_required_check_is_missing_while_a_check_of_its_name_failed_though_another_passed() {
        let pr: GqlPull = serde_json::from_str(include_str!(
            "fixtures/pull-check-run-concluded-in-progress.json"
        ))
        .unwrap();
        let rules = BranchRules {
            checks: vec!["test".into()],
            ..BranchRules::default()
        };
        let checks = checks_on(
            &pr.head_ref_oid,
            [
                status_check("ci", CheckState::Passed),
                status_check("test", CheckState::Passed),
                no_app_check("test", CheckState::Failed),
            ],
        );

        assert_eq!(
            pr.requirements(&rules, &checks),
            [Requirement::Check {
                name: "test".into()
            }]
        );
    }

    fn no_review_decision(requests: &Value) -> GqlPull {
        let mut pr = review_required(requests);
        pr.review_decision = None;
        pr
    }

    fn code_owner_review_ruled() -> BranchRules {
        BranchRules {
            code_owner_review: true,
            ..BranchRules::default()
        }
    }

    #[test_log::test]
    fn a_team_requested_as_code_owner_under_rules_requiring_its_review_is_required_unnamed() {
        let pr = no_review_decision(&json!([code_owner(&json!({"__typename": "Team"}))]));

        assert_eq!(
            pr.requirements(&code_owner_review_ruled(), &no_checks()),
            [Requirement::CodeOwnerReview { owners: vec![] }]
        );
    }

    #[test_log::test]
    fn a_code_owner_requested_without_a_review_decision_or_a_rule_requiring_it_is_not_required() {
        let pr = no_review_decision(&json!([code_owner(
            &json!({"__typename": "User", "login": "tibbe"})
        )]));

        assert_eq!(pr.requirements(&BranchRules::default(), &no_checks()), []);
    }

    #[test_log::test]
    fn rules_requiring_a_code_owners_review_require_none_when_no_code_owner_is_requested() {
        let pr = no_review_decision(&json!([{
            "asCodeOwner": false,
            "requestedReviewer": {"__typename": "User", "login": "alice"},
        }]));

        assert_eq!(
            pr.requirements(&code_owner_review_ruled(), &no_checks()),
            []
        );
    }

    #[test_log::test]
    fn a_branchs_rules_give_its_required_checks_and_whether_a_code_owners_review_is_required() {
        let linewright_main_rules_from_github: Vec<Value> = serde_json::from_value(json!([
            {"type": "deletion", "ruleset_source_type": "Repository",
             "ruleset_source": "tibbe/linewright", "ruleset_id": 1},
            {"type": "pull_request", "ruleset_source_type": "Repository",
             "ruleset_source": "tibbe/linewright", "ruleset_id": 1,
             "parameters": {
                "required_approving_review_count": 0,
                "dismiss_stale_reviews_on_push": false,
                "require_code_owner_review": true,
                "require_last_push_approval": false,
                "required_review_thread_resolution": false,
                "allowed_merge_methods": ["rebase"],
             }},
            {"type": "required_status_checks", "ruleset_source_type": "Repository",
             "ruleset_source": "tibbe/linewright", "ruleset_id": 1,
             "parameters": {
                "strict_required_status_checks_policy": false,
                "do_not_enforce_on_create": false,
                "required_status_checks": [{"context": "check", "integration_id": 15368}],
             }},
        ]))
        .unwrap();

        let rules = BranchRules::from_rules(&linewright_main_rules_from_github);

        assert_eq!(rules.checks, ["check"]);
        assert!(rules.code_owner_review);
    }

    /// Each label applied among `events`, with who applied it.
    fn labelings(events: &[IssueEvent]) -> Vec<(&str, Option<&str>)> {
        events
            .iter()
            .filter_map(|event| {
                if let IssueEvent::Labeled { label, by, .. } = event {
                    Some((label.as_str(), by.as_ref().map(Login::as_str)))
                } else {
                    None
                }
            })
            .collect()
    }

    /// `fixtures/issue-handed-back.json` is `IssueFields` as GitHub returned
    /// it for <https://github.com/tibbe/linewright/issues/731>, which tibbe
    /// filed and labeled `needs-triage`, and Linewright, as `tibbe-bot`,
    /// triaged and handed back.
    #[test_log::test]
    fn an_issue_lists_who_applied_each_label() {
        let issue: GqlIssue =
            serde_json::from_str(include_str!("fixtures/issue-handed-back.json")).unwrap();

        let issue = issue.into_issue(&Login::new("tibbe-bot"));

        assert_eq!(
            labelings(&issue.events),
            [
                ("needs-triage", Some("tibbe")),
                ("enhancement", Some("tibbe-bot")),
                ("ready-for-human", Some("tibbe-bot")),
            ]
        );
    }

    #[test_log::test]
    fn an_issue_is_held_with_when_github_last_updated_it_and_each_pull_request_closing_it() {
        let issue: GqlIssue =
            serde_json::from_str(include_str!("fixtures/issue-reopened.json")).unwrap();

        let issue = issue.into_issue(&Login::new("linewright"));

        assert_eq!(issue.updated_at, at("2024-09-19T12:01:27Z"));
        assert_eq!(
            issue
                .closed_by
                .iter()
                .map(|pull| pull.updated_at)
                .collect::<Vec<_>>(),
            [at("2024-10-30T07:11:13Z")]
        );
    }

    /// `fixtures/pull-changes-requested.json`, as in
    /// [`a_pull_request_is_held_with_githubs_review_decision_and_none_where_github_gives_none`].
    #[test_log::test]
    fn a_pull_request_is_held_with_when_github_last_updated_it() {
        let pr: GqlPull =
            serde_json::from_str(include_str!("fixtures/pull-changes-requested.json")).unwrap();

        let pull = pr.into_pull(vec![], &BranchRules::default(), no_checks());

        assert_eq!(pull.updated_at, at("2026-10-17T14:04:59Z"));
    }

    /// `fixtures/pull-changes-requested.json`, as in
    /// [`a_pull_request_is_held_with_githubs_review_decision_and_none_where_github_gives_none`].
    #[test_log::test]
    fn a_pull_request_is_held_with_the_branch_it_merges_into() {
        let pr: GqlPull =
            serde_json::from_str(include_str!("fixtures/pull-changes-requested.json")).unwrap();

        let pull = pr.into_pull(vec![], &BranchRules::default(), no_checks());

        assert_eq!(pull.base_ref, "main");
    }

    /// `fixtures/pull-closed-reopened-closed.json` is `PullFields` as GitHub
    /// returned it for <https://github.com/denoland/deno/pull/36299>: closed
    /// at 20:31:38, reopened at 20:32:01 and closed again at 21:13:25.
    #[test_log::test]
    fn a_pull_request_closed_reopened_and_closed_again_is_held_with_its_first_close_undone() {
        let pr: GqlPull =
            serde_json::from_str(include_str!("fixtures/pull-closed-reopened-closed.json"))
                .unwrap();

        let pull = pr.into_pull(vec![], &BranchRules::default(), no_checks());

        let spanned: Vec<bool> = [
            "2026-07-24T20:31:37Z",
            "2026-07-24T20:31:38Z",
            "2026-07-24T20:32:00Z",
            "2026-07-24T20:32:01Z",
            "2026-07-24T21:13:25Z",
        ]
        .into_iter()
        .map(|time| pull.undone_closes.spans(at(time)))
        .collect();
        assert_eq!(spanned, [false, true, true, false, false]);
        assert_eq!(
            pull.state,
            PullState::Closed {
                at: at("2026-07-24T21:13:25Z")
            }
        );
    }

    /// `fixtures/merged-pull-closed-reopened.json` is `MergedFields` as
    /// GitHub returned it for <https://github.com/tibbe/linewright/pull/1115>:
    /// closed at 19:01:07, reopened at 19:01:08 and merged at 19:07:59,
    /// which its timeline holds as a close too.
    #[test_log::test]
    fn a_pull_request_closed_reopened_and_merged_is_held_merged_with_its_close_undone() {
        let pr: GqlMerged =
            serde_json::from_str(include_str!("fixtures/merged-pull-closed-reopened.json"))
                .unwrap();

        let merged = pr.into_merged(at("2026-11-09T19:07:59Z"), vec![]);

        let spanned: Vec<bool> = [
            "2026-11-09T19:01:06Z",
            "2026-11-09T19:01:07Z",
            "2026-11-09T19:01:08Z",
            "2026-11-09T19:07:59Z",
        ]
        .into_iter()
        .map(|time| merged.undone_closes.spans(at(time)))
        .collect();
        assert_eq!(spanned, [false, true, false, false]);
    }

    /// `fixtures/merged-pull.json`, as below, was recorded before
    /// Linewright read a pull request's closes and reopenings.
    #[test_log::test]
    fn a_pull_request_recorded_before_its_closes_were_read_is_held_with_none_undone() {
        let pr: GqlMerged =
            serde_json::from_str(include_str!("fixtures/merged-pull.json")).unwrap();

        let merged = pr.into_merged(at("2026-10-21T14:56:28Z"), vec![]);

        assert_eq!(merged.undone_closes, UndoneCloses::default());
    }

    /// `fixtures/merged-pull.json` is `MergedFields` as GitHub returned it
    /// for <https://github.com/tibbe/linewright/pull/477>, a spec change
    /// Linewright designed after its merge.
    #[test_log::test]
    fn a_merged_pull_request_is_held_with_when_github_last_updated_it() {
        let pr: GqlMerged =
            serde_json::from_str(include_str!("fixtures/merged-pull.json")).unwrap();

        let merged = pr.into_merged(at("2026-10-21T14:56:28Z"), vec![]);

        assert_eq!(merged.updated_at, at("2026-10-21T15:05:15Z"));
    }

    /// `fixtures/merged-pull.json`, as above: merged at 14:56:28, and
    /// labeled designed, which updated it, at 15:05:15.
    #[test_log::test]
    fn a_spec_change_merged_before_the_lookback_window_is_held_while_it_was_designed_within_the_done_window()
     {
        let pr: GqlMerged =
            serde_json::from_str(include_str!("fixtures/merged-pull.json")).unwrap();
        let now = at("2026-10-21T15:10:00Z");
        let lookback = TimeDelta::minutes(10);

        let designed_within = Windows::at(now, lookback, TimeDelta::minutes(10));
        let designed_before = Windows::at(now, lookback, TimeDelta::minutes(4));

        assert_eq!(
            pr.held_merged_at("main", designed_within),
            Some(at("2026-10-21T14:56:28Z"))
        );
        assert_eq!(pr.held_merged_at("main", designed_before), None);
        assert_eq!(pr.held_merged_at("release", designed_within), None);
    }

    #[test_log::test]
    fn an_issue_lists_its_labelings_unlabelings_and_assignments_with_who_made_them() {
        let issue: GqlIssue = serde_json::from_value(json!({
            "number": 12, "title": "Store gadgets", "body": "",
            "createdAt": "2026-10-09T12:00:00Z", "updatedAt": "2026-10-09T12:00:00Z",
            "state": "OPEN",
            "author": {"__typename": "User", "login": "maintainer"},
            "labels": {"nodes": []},
            "assignees": {"nodes": []},
            "comments": {"nodes": []},
            "timelineItems": {"nodes": [
                {"__typename": "LabeledEvent", "createdAt": "2026-10-09T12:01:00Z", "label": {"name": "ready-for-agent"}},
                {"__typename": "AssignedEvent", "createdAt": "2026-10-09T12:02:00Z", "actor": {"__typename": "User", "login": "maintainer"}, "assignee": {"__typename": "User", "login": "linewright"}},
                {"__typename": "AssignedEvent", "createdAt": "2026-10-09T12:02:30Z", "actor": {"__typename": "User", "login": "linewright"}, "assignee": {"__typename": "User", "login": "reporter"}},
                {"__typename": "UnassignedEvent", "createdAt": "2026-10-09T12:03:00Z", "actor": {"__typename": "User", "login": "maintainer"}, "assignee": {"__typename": "User", "login": "linewright"}},
                {"__typename": "UnlabeledEvent", "createdAt": "2026-10-09T12:04:00Z", "label": {"name": "ready-for-agent"}},
            ]},
        }))
        .unwrap();

        let issue = issue.into_issue(&Login::new("linewright"));

        let at = |t: &str| t.parse::<Timestamp>().unwrap();
        assert_eq!(
            issue.events,
            [
                IssueEvent::Labeled {
                    label: "ready-for-agent".into(),
                    by: None,
                    at: at("2026-10-09T12:01:00Z"),
                },
                IssueEvent::Assignment(Assignment::Assigned {
                    assignee: Login::new("linewright"),
                    actor: Login::new("maintainer"),
                    at: at("2026-10-09T12:02:00Z"),
                }),
                IssueEvent::Assignment(Assignment::Assigned {
                    assignee: Login::new("reporter"),
                    actor: Login::new("linewright"),
                    at: at("2026-10-09T12:02:30Z"),
                }),
                IssueEvent::Assignment(Assignment::Unassigned {
                    assignee: Login::new("linewright"),
                    actor: Login::new("maintainer"),
                    at: at("2026-10-09T12:03:00Z"),
                }),
                IssueEvent::Unlabeled {
                    label: "ready-for-agent".into(),
                    at: at("2026-10-09T12:04:00Z"),
                },
            ]
        );
    }

    #[test_log::test]
    fn a_merged_pull_request_lists_its_assignees_and_when_each_was_assigned_unassigned_and_labeled()
    {
        let pr: GqlMerged = serde_json::from_value(json!({
            "number": 5, "title": "Gadgets", "body": "",
            "mergedAt": "2026-10-09T12:00:00Z", "updatedAt": "2026-10-09T13:00:00Z",
            "baseRefName": "main",
            "author": {"__typename": "User", "login": "maintainer"},
            "closingIssuesReferences": {"nodes": []},
            "labels": {"nodes": [{"name": "linewright"}]},
            "assignees": {"nodes": [{"login": "linewright"}]},
            "files": {"pageInfo": {"hasNextPage": false}, "nodes": [{"path": "docs/spec.md"}]},
            "timelineItems": {"nodes": [
                {"__typename": "LabeledEvent", "createdAt": "2026-10-09T11:00:00Z",
                 "label": {"name": "linewright"}},
                {"__typename": "AssignedEvent", "createdAt": "2026-10-09T12:01:00Z",
                 "actor": {"__typename": "User", "login": "linewright"},
                 "assignee": {"__typename": "User", "login": "linewright"}},
                {"__typename": "UnassignedEvent", "createdAt": "2026-10-09T12:02:00Z",
                 "actor": {"__typename": "User", "login": "maintainer"},
                 "assignee": {"__typename": "User", "login": "linewright"}},
                {"__typename": "AssignedEvent", "createdAt": "2026-10-09T12:03:00Z",
                 "actor": {"__typename": "User", "login": "maintainer"},
                 "assignee": {"__typename": "User", "login": "linewright"}},
            ]},
        }))
        .unwrap();
        let at = |time: &str| time.parse::<Timestamp>().unwrap();

        let merged = pr.into_merged(at("2026-10-09T12:00:00Z"), vec!["docs/spec.md".into()]);

        assert_eq!(merged.assignees, [Login::new("linewright")]);
        assert_eq!(
            merged.events,
            [
                IssueEvent::Labeled {
                    label: "linewright".into(),
                    by: None,
                    at: at("2026-10-09T11:00:00Z"),
                },
                IssueEvent::Assignment(Assignment::Assigned {
                    assignee: Login::new("linewright"),
                    actor: Login::new("linewright"),
                    at: at("2026-10-09T12:01:00Z"),
                }),
                IssueEvent::Assignment(Assignment::Unassigned {
                    assignee: Login::new("linewright"),
                    actor: Login::new("maintainer"),
                    at: at("2026-10-09T12:02:00Z"),
                }),
                IssueEvent::Assignment(Assignment::Assigned {
                    assignee: Login::new("linewright"),
                    actor: Login::new("maintainer"),
                    at: at("2026-10-09T12:03:00Z"),
                }),
            ]
        );
    }

    fn ticket_with_parent(parent: &Value) -> Issue {
        ticket(parent, &json!([]))
    }

    fn ticket(parent: &Value, closing: &Value) -> Issue {
        let issue: GqlIssue = serde_json::from_value(json!({
            "number": 12, "title": "Store gadgets", "body": "Gadgets persist.",
            "createdAt": "2026-10-09T12:00:00Z", "updatedAt": "2026-10-09T12:00:00Z",
            "state": "OPEN",
            "author": {"__typename": "User", "login": "linewright"},
            "labels": {"nodes": [{"name": "ready-for-agent"}]},
            "assignees": {"nodes": []},
            "comments": {"nodes": []},
            "subIssues": {"nodes": []},
            "parent": parent,
            "blockedBy": {"nodes": []},
            "closedByPullRequestsReferences": {"nodes": closing},
            "timelineItems": {"nodes": []},
        }))
        .unwrap();
        issue.into_issue(&Login::new("linewright"))
    }

    /// `fixtures/sub-issues.json` is the `subIssues` connection GitHub
    /// returned for <https://github.com/tibbe/linewright/issues/373>, the
    /// tracking issue of tickets its account opened, all of them closed.
    #[test_log::test]
    fn an_issues_sub_issues_are_read_with_who_opened_them_and_when_they_closed() {
        let nodes: Nodes<SubIssueNode> =
            serde_json::from_str(include_str!("fixtures/sub-issues.json")).unwrap();

        assert_eq!(
            sub_issues(Some(nodes), None),
            [
                (374, "2026-10-20T07:25:56Z"),
                (375, "2026-10-20T07:37:18Z"),
                (376, "2026-10-20T07:59:39Z"),
                (377, "2026-10-20T09:35:32Z"),
                (378, "2026-10-20T12:02:46Z"),
            ]
            .map(|(number, closed_at)| SubIssue {
                number: Number(number),
                author: Login::new("tibbe-bot"),
                added_by: None,
                state: SubIssueState::Closed {
                    at: Some(at(closed_at)),
                },
            })
        );
    }

    /// `fixtures/issue-sub-issues-added.json` is `IssueFields` as GitHub
    /// returned it for <https://github.com/tibbe/linewright/issues/900>,
    /// whose sub-issues Linewright, as `tibbe-bot`, opened and added.
    #[test_log::test]
    fn an_issues_sub_issues_are_read_with_who_added_them() {
        let issue: GqlIssue =
            serde_json::from_str(include_str!("fixtures/issue-sub-issues-added.json")).unwrap();

        let issue = issue.into_issue(&Login::new("tibbe-bot"));

        let added: Vec<(u64, Option<&str>)> = issue
            .sub_issues
            .iter()
            .map(|s| (s.number.0, s.added_by.as_ref().map(Login::as_str)))
            .collect();
        assert_eq!(
            added,
            (901..=907)
                .map(|number| (number, Some("tibbe-bot")))
                .collect::<Vec<_>>()
        );
    }

    /// `fixtures/closed-issue-sub-issues-added.json` is `ClosedIssueFields`
    /// as GitHub returned it for
    /// <https://github.com/tibbe/linewright/issues/308>, whose sub-issues
    /// tibbe opened and added.
    #[test_log::test]
    fn a_closed_issues_sub_issues_are_read_with_who_added_them() {
        let issue: GqlClosedIssue =
            serde_json::from_str(include_str!("fixtures/closed-issue-sub-issues-added.json"))
                .unwrap();

        let closed = issue.into_closed(&Login::new("tibbe-bot")).unwrap();

        let ClosedKind::Issue { facts, .. } = closed.kind else {
            panic!("#308 is an issue");
        };
        let added: Vec<(u64, Option<&str>)> = facts
            .sub_issues
            .iter()
            .map(|s| (s.number.0, s.added_by.as_ref().map(Login::as_str)))
            .collect();
        assert_eq!(
            added,
            (300..=307)
                .map(|number| (number, Some("tibbe")))
                .collect::<Vec<_>>()
        );
    }

    #[test_log::test]
    fn a_ticket_is_closed_by_its_pull_requests_open_closed_or_merged_whoever_opened_them() {
        let issue = ticket(
            &Value::Null,
            &json!([
                {"number": 40, "state": "CLOSED", "isDraft": false, "mergedAt": null,
                 "closedAt": "2026-10-09T13:00:00Z",
                 "updatedAt": "2026-10-09T15:00:00Z",
                 "author": {"__typename": "User", "login": "alice"}},
                {"number": 41, "state": "MERGED", "isDraft": false,
                 "mergedAt": "2026-10-09T14:00:00Z", "closedAt": "2026-10-09T14:00:00Z",
                 "updatedAt": "2026-10-09T15:00:00Z",
                 "author": {"__typename": "User", "login": "alice"}},
                {"number": 43, "state": "OPEN", "isDraft": true, "mergedAt": null, "closedAt": null,
                 "updatedAt": "2026-10-09T15:00:00Z",
                 "author": {"__typename": "User", "login": "alice"}},
                {"number": 44, "state": "OPEN", "isDraft": false, "mergedAt": null, "closedAt": null,
                 "updatedAt": "2026-10-09T15:00:00Z",
                 "author": {"__typename": "Bot", "login": "renovate"}},
                {"number": 45, "state": "OPEN", "isDraft": false, "mergedAt": null, "closedAt": null,
                 "updatedAt": "2026-10-09T15:00:00Z",
                 "author": {"__typename": "User", "login": "linewright"}},
            ]),
        );
        let at = |time: &str| format!("2026-10-09T{time}:00Z").parse().unwrap();

        assert_eq!(
            issue.closed_by,
            [
                (40, "alice", PullState::Closed { at: at("13:00") }),
                (41, "alice", PullState::Merged { at: at("14:00") }),
                (43, "alice", PullState::Open { draft: true }),
                (44, "renovate[bot]", PullState::Open { draft: false }),
                (45, "linewright", PullState::Open { draft: false }),
            ]
            .map(|(number, author, state)| ClosingPull {
                number: Number(number),
                author: Login::new(author),
                state,
                updated_at: at("15:00"),
                base_ref: String::new(),
            })
        );
    }

    #[test_log::test]
    fn a_ticket_whose_parent_is_a_tracking_issue_knows_the_spec_change() {
        let issue = ticket_with_parent(&json!({
            "number": 11, "title": "Spec change: Gadgets",
            "body": "Tickets for the spec change in #10.\n\n- #12 Store gadgets\n",
            "author": {"__typename": "User", "login": "linewright"},
        }));

        assert_eq!(
            issue.parent,
            Some(Parent {
                number: Number(11),
                spec_change: Some(Number(10)),
            })
        );
    }

    #[test_log::test]
    fn a_ticket_without_a_parent_has_none() {
        assert_eq!(ticket_with_parent(&Value::Null).parent, None);
    }

    fn referenced_by(number: u64, author: &str, title: &str, body: &str, cross: bool) -> Value {
        json!({
            "isCrossRepository": cross,
            "source": {
                "__typename": "Issue", "number": number, "title": title, "body": body,
                "author": {"__typename": "Bot", "login": author},
            },
        })
    }

    #[test_log::test]
    fn a_spec_changes_issues_are_the_issues_linewright_filed_for_it_here() {
        let tracking = |number| {
            referenced_by(
                number,
                "linewright",
                "Spec change: Add invoices",
                "Tickets for the spec change in #5.\n\n- #9 Store invoices\n",
                false,
            )
        };
        let references: Nodes<CrossReference> = serde_json::from_value(json!({"nodes": [
            tracking(8),
            {"isCrossRepository": false, "source": {"__typename": "PullRequest"}},
            referenced_by(14, "maintainer", "Spec change: Add invoices",
                "Tickets for the spec change in #5.", false),
            referenced_by(15, "linewright", "Spec change: Add invoices",
                "Tickets for the spec change in #6.", false),
            referenced_by(16, "linewright", "Spec change: Add invoices",
                "Tickets for the spec change in #5.", true),
            tracking(12),
        ]}))
        .unwrap();

        assert_eq!(
            spec_change_issues_among(references, Number(5), &Login::new("linewright[bot]")),
            [Number(8), Number(12)]
        );
    }

    fn at(time: &str) -> Timestamp {
        time.parse().unwrap()
    }

    /// `fixtures/pull-changes-requested.json`, as in
    /// [`a_pull_request_is_held_with_githubs_review_decision_and_none_where_github_gives_none`]:
    /// a review is requested of its maintainer `tibbe` by name. A team is
    /// GitHub's documented `Team`
    /// (<https://docs.github.com/en/graphql/reference/unions#requestedreviewer>).
    #[test_log::test]
    fn a_pull_request_is_held_with_the_users_a_review_is_requested_of_leaving_out_teams() {
        let mut pr: Value =
            serde_json::from_str(include_str!("fixtures/pull-changes-requested.json")).unwrap();
        let held = |recorded: &Value| {
            let read: GqlPull = serde_json::from_value(recorded.clone()).unwrap();
            read.into_pull(vec![], &BranchRules::default(), no_checks())
                .review_requests
        };

        assert_eq!(held(&pr), [Login::new("tibbe")]);
        pr["reviewRequests"]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"asCodeOwner": false, "requestedReviewer": {"__typename": "Team"}}));
        assert_eq!(held(&pr), [Login::new("tibbe")]);
    }

    /// `fixtures/merged-pull-review-requested.json` is `MergedFields` as
    /// GitHub returned it for <https://github.com/tibbe/linewright/pull/862>,
    /// merged with a review still requested of its maintainer `tibbe`, who
    /// reviewed it, as its account `tibbe-bot` did twice. A team is as
    /// above.
    #[test_log::test]
    fn a_merged_pull_request_is_held_with_the_users_a_review_is_requested_of_and_who_reviewed_it() {
        let mut pr: Value =
            serde_json::from_str(include_str!("fixtures/merged-pull-review-requested.json"))
                .unwrap();
        pr["reviewRequests"]["nodes"]
            .as_array_mut()
            .unwrap()
            .push(json!({"asCodeOwner": true, "requestedReviewer": {"__typename": "Team"}}));
        let pr: GqlMerged = serde_json::from_value(pr).unwrap();

        let merged = pr.into_merged(at("2026-10-30T20:52:00Z"), vec![]);

        assert_eq!(merged.review_requests, [Login::new("tibbe")]);
        assert_eq!(
            merged.reviewers,
            [Login::new("tibbe"), Login::new("tibbe-bot")]
        );
    }

    /// `fixtures/merged-pull.json`, as in
    /// [`a_merged_pull_request_is_held_with_when_github_last_updated_it`],
    /// recorded before Linewright read the reviews requested and the
    /// reviews.
    #[test_log::test]
    fn a_merged_pull_request_recorded_before_reviews_were_read_is_held_with_none() {
        let pr: GqlMerged =
            serde_json::from_str(include_str!("fixtures/merged-pull.json")).unwrap();

        let merged = pr.into_merged(at("2026-10-21T14:56:28Z"), vec![]);

        assert_eq!(merged.review_requests, []);
        assert_eq!(merged.reviewers, []);
    }

    /// `fixtures/closed-issue-worked.json` is `ClosedIssueFields` as GitHub
    /// returned it for <https://github.com/tibbe/linewright/issues/673>, a
    /// person's issue Linewright claimed, let go of, claimed again and closed
    /// with its merged pull request #675.
    #[test_log::test]
    fn a_closed_issue_is_held_with_its_assignees_assignments_and_the_pull_requests_closing_it() {
        let issue: GqlClosedIssue =
            serde_json::from_str(include_str!("fixtures/closed-issue-worked.json")).unwrap();

        let closed = issue.into_closed(&Login::new("tibbe-bot")).unwrap();

        let ClosedKind::Issue {
            facts: ManagedFacts { work, .. },
            ..
        } = closed.kind
        else {
            panic!("an issue");
        };
        let bot = || Login::new("tibbe-bot");
        assert_eq!(work.author, Some(Login::new("tibbe")));
        assert_eq!(work.assignees, [bot()]);
        assert_eq!(
            work.events,
            [
                IssueEvent::Assignment(Assignment::Assigned {
                    assignee: bot(),
                    actor: bot(),
                    at: at("2026-10-27T05:29:42Z"),
                }),
                IssueEvent::Assignment(Assignment::Unassigned {
                    assignee: bot(),
                    actor: bot(),
                    at: at("2026-10-27T05:30:54Z"),
                }),
                IssueEvent::Assignment(Assignment::Assigned {
                    assignee: bot(),
                    actor: bot(),
                    at: at("2026-10-27T05:40:47Z"),
                }),
            ]
        );
        assert_eq!(
            work.closed_by,
            [ClosingPull {
                number: Number(675),
                author: bot(),
                state: PullState::Merged {
                    at: at("2026-10-27T05:54:12Z"),
                },
                updated_at: at("2026-10-27T05:54:14Z"),
                base_ref: String::new(),
            }]
        );
    }

    /// `fixtures/closed-issue-reopened.json` is `ClosedIssueFields` as GitHub
    /// returned it for <https://github.com/rust-lang/cargo/issues/15010>,
    /// which its merged pull request #16807 closed, someone reopened, and its
    /// merged pull request #17354 closed again.
    #[test_log::test]
    fn a_closed_issue_is_held_with_its_reopenings_and_the_branch_each_pull_request_closing_it_merged_into()
     {
        let issue: GqlClosedIssue =
            serde_json::from_str(include_str!("fixtures/closed-issue-reopened.json")).unwrap();

        let closed = issue.into_closed(&Login::new("tibbe-bot")).unwrap();

        let ClosedKind::Issue {
            facts: ManagedFacts { work, .. },
            ..
        } = closed.kind
        else {
            panic!("an issue");
        };
        let reopenings: Vec<&IssueEvent> = work
            .events
            .iter()
            .filter(|event| matches!(event, IssueEvent::Reopened { .. }))
            .collect();
        assert_eq!(
            reopenings,
            [&IssueEvent::Reopened {
                at: at("2026-07-20T15:02:16Z")
            }]
        );
        assert_eq!(
            work.closed_by
                .iter()
                .map(|pull| (pull.number.0, pull.base_ref.as_str()))
                .collect::<Vec<_>>(),
            [(16807, "master"), (17354, "master")]
        );
    }

    /// `fixtures/closed-issue-handed-back.json` is `ClosedIssueFields` as
    /// GitHub returned it for <https://github.com/tibbe/linewright/issues/731>,
    /// as in [`an_issue_lists_who_applied_each_label`].
    #[test_log::test]
    fn a_closed_issue_is_held_with_who_applied_each_label() {
        let issue: GqlClosedIssue =
            serde_json::from_str(include_str!("fixtures/closed-issue-handed-back.json")).unwrap();

        let closed = issue.into_closed(&Login::new("tibbe-bot")).unwrap();

        let ClosedKind::Issue {
            facts: ManagedFacts { work, .. },
            ..
        } = closed.kind
        else {
            panic!("an issue");
        };
        assert_eq!(
            labelings(&work.events),
            [
                ("needs-triage", Some("tibbe")),
                ("enhancement", Some("tibbe-bot")),
                ("ready-for-human", Some("tibbe-bot")),
            ]
        );
    }

    /// `fixtures/closed-issue-not-planned.json` is `ClosedIssueFields` as
    /// GitHub returned it for <https://github.com/tibbe/linewright/issues/305>,
    /// which its maintainer closed as not planned.
    #[test_log::test]
    fn an_issue_closed_as_not_planned_is_held_with_that_reason() {
        let issue: GqlClosedIssue =
            serde_json::from_str(include_str!("fixtures/closed-issue-not-planned.json")).unwrap();

        let closed = issue.into_closed(&Login::new("tibbe-bot")).unwrap();

        let ClosedKind::Issue { reason, .. } = closed.kind else {
            panic!("an issue");
        };
        assert_eq!(reason, Some(IssueCloseReason::NotPlanned));
    }

    /// The fixture with GitHub's other documented reasons
    /// (<https://docs.github.com/en/graphql/reference/enums#issuestatereason>).
    #[test_log::test]
    fn a_closed_issue_is_held_with_githubs_reason_and_none_where_github_gives_none() {
        let reason = |state_reason: Value| {
            let mut issue: Value =
                serde_json::from_str(include_str!("fixtures/closed-issue-not-planned.json"))
                    .unwrap();
            issue["stateReason"] = state_reason;
            let issue: GqlClosedIssue = serde_json::from_value(issue).unwrap();
            match issue.into_closed(&Login::new("tibbe-bot")).unwrap().kind {
                ClosedKind::Issue { reason, .. } => reason,
                ClosedKind::Pull { .. } => panic!("an issue"),
            }
        };

        assert_eq!(
            reason(json!("COMPLETED")),
            Some(IssueCloseReason::Completed)
        );
        assert_eq!(
            reason(json!("DUPLICATE")),
            Some(IssueCloseReason::Duplicate)
        );
        assert_eq!(reason(json!(null)), None);
    }

    /// `fixtures/open-pulls-listed.json` is the first page of the open pull
    /// requests listed for <https://github.com/cli/cli> on 2026-10-30. Of
    /// them, its maintainer `babakks` opened #11500, labeled #13013, was
    /// assigned by another to #13017, only commented on #14017, and did
    /// nothing on #9847.
    #[test_log::test]
    fn open_pull_requests_are_held_as_linewrights_own_or_as_a_persons_linewright_labeled_or_is_assigned_to()
     {
        let page: Page<Value> =
            serde_json::from_str(include_str!("fixtures/open-pulls-listed.json")).unwrap();

        let maintainer_as_linewright = Login::new("babakks");
        let held: BTreeMap<u64, Option<PullHeld>> = page
            .nodes
            .into_iter()
            .map(|pr| {
                let number = pr["number"].as_u64().unwrap();
                let signs: GqlPullSigns = serde_json::from_value(pr).unwrap();
                (number, signs.held(&maintainer_as_linewright))
            })
            .collect();

        let of = |numbers: &[u64]| -> Vec<Option<PullHeld>> {
            numbers.iter().map(|n| held[n]).collect()
        };
        assert_eq!(
            of(&[11500, 13013, 13017, 14017, 9847]),
            [
                Some(PullHeld::Linewrights),
                Some(PullHeld::Peoples),
                Some(PullHeld::Peoples),
                None,
                None,
            ]
        );
    }

    /// `fixtures/peoples-pulls.json` is `PeoplesPullFields` as GitHub
    /// returned it, by number, for pull requests of
    /// <https://github.com/cli/cli> on 2026-10-30: #13017, open, which
    /// `babakks` was assigned to; #9847, open, which `babakks` did nothing
    /// on; and #14664, which `babakks` commented on, closed.
    #[test_log::test]
    fn a_persons_pull_request_is_read_in_full_while_it_is_open_and_linewright_may_manage_it() {
        let response: GqlResponse<RepoData<BTreeMap<String, Option<GqlPeoplesPull>>>> =
            serde_json::from_str(include_str!("fixtures/peoples-pulls.json")).unwrap();
        let mut pulls = response.data.unwrap().repository;
        let mut read = |alias: &str| {
            pulls
                .remove(alias)
                .flatten()
                .unwrap()
                .read(&Login::new("babakks"))
        };

        assert_eq!(read("i13017"), (vec![Number(13016)], true));
        assert_eq!(read("i9847"), (vec![Number(9828)], false));
        assert_eq!(read("i14664"), (vec![], false));
    }

    /// `fixtures/pull-labeled.json` is `PullFields` as GitHub returned it
    /// for <https://github.com/tibbe/linewright/pull/817>, a spec change of
    /// `tibbe`'s that `tibbe-bot` assigned itself to and labeled designed.
    #[test_log::test]
    fn a_pull_request_lists_who_applied_each_label_when_and_is_worked_by_who_applied_one() {
        let pr: GqlPull = serde_json::from_str(include_str!("fixtures/pull-labeled.json")).unwrap();

        let pull = pr.into_pull(vec![], &BranchRules::default(), no_checks());

        assert_eq!(
            pull.labelings,
            [Labeling {
                label: "linewright:designed".into(),
                by: Some(Login::new("tibbe-bot")),
                at: at("2026-10-30T09:14:46Z"),
            }]
        );
        assert_eq!(pull.assignments.len(), 2);
        assert!(pull.worked_by(&Login::new("tibbe-bot")));
        assert!(!pull.worked_by(&Login::new("alice")));
    }

    /// `fixtures/pull-from-fork.json` is `PullFields` as GitHub returned it
    /// for <https://github.com/cli/cli/pull/14017>, open from a fork;
    /// `fixtures/pull-labeled.json`, as above, merged from a branch of the
    /// repository itself; and
    /// `fixtures/pull-check-run-concluded-in-progress.json` an open pull
    /// request from a branch of the repository itself.
    #[test_log::test]
    fn the_pushes_of_a_pull_request_are_read_only_while_it_is_open_from_a_branch_of_the_repository()
    {
        let read = |recorded: &str| serde_json::from_str::<GqlPull>(recorded).unwrap();

        assert!(!read(include_str!("fixtures/pull-from-fork.json")).pushes_readable());
        assert!(!read(include_str!("fixtures/pull-labeled.json")).pushes_readable());
        assert!(
            read(include_str!(
                "fixtures/pull-check-run-concluded-in-progress.json"
            ))
            .pushes_readable()
        );
    }

    /// `fixtures/merged-pull-commented.json` is `MergedFields` as GitHub
    /// returned it for <https://github.com/tibbe/linewright/pull/817>, as
    /// above, which `tibbe-bot` also commented on. Its timeline is kept to
    /// that comment.
    #[test_log::test]
    fn a_merged_pull_request_lists_its_comments_and_is_not_worked_by_who_only_commented_on_it() {
        let mut pr: Value =
            serde_json::from_str(include_str!("fixtures/merged-pull-commented.json")).unwrap();
        pr["timelineItems"]["nodes"]
            .as_array_mut()
            .unwrap()
            .retain(|item| item["__typename"] == "IssueComment");
        let pr: GqlMerged = serde_json::from_value(pr).unwrap();

        let merged = pr.into_merged(at("2026-10-30T09:05:41Z"), vec![]);

        assert_eq!(
            merged.events,
            [IssueEvent::Commented {
                by: Login::new("tibbe-bot"),
                at: at("2026-10-30T09:14:45Z"),
            }]
        );
        assert!(!merged.worked_by(&Login::new("tibbe-bot")));
    }

    /// `fixtures/labels.json` is the example response GitHub documents for
    /// listing a repository's labels
    /// (<https://docs.github.com/en/rest/issues/labels#list-labels-for-a-repository>).
    #[test_log::test(tokio::test)]
    async fn the_repositorys_labels_are_read_with_their_descriptions_from_every_page() {
        let documented: Vec<RestLabel> =
            serde_json::from_str(include_str!("fixtures/labels.json")).unwrap();
        let mut pages = vec![documented.clone(), documented[..1].to_vec(), documented].into_iter();
        let mut asked = vec![];

        let labels = every_page(2, |n| {
            asked.push(n);
            let page = pages.next().unwrap();
            async move { Ok(page) }
        })
        .await
        .unwrap();

        assert_eq!(asked, [1, 2]);
        let read = |name: &str, description: &str| label::RepoLabel {
            name: name.into(),
            description: Some(description.into()),
        };
        assert_eq!(
            labels
                .into_iter()
                .map(label::RepoLabel::from)
                .collect::<Vec<_>>(),
            [
                read("bug", "Something isn't working"),
                read("enhancement", "New feature or request"),
                read("bug", "Something isn't working"),
            ]
        );
    }

    /// As GitHub documents updating a label
    /// (<https://docs.github.com/en/rest/issues/labels#update-a-label>):
    /// `PATCH /repos/{owner}/{repo}/labels/{name}`, the name a path segment,
    /// with the new `description` in the body.
    #[test_log::test]
    fn a_label_named_with_a_colon_is_described_at_its_percent_encoded_name() {
        let (method, path, body) =
            describe_label_request("linewright:stalled", "Handed back in a stall");

        assert_eq!(method, Method::PATCH);
        assert_eq!(path, "/labels/linewright%3Astalled");
        assert_eq!(body, json!({"description": "Handed back in a stall"}));
    }

    /// One alias per path, each asking for the blob at `BRANCH:PATH`
    /// (<https://docs.github.com/en/graphql/reference/objects#repository>,
    /// `object`), the expression a variable of its own.
    #[test_log::test]
    fn files_are_read_in_one_query_an_alias_per_path() {
        let paths = [
            ".linewright/config.yaml".to_string(),
            ".linewright/prompts/triage.md".to_string(),
        ];

        let (query, variables) = files_query("tibbe", "linewright", "main", &paths);

        let compact: String = query.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            compact,
            "query($owner: String!, $name: String!, $f0: String!, $f1: String!) { \
             repository(owner: $owner, name: $name) { \
             f0: object(expression: $f0) { ... on Blob { text isBinary isTruncated } } \
             f1: object(expression: $f1) { ... on Blob { text isBinary isTruncated } } } }"
        );
        assert_eq!(
            variables,
            json!({
                "owner": "tibbe",
                "name": "linewright",
                "f0": "main:.linewright/config.yaml",
                "f1": "main:.linewright/prompts/triage.md",
            })
        );
    }

    /// As GitHub documents getting a tree
    /// (<https://docs.github.com/en/rest/git/trees#get-a-tree>):
    /// `GET /repos/{owner}/{repo}/git/trees/{tree_sha}?recursive=1`, the tree
    /// named as `BRANCH:DIR`, one percent-encoded path segment.
    #[test_log::test]
    fn a_directory_is_listed_from_its_tree_at_the_head_of_the_branch() {
        assert_eq!(
            tree_path("7-a/b", ".linewright/automations"),
            "/git/trees/7-a%2Fb%3A.linewright%2Fautomations?recursive=1"
        );
    }

    /// `fixtures/linewright-tree.json` is what GitHub returned for
    /// `main:.linewright` on <https://github.com/tibbe/linewright>.
    #[test_log::test]
    fn a_tree_lists_each_file_under_it_by_its_path_leaving_out_its_subtrees() {
        let tree = serde_json::from_str(include_str!("fixtures/linewright-tree.json")).unwrap();

        assert_eq!(
            files_listed(tree).unwrap(),
            [
                "automations/dependencies.md",
                "automations/image-tools.md",
                "automations/rust-toolchain.md",
            ]
        );
    }

    /// `fixtures/linux-tree-truncated.json` is what GitHub returned for
    /// `master` on <https://github.com/torvalds/linux>, cut here to its first
    /// three entries.
    #[test_log::test]
    fn a_tree_too_large_for_github_to_list_whole_is_an_error() {
        let tree =
            serde_json::from_str(include_str!("fixtures/linux-tree-truncated.json")).unwrap();

        assert!(files_listed(tree).is_err());
    }

    /// `fixtures/repository-files.json` is what GitHub returned for that
    /// query on <https://github.com/rust-lang/rust>, asking for a PNG
    /// image, a path with no file, a directory and the script `x`.
    #[test_log::test]
    fn files_read_are_by_path_with_binary_ones_marked_and_paths_with_no_file_left_out() {
        let paths = [
            "src/librustdoc/html/static/images/favicon-32x32.png",
            ".linewright/config.yaml",
            "src/librustdoc",
            "x",
        ]
        .map(String::from);
        let files = files_read(
            files_response(include_str!("fixtures/repository-files.json")),
            &paths,
        );

        assert_eq!(
            files.keys().collect::<Vec<_>>(),
            ["src/librustdoc/html/static/images/favicon-32x32.png", "x"]
        );
        assert_eq!(
            files["src/librustdoc/html/static/images/favicon-32x32.png"],
            Blob::Binary
        );
        let Blob::Text(x) = &files["x"] else {
            panic!("{:?}", files["x"]);
        };
        assert!(x.starts_with("#!/bin/sh\n"), "{x}");
    }

    /// `fixtures/repository-file-truncated.json` is what GitHub returned for
    /// that query on <https://github.com/torvalds/linux>, asking for
    /// `MAINTAINERS` (951 kB), its text cut here to its first line.
    #[test_log::test]
    fn a_file_too_large_for_github_to_give_whole_is_read_as_too_large() {
        let paths = ["MAINTAINERS".to_string()];

        let files = files_read(
            files_response(include_str!("fixtures/repository-file-truncated.json")),
            &paths,
        );

        assert_eq!(files, BTreeMap::from([(paths[0].clone(), Blob::TooLarge)]));
    }

    fn files_response(recorded: &str) -> BTreeMap<String, Option<GqlObject>> {
        let response: GqlResponse<RepoData<BTreeMap<String, Option<GqlObject>>>> =
            serde_json::from_str(recorded).unwrap();
        response.data.unwrap().repository
    }

    pub(super) fn github(token: &str) -> GitHub {
        GitHub {
            http: reqwest::Client::new(),
            api: API.into(),
            token: token.to_string(),
            owner: "owner".into(),
            name: "repo".into(),
            viewer: Viewer {
                login: "linewright".into(),
            },
            repository_id: Arc::default(),
            sending: Arc::default(),
            clock: Arc::new(skipping::Skipping::new(std::time::Duration::from_hours(1))),
            runs_listed: Arc::default(),
            checks_read: Arc::default(),
        }
    }

    fn answer(status: u16, headers: &[(&'static str, &str)], body: &str) -> Answer {
        let mut map = reqwest::header::HeaderMap::new();
        for (name, value) in headers {
            map.insert(*name, value.parse().unwrap());
        }
        Answer {
            request: UPLOAD.into(),
            status: StatusCode::from_u16(status).unwrap(),
            headers: map,
            body: body.to_string(),
        }
    }

    const UPLOAD: &str = "POST https://uploads.github.com/user-attachments/assets";

    /// As gh's `TestUpload` and `TestUploadAuthentication`
    /// (`internal/attachments/client_test.go` in cli/cli) expect it.
    #[test_log::test]
    fn an_attachment_is_uploaded_as_gh_uploads_it() {
        let request = github("github-token")
            .attach_request(1234, "shot.png", "image/png", b"the bytes".to_vec())
            .build()
            .unwrap();

        assert_eq!(request.method(), Method::POST);
        assert_eq!(
            request.url().as_str(),
            "https://uploads.github.com/user-attachments/assets?content_type=image%2Fpng&name=shot.png&repository_id=1234"
        );
        let header = |name: &str| request.headers()[name].to_str().unwrap().to_string();
        assert_eq!(header("Authorization"), "token github-token");
        assert_eq!(header("Content-Type"), "application/octet-stream");
        assert_eq!(header("Accept"), "application/vnd.github+json");
        assert_eq!(
            request.body().and_then(reqwest::Body::as_bytes),
            Some(&b"the bytes"[..])
        );
    }

    /// The answers in `fixtures/attachment-*.json` are gh's
    /// (`internal/attachments/client_test.go` in cli/cli), but for
    /// `attachment-forbidden.json`, whose message is GitHub's for a token
    /// that lacks a permission
    /// (<https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api#resource-not-accessible>).
    #[test_log::test]
    fn an_uploaded_attachment_gives_its_url() {
        let url = attached(
            UPLOAD,
            answer(201, &[], include_str!("fixtures/attachment-uploaded.json")),
        );

        assert_eq!(
            url.unwrap(),
            "https://github.com/user-attachments/assets/be9b3920"
        );
    }

    #[test_log::test]
    fn a_file_github_refuses_is_refused_with_githubs_reason() {
        let refused = attached(
            UPLOAD,
            answer(422, &[], include_str!("fixtures/attachment-refused.json")),
        );

        let Err(AttachError::RefusedFile { reason }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(
            reason,
            "Validation Failed; content_type is not included in the list of allowed content types"
        );
    }

    /// GitHub answers a token that cannot write with 404, as gh's
    /// `uploadPermissions` says.
    #[test_log::test]
    fn an_upload_not_found_refuses_the_token() {
        let refused = attached(
            UPLOAD,
            answer(404, &[], include_str!("fixtures/attachment-not-found.json")),
        );

        let Err(AttachError::RefusedToken { reason }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(reason, "Not Found");
    }

    #[test_log::test]
    fn an_upload_forbidden_refuses_the_token() {
        let refused = attached(
            UPLOAD,
            answer(403, &[], include_str!("fixtures/attachment-forbidden.json")),
        );

        let Err(AttachError::RefusedToken { reason }) = refused else {
            panic!("{refused:?}");
        };
        assert_eq!(reason, "Resource not accessible by personal access token");
    }

    /// GitHub's `answer` as reqwest gives it.
    fn response(answer: Answer) -> reqwest::Response {
        let mut response = axum::http::Response::builder().status(answer.status);
        for (name, value) in &answer.headers {
            response = response.header(name, value);
        }
        reqwest::Response::from(response.body(answer.body).unwrap())
    }

    /// A rate limit GitHub gives one request holds back the requests sent
    /// after it until it is waited out, as GitHub asks
    /// (<https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#exceeding-the-rate-limit>).
    #[test_log::test(tokio::test)]
    async fn a_rate_limit_holds_back_the_requests_sent_after_it_until_it_is_waited_out() {
        let clock = FakeClock::new();
        let sending = Sending::default();
        let limited = answer_once(UPLOAD, &sending, &clock, || {
            std::future::ready(Ok(response(answer(
                429,
                &[("retry-after", "120")],
                include_str!("fixtures/attachment-rate-limited.json"),
            ))))
        })
        .await;
        clock.advance(chrono::TimeDelta::seconds(1));
        let sent = std::sync::atomic::AtomicBool::new(false);
        let mut after = std::pin::pin!(answer_once(UPLOAD, &sending, &clock, || {
            sent.store(true, std::sync::atomic::Ordering::SeqCst);
            std::future::ready(Ok(response(answer(
                201,
                &[],
                include_str!("fixtures/attachment-uploaded.json"),
            ))))
        }));
        let held = futures_util::FutureExt::now_or_never(&mut after).is_none();
        clock.advance(chrono::TimeDelta::seconds(118));
        let held_until_just_before = futures_util::FutureExt::now_or_never(&mut after).is_none()
            && !sent.load(std::sync::atomic::Ordering::SeqCst);
        clock.advance(chrono::TimeDelta::seconds(1));
        let after = after.await;

        let Err(limited) = limited else {
            panic!("the rate limited request was answered");
        };
        assert_eq!(
            RequestFailed::in_chain(&limited).map(|failed| failed.by),
            Some(FailedBy::GitHub),
            "{limited:#}"
        );
        assert!(
            held && held_until_just_before,
            "sent before the limit was waited out"
        );
        after.unwrap();
    }

    /// A request queued behind as many as may be in flight is held back by
    /// a limit that one of them reaches while it waits.
    #[test_log::test(tokio::test)]
    async fn a_request_queued_behind_those_in_flight_waits_out_a_limit_one_of_them_reaches() {
        let clock = FakeClock::new();
        let sending = Sending::default();
        let (answered, answer_now) = tokio::sync::oneshot::channel::<()>();
        let spending = Box::pin(answer_once(UPLOAD, &sending, &clock, || async move {
            answer_now.await.unwrap();
            Ok(response(answer(
                201,
                &[("x-ratelimit-remaining", "0"), ("retry-after", "120")],
                include_str!("fixtures/attachment-uploaded.json"),
            )))
        }));
        let mut in_flight: Vec<std::pin::Pin<Box<dyn Future<Output = Result<Answer>> + '_>>> =
            vec![spending];
        for _ in 1..IN_FLIGHT {
            in_flight.push(Box::pin(answer_once(UPLOAD, &sending, &clock, || {
                std::future::pending()
            })));
        }
        for request in &mut in_flight {
            assert!(futures_util::FutureExt::now_or_never(request).is_none());
        }
        let sent = std::sync::atomic::AtomicBool::new(false);
        let mut queued = std::pin::pin!(answer_once(UPLOAD, &sending, &clock, || {
            sent.store(true, std::sync::atomic::Ordering::SeqCst);
            std::future::ready(Ok(response(answer(
                201,
                &[],
                include_str!("fixtures/attachment-uploaded.json"),
            ))))
        }));
        assert!(futures_util::FutureExt::now_or_never(&mut queued).is_none());

        answered.send(()).unwrap();
        let spent = in_flight.remove(0).await;
        drop(in_flight);
        let held = futures_util::FutureExt::now_or_never(&mut queued).is_none()
            && !sent.load(std::sync::atomic::Ordering::SeqCst);
        assert!(held, "sent before the limit was waited out");
        clock.advance(chrono::TimeDelta::seconds(120));
        let queued = queued.await;

        spent.unwrap();
        queued.unwrap();
    }

    /// [`Store::completed_attempts`] against a fake GitHub serving recorded
    /// workflow runs, as [`attempts_read`] checks it on each store.
    mod workflow_runs {
        use sha2::{Digest, Sha256};

        use super::*;
        use linewright_core::store::attempts_read::{self as read, LINEWRIGHT, REGISTER};

        /// What a fake GitHub holds of a repository's workflow runs.
        #[derive(Clone, Default)]
        struct Actions {
            /// Each run as GitHub gives it at its latest attempt, newest
            /// first once served.
            runs: Vec<Value>,
            /// Each earlier attempt as GitHub gives it, by its run and number.
            attempts: BTreeMap<(u64, u64), Value>,
        }

        /// The most runs GitHub lists for one filter
        /// (<https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-repository>).
        const LISTED_AT_MOST: usize = 1000;

        fn recorded(json: &str) -> Value {
            serde_json::from_str(json).unwrap()
        }

        /// tibbe/linewright's run 43463419555 at its fourth attempt, with
        /// its first three.
        fn re_run_three_times() -> Actions {
            Actions {
                runs: vec![recorded(
                    linewright_core::store::fixtures::WORKFLOW_RUN_RE_RUN_THREE_TIMES,
                )],
                attempts: BTreeMap::from([
                    (
                        (43_463_419_555, 1),
                        recorded(include_str!(
                            "fixtures/workflow-run-re-run-three-times-attempt-1.json"
                        )),
                    ),
                    (
                        (43_463_419_555, 2),
                        recorded(include_str!(
                            "fixtures/workflow-run-re-run-three-times-attempt-2.json"
                        )),
                    ),
                    (
                        (43_463_419_555, 3),
                        recorded(include_str!(
                            "fixtures/workflow-run-re-run-three-times-attempt-3.json"
                        )),
                    ),
                ]),
            }
        }

        fn fork_run_on_main() -> Value {
            recorded(linewright_core::store::fixtures::WORKFLOW_RUN_FORK_MAIN)
        }

        impl Actions {
            /// GitHub's answer to a listing of the runs with `query`: those
            /// created within its `created` range, in the order of `runs`,
            /// paged by its
            /// `per_page` and `page`, of at most [`LISTED_AT_MOST`], with the
            /// link to the next page, if any, under `base`.
            fn listing(&self, base: &str, path: &str, query: &str) -> (Value, Option<String>) {
                let params: BTreeMap<String, String> = form_urlencoded::parse(query.as_bytes())
                    .into_owned()
                    .collect();
                let range = &params["created"];
                let (from, to) = match range.strip_prefix(">=") {
                    Some(from) => (from, None),
                    None => {
                        let (from, to) = range.split_once("..").unwrap();
                        (from, Some(to))
                    }
                };
                let time = |time: &str| time.parse::<Timestamp>().unwrap();
                let matching: Vec<&Value> = self
                    .runs
                    .iter()
                    .filter(|run| {
                        let created = time(run["created_at"].as_str().unwrap());
                        created >= time(from) && to.is_none_or(|to| created <= time(to))
                    })
                    .collect();
                let per_page: usize = params.get("per_page").map_or(30, |n| n.parse().unwrap());
                let page: usize = params.get("page").map_or(1, |n| n.parse().unwrap());
                let listed = matching.len().min(LISTED_AT_MOST);
                let start = ((page - 1) * per_page).min(listed);
                let end = (page * per_page).min(listed);
                let body = json!({
                    "total_count": matching.len(),
                    "workflow_runs": matching[start..end],
                });
                let next = (end < listed).then(|| {
                    let mut params = params.clone();
                    params.insert("page".into(), (page + 1).to_string());
                    let next: String = form_urlencoded::Serializer::new(String::new())
                        .extend_pairs(&params)
                        .finish();
                    format!("{base}{path}?{next}")
                });
                (body, next)
            }
        }

        /// Each request a fake GitHub answered: its path and query, and the
        /// status it answered with.
        type Answered = Arc<std::sync::Mutex<Vec<(String, u16)>>>;

        /// A GitHub store on `repo`, served by a fake GitHub holding
        /// `actions`, which gives each listing an `ETag` and answers a request
        /// sending it in `If-None-Match` with 304, as GitHub does
        /// (<https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#use-conditional-requests-if-appropriate>);
        /// with what it answered.
        async fn serving_actions(repo: &str, actions: Actions) -> (GitHub, Answered) {
            use axum::http::{HeaderMap, StatusCode as Status, Uri};
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .unwrap_or_else(|e| panic!("serving GitHub's Actions: {e}"));
            let base = format!("http://{}", listener.local_addr().unwrap());
            let answered = Answered::default();
            let runs = format!("/repos/{repo}/actions/runs");
            let mut actions = actions;
            actions
                .runs
                .sort_by_key(|run| std::cmp::Reverse(run["created_at"].to_string()));
            let actions = Arc::new(actions);
            let app = axum::Router::new().fallback({
                let (base, answered) = (base.clone(), answered.clone());
                move |uri: Uri, headers: HeaderMap| {
                    let (base, answered, runs) = (base.clone(), answered.clone(), runs.clone());
                    let actions = actions.clone();
                    async move {
                        let path = uri.path();
                        let query = uri.query().unwrap_or_default();
                        let (status, link, body) = if path == runs {
                            let (body, next) = actions.listing(&base, path, query);
                            let body = body.to_string();
                            let etag = format!("W/\"{}\"", hex::encode(Sha256::digest(&body)));
                            if headers
                                .get("If-None-Match")
                                .is_some_and(|sent| sent == &*etag)
                            {
                                (Status::NOT_MODIFIED, None, (etag, String::new()))
                            } else {
                                let link = next.map(|next| format!("<{next}>; rel=\"next\""));
                                (Status::OK, link, (etag, body))
                            }
                        } else {
                            let attempt = path
                                .strip_prefix(&format!("{runs}/"))
                                .and_then(|rest| rest.split_once("/attempts/"))
                                .and_then(|(run, n)| {
                                    actions.attempts.get(&(run.parse().ok()?, n.parse().ok()?))
                                });
                            match attempt {
                                Some(attempt) => {
                                    (Status::OK, None, (String::new(), attempt.to_string()))
                                }
                                None => (Status::NOT_FOUND, None, (String::new(), "{}".into())),
                            }
                        };
                        answered
                            .lock()
                            .unwrap()
                            .push((uri.to_string(), status.as_u16()));
                        let (etag, body) = body;
                        let mut answer = axum::http::Response::builder().status(status);
                        if !etag.is_empty() {
                            answer = answer.header("ETag", etag);
                        }
                        if let Some(link) = link {
                            answer = answer.header("Link", link);
                        }
                        answer.body(axum::body::Body::from(body)).unwrap()
                    }
                }
            });
            tokio::spawn(async move { axum::serve(listener, app).await });
            let (owner, name) = repo.split_once('/').unwrap();
            let github = GitHub {
                api: base,
                owner: owner.into(),
                name: name.into(),
                ..github("token")
            };
            (github, answered)
        }

        /// The requests answered for the path `path`, with their statuses.
        fn asked(answered: &Answered, path: &str) -> Vec<(String, u16)> {
            answered
                .lock()
                .unwrap()
                .iter()
                .filter(|(uri, _)| uri.split('?').next() == Some(path))
                .cloned()
                .collect()
        }

        #[test_log::test]
        fn a_completed_run_is_read_with_who_caused_it_and_the_pull_requests_of_its_repository() {
            let recorded: serde_json::Value =
                serde_json::from_str(include_str!("fixtures/workflow-run-of-a-pull-request.json"))
                    .unwrap();
            let mut of_another = recorded.clone();
            of_another["pull_requests"][0]["base"]["repo"]["id"] = serde_json::json!(1);
            let read = |value: serde_json::Value| {
                let run: RestWorkflowRun = serde_json::from_value(value).unwrap();
                run.completed(&run).unwrap()
            };

            let attempt = read(recorded);
            assert_eq!(attempt.actor, Login::new("tibbe"));
            assert_eq!(attempt.pulls, [Number(1874)]);
            assert_eq!(attempt.branch.as_deref(), Some("cutover-pipeline"));
            assert_eq!(
                read(of_another).pulls,
                [],
                "a pull request of another repository whose head the run ran on is none of its"
            );
        }

        #[test_log::test(tokio::test)]
        async fn every_attempt_of_a_run_re_run_three_times_is_read_fetching_each_earlier_one_once()
        {
            let (github, answered) = serving_actions(LINEWRIGHT, re_run_three_times()).await;

            read::every_attempt_of_a_run_re_run_three_times_is_read(&github).await;

            for n in 1..=3 {
                let path = format!("/repos/{LINEWRIGHT}/actions/runs/43463419555/attempts/{n}");
                assert_eq!(asked(&answered, &path).len(), 1, "{path}");
            }
        }

        #[test_log::test(tokio::test)]
        async fn a_run_in_progress_is_left_out() {
            let mut actions = re_run_three_times();
            actions.runs.push(recorded(include_str!(
                "fixtures/workflow-run-in-progress.json"
            )));
            let (github, _) = serving_actions(LINEWRIGHT, actions).await;

            read::every_attempt_of_a_run_re_run_three_times_is_read(&github).await;
        }

        #[test_log::test(tokio::test)]
        async fn a_forks_run_on_a_branch_named_main_reads_with_no_branch() {
            let actions = Actions {
                runs: vec![fork_run_on_main()],
                ..Actions::default()
            };
            let (github, _) = serving_actions(REGISTER, actions).await;

            read::the_attempt_is_read(&github, read::fork_run_on_main()).await;
        }

        #[test_log::test(tokio::test)]
        async fn a_conclusion_outside_the_nine_reads_as_other() {
            let mut run = fork_run_on_main();
            run["conclusion"] = json!(read::UNKNOWN_CONCLUSION);
            let actions = Actions {
                runs: vec![run],
                ..Actions::default()
            };
            let (github, _) = serving_actions(REGISTER, actions).await;

            read::the_attempt_is_read(&github, read::concluded_outside_the_nine()).await;
        }

        /// GitHub answers 304 to a listing that has not changed since the
        /// `ETag` sent
        /// (<https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#use-conditional-requests-if-appropriate>):
        /// a poll in the same hour lists the runs at the same URL.
        #[test_log::test(tokio::test)]
        async fn a_poll_with_nothing_new_is_answered_304() {
            let (github, answered) = serving_actions(LINEWRIGHT, re_run_three_times()).await;

            read::a_poll_with_nothing_new_reads_the_same(&github).await;

            let listings = asked(&answered, &format!("/repos/{LINEWRIGHT}/actions/runs"));
            let statuses: Vec<u16> = listings.iter().map(|(_, status)| *status).collect();
            assert_eq!(statuses, [200, 304]);
            let query = listings[0].0.split_once('?').unwrap().1;
            let created = form_urlencoded::parse(query.as_bytes())
                .find(|(name, _)| name == "created")
                .unwrap()
                .1;
            assert_eq!(created, ">=2026-11-13T16:00:00Z");
        }

        /// GitHub lists at most 1000 runs for a filter
        /// (<https://docs.github.com/en/rest/actions/workflow-runs#list-workflow-runs-for-a-repository>),
        /// and lists none past them however many it counts.
        #[test_log::test(tokio::test)]
        async fn a_window_of_more_than_a_thousand_runs_is_read_in_narrower_ranges() {
            let run = recorded(linewright_core::store::fixtures::WORKFLOW_RUN_RE_RUN_THREE_TIMES);
            let since = read::re_run_created();
            let runs: Vec<Value> = (0..1200u64)
                .map(|n| {
                    let mut run = run.clone();
                    let created = since + TimeDelta::minutes(i64::try_from(n).unwrap());
                    run["id"] = json!(n + 1);
                    run["run_attempt"] = json!(1);
                    run["created_at"] = json!(query_time(created));
                    run
                })
                .collect();
            let (github, _) = serving_actions(
                LINEWRIGHT,
                Actions {
                    runs,
                    ..Actions::default()
                },
            )
            .await;

            let read = github
                .completed_attempts(since, &BTreeSet::new())
                .await
                .unwrap();

            let ids: BTreeSet<u64> = read.iter().map(|attempt| attempt.id.run.0).collect();
            assert_eq!(ids, (1..=1200).collect());
        }
    }
}

#[cfg(test)]
mod retry_tests {
    use std::cell::Cell;

    use linewright_core::store::{ReviewComment, ReviewEvent, Side};

    use super::*;

    const CREATE: &str = "POST /repos/tibbe/linewright/issues";

    /// The error of a request whose connection closes before GitHub answers,
    /// as #934's did.
    async fn lost_answer() -> anyhow::Error {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|e| panic!("binding: {e}"));
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut request).await;
        });
        let github = GitHub {
            api: format!("http://{address}"),
            ..github()
        };
        let answered = github
            .rest_once::<Value>(
                Method::POST,
                "/repos/tibbe/linewright/issues",
                Some(json!({})),
            )
            .await;
        answered.map_or_else(|e| e, |v| panic!("answered: {v}"))
    }

    fn github() -> GitHub {
        GitHub {
            http: reqwest::Client::new(),
            api: API.into(),
            token: "token".into(),
            owner: "tibbe".into(),
            name: "linewright".into(),
            viewer: Viewer {
                login: "tibbe-bot".into(),
            },
            repository_id: Arc::default(),
            sending: Arc::default(),
            clock: Arc::new(skipping::Skipping::new(std::time::Duration::from_hours(1))),
            runs_listed: Arc::default(),
            checks_read: Arc::default(),
        }
    }

    /// GitHub's answer of `status` to [`CREATE`], as the error of `fault`.
    fn answered(status: u16, fault: Fault) -> anyhow::Error {
        Answer {
            request: CREATE.into(),
            status: StatusCode::from_u16(status).unwrap(),
            headers: reqwest::header::HeaderMap::new(),
            body: String::new(),
        }
        .failing(fault)
        .into()
    }

    #[test_log::test(tokio::test)]
    async fn a_refusal_is_not_retried() {
        let mut tries = vec![Err(answered(422, Fault::Refused))].into_iter();
        let looked = Cell::new(false);

        let made: Result<Number> = retried_once(
            CREATE,
            &skipping::Skipping::new(std::time::Duration::from_hours(1)),
            || std::future::ready(tries.next().expect("a try left")),
            || async {
                looked.set(true);
                Ok(None)
            },
        )
        .await;

        let refusal = made.unwrap_err();
        assert_eq!(
            refusal.downcast_ref::<ErrorResponse>().unwrap().status,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert!(!looked.get());
    }

    #[test_log::test(tokio::test)]
    async fn a_second_failure_fails_saying_both() {
        let mut tries =
            vec![Err(lost_answer().await), Err(answered(503, Fault::GitHub))].into_iter();

        let made: Result<Number> = retried_once(
            CREATE,
            &skipping::Skipping::new(std::time::Duration::from_hours(1)),
            || std::future::ready(tries.next().expect("a try left")),
            finds_nothing,
        )
        .await;

        let error = format!("{:#}", made.unwrap_err());
        assert!(
            error.starts_with(&format!("{CREATE} failed twice")),
            "{error}"
        );
        assert!(
            error.contains("connection closed before message completed"),
            "{error}"
        );
        assert!(error.contains("503 Service Unavailable"), "{error}");
    }

    #[test_log::test(tokio::test)]
    async fn a_failed_look_fails_saying_what_the_write_met() {
        let mut tries = vec![Err(lost_answer().await)].into_iter();

        let made: Result<Number> = retried_once(
            CREATE,
            &skipping::Skipping::new(std::time::Duration::from_hours(1)),
            || std::future::ready(tries.next().expect("a try left")),
            || async { Err(answered(500, Fault::GitHub)) },
        )
        .await;

        let error = format!("{:#}", made.unwrap_err());
        assert!(
            error.contains("connection closed before message completed"),
            "{error}"
        );
        assert!(error.contains("500 Internal Server Error"), "{error}");
    }

    fn at(time: &str) -> Timestamp {
        time.parse().unwrap()
    }

    /// `fixtures/issues-created.json` is what GitHub returned for the six
    /// issues and pull requests `tibbe-bot` opened last on
    /// <https://github.com/tibbe/linewright>, newest first, cut here to the
    /// fields read. Among them is #934, whose answer was lost.
    fn issues_created() -> Vec<ListedIssue> {
        serde_json::from_str(include_str!("fixtures/issues-created.json")).unwrap()
    }

    /// The issue that would have been opened as the `index`th of
    /// `fixtures/issues-created.json`.
    fn opened_as(index: usize) -> NewIssue {
        let listed: Vec<Value> =
            serde_json::from_str(include_str!("fixtures/issues-created.json")).unwrap();
        NewIssue {
            title: listed[index]["title"].as_str().unwrap().into(),
            body: listed[index]["body"].as_str().unwrap().into(),
            labels: vec!["ready-for-human".into()],
        }
    }

    fn issue_934() -> NewIssue {
        opened_as(2)
    }

    #[test_log::test]
    fn an_issue_linewright_opened_since_the_request_is_found_by_its_title_and_body() {
        let made = issue_made(
            issues_created(),
            &Login::new("tibbe-bot"),
            &issue_934(),
            at("2026-11-01T09:29:22Z"),
        );

        assert_eq!(made, Some(Number(934)));
    }

    #[test_log::test]
    fn an_issue_someone_else_opened_is_not_taken_for_linewrights() {
        let made = issue_made(
            issues_created(),
            &Login::new("tibbe"),
            &issue_934(),
            at("2026-11-01T09:29:22Z"),
        );

        assert_eq!(made, None);
    }

    #[test_log::test]
    fn an_issue_opened_before_the_request_is_not_taken_for_its() {
        let made = issue_made(
            issues_created(),
            &Login::new("tibbe-bot"),
            &issue_934(),
            at("2026-11-01T09:31:00Z"),
        );

        assert_eq!(made, None);
    }

    #[test_log::test]
    fn a_pull_request_is_not_taken_for_an_issue() {
        let pull_935 = opened_as(0);

        let made = issue_made(
            issues_created(),
            &Login::new("tibbe-bot"),
            &pull_935,
            at("2026-11-01T09:45:00Z"),
        );

        assert_eq!(made, None);
    }

    /// `fixtures/issue-comments.json` is what GitHub returned for the
    /// comments on <https://github.com/tibbe/linewright/issues/930>, cut
    /// here to the fields read.
    fn comments_on_930() -> Vec<ListedComment> {
        serde_json::from_str(include_str!("fixtures/issue-comments.json")).unwrap()
    }

    const HANDED_BACK: &str = "Recording the run's outcome failed: POST /repos/tibbe/linewright/issues: error sending request for url (https://api.github.com/repos/tibbe/linewright/issues): client error (SendRequest): connection closed before message completed";

    #[test_log::test]
    fn a_comment_linewright_made_since_the_request_is_found_by_its_body_with_its_id() {
        assert_eq!(
            posted_comment(
                comments_on_930(),
                &Login::new("tibbe-bot"),
                HANDED_BACK,
                at("2026-11-01T09:29:23Z")
            ),
            Some(CommentId("IC_kwDOU_pihc8AAAABhsacrA".into()))
        );
    }

    #[test_log::test]
    fn a_comment_with_another_body_another_author_or_made_before_the_request_is_not_found() {
        let since = at("2026-11-01T09:29:23Z");

        assert_eq!(
            posted_comment(
                comments_on_930(),
                &Login::new("tibbe-bot"),
                "Another body",
                since
            ),
            None
        );
        assert_eq!(
            posted_comment(comments_on_930(), &Login::new("tibbe"), HANDED_BACK, since),
            None
        );
        assert_eq!(
            posted_comment(
                comments_on_930(),
                &Login::new("tibbe-bot"),
                HANDED_BACK,
                at("2026-11-01T09:31:00Z")
            ),
            None
        );
    }

    /// `fixtures/pull-reviews.json` is what GitHub returned for the reviews
    /// of <https://github.com/rust-lang/rust/pull/166923> on 2026-12-03.
    fn reviews_of_166923() -> Vec<ListedReview> {
        let response: GqlResponse<ReviewsData> =
            serde_json::from_str(include_str!("fixtures/pull-reviews.json")).unwrap();
        gql_data(response)
            .unwrap()
            .repository
            .pull_request
            .reviews
            .nodes
    }

    #[test_log::test]
    fn the_reviews_an_account_submitted_since_a_time_are_read_with_their_comments_in_order() {
        let since = at("2026-12-02T22:11:12Z");

        let earlier = reviews_since(
            reviews_of_166923(),
            &Login::new("paradoxicalguy"),
            at("2026-12-02T22:00:00Z"),
        );
        let since_then = reviews_since(reviews_of_166923(), &Login::new("paradoxicalguy"), since);
        let approved = reviews_since(reviews_of_166923(), &Login::new("weihanglo"), since);

        assert_eq!(earlier.len(), 2, "{earlier:?}");
        assert_eq!(
            since_then.len(),
            1,
            "a review submitted at the time is since it: {since_then:?}"
        );
        assert_eq!(since_then[0].body, "");
        assert_eq!(since_then[0].comments.len(), 1, "{since_then:?}");
        assert_eq!(approved.len(), 1, "{approved:?}");
        assert!(
            approved[0]
                .body
                .starts_with("Thank you both for fixing my oversight"),
            "{approved:?}"
        );
        assert_eq!(approved[0].comments, Vec::<String>::new());
        assert_eq!(
            reviews_since(reviews_of_166923(), &Login::new("tibbe-bot"), since),
            []
        );
    }

    /// The request of the documented example of
    /// <https://docs.github.com/en/rest/pulls/reviews#create-a-review-for-a-pull-request>,
    /// without its `commit_id`, for a comment on one line, and a comment on
    /// several.
    #[test_log::test]
    fn a_review_is_requested_with_its_event_body_and_comments_on_their_lines_and_sides() {
        let review = NewReview {
            event: ReviewEvent::RequestChanges,
            body: "This is close to perfect! Please address the suggested inline change.".into(),
            comments: vec![
                ReviewComment {
                    path: "file.md".into(),
                    line: 6,
                    start_line: None,
                    side: Side::Right,
                    body: "Please add more information here, and fix this typo.".into(),
                },
                ReviewComment {
                    path: "file.md".into(),
                    line: 9,
                    start_line: Some(7),
                    side: Side::Left,
                    body: "Why?".into(),
                },
            ],
        };

        assert_eq!(
            review_request(&review),
            json!({
                "body": "This is close to perfect! Please address the suggested inline change.",
                "event": "REQUEST_CHANGES",
                "comments": [
                    {
                        "path": "file.md",
                        "line": 6,
                        "side": "RIGHT",
                        "body": "Please add more information here, and fix this typo."
                    },
                    {
                        "path": "file.md",
                        "line": 9,
                        "side": "LEFT",
                        "start_line": 7,
                        "start_side": "LEFT",
                        "body": "Why?"
                    }
                ]
            })
        );
        assert_eq!(
            review_request(&NewReview {
                event: ReviewEvent::Approve,
                body: String::new(),
                comments: vec![],
            }),
            json!({ "event": "APPROVE", "comments": [] }),
            "a review without text sends none"
        );
    }

    /// `fixtures/pulls-by-head.json` is what GitHub returned for the pull
    /// requests from `tibbe:931-work-a-pull-request-by-a-facts-record-an` on
    /// <https://github.com/tibbe/linewright>, cut here to the fields read.
    #[test_log::test]
    fn a_pull_request_is_found_by_its_head_when_linewright_opened_it() {
        let listed = || -> Vec<ListedPull> {
            serde_json::from_str(include_str!("fixtures/pulls-by-head.json")).unwrap()
        };

        assert_eq!(
            pull_made(listed(), &Login::new("tibbe-bot")),
            Some(Number(935))
        );
        assert_eq!(pull_made(listed(), &Login::new("tibbe")), None);
    }

    /// `fixtures/thread-comments.json` is what GitHub returned for the
    /// comments of a review thread on
    /// <https://github.com/tibbe/linewright/pull/862>: `tibbe`'s, then
    /// `tibbe-bot`'s reply.
    fn thread_on_862() -> Vec<ThreadComment> {
        let response: GqlResponse<ThreadData> =
            serde_json::from_str(include_str!("fixtures/thread-comments.json")).unwrap();
        response.data.unwrap().node.comments.nodes
    }

    /// What GitHub answers the query of [`GitHub::review_thread`] with,
    /// in `fixture`.
    fn thread_node(fixture: &str) -> Option<ReviewThreadNode> {
        let response: GqlResponse<ReviewThreadData> = serde_json::from_str(fixture).unwrap();
        response.data.unwrap().node
    }

    /// The numeric id of <https://github.com/tibbe/linewright>.
    const LINEWRIGHT_REPOSITORY: u64 = 1_408_918_149;

    /// `fixtures/review-thread.json` is what GitHub returned for a review
    /// thread of <https://github.com/tibbe/linewright/pull/862>.
    #[test_log::test]
    fn a_thread_of_the_repository_is_shown_with_its_pull_request() {
        assert_eq!(
            thread_shown(
                thread_node(include_str!("fixtures/review-thread.json")),
                LINEWRIGHT_REPOSITORY
            ),
            Some(ThreadShown {
                pull: Number(862),
                resolved: false,
            })
        );
    }

    /// `fixtures/review-thread-other-repo.json` is what GitHub returned for
    /// a review thread of <https://github.com/cli/cli/pull/15159>, and
    /// `fixtures/review-thread-an-issue.json` for the ID of
    /// <https://github.com/tibbe/linewright/issues/2037>.
    #[test_log::test]
    fn a_thread_of_another_repository_or_a_node_that_is_no_thread_is_none() {
        assert_eq!(
            thread_shown(
                thread_node(include_str!("fixtures/review-thread-other-repo.json")),
                LINEWRIGHT_REPOSITORY
            ),
            None
        );
        assert_eq!(
            thread_shown(
                thread_node(include_str!("fixtures/review-thread-an-issue.json")),
                LINEWRIGHT_REPOSITORY
            ),
            None
        );
    }

    #[test_log::test]
    fn a_reply_linewright_made_since_the_request_is_found_by_its_body() {
        let since = at("2026-10-30T20:50:00Z");

        assert!(replied(
            thread_on_862(),
            &Login::new("tibbe-bot"),
            "Removed the comment from the test step.",
            since
        ));
        assert!(!replied(
            thread_on_862(),
            &Login::new("tibbe-bot"),
            "Don't narrate code or config.",
            since
        ));
        assert!(!replied(
            thread_on_862(),
            &Login::new("tibbe-bot"),
            "Removed the comment from the test step.",
            at("2026-10-30T20:52:00Z")
        ));
    }

    #[test_log::test]
    fn linewrights_comments_since_a_time_are_its_own_posted_then_or_later_in_order() {
        let bodies = |login: &str, since: &str| {
            comments_since(comments_on_930(), &Login::new(login), at(since))
        };
        let listed: Vec<Value> =
            serde_json::from_str(include_str!("fixtures/issue-comments.json")).unwrap();
        let body = |index: usize| listed[index]["body"].as_str().unwrap().to_string();

        assert_eq!(
            bodies("tibbe-bot", "2026-11-01T09:30:14Z"),
            [body(1), body(2)]
        );
        assert_eq!(bodies("tibbe-bot", "2026-11-01T09:46:10Z"), [body(2)]);
        assert_eq!(
            bodies("tibbe", "2026-11-01T09:00:00Z"),
            Vec::<String>::new()
        );
    }

    #[test_log::test]
    fn linewrights_issues_are_found_by_their_title_from_when_they_were_opened() {
        let title = "Which comments count as \"Linewright has commented on it this round\" for a blocked merge";
        let linewright = Login::new("tibbe-bot");

        assert_eq!(
            issues_titled(
                issues_created(),
                &linewright,
                title,
                at("2026-11-01T09:30:22Z")
            ),
            [Number(934)]
        );
        assert_eq!(
            issues_titled(
                issues_created(),
                &linewright,
                title,
                at("2026-11-01T09:30:23Z")
            ),
            Vec::<Number>::new()
        );
        assert_eq!(
            issues_titled(
                issues_created(),
                &Login::new("tibbe"),
                title,
                at("2026-11-01T09:00:00Z")
            ),
            Vec::<Number>::new()
        );
        assert_eq!(
            issues_titled(
                issues_created(),
                &linewright,
                "Work a pull request by a facts record and the first row that holds",
                at("2026-11-01T09:00:00Z")
            ),
            [Number(931)]
        );
    }

    #[test_log::test]
    fn a_pull_request_title_is_not_taken_for_an_issues() {
        assert_eq!(
            issues_titled(
                issues_created(),
                &Login::new("tibbe-bot"),
                "Take up a spec change by opening its issue",
                at("2026-11-01T09:00:00Z")
            ),
            Vec::<Number>::new()
        );
    }

    /// `fixtures/pulls-open-by-head.json` is what GitHub returned for the
    /// open pull requests from `tibbe:default-pipeline` on
    /// <https://github.com/tibbe/linewright>, cut here to the fields read.
    #[test_log::test]
    fn the_open_pull_request_of_a_branch_is_read_though_a_person_opened_it() {
        let listed: Vec<ListedPull> =
            serde_json::from_str(include_str!("fixtures/pulls-open-by-head.json")).unwrap();

        assert_eq!(open_of(&listed), Some(Number(1804)));
        assert_eq!(open_of(&[]), None);
    }

    /// `fixtures/sub-issues-listed.json` and `fixtures/blocked-by.json` are
    /// what GitHub returned for the sub-issues of
    /// <https://github.com/tibbe/linewright/issues/900> and the issues
    /// blocking #744, cut here to the fields read.
    #[test_log::test]
    fn a_link_is_found_by_the_linked_issues_id() {
        let sub_issues = || -> Vec<ListedIssueId> {
            serde_json::from_str(include_str!("fixtures/sub-issues-listed.json")).unwrap()
        };
        let blocked_by: Vec<ListedIssueId> =
            serde_json::from_str(include_str!("fixtures/blocked-by.json")).unwrap();

        let issue_903_id = 6_142_173_193;
        let issue_743_id = 6_080_099_910;
        assert!(linked_already(&sub_issues(), issue_903_id));
        assert!(!linked_already(&sub_issues(), issue_743_id));
        assert!(linked_already(&blocked_by, issue_743_id));
    }
}

#[cfg(test)]
mod update_tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use axum::http::{Method as HttpMethod, StatusCode as Status, Uri};

    use super::*;

    const BEFORE: &str = "31859654f564891332c6299a483b8e11c0be1484";
    const AFTER: &str = "4ce0ed0f2a89eadbbce1b9638739bcefbe99cf8d";

    /// How far the store's clock sleeps, from where it starts, before it
    /// fails the test, saying the wait never stops.
    const HORIZON: Duration = Duration::from_secs(300);

    /// How many reads of the pull request after an update the fake GitHub
    /// answers before it refuses them, saying the wait never stops: one every
    /// [`UPDATE_READ_EVERY`] up to [`HORIZON`].
    const READS_UP_TO_THE_HORIZON: u64 = HORIZON.as_secs() / UPDATE_READ_EVERY.as_secs();

    /// What a fake GitHub was sent: the variables of each update of the
    /// branch, when by the store's clock it got the first of them, how
    /// many times it read the pull request, and when by the clock it read it
    /// after that update.
    #[derive(Default)]
    struct Sent {
        updates: Vec<Value>,
        updated_at: Option<tokio::time::Instant>,
        pull_reads: usize,
        pull_reads_after_update: Vec<tokio::time::Instant>,
    }

    /// A GitHub store on tibbe/linewright, served by a fake GitHub holding
    /// <https://github.com/tibbe/linewright/pull/1845> as
    /// `fixtures/pull-1845.json` records it, compared with `main` as
    /// `compared` (a recorded comparison). After an update it gives the pull
    /// request's head as [`BEFORE`] for `reads_before_the_move` reads, and as
    /// [`AFTER`] from then on. It answers `updatePullRequestBranch` as GitHub
    /// documents it
    /// (<https://docs.github.com/en/graphql/reference/mutations#updatepullrequestbranch>).
    /// The store waits by the [`skipping::Skipping`] it gives too, so only the
    /// store's own sleeps move the time, never the I/O. Past
    /// [`READS_UP_TO_THE_HORIZON`] reads after an update, it refuses them.
    async fn serving(
        compared: &'static str,
        reads_before_the_move: usize,
    ) -> (GitHub, Arc<Mutex<Sent>>, Arc<skipping::Skipping>) {
        let clock = Arc::new(skipping::Skipping::new(HORIZON));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|e| panic!("serving GitHub: {e}"));
        let base = format!("http://{}", listener.local_addr().unwrap());
        let sent = Arc::new(Mutex::new(Sent::default()));
        let app = axum::Router::new().fallback({
            let sent = sent.clone();
            let clock = clock.clone();
            move |method: HttpMethod, uri: Uri, body: String| {
                let sent = sent.clone();
                let clock = clock.clone();
                async move {
                    let mut sent = sent.lock().unwrap();
                    match (method, uri.path()) {
                        (HttpMethod::GET, path)
                            if path
                                == format!("/repos/tibbe/linewright/compare/main...{BEFORE}") =>
                        {
                            (Status::OK, compared.to_string())
                        }
                        (HttpMethod::POST, "/graphql") => {
                            let request: Value = serde_json::from_str(&body).unwrap();
                            let query = request["query"].as_str().unwrap_or_default();
                            if query.contains("updatePullRequestBranch") {
                                sent.updates.push(request["variables"].clone());
                                sent.updated_at.get_or_insert(clock.instant());
                                let answer = json!({"data": {"updatePullRequestBranch": {"clientMutationId": null}}});
                                return (Status::OK, answer.to_string());
                            }
                            sent.pull_reads += 1;
                            if sent.updated_at.is_some() {
                                sent.pull_reads_after_update.push(clock.instant());
                            }
                            if sent.pull_reads_after_update.len() as u64 > READS_UP_TO_THE_HORIZON {
                                let refusal = format!(
                                    "read {} times after the update, more than one every {UPDATE_READ_EVERY:?} up to the horizon of {HORIZON:?}: the wait never stops",
                                    sent.pull_reads_after_update.len()
                                );
                                return (Status::BAD_REQUEST, refusal);
                            }
                            let after_reads = sent.pull_reads - 1;
                            let pull = include_str!("fixtures/pull-1845.json");
                            let pull = if sent.updated_at.is_some()
                                && after_reads > reads_before_the_move
                            {
                                pull.replace(BEFORE, AFTER)
                            } else {
                                pull.to_string()
                            };
                            let pull: Value = serde_json::from_str(&pull).unwrap();
                            let answer = json!({"data": {"repository": {"pullRequest": pull}}});
                            (Status::OK, answer.to_string())
                        }
                        _ => (Status::NOT_FOUND, "{}".to_string()),
                    }
                }
            }
        });
        tokio::spawn(async move { axum::serve(listener, app).await });
        let github = GitHub {
            http: reqwest::Client::new(),
            api: base,
            token: "token".into(),
            owner: "tibbe".into(),
            name: "linewright".into(),
            viewer: Viewer {
                login: "tibbe-bot".into(),
            },
            repository_id: Arc::default(),
            sending: Arc::default(),
            clock: clock.clone(),
            runs_listed: Arc::default(),
            checks_read: Arc::default(),
        };
        (github, sent, clock)
    }

    #[test_log::test(tokio::test)]
    async fn a_branch_behind_gives_the_head_once_github_moves_it() {
        let (github, sent, clock) = serving(include_str!("fixtures/compare-behind.json"), 2).await;

        let update = github
            .update_branch(Number(1845), UpdateMethod::Rebase)
            .await
            .unwrap();

        assert_eq!(update, BranchUpdate::Updated(git::CommitId::from(AFTER)));
        let sent = sent.lock().unwrap();
        assert_eq!(
            sent.updates,
            [json!({"id": "PR_kwDOU_pihc8AAAABTS-8RQ", "head": BEFORE, "method": "REBASE"})]
        );
        let updated_at = sent.updated_at.unwrap();
        let read_after: Vec<Duration> = sent
            .pull_reads_after_update
            .iter()
            .map(|read_at| *read_at - updated_at)
            .collect();
        assert_eq!(
            read_after,
            [1, 2, 3].map(Duration::from_secs),
            "the pull request read after the update"
        );
        assert_eq!(clock.instant() - updated_at, Duration::from_secs(3));
    }

    #[test_log::test(tokio::test)]
    async fn a_branch_behind_whose_head_github_never_moves_fails_at_the_limit() {
        let (github, sent, clock) =
            serving(include_str!("fixtures/compare-behind.json"), usize::MAX).await;

        let updated = github
            .update_branch(Number(1845), UpdateMethod::Merge)
            .await;

        assert_eq!(
            format!("{:#}", updated.unwrap_err()),
            format!("GitHub did not move the head of #1845 from {BEFORE} within 60s")
        );
        let sent = sent.lock().unwrap();
        let waited = clock.instant() - sent.updated_at.unwrap();
        assert!(
            waited >= Duration::from_secs(60) && waited < Duration::from_secs(61),
            "gave up {waited:?} after the update"
        );
        assert!(
            (60..=61).contains(&sent.pull_reads_after_update.len()),
            "read the pull request {} times after the update",
            sent.pull_reads_after_update.len()
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_branch_up_to_date_gives_its_head_sending_no_update() {
        let (github, sent, _) = serving(include_str!("fixtures/compare-ahead.json"), 0).await;

        let update = github
            .update_branch(Number(1845), UpdateMethod::Rebase)
            .await
            .unwrap();

        assert_eq!(update, BranchUpdate::Current(git::CommitId::from(BEFORE)));
        assert_eq!(sent.lock().unwrap().updates, Vec::<Value>::new());
    }

    #[test_log::test(tokio::test)]
    async fn a_read_that_fails_ends_the_wait_with_its_error() {
        let reads = std::cell::Cell::new(0);

        let moved = head_once_moved_from(
            Number(1845),
            &git::CommitId::from(BEFORE),
            &skipping::Skipping::new(std::time::Duration::from_hours(1)),
            || {
                reads.set(reads.get() + 1);
                std::future::ready(if reads.get() < 2 {
                    Ok(git::CommitId::from(BEFORE))
                } else {
                    Err(anyhow::anyhow!("GraphQL errors: rate limited"))
                })
            },
        )
        .await;

        let error = format!("{:#}", moved.unwrap_err());
        assert!(error.contains("GraphQL errors: rate limited"), "{error}");
        assert_eq!(reads.get(), 2);
    }
}

#[cfg(test)]
mod recording_tests {
    use axum::extract::{Path as UrlPath, Query};
    use axum::http::{HeaderMap, StatusCode as Status};

    use super::*;

    /// What GitHub answered, read with [`API_VERSION`], for each REST path
    /// under tibbe/linewright that recording #1130, #1155 and #1158 and the
    /// heads of `main` and `1158-no-such-branch` reads, on 2026-11-12, and
    /// that recording the properties reads, on 2026-11-15, and the workflow
    /// runs whose head is #1155's, on 2026-12-12: each listing's first page,
    /// and its second as none. A path filtered to a head ends in its
    /// `?head_sha=`.
    fn recorded(path: &str, page: Option<&str>) -> Option<(Status, &'static str)> {
        let found = |body| Some((Status::OK, body));
        let parentless = Some((
            Status::NOT_FOUND,
            include_str!("fixtures/rest-parent-not-found.json"),
        ));
        match (path, page) {
            (_, Some("2")) => found("[]"),
            ("issues/1158", None) => found(linewright_core::store::fixtures::REST_ISSUE_1158),
            ("issues/1158/comments", Some("1")) => {
                found(linewright_core::store::fixtures::REST_ISSUE_1158_COMMENTS)
            }
            ("issues/1158/parent", None) => {
                found(linewright_core::store::fixtures::REST_ISSUE_1158_PARENT)
            }
            ("issues/1158/dependencies/blocked_by", Some("1")) => {
                found(linewright_core::store::fixtures::REST_ISSUE_1158_BLOCKED_BY)
            }
            ("issues/1130", None) => found(linewright_core::store::fixtures::REST_ISSUE_1130),
            ("issues/1130/comments", Some("1")) => {
                found(linewright_core::store::fixtures::REST_ISSUE_1130_COMMENTS)
            }
            ("issues/1130/dependencies/blocked_by", Some("1")) => {
                found(linewright_core::store::fixtures::REST_ISSUE_1130_BLOCKED_BY)
            }
            ("issues/1155", None) => found(linewright_core::store::fixtures::REST_ISSUE_1155),
            ("issues/1155/comments", Some("1")) => {
                found(linewright_core::store::fixtures::REST_ISSUE_1155_COMMENTS)
            }
            ("issues/1155/dependencies/blocked_by", Some("1")) => {
                found(linewright_core::store::fixtures::REST_ISSUE_1155_BLOCKED_BY)
            }
            ("pulls/1155", None) => found(linewright_core::store::fixtures::REST_PULL_1155),
            ("commits/105fad64486a87d86d9d76242beb6e4aff6dd4e0/check-runs", None) => {
                found(linewright_core::store::fixtures::REST_CHECK_RUNS_1155)
            }
            ("commits/105fad64486a87d86d9d76242beb6e4aff6dd4e0/status", None) => {
                found(linewright_core::store::fixtures::REST_STATUS_1155)
            }
            ("actions/runs?head_sha=105fad64486a87d86d9d76242beb6e4aff6dd4e0", None) => {
                found(linewright_core::store::fixtures::REST_WORKFLOW_RUNS_1155)
            }
            ("issues/1130/parent" | "issues/1155/parent", None) => parentless,
            ("git/ref/heads/main", None) => found(include_str!("fixtures/rest-ref-main.json")),
            ("rules/branches/main", None) => {
                found(linewright_core::store::fixtures::REST_RULES_MAIN)
            }
            ("branches/main/protection", None) => Some((
                Status::NOT_FOUND,
                include_str!("fixtures/rest-protection-not-found.json"),
            )),
            ("git/ref/heads/1158-no-such-branch", None) => Some((
                Status::NOT_FOUND,
                include_str!("fixtures/rest-ref-not-found.json"),
            )),
            _ => None,
        }
    }

    /// A GitHub store on tibbe/linewright, served [`recorded`]'s answers to
    /// requests made with [`API_VERSION`], and refused any other.
    async fn serving_recorded() -> GitHub {
        serving_recorded_with_rules(None).await
    }

    /// [`serving_recorded`]'s store, answering a request for `main`'s rules
    /// with `rules` in place of the recorded list, when given.
    async fn serving_recorded_with_rules(rules: Option<(Status, &'static str)>) -> GitHub {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|e| panic!("serving the recorded answers: {e}"));
        serving_on(listener, rules)
    }

    /// What GitHub answered, read with [`API_VERSION`], for `main`'s rules on
    /// tibbe/linewright-contract, a private repository on a free plan, on
    /// 2026-11-16.
    fn rules_refused_by_plan() -> (Status, &'static str) {
        (
            Status::FORBIDDEN,
            include_str!("fixtures/rest-rules-refused-by-plan.json"),
        )
    }

    /// [`serving_recorded_with_rules`]'s store, served on `listener`, with
    /// the repository, tibbe-bot's account and the answer to
    /// [`properties::ISSUE_TYPES_AND_MERGE_METHODS_QUERY`] as GitHub gave them on 2026-11-15,
    /// and `main`'s rules as `rules`, when given.
    fn serving_on(
        listener: tokio::net::TcpListener,
        rules: Option<(Status, &'static str)>,
    ) -> GitHub {
        fn pinned(
            headers: &HeaderMap,
            answer: Option<(Status, &'static str)>,
        ) -> (Status, &'static str) {
            if headers
                .get("X-GitHub-Api-Version")
                .map(axum::http::HeaderValue::as_bytes)
                != Some(API_VERSION.as_bytes())
            {
                return (Status::BAD_REQUEST, "unpinned API version");
            }
            answer.unwrap_or((Status::IM_A_TEAPOT, "not recorded"))
        }
        async fn answer(
            UrlPath(path): UrlPath<String>,
            Query(query): Query<BTreeMap<String, String>>,
            headers: HeaderMap,
        ) -> (Status, &'static str) {
            let path = match query.get("head_sha") {
                Some(head) => format!("{path}?head_sha={head}"),
                None => path,
            };
            pinned(
                &headers,
                recorded(&path, query.get("page").map(String::as_str)),
            )
        }
        let fixed = |body: &'static str| {
            move |headers: HeaderMap| async move { pinned(&headers, Some((Status::OK, body))) }
        };
        let address = listener
            .local_addr()
            .expect("a bound listener has an address");
        let mut app = axum::Router::new().route(
            "/repos/tibbe/linewright/{*path}",
            axum::routing::get(answer),
        );
        if let Some(rules) = rules {
            app = app.route(
                "/repos/tibbe/linewright/rules/branches/main",
                axum::routing::get(move |headers: HeaderMap| async move {
                    pinned(&headers, Some(rules))
                }),
            );
        }
        let app = app
            .route(
                "/repos/tibbe/linewright",
                axum::routing::get(fixed(linewright_core::store::fixtures::REST_REPOSITORY)),
            )
            .route(
                "/user",
                axum::routing::get(fixed(linewright_core::store::fixtures::REST_USER)),
            )
            .route(
                "/graphql",
                axum::routing::post(fixed(
                    linewright_core::store::fixtures::GRAPHQL_ISSUE_TYPES_AND_MERGE_METHODS,
                )),
            );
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
            clock: Arc::new(skipping::Skipping::new(std::time::Duration::from_hours(1))),
            runs_listed: Arc::default(),
            checks_read: Arc::default(),
        }
    }

    fn resource(recorded: &str) -> Value {
        serde_json::from_str(recorded).unwrap()
    }

    #[test_log::test(tokio::test)]
    async fn items_are_recorded_as_githubs_rest_api_gives_them() {
        let github = serving_recorded().await;
        let numbers = [1130, 1155, 1158].into_iter().map(Number).collect();

        let items = github.record_items(&numbers).await.unwrap();

        let item = |number: u64, resources: &[(&str, &str)]| RecordedItem {
            number: Number(number),
            resources: resources
                .iter()
                .map(|(path, recorded)| (path.to_string(), resource(recorded)))
                .collect(),
        };
        assert_eq!(
            items,
            [
                item(
                    1130,
                    &[
                        (
                            "issues/1130",
                            linewright_core::store::fixtures::REST_ISSUE_1130
                        ),
                        (
                            "issues/1130/comments",
                            linewright_core::store::fixtures::REST_ISSUE_1130_COMMENTS
                        ),
                        (
                            "issues/1130/dependencies/blocked_by",
                            linewright_core::store::fixtures::REST_ISSUE_1130_BLOCKED_BY
                        ),
                    ]
                ),
                item(
                    1155,
                    &[
                        (
                            "issues/1155",
                            linewright_core::store::fixtures::REST_ISSUE_1155
                        ),
                        (
                            "issues/1155/comments",
                            linewright_core::store::fixtures::REST_ISSUE_1155_COMMENTS
                        ),
                        (
                            "issues/1155/dependencies/blocked_by",
                            linewright_core::store::fixtures::REST_ISSUE_1155_BLOCKED_BY
                        ),
                        (
                            "pulls/1155",
                            linewright_core::store::fixtures::REST_PULL_1155
                        ),
                        (
                            "commits/105fad64486a87d86d9d76242beb6e4aff6dd4e0/check-runs",
                            linewright_core::store::fixtures::REST_CHECK_RUNS_1155
                        ),
                        (
                            "commits/105fad64486a87d86d9d76242beb6e4aff6dd4e0/status",
                            linewright_core::store::fixtures::REST_STATUS_1155
                        ),
                        (
                            "actions/runs?head_sha=105fad64486a87d86d9d76242beb6e4aff6dd4e0",
                            linewright_core::store::fixtures::REST_WORKFLOW_RUNS_1155
                        ),
                    ]
                ),
                item(
                    1158,
                    &[
                        (
                            "issues/1158",
                            linewright_core::store::fixtures::REST_ISSUE_1158
                        ),
                        (
                            "issues/1158/comments",
                            linewright_core::store::fixtures::REST_ISSUE_1158_COMMENTS
                        ),
                        (
                            "issues/1158/parent",
                            linewright_core::store::fixtures::REST_ISSUE_1158_PARENT
                        ),
                        (
                            "issues/1158/dependencies/blocked_by",
                            linewright_core::store::fixtures::REST_ISSUE_1158_BLOCKED_BY
                        ),
                    ]
                ),
            ]
        );
    }

    #[test_log::test(tokio::test)]
    async fn the_properties_are_recorded_as_github_gives_them() {
        let github = serving_recorded().await;

        let recorded = github.record_properties().await.unwrap();

        let settings =
            resource(linewright_core::store::fixtures::GRAPHQL_ISSUE_TYPES_AND_MERGE_METHODS);
        assert_eq!(
            recorded,
            [
                (
                    Property::Repository,
                    resource(linewright_core::store::fixtures::REST_REPOSITORY)
                ),
                (
                    Property::Account,
                    resource(linewright_core::store::fixtures::REST_USER)
                ),
                (
                    Property::IssueTypesAndMergeMethods,
                    settings["data"].clone()
                ),
                (
                    Property::Rules,
                    resource(linewright_core::store::fixtures::REST_RULES_MAIN)
                ),
                (Property::Protection, Value::Null),
            ]
            .into_iter()
            .collect()
        );
    }

    #[test_log::test(tokio::test)]
    async fn the_rules_are_recorded_as_null_when_github_refuses_them_for_the_plan() {
        let github = serving_recorded_with_rules(Some(rules_refused_by_plan())).await;

        let recorded = github.record_properties().await.unwrap();

        assert_eq!(recorded.resource(Property::Rules), Some(&Value::Null));
    }

    #[test_log::test(tokio::test)]
    async fn recording_the_properties_fails_when_github_refuses_the_rules_for_another_reason() {
        let github = serving_recorded_with_rules(Some((
            Status::FORBIDDEN,
            include_str!("fixtures/attachment-forbidden.json"),
        )))
        .await;

        let error = github.record_properties().await.unwrap_err();

        assert_eq!(
            error.downcast_ref::<ErrorResponse>().unwrap().status,
            StatusCode::FORBIDDEN
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_branch_has_no_rules_when_github_refuses_them_for_the_plan() {
        let github = serving_recorded_with_rules(Some(rules_refused_by_plan())).await;

        let rules = github.branch_rules("main", &RulesRead::default()).await;

        assert_eq!(*rules, BranchRules::default());
    }

    #[test_log::test(tokio::test)]
    async fn the_settings_and_identity_are_read_from_the_recorded_properties() {
        let github = serving_recorded().await;

        let settings = github.settings().await.unwrap();
        let identity = github.identity().await.unwrap();

        assert_eq!(settings.repo, "tibbe/linewright".parse::<Repo>().unwrap());
        assert_eq!(identity.login, Login::new("tibbe-bot"));
    }

    #[test_log::test(tokio::test)]
    async fn the_heads_are_of_the_branches_github_has() {
        let github = serving_recorded().await;

        let heads = github
            .heads(&["main".into(), "1158-no-such-branch".into()])
            .await
            .unwrap();

        assert_eq!(
            heads,
            BTreeMap::from([(
                "main".to_string(),
                git::CommitId::from("907d6f89ea31d416ede8b5230526b6d9b02c3901")
            )])
        );
    }
}

#[cfg(test)]
mod failing_tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use linewright_core::store::{FailedBy, RequestFailed};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::Instant;

    use super::*;

    /// How far the store's clock sleeps before it fails the test.
    const HORIZON: Duration = Duration::from_hours(2);

    /// How long the store's client waits for an answer in these tests.
    const NO_ANSWER_HERE: Duration = Duration::from_millis(300);

    /// What the fake GitHub does with a request.
    #[derive(Clone)]
    enum Scripted {
        /// Answers with the status, the headers and the body.
        Answer(u16, Vec<(&'static str, String)>, String),
        /// Closes the connection without answering.
        Close,
        /// Holds the connection open without answering.
        Hang,
    }

    fn answer(status: u16, headers: &[(&'static str, &str)], body: &str) -> Scripted {
        Scripted::Answer(
            status,
            headers
                .iter()
                .map(|(name, value)| (*name, value.to_string()))
                .collect(),
            body.to_string(),
        )
    }

    const VIEWER: &str = r#"{"data":{"viewer":{"login":"tibbe-bot"}}}"#;

    const REPOSITORY: &str = linewright_core::store::fixtures::REST_REPOSITORY;

    /// GitHub's documented answer to a merge
    /// (<https://docs.github.com/en/rest/pulls/pulls#merge-a-pull-request>).
    const MERGED: &str = r#"{"sha":"6dcb09b5b57875f334f61aebed695e2e4193db5e","merged":true,"message":"Pull Request successfully merged"}"#;

    const BEFORE_MERGE: &str = "31859654f564891332c6299a483b8e11c0be1484";

    /// GitHub's message for a secondary rate limit
    /// (<https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#about-secondary-rate-limits>).
    const SECONDARY_LIMIT: &str = r#"{"message":"You have exceeded a secondary rate limit. Please wait a few minutes before you try again.","documentation_url":"https://docs.github.com/rest/overview/rate-limits-for-the-rest-api"}"#;

    /// GitHub's answer to a GraphQL query over the rate limit
    /// (<https://docs.github.com/en/graphql/overview/rate-limits-and-query-limits-for-the-graphql-api#exceeding-the-rate-limit>).
    const GRAPHQL_LIMITED: &str = r#"{"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded for user ID 1."}]}"#;

    /// GitHub's refusal of a GraphQL query over the rate limit, as it gave
    /// it to Linewright with HTTP 200.
    const GRAPHQL_RATE_LIMIT: &str = r#"{"errors":[{"type":"RATE_LIMIT","code":"graphql_rate_limit","message":"API rate limit already exceeded for user ID 1."}]}"#;

    /// GitHub's message for a token that lacks a permission
    /// (<https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api#resource-not-accessible>).
    const NOT_ACCESSIBLE: &str = r#"{"message":"Resource not accessible by personal access token","documentation_url":"https://docs.github.com/rest/issues/labels#add-labels-to-an-issue","status":"403"}"#;

    /// A GitHub store on tibbe/linewright, served by a fake GitHub that
    /// does with each request the next of `script`, and the time by the
    /// store's clock at which each request came. The store waits by the
    /// [`skipping::Skipping`] it gives too.
    async fn scripted(
        script: Vec<Scripted>,
    ) -> (GitHub, Arc<Mutex<Vec<Instant>>>, Arc<skipping::Skipping>) {
        let clock = Arc::new(skipping::Skipping::new(HORIZON));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap_or_else(|e| panic!("serving GitHub: {e}"));
        let base = format!("http://{}", listener.local_addr().unwrap());
        let sent = Arc::new(Mutex::new(vec![]));
        tokio::spawn({
            let sent = sent.clone();
            let clock = clock.clone();
            async move {
                let mut script = script.into_iter();
                loop {
                    let (mut stream, _) = listener.accept().await.unwrap();
                    read_request(&mut stream).await;
                    sent.lock().unwrap().push(clock.instant());
                    match script.next().expect("a scripted answer left") {
                        Scripted::Answer(status, headers, body) => {
                            let mut response = format!(
                                "HTTP/1.1 {status} {}\r\ncontent-length: {}\r\ncontent-type: application/json\r\nconnection: close\r\n",
                                StatusCode::from_u16(status)
                                    .unwrap()
                                    .canonical_reason()
                                    .unwrap_or("Status"),
                                body.len()
                            );
                            for (name, value) in headers {
                                response.push_str(&format!("{name}: {value}\r\n"));
                            }
                            response.push_str("\r\n");
                            response.push_str(&body);
                            stream.write_all(response.as_bytes()).await.unwrap();
                            stream.shutdown().await.unwrap();
                        }
                        Scripted::Close => drop(stream),
                        Scripted::Hang => {
                            tokio::spawn(async move {
                                let _held = stream;
                                std::future::pending::<()>().await;
                            });
                        }
                    }
                }
            }
        });
        let github = GitHub {
            http: reqwest::Client::builder()
                .read_timeout(NO_ANSWER_HERE)
                .build()
                .unwrap(),
            api: base,
            token: "token".into(),
            owner: "tibbe".into(),
            name: "linewright".into(),
            viewer: Viewer {
                login: "tibbe-bot".into(),
            },
            repository_id: Arc::default(),
            sending: Arc::default(),
            clock: clock.clone(),
            runs_listed: Arc::default(),
            checks_read: Arc::default(),
        };
        (github, sent, clock)
    }

    /// Reads a request whole: its head, and as much body as its
    /// `content-length` says.
    async fn read_request(stream: &mut tokio::net::TcpStream) {
        let mut read = vec![];
        let mut buffer = [0; 4096];
        let head_end = loop {
            let n = stream.read(&mut buffer).await.unwrap();
            assert!(n > 0, "the request ended before its head did");
            read.extend_from_slice(&buffer[..n]);
            if let Some(at) = read.windows(4).position(|w| w == b"\r\n\r\n") {
                break at + 4;
            }
        };
        let head = String::from_utf8_lossy(&read[..head_end]).to_lowercase();
        let length: usize = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .map_or(0, |length| length.trim().parse().unwrap());
        while read.len() < head_end + length {
            let n = stream.read(&mut buffer).await.unwrap();
            assert!(n > 0, "the request ended before its body did");
            read.extend_from_slice(&buffer[..n]);
        }
    }

    /// A REST read of the repository, which makes nothing.
    async fn read_repository(github: &GitHub) -> Result<Value> {
        github.repo_request(Method::GET, "", None).await
    }

    async fn read_viewer(github: &GitHub) -> Result<Value> {
        github
            .graphql("query { viewer { login } }", json!({}))
            .await
    }

    fn failed(error: &anyhow::Error) -> RequestFailed {
        RequestFailed::in_chain(error)
            .unwrap_or_else(|| panic!("no failed request in {error:#}"))
            .clone()
    }

    /// Each way GitHub fails a request, by the request that reads it.
    fn githubs_failures() -> Vec<(&'static str, Scripted)> {
        vec![
            ("no answer: a closed connection", Scripted::Close),
            ("no answer: a timeout", Scripted::Hang),
            ("500", answer(500, &[], "")),
            ("502", answer(502, &[], "<html>Bad gateway</html>")),
            ("503", answer(503, &[], "")),
            ("429", answer(429, &[("retry-after", "5")], "")),
            (
                "403 for a secondary rate limit, by its message",
                answer(403, &[], SECONDARY_LIMIT),
            ),
            (
                "403 for a spent rate limit, by its headers",
                answer(
                    403,
                    &[("x-ratelimit-remaining", "0")],
                    r#"{"message":"API rate limit exceeded"}"#,
                ),
            ),
        ]
    }

    #[test_log::test(tokio::test)]
    async fn each_failure_of_githubs_is_retried_once() {
        for (failure, scripted_failure) in githubs_failures() {
            let (github, sent, _) =
                scripted(vec![scripted_failure, answer(200, &[], REPOSITORY)]).await;

            let read = read_repository(&github).await;

            assert_eq!(
                read.unwrap_or_else(|e| panic!("{failure}: {e:#}"))["id"],
                json!(1_408_918_149),
                "{failure}"
            );
            assert_eq!(sent.lock().unwrap().len(), 2, "{failure}");
        }
    }

    #[test_log::test(tokio::test)]
    async fn a_graphql_answer_that_is_rate_limited_is_retried_once() {
        let (github, sent, _) = scripted(vec![
            answer(200, &[("retry-after", "5")], GRAPHQL_LIMITED),
            answer(200, &[], VIEWER),
        ])
        .await;

        let read = read_viewer(&github).await.unwrap();

        assert_eq!(read, json!({"viewer": {"login": "tibbe-bot"}}));
        assert_eq!(sent.lock().unwrap().len(), 2);
    }

    #[test_log::test(tokio::test)]
    async fn a_failure_of_githubs_that_the_retry_meets_too_fails_as_githubs_with_what_it_gave() {
        for (failure, scripted_failure) in githubs_failures() {
            let (github, sent, _) =
                scripted(vec![scripted_failure.clone(), scripted_failure]).await;

            let error = read_repository(&github).await.unwrap_err();

            assert_eq!(failed(&error).by, FailedBy::GitHub, "{failure}: {error:#}");
            assert_eq!(sent.lock().unwrap().len(), 2, "{failure}");
        }
    }

    #[test_log::test(tokio::test)]
    async fn githubs_error_is_what_github_gave() {
        let (github, _, _) = scripted(vec![
            answer(502, &[], "<html>Bad gateway</html>"),
            answer(502, &[], "<html>Bad gateway</html>"),
        ])
        .await;

        let error = read_repository(&github).await.unwrap_err();

        assert_eq!(
            failed(&error),
            RequestFailed {
                by: FailedBy::GitHub,
                error: "502 Bad Gateway: <html>Bad gateway</html>".into(),
            }
        );
    }

    #[test_log::test(tokio::test)]
    async fn a_graphql_answer_rate_limited_on_the_retry_too_fails_as_githubs() {
        let (github, _, _) = scripted(vec![
            answer(200, &[("retry-after", "5")], GRAPHQL_LIMITED),
            answer(200, &[("retry-after", "5")], GRAPHQL_LIMITED),
        ])
        .await;

        let error = read_viewer(&github).await.unwrap_err();

        assert_eq!(failed(&error).by, FailedBy::GitHub, "{error:#}");
    }

    #[test_log::test(tokio::test)]
    async fn a_refusal_is_not_retried_and_fails_as_the_requests() {
        let refusals = [
            ("404", answer(404, &[], r#"{"message":"Not Found"}"#)),
            (
                "422",
                answer(422, &[], r#"{"message":"Validation Failed","errors":[]}"#),
            ),
            (
                "403 for a permission",
                answer(403, &[("x-ratelimit-remaining", "4999")], NOT_ACCESSIBLE),
            ),
        ];
        for (refusal, scripted_refusal) in refusals {
            let (github, sent, _) = scripted(vec![scripted_refusal]).await;

            let error = read_repository(&github).await.unwrap_err();

            assert_eq!(failed(&error).by, FailedBy::Request, "{refusal}: {error:#}");
            assert_eq!(sent.lock().unwrap().len(), 1, "{refusal}");
        }
    }

    #[test_log::test(tokio::test)]
    async fn graphql_errors_other_than_a_rate_limit_fail_as_the_requests() {
        let (github, sent, _) = scripted(vec![answer(
            200,
            &[],
            r#"{"errors":[{"type":"NOT_FOUND","message":"Could not resolve to a node with the global id of 'x'."}]}"#,
        )])
        .await;

        let error = read_viewer(&github).await.unwrap_err();

        assert_eq!(failed(&error).by, FailedBy::Request, "{error:#}");
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    /// How long after the first request the fake GitHub got the second.
    fn waited(sent: &Mutex<Vec<Instant>>) -> Duration {
        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 2);
        sent[1] - sent[0]
    }

    /// The comment that GitHub posted for Linewright's handing back
    /// <https://github.com/tibbe/linewright/issues/930>, as it lists it: what
    /// it answers the `POST` that made it with too
    /// (<https://docs.github.com/en/rest/issues/comments#create-an-issue-comment>).
    /// Its time is moved on to after the store's clock starts.
    fn handed_back_930() -> Value {
        let mut listed: Vec<Value> =
            serde_json::from_str(include_str!("fixtures/issue-comments.json")).unwrap();
        let mut comment = listed.remove(1);
        comment["created_at"] = json!(query_time(skipping::wall_start()));
        comment
    }

    const HANDED_BACK_930: &str = "IC_kwDOU_pihc8AAAABhsacrA";

    #[test_log::test(tokio::test)]
    async fn a_posted_comment_is_given_by_the_node_id_github_answers_with() {
        let answered = handed_back_930().to_string();
        let (github, sent, _) = scripted(vec![answer(201, &[], &answered)]).await;

        let posted = github
            .comment(Number(930), handed_back_930()["body"].as_str().unwrap())
            .await;

        assert_eq!(posted.unwrap(), CommentId(HANDED_BACK_930.into()));
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[test_log::test(tokio::test)]
    async fn a_comment_whose_answer_is_lost_is_given_by_the_id_of_the_one_found_posted() {
        let listed = json!([handed_back_930()]).to_string();
        let (github, sent, _) = scripted(vec![Scripted::Close, answer(200, &[], &listed)]).await;

        let posted = github
            .comment(Number(930), handed_back_930()["body"].as_str().unwrap())
            .await;

        assert_eq!(posted.unwrap(), CommentId(HANDED_BACK_930.into()));
        assert_eq!(sent.lock().unwrap().len(), 2, "not posted again");
    }

    /// `fixtures/latest-comments-1924.json` is what GitHub answered the
    /// query of [`Store::latest_linewright_comment`] with for
    /// <https://github.com/tibbe/linewright/issues/1924> on 2026-12-23: a
    /// comment of tibbe-bot's, then one of tibbe's.
    #[test_log::test(tokio::test)]
    async fn linewrights_latest_comment_is_its_own_latest_whoever_commented_after_it() {
        let (github, _, _) = scripted(vec![answer(
            200,
            &[],
            include_str!("fixtures/latest-comments-1924.json"),
        )])
        .await;

        let latest = github.latest_linewright_comment(Number(1924)).await;

        assert_eq!(
            latest.unwrap(),
            Some(CommentId("IC_kwDOU_pihc8AAAABt_6_jg".into()))
        );
    }

    /// `fixtures/latest-comments-2154.json` is what GitHub answered the
    /// query of [`Store::latest_linewright_comment`] with for
    /// <https://github.com/tibbe/linewright/issues/2154> on 2026-12-23: a
    /// comment of tibbe's alone.
    #[test_log::test(tokio::test)]
    async fn an_item_that_only_others_commented_on_has_no_latest_comment_of_linewrights() {
        let (github, _, _) = scripted(vec![answer(
            200,
            &[],
            include_str!("fixtures/latest-comments-2154.json"),
        )])
        .await;

        let latest = github.latest_linewright_comment(Number(2154)).await;

        assert_eq!(latest.unwrap(), None);
    }

    #[test_log::test(tokio::test)]
    async fn a_merge_whose_answer_is_lost_is_not_sent_again_where_the_pull_request_merged() {
        let (github, sent, _) = scripted(vec![
            Scripted::Close,
            answer(200, &[], linewright_core::store::fixtures::REST_PULL_1155),
        ])
        .await;

        let merged = github
            .merge(Number(1155), BEFORE_MERGE, MergeMethod::Squash)
            .await;

        merged.unwrap();
        assert_eq!(sent.lock().unwrap().len(), 2);
    }

    #[test_log::test(tokio::test)]
    async fn a_merge_whose_answer_is_lost_is_sent_again_where_the_pull_request_did_not_merge() {
        let unmerged = linewright_core::store::fixtures::REST_PULL_1155
            .replace(r#""merged":true"#, r#""merged":false"#);
        let (github, sent, _) = scripted(vec![
            Scripted::Close,
            answer(200, &[], &unmerged),
            answer(200, &[], MERGED),
        ])
        .await;

        let merged = github
            .merge(Number(1155), BEFORE_MERGE, MergeMethod::Squash)
            .await;

        merged.unwrap();
        assert_eq!(sent.lock().unwrap().len(), 3);
    }

    #[test_log::test(tokio::test)]
    async fn a_retry_after_a_rate_limit_waits_for_retry_after() {
        let (github, sent, _) = scripted(vec![
            answer(
                403,
                &[("retry-after", "30"), ("x-ratelimit-remaining", "0")],
                SECONDARY_LIMIT,
            ),
            answer(200, &[], REPOSITORY),
        ])
        .await;

        read_repository(&github).await.unwrap();

        assert_eq!(waited(&sent), Duration::from_secs(30));
    }

    #[test_log::test(tokio::test)]
    async fn a_retry_after_a_spent_rate_limit_waits_until_it_resets() {
        let reset = reset_in_600_seconds();
        let (github, sent, _) = scripted(vec![
            answer(
                403,
                &[
                    ("x-ratelimit-remaining", "0"),
                    ("x-ratelimit-reset", &reset),
                ],
                r#"{"message":"API rate limit exceeded for user ID 1."}"#,
            ),
            answer(200, &[], REPOSITORY),
        ])
        .await;

        read_repository(&github).await.unwrap();

        let waited = waited(&sent);
        assert!(until_the_reset_in_600_seconds(waited), "{waited:?}");
    }

    /// `x-ratelimit-reset` for 600 seconds after the store's clock starts.
    fn reset_in_600_seconds() -> String {
        (skipping::wall_start() + chrono::TimeDelta::seconds(600))
            .timestamp()
            .to_string()
    }

    /// Whether `waited` is the 600 seconds until [`reset_in_600_seconds`],
    /// give or take the clock's second.
    fn until_the_reset_in_600_seconds(waited: Duration) -> bool {
        Duration::from_secs(598) <= waited && waited <= Duration::from_secs(600)
    }

    #[test_log::test(tokio::test)]
    async fn githubs_current_graphql_refusal_is_retried_once_the_limit_resets() {
        let reset = reset_in_600_seconds();
        let (github, sent, _) = scripted(vec![
            answer(
                200,
                &[
                    ("x-ratelimit-remaining", "0"),
                    ("x-ratelimit-reset", &reset),
                ],
                GRAPHQL_RATE_LIMIT,
            ),
            answer(200, &[], VIEWER),
        ])
        .await;

        let read = read_viewer(&github).await.unwrap();

        assert_eq!(read, json!({"viewer": {"login": "tibbe-bot"}}));
        let waited = waited(&sent);
        assert!(until_the_reset_in_600_seconds(waited), "{waited:?}");
    }

    #[test_log::test(tokio::test)]
    async fn an_answer_that_spends_the_limit_is_given_and_the_next_request_waits_until_it_resets() {
        let reset = reset_in_600_seconds();
        let (github, sent, _) = scripted(vec![
            answer(
                200,
                &[
                    ("x-ratelimit-remaining", "0"),
                    ("x-ratelimit-reset", &reset),
                ],
                REPOSITORY,
            ),
            answer(200, &[], REPOSITORY),
        ])
        .await;

        let first = read_repository(&github).await.unwrap();
        read_repository(&github).await.unwrap();

        assert_eq!(first["id"], json!(1_408_918_149));
        let waited = waited(&sent);
        assert!(until_the_reset_in_600_seconds(waited), "{waited:?}");
    }

    #[test_log::test(tokio::test)]
    async fn a_retry_after_a_rate_limit_that_gives_no_time_waits_a_minute() {
        let (github, sent, _) =
            scripted(vec![answer(429, &[], ""), answer(200, &[], REPOSITORY)]).await;

        read_repository(&github).await.unwrap();

        assert_eq!(waited(&sent), Duration::from_mins(1));
    }

    #[test_log::test(tokio::test)]
    async fn a_retry_after_a_server_error_waits_a_second() {
        let (github, sent, _) =
            scripted(vec![answer(502, &[], ""), answer(200, &[], REPOSITORY)]).await;

        read_repository(&github).await.unwrap();

        assert_eq!(waited(&sent), Duration::from_secs(1));
    }

    #[test_log::test(tokio::test)]
    async fn a_retry_waits_as_long_as_github_says_however_long() {
        let (github, sent, _) = scripted(vec![
            answer(429, &[("retry-after", "3600")], ""),
            answer(200, &[], REPOSITORY),
        ])
        .await;

        read_repository(&github).await.unwrap();

        assert_eq!(waited(&sent), Duration::from_hours(1));
    }
}
