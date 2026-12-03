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
    Accounts, AddComment, Asked, AssignMilestone, AssignToUser, BodyOperation, CloseIssue,
    CommentRef, CreateIssue, CreatePullRequest, FieldRef, FieldValue, HideComment, IssueField,
    ItemNumber, ItemRef, Labels, LinkSubIssue, MarkReady, MilestoneRef, Output, OutputId,
    PushToPullRequestBranch, Requested, SetIssueField, SetIssueStatus, SetIssueType, StateReason,
    StatusRef, TemporaryId, UnassignFromUser, UpdateIssue, check,
};
pub use names::{Needs, OutputName, SettingName};
pub use plan::{
    ItemShown, Made, OutputError, Planned, Reads, Required, Shown, nothing_to_push, plan, reads,
    requirements,
};
pub use schema::schema;
pub use settings::{Can, Settings, Target, can};
