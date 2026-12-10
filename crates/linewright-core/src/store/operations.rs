//! The writes to the store that outputs plan, and [`execute`], which makes
//! one write at most once.

mod execute;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::attachments::{self, Refusal};
use crate::domain::{Item, Login, MergeMethod, MergeMethods, Number, Timestamp, UpdateMethod};
use crate::git::CommitId;
use crate::outputs::{Cycle, IssueField, ItemRef, TemporaryId};
use crate::secrets::{Held, Secrets};
use crate::store::json::IssueState;
use crate::store::{Categories, FoundSecrets, HideReason, IssueStatus, MilestoneChange, NewReview};

pub use crate::domain::CloseAs;
pub use execute::{execute, lacking_label};

/// What of a run its writes work on and with.
#[derive(Clone, Debug, Default)]
pub struct RunFacts {
    /// The run's item: `None` for a run without one.
    pub item: Option<Item>,
    /// The run's pull request, where it has one.
    pub pull: Option<Number>,
    /// The run's branch, where it has one.
    pub branch: Option<String>,
    /// The run's clone, from which it pushes.
    pub clone: Option<PathBuf>,
    /// The head of the run's branch in the store when the run last pushed
    /// it or took it: `None` where the store had no such branch.
    pub taken: Option<CommitId>,
    /// The attachments directory of the session whose result is written.
    pub attachments: Option<attachments::Dir>,
    pub secrets: Secrets,
    /// The issues that the outputs of the result filed so far.
    pub filed: Vec<Number>,
}

/// What of the repository decides a run's writes.
#[derive(Clone, Debug)]
pub struct RepoFacts {
    pub categories: Categories,
    pub default_branch: String,
    /// The required label, where `require-label` names one.
    pub required_label: Option<String>,
    /// Linewright's account, which stays assigned to the items that a run
    /// holds.
    pub linewright: Login,
    /// The merge methods that the repository allows.
    pub merge_methods: MergeMethods,
}

impl RepoFacts {
    /// The repository's issue type that `name` names, whatever its case:
    /// `None` where it has none of that name.
    pub fn issue_type(&self, name: &str) -> Option<&str> {
        match &self.categories {
            Categories::IssueTypes(types) => types
                .iter()
                .find(|known| known.to_lowercase() == name.to_lowercase())
                .map(String::as_str),
            Categories::Labels => None,
        }
    }

