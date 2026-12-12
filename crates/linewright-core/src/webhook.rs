use std::borrow::Cow;
use std::fmt;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tracing::{info, info_span, warn};

use crate::clock::Clock;
use crate::domain::{Item, Number, Timestamp};
use crate::listening::{Address, Listening};
use crate::store::changes::{BranchPush, StatusRead, SuiteRead};
use crate::workflow_run::CompletedAttempt;

pub const SECRET_VARIABLE: &str = "LINEWRIGHT_WEBHOOK_SECRET";

#[derive(Clone, Debug)]
pub struct Webhooks {
    pub address: Address,
    pub secret: Secret,
}

#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Option<Secret> {
        (!value.is_empty()).then_some(Secret(value))
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// What a delivery names, and the change it carries where it carries one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivered {
    Item(Item),
    Ci(Ci),
    Push(BranchPush),
}

/// A delivery of a check run, a check suite, a commit status or a workflow
/// run: the change it shows that can be an event, as a poll reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ci {
    /// The commit alone, where the delivery shows no change that can be an
    /// event, such as a check run's.
    Commit(String),
    Suite(SuiteRead),
    Status(StatusRead),
    Attempt(CompletedAttempt),
}

impl Ci {
    /// The commit that it is about.
    pub fn commit(&self) -> &str {
        match self {
            Ci::Commit(commit) => commit,
            Ci::Suite(suite) => &suite.commit,
            Ci::Status(status) => &status.commit,
            Ci::Attempt(attempt) => &attempt.commit,
        }
    }
}

impl From<Item> for Delivered {
    fn from(item: Item) -> Delivered {
        Delivered::Item(item)
    }
}

impl fmt::Display for Delivered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Delivered::Item(item) => write!(f, "{item}"),
            Delivered::Ci(Ci::Commit(commit)) => write!(f, "commit {commit}"),
            Delivered::Ci(Ci::Suite(suite)) => {
                write!(f, "check suite {} of commit {}", suite.id, suite.commit)
            }
            Delivered::Ci(Ci::Status(status)) => {
                write!(f, "status {} of commit {}", status.context, status.commit)
            }
            Delivered::Ci(Ci::Attempt(attempt)) => write!(
                f,
                "attempt {} of workflow run {} on commit {}",
                attempt.id.attempt, attempt.id.run, attempt.commit
            ),
            Delivered::Push(push) => write!(
                f,
                "a push to branch {} from {} to {}",
                push.id.branch,
                push.id.before.as_deref().unwrap_or("nothing"),
                push.id.after
            ),
        }
    }
}

#[derive(Debug)]
pub enum Delivery {
    Accepted(Box<Delivered>),
    Ignored,
}

#[derive(Debug, thiserror::Error)]
pub enum Refusal {
    #[error("it has no signature (`X-Hub-Signature-256`)")]
    NoSignature,
    #[error("its signature does not match the secret")]
    WrongSignature,
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
}

