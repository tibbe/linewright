//! What the store shows of what changed since a time: the items, as
//! [`Store::changes`](super::Store::changes) and
//! [`Store::item`](super::Store::item) read them, and the completed attempts
//! of workflow runs.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::domain::{Check, Item, Login, Number, Timestamp};
use crate::store::json::{IssueJson, IssueState, ItemJson, PullJson, PullState};
use crate::workflow_run::{AttemptId, CompletedAttempt};

/// Where the last read of what changed left off: the next reads what was
/// updated at or after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Cursor(pub Timestamp);

/// What a read of what changed reads, or leaves out, beside what changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Watched {
    /// The pull requests that it reads whether they changed or not.
    pub pulls: BTreeSet<Number>,
    /// The attempts of workflow runs read before, which it need not read
    /// again.
    pub attempts: BTreeSet<AttemptId>,
}

/// What the store shows of what changed since a cursor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Each issue and pull request that was updated since the cursor, that a
    /// comment updated since the cursor is on, or that is watched: Linewright's
    /// open pull requests and those of [`Watched`]. Each once.
    pub items: Vec<ItemRead>,
    /// The completed attempts of workflow runs, those that completed since the
    /// cursor among them.
    pub attempts: Vec<CompletedAttempt>,
}

/// An issue or a pull request, as the store shows it now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemRead {
    Issue(Box<StoreIssue>),
    Pull(Box<StorePull>),
}

impl ItemRead {
    pub fn number(&self) -> Number {
        match self {
            ItemRead::Issue(issue) => issue.json.number,
            ItemRead::Pull(pull) => pull.json.number,
        }
    }

    pub fn item(&self) -> Item {
        match self {
            ItemRead::Issue(issue) => Item::Issue(issue.json.number),
            ItemRead::Pull(pull) => Item::Pull(pull.json.number),
        }
    }

    /// Whether it is open: an issue not closed, a pull request neither
    /// merged nor closed.
    pub fn is_open(&self) -> bool {
        match self {
            ItemRead::Issue(issue) => issue.json.state == IssueState::Open,
            ItemRead::Pull(pull) => pull.json.state == PullState::Open,
        }
    }

    pub fn assignees(&self) -> &[Login] {
        match self {
            ItemRead::Issue(issue) => &issue.assignees,
            ItemRead::Pull(pull) => &pull.assignees,
        }
    }

    pub fn updated_at(&self) -> Timestamp {
        match self {
            ItemRead::Issue(issue) => issue.updated_at,
            ItemRead::Pull(pull) => pull.updated_at,
        }
    }

    /// The item as `{{item}}` gives it, when it is the run's item.
    pub fn json(&self) -> ItemJson {
        match self {
            ItemRead::Issue(issue) => ItemJson {
                issue: Some(issue.json.clone()),
                pull_request: None,
            },
            ItemRead::Pull(pull) => ItemJson {
                issue: None,
                pull_request: Some(pull.json.clone()),
            },
        }
    }
}

/// An issue, with what of its history an event is derived from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreIssue {
    /// Its comments: the latest hundred at most.
    pub json: IssueJson,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub assignees: Vec<Login>,
    /// Its labelings, assignments and closings, oldest first: the latest
    /// hundred at most.
    pub timeline: Vec<Happened>,
}

/// A change to an item that its timeline shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Happened {
    Labeled {
        label: String,
        /// `None` where the store names no one, as for a deleted account.
        by: Option<Login>,
        at: Timestamp,
    },
    Assigned {
        assignee: Login,
        by: Option<Login>,
        at: Timestamp,
    },
    /// Closed, for a pull request without a merge.
    Closed { by: Option<Login>, at: Timestamp },
}

impl Happened {
    pub fn at(&self) -> Timestamp {
        match self {
            Happened::Labeled { at, .. }
            | Happened::Assigned { at, .. }
            | Happened::Closed { at, .. } => *at,
        }
    }

    /// Who made it: `None` where the store names no one, as for a deleted
    /// account.
    pub fn by(&self) -> Option<&Login> {
        match self {
            Happened::Labeled { by, .. }
            | Happened::Assigned { by, .. }
            | Happened::Closed { by, .. } => by.as_ref(),
        }
    }
}

/// A pull request, with what an event or a wait is derived from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorePull {
    /// Its comments and reviews: the latest hundred at most; its threads:
    /// the first hundred, each with its first hundred comments.
    pub json: PullJson,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub assignees: Vec<Login>,
    pub labels: Vec<String>,
    /// The commit at the head of its branch.
    pub head_commit: String,
    /// The commit at the head of its base branch, `None` where the base
    /// branch is gone.
    pub base_commit: Option<String>,
    /// The paths of the files that it changes.
    pub paths: Vec<String>,
    /// Its closings, oldest first: the latest hundred at most.
    pub timeline: Vec<Happened>,
    /// `None` while it is not merged.
    pub merged: Option<Merged>,
    pub mergeable: Mergeable,
    pub merge_state: MergeState,
    /// The checks on its head.
    pub checks: Vec<Check>,
    /// The approvals of its latest hundred reviews, oldest first.
    pub approvals: Vec<Approval>,
    /// Its review threads, resolved or not: the first hundred, each with
    /// its first hundred comments.
    pub review_threads: Vec<ThreadIds>,
}

/// A review that approved a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub by: Login,
    /// The commit that it approved.
    pub commit: String,
}

/// A review thread, by its ID and those of its comments, as a session is
/// given them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadIds {
    pub id: String,
    pub resolved: bool,
    /// Oldest first.
    pub comments: Vec<String>,
}

impl StorePull {
    /// Whether the store shows it in conflict with its base: `None` while the
    /// store has not worked out whether it is.
    pub fn conflicting(&self) -> Option<bool> {
        match (self.mergeable, self.merge_state) {
            (Mergeable::Conflicting, _) | (_, MergeState::Dirty) => Some(true),
            (Mergeable::Unknown, _) => None,
            (Mergeable::Mergeable, _) => Some(false),
        }
    }
}

/// The merge of a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    pub at: Timestamp,
    /// `None` where the store names no one.
    pub by: Option<Login>,
}

/// Whether a pull request can be merged without a conflict
/// (<https://docs.github.com/en/graphql/reference/enums#mergeablestate>).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mergeable {
    Mergeable,
    Conflicting,
    /// Not worked out yet.
    Unknown,
}

/// Whether a pull request's merge is allowed, and if not why
/// (<https://docs.github.com/en/graphql/reference/enums#mergestatestatus>).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeState {
    /// Behind its base, which the repository requires it not to be.
    Behind,
    /// Blocked by what the repository requires, such as a review.
    Blocked,
    Clean,
    /// In conflict with its base.
    Dirty,
    Draft,
    /// Allowed, with hooks of the repository's that have not passed.
    HasHooks,
    /// Allowed, with checks that have not passed.
    Unstable,
    Unknown,
}
