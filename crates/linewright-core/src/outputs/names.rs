//! The outputs by name, and the settings that each takes.

use std::fmt;

/// An output of the store, by its name in a stage's `can` and in a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OutputName {
    CreateIssue,
    UpdateIssue,
    CloseIssue,
    LinkSubIssue,
    AddComment,
    HideComment,
    AddLabels,
    RemoveLabels,
    AssignMilestone,
    AssignToUser,
    UnassignFromUser,
    SetIssueType,
    SetIssueStatus,
    SetIssueField,
    CreatePullRequest,
    PushToPullRequestBranch,
    UpdatePullRequest,
    MarkPullRequestAsReadyForReview,
    ClosePullRequest,
    MergePullRequest,
    AddReviewer,
    CreatePullRequestReviewComment,
    SubmitPullRequestReview,
    ReplyToPullRequestReviewComment,
    ResolvePullRequestReviewThread,
}

impl OutputName {
    pub const ALL: [OutputName; 25] = [
        OutputName::CreateIssue,
        OutputName::UpdateIssue,
        OutputName::CloseIssue,
        OutputName::LinkSubIssue,
        OutputName::AddComment,
        OutputName::HideComment,
        OutputName::AddLabels,
        OutputName::RemoveLabels,
        OutputName::AssignMilestone,
        OutputName::AssignToUser,
        OutputName::UnassignFromUser,
        OutputName::SetIssueType,
        OutputName::SetIssueStatus,
        OutputName::SetIssueField,
        OutputName::CreatePullRequest,
        OutputName::PushToPullRequestBranch,
        OutputName::UpdatePullRequest,
        OutputName::MarkPullRequestAsReadyForReview,
        OutputName::ClosePullRequest,
        OutputName::MergePullRequest,
        OutputName::AddReviewer,
        OutputName::CreatePullRequestReviewComment,
        OutputName::SubmitPullRequestReview,
        OutputName::ReplyToPullRequestReviewComment,
        OutputName::ResolvePullRequestReviewThread,
    ];

