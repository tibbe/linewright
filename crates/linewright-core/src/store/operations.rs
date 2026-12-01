//! The operations of the store, done from a stage's result: [`plan`] turns
//! an action and a result into the writes that it makes, checking what it
//! can before any of them, and [`execute`] does one write, at most once.

mod execute;
mod plan;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::attachments::{self, Refusal};
use crate::domain::{Item, Login, MergeMethod, Number, Timestamp, UpdateMethod};
use crate::git::CommitId;
use crate::pipeline::WorksOn;
use crate::secrets::{Held, Secrets};
use crate::store::{Categories, FoundSecrets};

pub use execute::execute;
pub use plan::plan;

/// What of a run its writes work on and with.
#[derive(Clone, Debug, Default)]
pub struct RunFacts {
    /// The run's item: `None` for a run without one.
    pub item: Option<Item>,
    /// The run's pull request, where it has one.
    pub pull: Option<Number>,
    /// The run's branch, where it has one.
    pub branch: Option<String>,
    /// The IDs of the review threads of the run's pull request.
    pub threads: Vec<String>,
    /// The people whose feedback the run was given.
    pub feedback_from: Vec<Login>,
    /// The run's clone, from which it pushes.
    pub clone: Option<PathBuf>,
    /// The head of the run's branch in the store when the run last pushed
    /// it or took it: `None` where the store had no such branch.
    pub taken: Option<CommitId>,
    /// The attachments directory of the session whose result is written.
    pub attachments: Option<attachments::Dir>,
    pub secrets: Secrets,
    /// The issues that the action filed so far, by their `id`.
    pub filed: BTreeMap<String, Number>,
}

/// What of the repository decides a run's writes.
#[derive(Clone, Debug)]
pub struct RepoFacts {
    pub categories: Categories,
    pub merge_method: MergeMethod,
    /// The required label, where `require-label` names one.
    pub required_label: Option<String>,
    /// The labels that the pipeline file names.
    pub pipeline_labels: Vec<String>,
}

impl RepoFacts {
    /// What becomes of the label `name` where the repository lacks it:
    /// created for `ready-for-human`, the required label and a label of the
    /// pipeline file, and left out otherwise.
    fn missing(&self, name: &str) -> Missing {
        let creatable = name == crate::domain::label::READY_FOR_HUMAN
            || self.required_label.as_deref() == Some(name)
            || self.pipeline_labels.iter().any(|label| label == name);
        if creatable {
            Missing::Create
        } else {
            Missing::LeaveOut
        }
    }

    fn label(&self, name: &str) -> Label {
        Label {
            name: name.to_string(),
            missing: self.missing(name),
        }
    }
}

/// A label that a write adds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub name: String,
    pub missing: Missing,
}

/// What a write does with a label that the repository lacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Missing {
    Create,
    LeaveOut,
}

/// One write to the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "write", rename_all = "kebab-case")]
pub enum Write {
    Comment {
        on: Number,
        body: String,
    },
    FileIssue(FileIssue),
    CloseIssue {
        issue: Number,
    },
    ClosePull {
        pull: Number,
    },
    AddLabel {
        on: Number,
        label: Label,
    },
    RemoveLabel {
        on: Number,
        label: String,
    },
    SetType {
        issue: Number,
        issue_type: String,
    },
    Assign {
        on: Number,
        person: Login,
    },
    Push {
        branch: String,
    },
    OpenPull(OpenPull),
    EditBody {
        pull: Number,
        body: String,
    },
    UpdateBranch {
        pull: Number,
        method: UpdateMethod,
    },
    Ready {
        pull: Number,
    },
    Merge {
        pull: Number,
        method: MergeMethod,
    },
    Reply {
        pull: Number,
        thread: String,
        body: String,
        resolve: bool,
    },
    RequestReview {
        pull: Number,
        reviewers: Vec<Login>,
    },
}