    /// The label `name`, which an output gives: created where the
    /// repository lacks it if it is `ready-for-human` or the required
    /// label, or `create` says so.
    pub fn label(&self, name: &str, create: bool) -> Label {
        let creatable = create
            || name == crate::domain::label::READY_FOR_HUMAN
            || self.required_label.as_deref() == Some(name);
        Label {
            name: name.to_string(),
            missing: if creatable {
                Missing::Create
            } else {
                Missing::Fail
            },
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
    Fail,
}

/// One write to the store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "write", rename_all = "kebab-case")]
pub enum Write {
    Comment {
        on: Number,
        body: String,
    },
    /// Puts `body` in place of the text of the comment `comment`, by its ID
    /// as the session was given it.
    EditComment {
        comment: String,
        body: String,
    },
    FileIssue(FileIssue),
    /// Makes the issue `sub` a sub-issue of `parent`.
    LinkSubIssue {
        parent: Number,
        sub: Number,
    },
    /// Closes the issue as `close_as` says; done where it is closed
    /// already.
    CloseIssue {
        issue: Number,
        #[serde(default)]
        close_as: CloseAs,
    },
    UpdateIssue(IssueUpdate),
    /// Hides the comment `comment`, by its ID as the session was given it.
    HideComment {
        comment: String,
        reason: HideReason,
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
    /// Gives the issue the type `issue_type`, or none where it is `None`.
    SetType {
        issue: Number,
        issue_type: Option<String>,
    },
    /// Gives the issue the status `status`, which opens or closes it as
    /// its category says, with `duplicate_of` for a status of duplicates.
    SetStatus {
        issue: Number,
        status: IssueStatus,
        duplicate_of: Option<Number>,
    },
    SetField {
        issue: Number,
        field: IssueField,
    },
    /// Assigns `people` to the item: failed where the store refuses one.
    Assign {
        on: Number,
        people: Vec<Login>,
    },
    Unassign {
        on: Number,
        people: Vec<Login>,
    },
    /// Makes the store's `branch` the run's. Where `base` is given, there
    /// is nothing to push where the run's branch holds no commit that
    /// `base` lacks; else where the store's branch is already the run's.
    Push {
        branch: String,
        #[serde(default)]
        base: Option<String>,
    },
    /// Makes the branch of the pull request `pull` the run's branch.
    PushToPull {
        pull: Number,
    },
    OpenPull(OpenPull),
    EditBody {
        pull: Number,
        body: String,
    },
    EditTitle {
        pull: Number,
        title: String,
    },
    UpdateBranch {
        pull: Number,
        method: UpdateMethod,
    },
    Ready {
        pull: Number,
    },
    /// Merges the pull request by `method` if its head is still the commit
    /// `head`; done where it is merged already.
    Merge {
        pull: Number,
        method: MergeMethod,
        head: String,
    },
    /// Replies in the review thread `thread` of the pull request.
    Reply {
        pull: Number,
        thread: String,
        body: String,
    },
    /// Resolves the review thread `thread` of the pull request.
    Resolve {
        pull: Number,
        thread: String,
    },
    RequestReview {
        pull: Number,
        reviewers: Vec<Login>,
        /// The slugs of the teams asked.
        #[serde(default)]
        teams: Vec<String>,
    },
    /// Posts `review` on the pull request.
    Review {
        pull: Number,
        review: NewReview,
    },
}

/// An issue to file, with its links to the issues that block it. A link
/// that fails leaves the issue, with a warning.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIssue {
    #[serde(default)]
    pub temporary_id: Option<TemporaryId>,
    pub title: String,
    pub body: String,
    pub labels: Vec<Label>,
    #[serde(default)]
    pub assignees: Vec<Login>,
    #[serde(default)]
    pub fields: Vec<IssueField>,
    #[serde(default)]
    pub blocked_by: Vec<Number>,
}

/// The changes that an output makes to an issue at once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueUpdate {
    pub issue: Number,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub state: Option<IssueState>,
    /// The issue's labels, in place of those it has.
    #[serde(default)]
    pub labels: Option<Vec<Label>>,
    /// The issue's assignees, in place of those it has.
    #[serde(default)]
    pub assignees: Option<Vec<Login>>,
    /// What to do with its milestone, `None` to leave it: journalled as
    /// the milestone's number, `"remove"`, or `null` to leave it.
    #[serde(default)]
    pub milestone: Option<MilestoneChange>,
}

impl IssueUpdate {
    /// An update of `issue` that changes nothing.
    pub fn of(issue: Number) -> IssueUpdate {
        IssueUpdate {
            issue,
            title: None,
            body: None,
            state: None,
            labels: None,
            assignees: None,
            milestone: None,
        }
    }

    pub fn changes_nothing(&self) -> bool {
        *self == IssueUpdate::of(self.issue)
    }
}

/// A pull request to open from the run's branch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenPull {
    pub branch: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
    pub labels: Vec<Label>,
    /// The people asked for a review of it.
    #[serde(default)]
    pub reviewers: Vec<Login>,
}