impl Refusal {
    /// Only a signed delivery's says why, so a sender without the secret
    /// learns nothing.
    pub fn response(&self) -> (StatusCode, String) {
        match self {
            Refusal::NoSignature | Refusal::WrongSignature => {
                (StatusCode::UNAUTHORIZED, String::new())
            }
            Refusal::Unreadable(reason) => {
                (StatusCode::BAD_REQUEST, format!("refused: {reason}\n"))
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Unreadable {
    #[error("it names no event (`X-GitHub-Event`)")]
    NoEvent,
    #[error(
        "its content type (`Content-Type`) is {}, and Linewright reads only `application/json` and `application/x-www-form-urlencoded`",
        .0.as_deref().map_or("missing".into(), |got| format!("`{got}`"))
    )]
    ContentType(Option<String>),
    #[error("it is form-encoded and has no `payload` field")]
    NoPayloadField,
    #[error("Linewright cannot tell what its `{event}` payload names: {error}")]
    Payload {
        event: String,
        error: serde_json::Error,
    },
}

/// <https://docs.github.com/en/webhooks/webhook-events-and-payloads>
#[derive(Clone, Copy)]
enum Event {
    Issue,
    PullRequest,
    CheckRun,
    CheckSuite,
    Status,
    Push,
    WorkflowRun,
}

impl Event {
    fn parse(name: &str) -> Option<Event> {
        Some(match name {
            "issues" | "issue_comment" => Event::Issue,
            "pull_request" | "pull_request_review" | "pull_request_review_comment" => {
                Event::PullRequest
            }
            "check_run" => Event::CheckRun,
            "check_suite" => Event::CheckSuite,
            "status" => Event::Status,
            "push" => Event::Push,
            "workflow_run" => Event::WorkflowRun,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Headers<'a> {
    pub event: Option<&'a str>,
    pub content_type: Option<&'a str>,
    pub signature: Option<&'a str>,
}

/// <https://docs.github.com/en/webhooks/using-webhooks/validating-webhook-deliveries>
pub fn receive(secret: &Secret, headers: Headers, body: &[u8]) -> Result<Delivery, Refusal> {
    use hmac::{KeyInit, Mac};
    let signature = headers.signature.ok_or(Refusal::NoSignature)?;
    let signature = signature
        .strip_prefix("sha256=")
        .and_then(|hex| hex::decode(hex).ok())
        .ok_or(Refusal::WrongSignature)?;
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.0.as_bytes())
        .expect("HMAC takes a key of any length");
    mac.update(body);
    mac.verify_slice(&signature)
        .map_err(|_| Refusal::WrongSignature)?;
    let name = headers.event.ok_or(Unreadable::NoEvent)?;
    let Some(table_event) = Event::parse(name) else {
        return Ok(Delivery::Ignored);
    };
    let payload = Format::parse(headers.content_type)?.payload(body)?;
    read_delivery(table_event, &payload).map_err(|error| {
        Unreadable::Payload {
            event: name.to_string(),
            error,
        }
        .into()
    })
}

/// <https://docs.github.com/en/webhooks/using-webhooks/creating-webhooks#creating-a-repository-webhook>
#[derive(Clone, Copy)]
enum Format {
    Json,
    Form,
}

impl Format {
    /// <https://www.rfc-editor.org/rfc/rfc9110#name-media-type>
    fn parse(content_type: Option<&str>) -> Result<Format, Unreadable> {
        let unreadable = || Unreadable::ContentType(content_type.map(str::to_string));
        let media_type = content_type
            .and_then(|header| header.split(';').next())
            .map(str::trim)
            .ok_or_else(unreadable)?;
        if media_type.eq_ignore_ascii_case("application/json") {
            Ok(Format::Json)
        } else if media_type.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
            Ok(Format::Form)
        } else {
            Err(unreadable())
        }
    }

    fn payload(self, body: &[u8]) -> Result<Cow<'_, [u8]>, Unreadable> {
        match self {
            Format::Json => Ok(Cow::Borrowed(body)),
            Format::Form => form_urlencoded::parse(body)
                .find(|(name, _)| name == "payload")
                .map(|(_, payload)| Cow::Owned(payload.into_owned().into_bytes()))
                .ok_or(Unreadable::NoPayloadField),
        }
    }
}

fn read_delivery(event: Event, body: &[u8]) -> serde_json::Result<Delivery> {
    use serde_json::from_slice;
    #[derive(Deserialize)]
    struct Numbered {
        number: Number,
    }
    #[derive(Deserialize)]
    struct Issue {
        number: Number,
        pull_request: Option<serde::de::IgnoredAny>,
    }
    #[derive(Deserialize)]
    struct IssueEvent {
        issue: Issue,
    }
    #[derive(Deserialize)]
    struct PullRequestEvent {
        pull_request: Numbered,
    }
    #[derive(Deserialize)]
    struct Check {
        head_sha: String,
    }
    #[derive(Deserialize)]
    struct CheckRunEvent {
        check_run: Check,
    }
    let delivered = match event {
        Event::Issue => {
            let IssueEvent { issue } = from_slice(body)?;
            Delivered::Item(match issue.pull_request {
                Some(_) => Item::Pull(issue.number),
                None => Item::Issue(issue.number),
            })
        }
        Event::PullRequest => {
            let PullRequestEvent { pull_request } = from_slice(body)?;
            Delivered::Item(Item::Pull(pull_request.number))
        }
        Event::CheckRun => Delivered::Ci(Ci::Commit(
            from_slice::<CheckRunEvent>(body)?.check_run.head_sha,
        )),
        Event::CheckSuite => Delivered::Ci(payload::check_suite(body)?),
        Event::Status => Delivered::Ci(payload::status(body)?),
        Event::WorkflowRun => Delivered::Ci(payload::workflow_run(body)?),
        Event::Push => match payload::push(body)? {
            Some(push) => Delivered::Push(push),
            None => return Ok(Delivery::Ignored),
        },
    };
    Ok(Delivery::Accepted(Box::new(delivered)))
}

/// The CI deliveries' payloads
/// (<https://docs.github.com/en/webhooks/webhook-events-and-payloads>), read
/// into what a poll reads of the same change.
mod payload {
    use std::num::NonZeroU32;

    use serde::Deserialize;

    use super::Ci;
    use crate::domain::{Login, Number, Timestamp};
    use crate::store::changes::{BranchPush, PushId, StatusRead, SuiteRead};
    use crate::store::events::GHOST;
    use crate::store::json::StatusState;
    use crate::workflow_run::{
        AttemptConclusion, AttemptId, CompletedAttempt, Conclusion, WorkflowRunId,
    };

    #[derive(Deserialize)]
    struct User {
        login: String,
    }

    #[derive(Deserialize)]
    struct RepositoryId {
        id: u64,
    }

    #[derive(Deserialize, PartialEq)]
    #[serde(rename_all = "snake_case")]
    enum Status {
        Completed,
        #[serde(other)]
        NotCompleted,
    }

    /// The commit that a check suite or a workflow run is of, and whether
    /// it has completed.
    #[derive(Deserialize)]
    struct Head {
        head_sha: String,
        status: Option<Status>,
    }

    impl Head {
        /// Its commit alone where it has not completed; `None` where it has,
        /// and the payload holds its change.
        fn unfinished(self) -> Option<Ci> {
            (self.status != Some(Status::Completed)).then_some(Ci::Commit(self.head_sha))
        }
    }

    #[derive(Deserialize)]
    struct PullHead {
        sha: String,
    }

    #[derive(Deserialize)]
    struct PullBase {
        repo: RepositoryId,
    }

    #[derive(Deserialize)]
    struct LinkedPull {
        number: u64,
        head: Option<PullHead>,
        base: PullBase,
    }

    fn conclusion(wire: String) -> AttemptConclusion {
        match Conclusion::from_wire(&wire) {
            Some(known) => AttemptConclusion::Known(known),
            None => AttemptConclusion::Other(wire),
        }
    }

    fn login(user: Option<User>) -> Option<Login> {
        user.map(|user| Login::new(user.login))
    }

    /// <https://docs.github.com/en/webhooks/webhook-events-and-payloads#check_suite>
    pub(super) fn check_suite(body: &[u8]) -> serde_json::Result<Ci> {
        #[derive(Deserialize)]
        struct Named {
            check_suite: Head,
        }
        #[derive(Deserialize)]
        struct Event {
            check_suite: Suite,
            repository: RepositoryId,
            sender: Option<User>,
        }
        #[derive(Deserialize)]
        struct Suite {
            id: u64,
            head_sha: String,
            head_branch: Option<String>,
            /// The branch's head after the push that created the suite: `null`
            /// for a fork's commit, whose `head_branch` is the fork's
            /// (<https://docs.github.com/en/rest/checks/suites#get-a-check-suite>).
            after: Option<String>,
            conclusion: Option<String>,
            updated_at: Timestamp,
            #[serde(default)]
            pull_requests: Vec<LinkedPull>,
        }
        let Named { check_suite } = serde_json::from_slice(body)?;
        if let Some(unfinished) = check_suite.unfinished() {
            return Ok(unfinished);
        }
        let Event {
            check_suite: suite,
            repository,
            sender,
        } = serde_json::from_slice(body)?;
        let Some(wire) = suite.conclusion else {
            return Ok(Ci::Commit(suite.head_sha));
        };
        let pulls = suite
            .pull_requests
            .iter()
            .filter(|pull| {
                pull.head
                    .as_ref()
                    .is_some_and(|head| head.sha == suite.head_sha)
            })
            .filter(|pull| pull.base.repo.id == repository.id)
            .map(|pull| Number(pull.number))
            .collect();
        Ok(Ci::Suite(SuiteRead {
            id: suite.id,
            commit: suite.head_sha,
            branch: suite.head_branch.filter(|_| suite.after.is_some()),
            conclusion: conclusion(wire),
            completed_at: suite.updated_at,
            by: login(sender),
            pulls,
        }))
    }

    /// <https://docs.github.com/en/webhooks/webhook-events-and-payloads#status>
    pub(super) fn status(body: &[u8]) -> serde_json::Result<Ci> {
        #[derive(Deserialize)]
        struct Event {
            sha: String,
            context: String,
            state: String,
            created_at: Timestamp,
            sender: Option<User>,
        }
        let event: Event = serde_json::from_slice(body)?;
        let Some(state) = StatusState::from_name(&event.state) else {
            return Ok(Ci::Commit(event.sha));
        };
        Ok(Ci::Status(StatusRead {
            commit: event.sha,
            context: event.context,
            state,
            at: event.created_at,
            by: login(event.sender),
        }))
    }

    /// The commit that GitHub gives as a branch's head before its creation,
    /// or after its deletion.
    const NO_COMMIT: &str = "0000000000000000000000000000000000000000";

    /// <https://docs.github.com/en/webhooks/webhook-events-and-payloads#push>:
    /// `None` for a push to a tag, or one that deletes a branch.
    pub(super) fn push(body: &[u8]) -> serde_json::Result<Option<BranchPush>> {
        #[derive(Deserialize)]
        struct Event {
            #[serde(rename = "ref")]
            reference: String,
            before: String,
            after: String,
            repository: Repository,
            sender: Option<User>,
        }
        /// Its `pushed_at` is in Unix seconds, unlike the times of other
        /// payloads.
        #[derive(Deserialize)]
        struct Repository {
            pushed_at: i64,
        }
        let event: Event = serde_json::from_slice(body)?;
        let Some(branch) = event.reference.strip_prefix("refs/heads/") else {
            return Ok(None);
        };
        if event.after == NO_COMMIT {
            return Ok(None);
        }
        let at = Timestamp::from_timestamp(event.repository.pushed_at, 0).ok_or_else(|| {
            serde::de::Error::custom("its `repository.pushed_at` is out of range")
        })?;
        Ok(Some(BranchPush {
            id: PushId {
                branch: branch.to_string(),
                before: (event.before != NO_COMMIT).then_some(event.before),
                after: event.after,
            },
            by: login(event.sender),
            at,
        }))
    }

    /// <https://docs.github.com/en/webhooks/webhook-events-and-payloads#workflow_run>
    pub(super) fn workflow_run(body: &[u8]) -> serde_json::Result<Ci> {
        #[derive(Deserialize)]
        struct Named {
            workflow_run: Head,
        }
        #[derive(Deserialize)]
        struct Event {
            workflow_run: Run,
        }
        #[derive(Deserialize)]
        struct Repository {
            id: u64,
            full_name: String,
        }
        #[derive(Deserialize)]
        struct Run {
            id: WorkflowRunId,
            name: Option<String>,
            #[serde(rename = "run_attempt")]
            attempt: NonZeroU32,
            conclusion: Option<String>,
            created_at: Timestamp,
            updated_at: Timestamp,
            head_branch: Option<String>,
            head_sha: String,
            repository: Repository,
            head_repository: Option<RepositoryId>,
            triggering_actor: Option<User>,
            actor: Option<User>,
            #[serde(default)]
            pull_requests: Vec<LinkedPull>,
        }
        let Named { workflow_run } = serde_json::from_slice(body)?;
        if let Some(unfinished) = workflow_run.unfinished() {
            return Ok(unfinished);
        }
        let Event { workflow_run: run } = serde_json::from_slice(body)?;
        let Some(wire) = run.conclusion else {
            return Ok(Ci::Commit(run.head_sha));
        };
        let ours = run
            .head_repository
            .as_ref()
            .is_some_and(|head| head.id == run.repository.id);
        let id = AttemptId {
            run: run.id,
            attempt: run.attempt,
        };
        let actor = login(run.triggering_actor.or(run.actor)).unwrap_or_else(|| Login::new(GHOST));
        Ok(Ci::Attempt(CompletedAttempt {
            id,
            workflow: run.name.unwrap_or_default(),
            run_created_at: run.created_at,
            completed_at: run.updated_at,
            conclusion: conclusion(wire),
            branch: run.head_branch.filter(|_| ours),
            link: format!(
                "https://github.com/{}/actions/runs/{}/attempts/{}",
                run.repository.full_name, id.run, id.attempt
            ),
            actor,
            pulls: run
                .pull_requests
                .iter()
                .filter(|pull| pull.base.repo.id == run.repository.id)
                .map(|pull| Number(pull.number))
                .collect(),
            commit: run.head_sha,
        }))
    }
}

/// The deliveries accepted since they were last taken, each with when it
/// arrived, in the order they arrived.
#[derive(Clone, Default)]
pub struct Pending(Arc<PendingDeliveries>);

#[derive(Default)]
struct PendingDeliveries {
    deliveries: Mutex<Vec<(Delivered, Timestamp)>>,
    arrived: Notify,
}

impl Pending {
    pub fn add(&self, delivered: Delivered, arrived_at: Timestamp) {
        self.0
            .deliveries
            .lock()
            .unwrap()
            .push((delivered, arrived_at));
        self.0.arrived.notify_one();
    }

    pub async fn next(&self) -> Vec<(Delivered, Timestamp)> {
        loop {
            let deliveries = self.take();
            if !deliveries.is_empty() {
                return deliveries;
            }
            self.0.arrived.notified().await;
        }
    }

    pub fn take(&self) -> Vec<(Delivered, Timestamp)> {
        std::mem::take(&mut *self.0.deliveries.lock().unwrap())
    }
}

/// Ignored deliveries count as accepted.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct Received {
    pub last_accepted: Option<Timestamp>,
    pub refused: u64,
    /// Absent from the answers of a `serve` from before it was kept.
    #[serde(default)]
    pub last_refused: Option<Timestamp>,
}

impl Received {
    /// When a delivery was refused with none accepted since, if one was.
    pub fn refused_since_accepted(&self) -> Option<Timestamp> {
        self.last_refused.filter(|refused| {
            self.last_accepted
                .is_none_or(|accepted| accepted < *refused)
        })
    }
}

#[derive(Clone)]
pub struct Tally {
    received: Arc<Mutex<Received>>,
    clock: Arc<dyn Clock>,
}

impl Tally {
    pub fn get(&self) -> Received {
        *self.received.lock().unwrap()
    }

