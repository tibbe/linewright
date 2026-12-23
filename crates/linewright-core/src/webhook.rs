use std::fmt;

use serde::{Deserialize, Serialize};

use crate::domain::{Item, Timestamp};
use crate::store::changes::{BranchPush, StatusRead, SuiteRead};
pub use crate::variable_names::WEBHOOK_SECRET_VARIABLE as SECRET_VARIABLE;
use crate::workflow_run::CompletedAttempt;

#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Option<Secret> {
        (!value.is_empty()).then_some(Secret(value))
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.0.as_bytes()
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

#[derive(Clone, Copy, Debug)]
pub struct Headers<'a> {
    pub event: Option<&'a str>,
    pub content_type: Option<&'a str>,
    pub signature: Option<&'a str>,
}

/// Verifies and decodes incoming webhook deliveries for a store.
pub trait Receiver: Send + Sync {
    fn receive(
        &self,
        secret: &Secret,
        headers: Headers<'_>,
        body: &[u8],
    ) -> Result<Delivery, Refusal>;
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