/// Whether `writes`, those that a run began, closed or merged `item`, which
/// the run holds. A merge of the run's pull request closes the issues that
/// the pull request closes too, the run's item among them.
pub fn closed_by(writes: &[Write], item: Number) -> bool {
    writes.iter().any(|write| match write {
        Write::Merge { .. } => true,
        Write::CloseIssue { issue, .. } => *issue == item,
        Write::UpdateIssue(update) => {
            update.issue == item && update.state == Some(IssueState::Closed)
        }
        Write::SetStatus { issue, status, .. } => *issue == item && status.category.closes(),
        Write::ClosePull { pull } => *pull == item,
        Write::Comment { .. }
        | Write::EditComment { .. }
        | Write::FileIssue(_)
        | Write::LinkSubIssue { .. }
        | Write::PushToPull { .. }
        | Write::AddLabel { .. }
        | Write::RemoveLabel { .. }
        | Write::SetType { .. }
        | Write::HideComment { .. }
        | Write::SetField { .. }
        | Write::Assign { .. }
        | Write::Unassign { .. }
        | Write::Push { .. }
        | Write::OpenPull(_)
        | Write::EditBody { .. }
        | Write::EditTitle { .. }
        | Write::UpdateBranch { .. }
        | Write::Ready { .. }
        | Write::Reply { .. }
        | Write::Resolve { .. }
        | Write::RequestReview { .. }
        | Write::Review { .. } => false,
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
    /// The issue #`number` was filed, with `temporary_id`, and these
    /// warnings of links that failed.
    Filed {
        #[serde(default)]
        temporary_id: Option<TemporaryId>,
        number: Number,
        #[serde(default)]
        warnings: Vec<String>,
    },
    /// The run's pull request is #`pull`.
    Opened { pull: Number },
    /// The write moved the run's branch in the store to `head`, which the
    /// run goes on from.
    Pushed { head: CommitId },
    /// The write moved the run's branch in the store to `head`, which the
    /// run's clone did not follow, as it holds commits of its own.
    Moved { head: CommitId },
    /// The write moved nothing: the run's branch in the store reads as
    /// `head`, which the run goes on from.
    Took { head: CommitId },
    /// There was nothing to push: the store's branch, where there is one,
    /// is at `head`.
    Unchanged { head: CommitId },
}

impl Written {
    /// What it made, taken in long after it was made: a move of the run's
    /// branch then is not one now, as someone may have moved the branch
    /// since.
    #[must_use]
    pub fn long_since(self) -> Written {
        match self {
            Written::Pushed { head } => Written::Took { head },
            Written::Moved { .. } => Written::Done,
            other @ (Written::Done
            | Written::Filed { .. }
            | Written::Opened { .. }
            | Written::Took { .. }
            | Written::Unchanged { .. }) => other,
        }
    }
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

/// Why Linewright sends a result back, each in the words of its part of
/// `prompts/parts/` ([`crate::prompts::reason`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Reason {
    /// The result asks for more of `output` than its `max`.
    TooManyOutputs {
        output: String,
        count: u32,
        max: u32,
    },
    /// The `output` outputs of the result name more accounts and teams
    /// than its `max`, `count` of them: each once for each item.
    TooManyAccounts {
        output: String,
        count: u32,
        max: u32,
    },
    /// Two outputs have the `id` as their `key`, `output_id` or
    /// `temporary_id`.
    DuplicateId {
        key: String,
        id: String,
    },
    /// A `temporary_id` that no `create_issue` of the result has.
    UnknownId {
        id: String,
    },
    /// A `depends-on` that names the `output_id` of no output of the
    /// result.
    UnknownDependency {
        id: String,
    },
    /// A group of outputs that depend on each other, by the cycle that
    /// shows it.
    DependencyCycle {
        cycle: Cycle,
    },
    /// What the outputs' types cannot hold, though the schema allows it,
    /// in the words of the reader.
    Unreadable(String),
    UnknownType {
        issue_type: String,
        types: Vec<String>,
    },
    NoTypes {
        issue_type: String,
    },
    /// A `comment_id` that is no review comment of the pull request.
    UnknownReviewComment {
        id: String,
    },
    /// A `thread_id` that is no review thread of the pull request.
    UnknownThread {
        thread: String,
    },
    /// A `thread_id` that is no review thread of a pull request of the
    /// repository, where the output's `target` is `"*"`.
    UnknownThreadAny {
        thread: String,
    },
    /// A `set_issue_status` that would close the open issue `issue`, by
    /// its number or by the `temporary_id` that files it, without
    /// `allow-close`.
    StatusCloses {
        status: String,
        issue: ItemRef,
    },
    /// A `set_issue_status` that would open the closed issue #`number`
    /// without `allow-reopen`.
    StatusReopens {
        status: String,
        number: Number,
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn milestone_of(record: serde_json::Value) -> Option<MilestoneChange> {
        serde_json::from_value::<IssueUpdate>(record)
            .unwrap()
            .milestone
    }

    #[test_log::test]
    fn a_journalled_issue_update_reads_its_milestone_as_an_earlier_release_wrote_it() {
        assert_eq!(
            milestone_of(json!({ "issue": 1, "milestone": 3 })),
            Some(MilestoneChange::Set(Number(3)))
        );
        assert_eq!(milestone_of(json!({ "issue": 1, "milestone": null })), None);
        assert_eq!(milestone_of(json!({ "issue": 1 })), None);
    }

    #[test_log::test]
    fn an_issue_update_reads_back_as_it_was_written() {
        for milestone in [
            None,
            Some(MilestoneChange::Set(Number(3))),
            Some(MilestoneChange::Remove),
        ] {
            let update = IssueUpdate {
                milestone,
                ..IssueUpdate::of(Number(1))
            };
            let written = serde_json::to_value(&update).unwrap();

            assert_eq!(
                serde_json::from_value::<IssueUpdate>(written).unwrap(),
                update
            );
        }
    }
}