    fn accepted(&self) {
        self.received.lock().unwrap().last_accepted = Some(self.clock.now());
    }

    fn refused(&self) {
        let mut received = self.received.lock().unwrap();
        received.refused += 1;
        received.last_refused = Some(self.clock.now());
    }
}

pub struct Listener {
    address: SocketAddr,
    tally: Tally,
    listening: Listening,
}

/// <https://docs.github.com/en/webhooks/webhook-events-and-payloads#payload-cap>
const PAYLOAD_CAP: usize = 25 * 1024 * 1024;

impl Listener {
    pub async fn bind(
        webhooks: &Webhooks,
        pending: Pending,
        clock: Arc<dyn Clock>,
    ) -> anyhow::Result<Listener> {
        let socket = webhooks.address.bind("webhook-address").await?;
        let local = socket.local_addr()?;
        let secret = webhooks.secret.clone();
        let tally = Tally {
            received: Arc::default(),
            clock,
        };
        let router = Router::new()
            .fallback({
                let tally = tally.clone();
                move |headers, body| {
                    std::future::ready(answer(&secret, &pending, &tally, &headers, &body))
                }
            })
            .layer(DefaultBodyLimit::max(PAYLOAD_CAP));
        let listening = Listening::spawn(socket, router, "receiving webhook deliveries");
        info!(address = %local, "listening for webhook deliveries");
        Ok(Listener {
            address: local,
            tally,
            listening,
        })
    }

