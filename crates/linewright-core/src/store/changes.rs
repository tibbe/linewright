//! What the store shows of what changed since a time: the items, as
//! [`Store::changes`](super::Store::changes) and
//! [`Store::item`](super::Store::item) read them, and the completed attempts
//! of workflow runs.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::checks::JobId;
use crate::domain::{ChecksRead, Item, Login, Number, Openness, Timestamp};
use crate::store::json::{IssueJson, PullFieldsJson, StatusState};
use crate::workflow_run::{AttemptConclusion, AttemptId, CompletedAttempt};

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
    /// The pushes read before, whose paths and commits it need not read
    /// again.
    pub pushes: BTreeSet<PushId>,
    /// What it reads of the pushes and of the workflow runs.
    pub reads: StoreReads,
}

/// What a read of what changed reads of the pushes and of the workflow
/// runs. By default, all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreReads {
    pub pushes: PushReads,
    /// Whether it reads the completed attempts of workflow runs.
    pub attempts: bool,
}

impl Default for StoreReads {
    fn default() -> StoreReads {
        StoreReads {
            pushes: PushReads::Compared,
            attempts: true,
        }
    }
}

/// What a read of what changed reads of the pushes to the repository's
/// branches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushReads {
    /// None: a pull request of the repository's own has no push to its
    /// branch read.
    Skipped,
    /// Each push, as a push to a pull request's branch, but no push as
    /// [`Changes::pushes`] gives it.
    Listed,
    /// Each push, as a push to a pull request's branch and in
    /// [`Changes::pushes`] with what it changes.
    Compared,
}

/// What the store shows of what changed since a cursor.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Each issue and pull request that was updated since the cursor, that a
    /// comment updated since the cursor is on, or that is watched: Linewright's
    /// open pull requests and those of [`Watched`]. Each once.
    pub items: Vec<ItemRead>,
    /// The pushes to the repository's branches since the cursor, oldest
    /// first.
    pub pushes: Vec<PushRead>,
    /// The completed check suites of the commits whose CI was read with it,
    /// as [`Store::commits_ci`](super::Store::commits_ci) reads them:
    /// [`Store::changes`](super::Store::changes) leaves it empty.
    pub suites: Vec<SuiteRead>,
    /// The statuses, other than pending, of the same commits: the latest of
    /// each name on each commit.
    pub statuses: Vec<StatusRead>,
    /// The completed attempts of workflow runs, those that completed since the
    /// cursor among them.
    pub attempts: Vec<CompletedAttempt>,
    /// The checks on the heads of open pull requests, each pull request's
    /// at most once, as [`Store::head_checks`](super::Store::head_checks)
    /// reads them: [`Store::changes`](super::Store::changes) leaves it
    /// empty.
    pub head_checks: Vec<HeadChecks>,
}

impl Changes {
    /// The pull request #`number` among its items, where it has it.
    pub fn pull(&self, number: Number) -> Option<&StorePull> {
        self.items.iter().find_map(|item| match item {
            ItemRead::Pull(pull) if pull.json.number == number => Some(pull.as_ref()),
            ItemRead::Pull(_) | ItemRead::Issue(_) => None,
        })
    }
}

/// The checks on the head of an open pull request, with the excerpts of the
/// logs of the jobs whose checks failed, those that were read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadChecks {
    pub pull: Number,
    pub read: ChecksRead,
    /// The excerpt of each job's log that was read, by its job.
    pub logs: BTreeMap<JobId, String>,
}

/// What tells a push to a branch of the repository apart from every other
/// push, whether a read of what changed or a webhook delivery shows it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PushId {
    pub branch: String,
    /// The branch's head before it: `None` for a new branch.
    pub before: Option<String>,
    /// The branch's head after it.
    pub after: String,
}

/// A push to a branch of the repository, as the store or a webhook
/// delivery shows it, before its commits are compared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchPush {
    pub id: PushId,
    /// Who pushed: `None` where the store names no one.
    pub by: Option<Login>,
    pub at: Timestamp,
}