    /// Its name, such as `create_issue`.
    pub fn name(self) -> &'static str {
        match self {
            OutputName::CreateIssue => "create_issue",
            OutputName::UpdateIssue => "update_issue",
            OutputName::CloseIssue => "close_issue",
            OutputName::LinkSubIssue => "link_sub_issue",
            OutputName::AddComment => "add_comment",
            OutputName::HideComment => "hide_comment",
            OutputName::AddLabels => "add_labels",
            OutputName::RemoveLabels => "remove_labels",
            OutputName::AssignMilestone => "assign_milestone",
            OutputName::AssignToUser => "assign_to_user",
            OutputName::UnassignFromUser => "unassign_from_user",
            OutputName::SetIssueType => "set_issue_type",
            OutputName::SetIssueStatus => "set_issue_status",
            OutputName::SetIssueField => "set_issue_field",
            OutputName::CreatePullRequest => "create_pull_request",
            OutputName::PushToPullRequestBranch => "push_to_pull_request_branch",
            OutputName::UpdatePullRequest => "update_pull_request",
            OutputName::MarkPullRequestAsReadyForReview => "mark_pull_request_as_ready_for_review",
            OutputName::ClosePullRequest => "close_pull_request",
            OutputName::MergePullRequest => "merge_pull_request",
            OutputName::AddReviewer => "add_reviewer",
            OutputName::CreatePullRequestReviewComment => "create_pull_request_review_comment",
            OutputName::SubmitPullRequestReview => "submit_pull_request_review",
            OutputName::ReplyToPullRequestReviewComment => "reply_to_pull_request_review_comment",
            OutputName::ResolvePullRequestReviewThread => "resolve_pull_request_review_thread",
        }
    }

    /// The output named `name`, or `None` where none is.
    pub fn from_name(name: &str) -> Option<OutputName> {
        OutputName::ALL
            .into_iter()
            .find(|output| output.name() == name)
    }

    /// How many of it an agent may ask for in one result where `max` is
    /// left out.
    pub fn default_max(self) -> u32 {
        match self {
            OutputName::AddReviewer => 3,
            OutputName::HideComment
            | OutputName::AddLabels
            | OutputName::RemoveLabels
            | OutputName::SetIssueType
            | OutputName::SetIssueStatus
            | OutputName::SetIssueField => 5,
            OutputName::ClosePullRequest
            | OutputName::CreatePullRequestReviewComment
            | OutputName::ReplyToPullRequestReviewComment
            | OutputName::ResolvePullRequestReviewThread => 10,
            OutputName::CreateIssue
            | OutputName::UpdateIssue
            | OutputName::CloseIssue
            | OutputName::LinkSubIssue
            | OutputName::AddComment
            | OutputName::AssignMilestone
            | OutputName::AssignToUser
            | OutputName::UnassignFromUser
            | OutputName::CreatePullRequest
            | OutputName::PushToPullRequestBranch
            | OutputName::UpdatePullRequest
            | OutputName::MarkPullRequestAsReadyForReview
            | OutputName::MergePullRequest
            | OutputName::SubmitPullRequestReview => 1,
        }
    }

    /// Whether its `max` counts the accounts and teams that its outputs
    /// name, each once for each item, rather than the outputs.
    pub fn counts_accounts(self) -> bool {
        match self {
            OutputName::AssignToUser | OutputName::AddReviewer => true,
            OutputName::CreateIssue
            | OutputName::UpdateIssue
            | OutputName::CloseIssue
            | OutputName::LinkSubIssue
            | OutputName::AddComment
            | OutputName::HideComment
            | OutputName::AddLabels
            | OutputName::RemoveLabels
            | OutputName::AssignMilestone
            | OutputName::UnassignFromUser
            | OutputName::SetIssueType
            | OutputName::SetIssueStatus
            | OutputName::SetIssueField
            | OutputName::CreatePullRequest
            | OutputName::PushToPullRequestBranch
            | OutputName::UpdatePullRequest
            | OutputName::MarkPullRequestAsReadyForReview
            | OutputName::ClosePullRequest
            | OutputName::MergePullRequest
            | OutputName::CreatePullRequestReviewComment
            | OutputName::SubmitPullRequestReview
            | OutputName::ReplyToPullRequestReviewComment
            | OutputName::ResolvePullRequestReviewThread => false,
        }
    }

    /// The settings that it takes, in the order of a list of them.
    pub fn settings(self) -> Vec<SettingName> {
        use SettingName as S;
        let mut taken = vec![S::Max];
        if !matches!(
            self,
            OutputName::CreateIssue | OutputName::CreatePullRequest
        ) {
            taken.push(S::Target);
        }
        let on_an_item_there = !matches!(
            self,
            OutputName::CreateIssue
                | OutputName::CreatePullRequest
                | OutputName::HideComment
                | OutputName::LinkSubIssue
        );
        if on_an_item_there {
            taken.extend([S::RequiredLabels, S::RequiredTitlePrefix]);
        }
        taken.extend(match self {
            OutputName::CreateIssue => {
                vec![S::TitlePrefix, S::Labels, S::Assignees, S::AllowedLabels]
            }
            OutputName::UpdateIssue => vec![S::Title, S::Body, S::Status, S::Operation],
            OutputName::CloseIssue => vec![S::AllowBody, S::StateReason],
            OutputName::LinkSubIssue => vec![
                S::ParentRequiredLabels,
                S::ParentTitlePrefix,
                S::SubRequiredLabels,
                S::SubTitlePrefix,
            ],
            OutputName::AddComment => vec![S::AllowsCommentIds],
            OutputName::HideComment => vec![S::AllowedReasons],
            OutputName::AddLabels => {
                vec![S::Allowed, S::Blocked, S::MaxLabels, S::CreateIfMissing]
            }
            OutputName::RemoveLabels | OutputName::AssignToUser | OutputName::UnassignFromUser => {
                vec![S::Allowed, S::Blocked]
            }
            OutputName::SetIssueType => vec![S::Allowed],
            OutputName::SetIssueStatus => vec![S::Allowed, S::AllowClose, S::AllowReopen],
            OutputName::SetIssueField => vec![S::AllowedFields],
            OutputName::CreatePullRequest => vec![
                S::TitlePrefix,
                S::Labels,
                S::Draft,
                S::Reviewers,
                S::AutoCloseIssue,
                S::IfNoChanges,
            ],
            OutputName::PushToPullRequestBranch => vec![S::RequiredAuthor, S::IfNoChanges],
            OutputName::UpdatePullRequest => vec![
                S::RequiredAuthor,
                S::Title,
                S::Body,
                S::Operation,
                S::UpdateBranch,
            ],
            OutputName::ClosePullRequest => vec![S::AllowBody, S::Comment],
            OutputName::MergePullRequest => vec![
                S::AllowedBaseBranches,
                S::AllowedBranches,
                S::RequiredChecks,
                S::RequiredApprovers,
            ],
            OutputName::AddReviewer => vec![S::AllowedReviewers, S::AllowedTeamReviewers],
            OutputName::CreatePullRequestReviewComment => vec![S::Side],
            OutputName::SubmitPullRequestReview => vec![S::AllowedEvents],
            OutputName::AssignMilestone
            | OutputName::MarkPullRequestAsReadyForReview
            | OutputName::ReplyToPullRequestReviewComment
            | OutputName::ResolvePullRequestReviewThread => vec![],
        });
        taken
    }

    /// What of its run it writes to where its `target` is `triggering`.
    pub(crate) fn writes_to(self) -> Option<Needs> {
        match self {
            OutputName::CreateIssue => None,
            OutputName::CreatePullRequest => Some(Needs::Branch),
            OutputName::UpdateIssue
            | OutputName::CloseIssue
            | OutputName::LinkSubIssue
            | OutputName::AssignMilestone
            | OutputName::SetIssueType
            | OutputName::SetIssueStatus
            | OutputName::SetIssueField => Some(Needs::Issue),
            OutputName::AddComment
            | OutputName::HideComment
            | OutputName::AddLabels
            | OutputName::RemoveLabels
            | OutputName::AssignToUser
            | OutputName::UnassignFromUser => Some(Needs::Item),
            OutputName::PushToPullRequestBranch
            | OutputName::UpdatePullRequest
            | OutputName::MarkPullRequestAsReadyForReview
            | OutputName::ClosePullRequest
            | OutputName::MergePullRequest
            | OutputName::AddReviewer
            | OutputName::CreatePullRequestReviewComment
            | OutputName::SubmitPullRequestReview
            | OutputName::ReplyToPullRequestReviewComment
            | OutputName::ResolvePullRequestReviewThread => Some(Needs::Pull),
        }
    }
}