    /// The address it listens on, with the port the system chose for port 0.
    pub fn local_address(&self) -> SocketAddr {
        self.address
    }

    pub fn tally(&self) -> Tally {
        self.tally.clone()
    }

    pub async fn stop(self) {
        self.listening.stop().await;
    }
}

fn answer(
    secret: &Secret,
    pending: &Pending,
    tally: &Tally,
    headers: &HeaderMap,
    body: &Bytes,
) -> (StatusCode, String) {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let event = header("X-GitHub-Event");
    let span = info_span!(
        "webhook_delivery",
        event = %event.unwrap_or("none"),
        delivery = %header("X-GitHub-Delivery").unwrap_or("none"),
    );
    let _entered = span.enter();
    let read_by = Headers {
        event,
        content_type: header("Content-Type"),
        signature: header("X-Hub-Signature-256"),
    };
    match receive(secret, read_by, body) {
        Ok(Delivery::Accepted(delivered)) => {
            info!(%delivered, "accepted");
            pending.add(*delivered, tally.clock.now());
        }
        Ok(Delivery::Ignored) => info!("ignored: not a change Linewright acts on"),
        Err(refusal) => {
            warn!(reason = %refusal, "refused");
            tally.refused();
            return refusal.response();
        }
    }
    tally.accepted();
    (StatusCode::ACCEPTED, String::new())
}