/// An issue to file, with its links to the run's item and to the other
/// issues of its list. Each link between two issues of the list is made
/// as the later of the two is filed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIssue {
    /// The `id` that the result gave it.
    pub id: String,
    pub title: String,
    pub body: String,
    pub labels: Vec<Label>,
    pub parent: Option<ParentOf>,
    /// The `id`s of the earlier issues of the list that block it.
    pub blocked_by: Vec<String>,
    /// The `id`s of the earlier issues of the list that it blocks.
    pub blocks: Vec<String>,
}

/// A pull request to open from the run's branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenPull {
    pub branch: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
    pub labels: Vec<Label>,
}

/// The issue that a filed issue is a sub-issue of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ParentOf {
    /// The run's item, an issue.
    Item(Number),
    /// An earlier issue of the list, by its `id`.
    Filed(String),
}

/// Whether `writes`, those that a run began, closed or merged `item`, which
/// the run holds. A merge of the run's pull request closes the issues that
/// the pull request closes too, the run's item among them.
pub fn closed_by(writes: &[Write], item: Number) -> bool {
    writes.iter().any(|write| match write {
        Write::Merge { .. } => true,
        Write::CloseIssue { issue } => *issue == item,
        Write::ClosePull { pull } => *pull == item,
        Write::Comment { .. }
        | Write::FileIssue(_)
        | Write::AddLabel { .. }
        | Write::RemoveLabel { .. }
        | Write::SetType { .. }
        | Write::Assign { .. }
        | Write::Push { .. }
        | Write::OpenPull(_)
        | Write::EditBody { .. }
        | Write::UpdateBranch { .. }
        | Write::Ready { .. }
        | Write::Reply { .. }
        | Write::RequestReview { .. } => false,
    })
}

/// Whether a write may have been made already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    /// Never begun before.
    Fresh,
    /// Begun at `at`, and not known to be done, as after a restart.
    Begun { at: Timestamp },
}

/// What a write made, or found made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "written", rename_all = "kebab-case")]
pub enum Written {
    /// It made nothing that a later write needs, or found the store already
    /// as it would have made it.
    Done,
    /// The issue of the list with `id` is #`number`.
    Filed { id: String, number: Number },
    /// The run's pull request is #`pull`.
    Opened { pull: Number },
    /// The store's branch is at `head`, which the run goes on from.
    Pushed { head: CommitId },
}

/// Why a write was not made.
#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    /// For a reason that the session can fix: its result goes back to it.
    #[error("{0}")]
    SendBack(Reason),
    /// For a reason that a retry could change.
    #[error(transparent)]
    Retry(anyhow::Error),
    /// For a reason that no retry changes.
    #[error(transparent)]
    Fail(anyhow::Error),
}

/// Why the writes of an action cannot be planned.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Unplanned {
    /// The result asks for what cannot be written: it goes back to the
    /// session with each reason.
    #[error("{}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))]
    SendBack(Vec<Reason>),
    /// The run lacks what the action works on, such as a pull request.
    #[error("the run has no {0:?} to work on")]
    Lacks(WorksOn),
    /// The result's key does not hold what its definition says, which a
    /// result checked against its schema always does.
    #[error("the result's `{key}` cannot be read: {error}")]
    Unreadable { key: &'static str, error: String },
}

/// Why Linewright sends a result back, each in the words of its part of
/// `prompts/parts/` ([`crate::prompts::reason`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Reason {
    DuplicateId {
        id: String,
    },
    ParentNotAnIssue {
        id: String,
    },
    UnknownParent {
        id: String,
    },
    UnknownBlocker {
        id: String,
    },
    /// The `id`s of a cycle, in its order.
    BlockingCycle {
        ids: Vec<String>,
    },
    UnknownType {
        issue_type: String,
        types: Vec<String>,
    },
    NoTypes {
        issue_type: String,
    },
    UnknownThread {
        thread: String,
    },
    HeldCredential(Held),
    /// The commits that the push would remove, by their full IDs.
    PushedOver {
        commits: Vec<String>,
    },
    PushedSecret(FoundSecrets),
    Attachment(Refusal),
    /// GitHub refused the attachment `file` itself.
    AttachmentRefused {
        file: String,
        reason: String,
    },
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::prompts::reason(self))
    }
}