impl fmt::Display for OutputName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// What of its run an output writes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Needs {
    /// The run's item, an issue or a pull request.
    Item,
    /// The run's item, which must be an issue.
    Issue,
    /// The run's branch.
    Branch,
    /// The run's pull request.
    Pull,
}

/// A setting of an output in a stage's `can`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SettingName {
    Max,
    Target,
    RequiredLabels,
    ParentRequiredLabels,
    ParentTitlePrefix,
    SubRequiredLabels,
    SubTitlePrefix,
    AllowsCommentIds,
    RequiredTitlePrefix,
    RequiredAuthor,
    Allowed,
    Blocked,
    MaxLabels,
    CreateIfMissing,
    TitlePrefix,
    Labels,
    Assignees,
    AllowedLabels,
    Title,
    Body,
    Status,
    Operation,
    UpdateBranch,
    AllowBody,
    Comment,
    StateReason,
    AllowClose,
    AllowReopen,
    AllowedFields,
    AllowedReasons,
    Draft,
    Reviewers,
    AutoCloseIssue,
    IfNoChanges,
    AllowedBaseBranches,
    AllowedBranches,
    RequiredChecks,
    RequiredApprovers,
    AllowedReviewers,
    AllowedTeamReviewers,
    Side,
    AllowedEvents,
}

/// What values a setting takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A whole number, 1 or more.
    Count,
    /// `triggering`, `"*"` or an item's number.
    Target,
    Flag,
    /// One of these.
    Choice(&'static [&'static str]),
    /// A list of these.
    Choices(&'static [&'static str]),
    Text,
    Texts,
    NameGlobs,
    BranchGlobs,
}

impl SettingName {
    pub const ALL: [SettingName; 42] = [
        SettingName::Max,
        SettingName::Target,
        SettingName::RequiredLabels,
        SettingName::ParentRequiredLabels,
        SettingName::ParentTitlePrefix,
        SettingName::SubRequiredLabels,
        SettingName::SubTitlePrefix,
        SettingName::AllowsCommentIds,
        SettingName::RequiredTitlePrefix,
        SettingName::RequiredAuthor,
        SettingName::Allowed,
        SettingName::Blocked,
        SettingName::MaxLabels,
        SettingName::CreateIfMissing,
        SettingName::TitlePrefix,
        SettingName::Labels,
        SettingName::Assignees,
        SettingName::AllowedLabels,
        SettingName::Title,
        SettingName::Body,
        SettingName::Status,
        SettingName::Operation,
        SettingName::UpdateBranch,
        SettingName::AllowBody,
        SettingName::Comment,
        SettingName::StateReason,
        SettingName::AllowClose,
        SettingName::AllowReopen,
        SettingName::AllowedFields,
        SettingName::AllowedReasons,
        SettingName::Draft,
        SettingName::Reviewers,
        SettingName::AutoCloseIssue,
        SettingName::IfNoChanges,
        SettingName::AllowedBaseBranches,
        SettingName::AllowedBranches,
        SettingName::RequiredChecks,
        SettingName::RequiredApprovers,
        SettingName::AllowedReviewers,
        SettingName::AllowedTeamReviewers,
        SettingName::Side,
        SettingName::AllowedEvents,
    ];

