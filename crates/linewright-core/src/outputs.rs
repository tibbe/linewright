//! The outputs: the writes to the store that an agent may ask for in its
//! result, from those that its stage `can` ask for. Their names and
//! settings, the `outputs` of a stage's result schema, the outputs that a
//! result asks for, checked, and the writes that make each.

mod asked;
mod cycles;
mod name_glob;
mod names;
mod order;
mod plan;
mod schema;
mod settings;
mod store_check;
#[cfg(test)]
mod tests;

pub use asked::{
    Accounts, AddComment, AddReviewer, Asked, AssignMilestone, AssignToUser, BodyOperation,
    CloseIssue, ClosePullRequest, CommentRef, CreateIssue, CreatePullRequest, CreateReviewComment,
    FieldRef, FieldValue, HideComment, IssueField, ItemNumber, ItemRef, Labels, LineNumber,
    LinkSubIssue, MarkReady, MergePullRequest, MilestoneRef, Output, OutputId,
    PushToPullRequestBranch, ReplyToReviewComment, Requested, ResolveThread, ReviewStep,
    SetIssueField, SetIssueStatus, SetIssueType, StateReason, Step, SubmitReview, TemporaryId,
    UnassignFromUser, UpdateIssue, UpdatePullRequest, check,
};
pub use cycles::Cycle;
pub use name_glob::NameGlob;
pub use names::{Needs, OutputName, SettingName};
pub use plan::{
    ItemShown, Made, MergeShown, NotPermitted, OutputError, Planned, PullShown, Reads, Required,
    Shown, Unmergeable, UnmetSetting, nothing_to_push, plan, reads, requirements,
};
pub use schema::schema;
pub use settings::{Can, Settings, Target, can};
pub use store_check::{store_reads, store_reasons};
