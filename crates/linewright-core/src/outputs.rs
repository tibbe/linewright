//! The outputs: the writes to the store that an agent may ask for in its
//! result, from those that its stage `can` ask for. Their names and
//! settings, the `outputs` of a stage's result schema, the outputs that a
//! result asks for, checked, and the writes that make each.

mod asked;
mod names;
mod plan;
mod schema;
mod settings;
#[cfg(test)]
mod tests;

pub use asked::{
    Accounts, AddComment, AddReviewer, Asked, AssignMilestone, AssignToUser, BodyOperation,
    CloseIssue, ClosePullRequest, CommentRef, CreateIssue, CreatePullRequest, CreateReviewComment,
    FieldRef, FieldValue, HideComment, IssueField, ItemNumber, ItemRef, Labels, LineNumber,
    LinkSubIssue, MarkReady, MergePullRequest, MilestoneRef, Output, OutputId,
    PushToPullRequestBranch, ReplyToReviewComment, Requested, ResolveThread, SetIssueField,
    SetIssueStatus, SetIssueType, StateReason, StatusRef, SubmitReview, TemporaryId,
    UnassignFromUser, UpdateIssue, UpdatePullRequest, check,
};
pub use names::{Needs, OutputName, SettingName};
pub use plan::{
    ItemShown, Made, OutputError, Planned, PullShown, Reads, Required, Shown, nothing_to_push,
    plan, reads, referenced_pulls, requirements, unknown_references,
};
pub use schema::schema;
pub use settings::{Can, Settings, Target, can};