    /// Its name, such as `max-labels`.
    pub fn name(self) -> &'static str {
        match self {
            SettingName::Max => "max",
            SettingName::Target => "target",
            SettingName::RequiredLabels => "required-labels",
            SettingName::ParentRequiredLabels => "parent-required-labels",
            SettingName::ParentTitlePrefix => "parent-title-prefix",
            SettingName::SubRequiredLabels => "sub-required-labels",
            SettingName::SubTitlePrefix => "sub-title-prefix",
            SettingName::AllowsCommentIds => "allows-comment-ids",
            SettingName::RequiredTitlePrefix => "required-title-prefix",
            SettingName::RequiredAuthor => "required-author",
            SettingName::Allowed => "allowed",
            SettingName::Blocked => "blocked",
            SettingName::MaxLabels => "max-labels",
            SettingName::CreateIfMissing => "create-if-missing",
            SettingName::TitlePrefix => "title-prefix",
            SettingName::Labels => "labels",
            SettingName::Assignees => "assignees",
            SettingName::AllowedLabels => "allowed-labels",
            SettingName::Title => "title",
            SettingName::Body => "body",
            SettingName::Status => "status",
            SettingName::Operation => "operation",
            SettingName::UpdateBranch => "update-branch",
            SettingName::AllowBody => "allow-body",
            SettingName::Comment => "comment",
            SettingName::StateReason => "state-reason",
            SettingName::AllowClose => "allow-close",
            SettingName::AllowReopen => "allow-reopen",
            SettingName::AllowedFields => "allowed-fields",
            SettingName::AllowedReasons => "allowed-reasons",
            SettingName::Draft => "draft",
            SettingName::Reviewers => "reviewers",
            SettingName::AutoCloseIssue => "auto-close-issue",
            SettingName::IfNoChanges => "if-no-changes",
            SettingName::AllowedBaseBranches => "allowed-base-branches",
            SettingName::AllowedBranches => "allowed-branches",
            SettingName::RequiredChecks => "required-checks",
            SettingName::RequiredApprovers => "required-approvers",
            SettingName::AllowedReviewers => "allowed-reviewers",
            SettingName::AllowedTeamReviewers => "allowed-team-reviewers",
            SettingName::Side => "side",
            SettingName::AllowedEvents => "allowed-events",
        }
    }

    pub fn from_name(name: &str) -> Option<SettingName> {
        SettingName::ALL
            .into_iter()
            .find(|setting| setting.name() == name)
    }

    pub(crate) fn kind(self) -> Kind {
        match self {
            SettingName::Max | SettingName::MaxLabels => Kind::Count,
            SettingName::Target => Kind::Target,
            SettingName::Draft
            | SettingName::UpdateBranch
            | SettingName::AutoCloseIssue
            | SettingName::CreateIfMissing
            | SettingName::AllowBody
            | SettingName::AllowClose
            | SettingName::AllowReopen
            | SettingName::Title
            | SettingName::Body
            | SettingName::Status => Kind::Flag,
            SettingName::Operation => {
                Kind::Choice(&["replace", "append", "prepend", "replace-island"])
            }
            SettingName::IfNoChanges => Kind::Choice(&["warn", "error", "ignore"]),
            SettingName::StateReason => Kind::Choice(&["completed", "not_planned", "duplicate"]),
            SettingName::Side => Kind::Choice(&["LEFT", "RIGHT"]),
            SettingName::AllowedEvents => Kind::Choices(&["COMMENT", "APPROVE", "REQUEST_CHANGES"]),
            SettingName::AllowedReasons => Kind::Choices(&[
                "SPAM",
                "ABUSE",
                "OFF_TOPIC",
                "OUTDATED",
                "RESOLVED",
                "LOW_QUALITY",
            ]),
            SettingName::TitlePrefix
            | SettingName::RequiredTitlePrefix
            | SettingName::RequiredAuthor
            | SettingName::Comment
            | SettingName::ParentTitlePrefix
            | SettingName::SubTitlePrefix => Kind::Text,
            SettingName::RequiredLabels
            | SettingName::ParentRequiredLabels
            | SettingName::SubRequiredLabels
            | SettingName::AllowsCommentIds
            | SettingName::Labels
            | SettingName::Assignees
            | SettingName::AllowedLabels
            | SettingName::AllowedFields
            | SettingName::Reviewers
            | SettingName::RequiredChecks
            | SettingName::RequiredApprovers
            | SettingName::AllowedReviewers
            | SettingName::AllowedTeamReviewers => Kind::Texts,
            SettingName::Allowed | SettingName::Blocked => Kind::NameGlobs,
            SettingName::AllowedBaseBranches | SettingName::AllowedBranches => Kind::BranchGlobs,
        }
    }
}

impl fmt::Display for SettingName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