impl BranchPush {
    /// It, with `compared`, what it changes.
    pub fn read(self, compared: Compared) -> PushRead {
        PushRead {
            id: self.id,
            by: self.by,
            at: self.at,
            compared,
        }
    }
}

/// A push to a branch of the repository, with what it changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushRead {
    pub id: PushId,
    /// Who pushed: `None` where the store names no one.
    pub by: Option<Login>,
    pub at: Timestamp,
    /// What it changes, where it was not read before.
    pub compared: Compared,
}

impl PushRead {
    /// The commits whose CI a read of it reads: those
    /// that it pushes, where it was not read before, and its head.
    pub fn commits(&self) -> impl Iterator<Item = &String> {
        let pushed = match &self.compared {
            Compared::New { commits, .. } => commits.as_slice(),
            Compared::Known => &[],
        };
        pushed.iter().chain([&self.id.after])
    }
}

/// What a push changes, from a comparison of the branch's heads before and
/// after it: for a new branch, of the default branch's head and the new
/// branch's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Compared {
    /// A push not read before. Where the store cannot compare the two, as
    /// for a branch of a history of its own, both are empty.
    New {
        /// The paths of the files that it changes.
        paths: Vec<String>,
        /// The commits that it pushes.
        commits: Vec<String>,
    },
    /// A push read before, whose paths and commits are not read again.
    Known,
}

impl Compared {
    /// A push not read before whose heads the store cannot compare.
    pub fn uncomparable() -> Compared {
        Compared::New {
            paths: vec![],
            commits: vec![],
        }
    }
}

/// A commit's CI as the store shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitCi {
    pub commit: String,
    /// Its check suites that completed.
    pub suites: Vec<SuiteRead>,
    /// Its statuses other than pending: the latest of each name.
    pub statuses: Vec<StatusRead>,
    /// Whether its CI is still running: a status of it is pending, or a
    /// check suite of it has not completed and has a check run. A suite
    /// without a check run is not running, completed or not.
    pub running: bool,
}

/// A check suite that completed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SuiteRead {
    pub id: u64,
    pub commit: String,
    /// Its head branch: `None` where it has none, as for a fork's commit.
    pub branch: Option<String>,
    pub conclusion: AttemptConclusion,
    pub completed_at: Timestamp,
    /// Who caused it: `None` where the store names no one.
    pub by: Option<Login>,
    /// The pull requests of the repository that the store links to it.
    pub pulls: Vec<Number>,
}

/// A commit's status of one name, as it stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusRead {
    pub commit: String,
    pub context: String,
    pub state: StatusState,
    /// When it was given.
    pub at: Timestamp,
    /// Who gave it: `None` where the store names no one.
    pub by: Option<Login>,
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
        self.openness().is_open()
    }

    /// Whether it is open, or when it closed: an issue's close, and a pull
    /// request's merge, else its close.
    pub fn openness(&self) -> Openness {
        match self {
            ItemRead::Issue(issue) => issue.openness,
            ItemRead::Pull(pull) => pull.openness,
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
}

/// An issue, with what of its history an event is derived from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreIssue {
    /// Its comments: the latest hundred at most.
    pub json: IssueJson,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// Whether it is open, or when it was last closed.
    pub openness: Openness,
    pub assignees: Vec<Login>,
    /// Its labelings, assignments and closings, oldest first: the latest
    /// hundred at most.
    pub timeline: Vec<Happened>,
}

/// A change to an item that its timeline shows. Each says who made it,
/// `None` where the store names no one, as for a deleted account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Happened {
    Labeled {
        label: String,
        by: Option<Login>,
        at: Timestamp,
    },
    Assigned {
        assignee: Login,
        by: Option<Login>,
        at: Timestamp,
    },
    /// Closed, for a pull request without a merge.
    Closed {
        by: Option<Login>,
        at: Timestamp,
    },
    Reopened {
        by: Option<Login>,
        at: Timestamp,
    },
    /// A draft pull request marked ready for review.
    ReadyForReview {
        by: Option<Login>,
        at: Timestamp,
    },
    ReviewRequested {
        reviewer: Reviewer,
        by: Option<Login>,
        at: Timestamp,
    },
    /// A pull request added to the merge queue.
    Enqueued {
        by: Option<Login>,
        at: Timestamp,
    },
    /// A pull request leaving the merge queue unmerged: its removal by the
    /// merge is no departure.
    Dequeued {
        by: Option<Login>,
        at: Timestamp,
    },
    /// Commits pushed to a pull request's branch.
    HeadPushed {
        /// The branch's head after the push.
        commit: String,
        by: Option<Login>,
        at: Timestamp,
    },
}

/// Who a review is asked of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum Reviewer {
    Account(Login),
    /// A team of the repository's organization, by its slug.
    Team(String),
}

impl Happened {
    pub fn at(&self) -> Timestamp {
        match self {
            Happened::Labeled { at, .. }
            | Happened::Assigned { at, .. }
            | Happened::Closed { at, .. }
            | Happened::Reopened { at, .. }
            | Happened::ReadyForReview { at, .. }
            | Happened::ReviewRequested { at, .. }
            | Happened::Enqueued { at, .. }
            | Happened::Dequeued { at, .. }
            | Happened::HeadPushed { at, .. } => *at,
        }
    }

    /// Who made it: `None` where the store names no one, as for a deleted
    /// account.
    pub fn by(&self) -> Option<&Login> {
        match self {
            Happened::Labeled { by, .. }
            | Happened::Assigned { by, .. }
            | Happened::Closed { by, .. }
            | Happened::Reopened { by, .. }
            | Happened::ReadyForReview { by, .. }
            | Happened::ReviewRequested { by, .. }
            | Happened::Enqueued { by, .. }
            | Happened::Dequeued { by, .. }
            | Happened::HeadPushed { by, .. } => by.as_ref(),
        }
    }
}

/// A pull request, with what an event is derived from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorePull {
    /// Its comments and reviews: the latest hundred at most; its threads:
    /// the first hundred, each with its first hundred comments.
    pub json: PullFieldsJson,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// Whether it is open, or when it merged, else when it was last
    /// closed.
    pub openness: Openness,
    pub assignees: Vec<Login>,
    pub labels: Vec<String>,
    /// The commit at the head of its branch.
    pub head_commit: String,
    /// The commit at the head of its base branch, `None` where the base
    /// branch is gone.
    pub base_commit: Option<String>,
    /// The paths of the files that it changes.
    pub paths: Vec<String>,
    /// Its labelings, assignments, closings, reopenings, markings ready for
    /// review, review requests and merge queue entries and exits, the latest
    /// hundred at most, with the latest pushes to its branch, oldest first.
    pub timeline: Vec<Happened>,
    /// The accounts and teams that a review is asked of, and not yet given.
    pub requested: Vec<Reviewer>,
    /// `None` while it is not merged.
    pub merged: Option<Merged>,
    pub mergeable: Mergeable,
    pub merge_state: MergeState,
    /// The approvals of its latest hundred reviews, oldest first.
    pub approvals: Vec<Approval>,
    /// Its review threads, resolved or not: the first hundred, each with
    /// its first hundred comments.
    pub review_threads: Vec<ThreadIds>,
    /// The bodies of each review's comments, oldest first, by the review's
    /// ID. A reply in a thread is a review of its own.
    pub review_comments: BTreeMap<String, Vec<String>>,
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
/// Whether the pull request is a draft is [`PullFieldsJson::is_draft`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeState {
    /// Behind its base, which the repository requires it not to be.
    Behind,
    /// Blocked by what the repository requires, such as a review.
    Blocked,
    Clean,
    /// In conflict with its base.
    Dirty,
    /// Allowed, with hooks of the repository's that have not passed.
    HasHooks,
    /// Allowed, with checks that have not passed.
    Unstable,
    Unknown,
}
