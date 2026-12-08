//! The outputs that a result asks for, read from its `outputs` and checked
//! for what only Linewright checks, before any of them is made.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::names::OutputName;
use super::plan::{Made, OutputError, item_of};
use super::settings::{Can, Target};
use crate::domain::{Login, MergeMethod, Number};
use crate::store::json::IssueState;
use crate::store::operations::{Reason, RepoFacts, RunFacts};
use crate::store::{Categories, HideReason, MilestoneChange, ReviewEvent, Side};

/// A name that an output of a result gives itself, unique in the result.
pub type OutputId = String;

/// A name that a `create_issue` gives the issue it files, `lw_` and 3 to 8
/// letters or digits.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct TemporaryId(String);

impl TemporaryId {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The id that `text` is: `lw_ID`, where ID is 3 to 8 letters or
    /// digits.
    pub fn named(text: &str) -> Option<TemporaryId> {
        let rest = text.strip_prefix("lw_")?;
        ((3..=8).contains(&rest.len()) && rest.chars().all(|c| c.is_ascii_alphanumeric()))
            .then(|| TemporaryId(text.to_string()))
    }
}

impl<'de> Deserialize<'de> for TemporaryId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<TemporaryId, D::Error> {
        let text = String::deserialize(deserializer)?;
        TemporaryId::named(&text).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "`{text}` is not `lw_` and 3 to 8 letters or digits"
            ))
        })
    }
}

impl fmt::Display for TemporaryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An issue or a pull request as an output names it: its number, or the
/// `temporary_id` of an issue that an earlier output of the result files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemRef {
    Number(Number),
    Temporary(TemporaryId),
}

impl<'de> Deserialize<'de> for ItemRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ItemRef, D::Error> {
        let value = Value::deserialize(deserializer)?;
        item_ref(&value).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "{value} is neither an item's whole number nor a `temporary_id`"
            ))
        })
    }
}

fn item_ref(value: &Value) -> Option<ItemRef> {
    match value {
        Value::String(text) => TemporaryId::named(text).map(ItemRef::Temporary),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_) => {
            whole_number(value).map(|n| ItemRef::Number(Number(n)))
        }
    }
}

/// The whole number, 1 or more, that `value` is, as an
/// [`integer` of JSON Schema](https://json-schema.org/draft-07/json-schema-validation#rfc.section.6.1.1)
/// is: a number with no fraction, however JSON writes it, which prints as
/// its digits alone. Text is never a number.
fn whole_number(value: &Value) -> Option<u64> {
    let Value::Number(number) = value else {
        return None;
    };
    let whole = number.as_u64().or_else(|| {
        number
            .as_f64()
            .filter(|n| n.fract() == 0.0)
            .and_then(|n| format!("{n:.0}").parse::<u64>().ok())
    });
    whole.filter(|n| *n > 0)
}

/// The whole number that `deserializer` gives, or else an error that it is
/// not one, saying of `what`.
fn read_whole_number<'de, D: Deserializer<'de>>(
    deserializer: D,
    what: &str,
) -> Result<u64, D::Error> {
    let value = Value::deserialize(deserializer)?;
    whole_number(&value).ok_or_else(|| serde::de::Error::custom(format!("{value} is not {what}")))
}

/// An item's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemNumber(pub Number);

impl<'de> Deserialize<'de> for ItemNumber {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<ItemNumber, D::Error> {
        read_whole_number(deserializer, "an item's whole number").map(|n| ItemNumber(Number(n)))
    }
}

/// One value or a list of them.
fn one_or_many<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany<T> {
        Many(Vec<T>),
        One(T),
    }
    Ok(match Option::<OneOrMany<T>>::deserialize(deserializer)? {
        None => vec![],
        Some(OneOrMany::Many(many)) => many,
        Some(OneOrMany::One(one)) => vec![one],
    })
}

/// An output that a result asks for.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Requested {
    #[serde(default)]
    pub output_id: Option<OutputId>,
    #[serde(default, rename = "depends-on", deserialize_with = "one_or_many")]
    pub depends_on: Vec<OutputId>,
    #[serde(flatten)]
    pub output: Output,
}

/// An output with the fields that the agent gives it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Output {
    CreateIssue(CreateIssue),
    UpdateIssue(UpdateIssue),
    CloseIssue(CloseIssue),
    LinkSubIssue(LinkSubIssue),
    AddComment(AddComment),
    HideComment(HideComment),
    AddLabels(Labels),
    RemoveLabels(Labels),
    AssignMilestone(AssignMilestone),
    AssignToUser(AssignToUser),
    UnassignFromUser(UnassignFromUser),
    SetIssueType(SetIssueType),
    SetIssueStatus(SetIssueStatus),
    SetIssueField(SetIssueField),
    CreatePullRequest(CreatePullRequest),
    PushToPullRequestBranch(PushToPullRequestBranch),
    MarkPullRequestAsReadyForReview(MarkReady),
    UpdatePullRequest(UpdatePullRequest),
    ClosePullRequest(ClosePullRequest),
    MergePullRequest(MergePullRequest),
    AddReviewer(AddReviewer),
    CreatePullRequestReviewComment(CreateReviewComment),
    SubmitPullRequestReview(SubmitReview),
    ReplyToPullRequestReviewComment(ReplyToReviewComment),
    ResolvePullRequestReviewThread(ResolveThread),
}

impl Output {
    pub fn name(&self) -> OutputName {
        match self {
            Output::CreateIssue(_) => OutputName::CreateIssue,
            Output::UpdateIssue(_) => OutputName::UpdateIssue,
            Output::CloseIssue(_) => OutputName::CloseIssue,
            Output::LinkSubIssue(_) => OutputName::LinkSubIssue,
            Output::AddComment(_) => OutputName::AddComment,
            Output::HideComment(_) => OutputName::HideComment,
            Output::AddLabels(_) => OutputName::AddLabels,
            Output::RemoveLabels(_) => OutputName::RemoveLabels,
            Output::AssignMilestone(_) => OutputName::AssignMilestone,
            Output::AssignToUser(_) => OutputName::AssignToUser,
            Output::UnassignFromUser(_) => OutputName::UnassignFromUser,
            Output::SetIssueType(_) => OutputName::SetIssueType,
            Output::SetIssueStatus(_) => OutputName::SetIssueStatus,
            Output::SetIssueField(_) => OutputName::SetIssueField,
            Output::CreatePullRequest(_) => OutputName::CreatePullRequest,
            Output::PushToPullRequestBranch(_) => OutputName::PushToPullRequestBranch,
            Output::MarkPullRequestAsReadyForReview(_) => {
                OutputName::MarkPullRequestAsReadyForReview
            }
            Output::UpdatePullRequest(_) => OutputName::UpdatePullRequest,
            Output::ClosePullRequest(_) => OutputName::ClosePullRequest,
            Output::MergePullRequest(_) => OutputName::MergePullRequest,
            Output::AddReviewer(_) => OutputName::AddReviewer,
            Output::CreatePullRequestReviewComment(_) => OutputName::CreatePullRequestReviewComment,
            Output::SubmitPullRequestReview(_) => OutputName::SubmitPullRequestReview,
            Output::ReplyToPullRequestReviewComment(_) => {
                OutputName::ReplyToPullRequestReviewComment
            }
            Output::ResolvePullRequestReviewThread(_) => OutputName::ResolvePullRequestReviewThread,
        }
    }

    /// The `temporary_id` that it gives the issue it files.
    pub fn temporary_id(&self) -> Option<&TemporaryId> {
        match self {
            Output::CreateIssue(issue) => issue.temporary_id.as_ref(),
            Output::UpdateIssue(_)
            | Output::CloseIssue(_)
            | Output::LinkSubIssue(_)
            | Output::AddComment(_)
            | Output::HideComment(_)
            | Output::AddLabels(_)
            | Output::RemoveLabels(_)
            | Output::AssignMilestone(_)
            | Output::AssignToUser(_)
            | Output::UnassignFromUser(_)
            | Output::SetIssueType(_)
            | Output::SetIssueStatus(_)
            | Output::SetIssueField(_)
            | Output::CreatePullRequest(_)
            | Output::PushToPullRequestBranch(_)
            | Output::MarkPullRequestAsReadyForReview(_)
            | Output::UpdatePullRequest(_)
            | Output::ClosePullRequest(_)
            | Output::MergePullRequest(_)
            | Output::AddReviewer(_)
            | Output::CreatePullRequestReviewComment(_)
            | Output::SubmitPullRequestReview(_)
            | Output::ReplyToPullRequestReviewComment(_)
            | Output::ResolvePullRequestReviewThread(_) => None,
        }
    }

    /// The accounts and the teams that it names, for an output whose `max`
    /// counts them.
    fn accounts_and_teams(&self) -> Vec<Named> {
        match self {
            Output::AssignToUser(assign) => assign
                .people
                .logins()
                .iter()
                .cloned()
                .map(Named::Account)
                .collect(),
            Output::AddReviewer(add) => add
                .reviewers
                .iter()
                .cloned()
                .map(Named::Account)
                .chain(
                    add.team_reviewers
                        .iter()
                        .map(|team| Named::Team(Login::new(team.as_str()))),
                )
                .collect(),
            Output::CreateIssue(_)
            | Output::UpdateIssue(_)
            | Output::CloseIssue(_)
            | Output::LinkSubIssue(_)
            | Output::AddComment(_)
            | Output::HideComment(_)
            | Output::AddLabels(_)
            | Output::RemoveLabels(_)
            | Output::AssignMilestone(_)
            | Output::UnassignFromUser(_)
            | Output::SetIssueType(_)
            | Output::SetIssueStatus(_)
            | Output::SetIssueField(_)
            | Output::CreatePullRequest(_)
            | Output::PushToPullRequestBranch(_)
            | Output::MarkPullRequestAsReadyForReview(_)
            | Output::UpdatePullRequest(_)
            | Output::ClosePullRequest(_)
            | Output::MergePullRequest(_)
            | Output::CreatePullRequestReviewComment(_)
            | Output::SubmitPullRequestReview(_)
            | Output::ReplyToPullRequestReviewComment(_)
            | Output::ResolvePullRequestReviewThread(_) => vec![],
        }
    }

    /// The `temporary_id`s of the issues of the result that must be filed
    /// before it is made: those of the items that it writes to, those that
    /// block the issue it files, and those that its texts name as `#ID`.
    pub fn names(&self) -> Vec<TemporaryId> {
        let (refs, texts): (Vec<&ItemRef>, Vec<&str>) = match self {
            Output::PushToPullRequestBranch(_)
            | Output::HideComment(_)
            | Output::AssignToUser(_)
            | Output::MergePullRequest(_)
            | Output::AddReviewer(_)
            | Output::ResolvePullRequestReviewThread(_) => (vec![], vec![]),
            Output::CreateIssue(issue) => (issue.blocked_by.iter().collect(), vec![&issue.body]),
            Output::UpdatePullRequest(update) => {
                (vec![], update.body.iter().map(String::as_str).collect())
            }
            Output::ClosePullRequest(close) => (vec![], vec![close.body.as_str()]),
            Output::CreatePullRequestReviewComment(comment) => {
                (vec![], vec![comment.body.as_str()])
            }
            Output::SubmitPullRequestReview(review) => (vec![], vec![review.body.as_str()]),
            Output::ReplyToPullRequestReviewComment(reply) => (vec![], vec![reply.body.as_str()]),
            Output::UpdateIssue(update) => (
                update.issue_number.iter().collect(),
                update.body.iter().map(String::as_str).collect(),
            ),
            Output::CloseIssue(close) => (
                close.issue_number.iter().collect(),
                vec![close.body.as_str()],
            ),
            Output::AssignMilestone(milestone) => (vec![&milestone.issue_number], vec![]),
            Output::UnassignFromUser(UnassignFromUser { issue_number, .. })
            | Output::SetIssueType(SetIssueType { issue_number, .. })
            | Output::SetIssueStatus(SetIssueStatus { issue_number, .. })
            | Output::SetIssueField(SetIssueField { issue_number, .. }) => {
                (issue_number.iter().collect(), vec![])
            }
            Output::LinkSubIssue(link) => (
                vec![&link.parent_issue_number, &link.sub_issue_number],
                vec![],
            ),
            Output::AddLabels(labels) | Output::RemoveLabels(labels) => {
                (labels.item_number.iter().collect(), vec![])
            }
            Output::AddComment(comment) => (
                comment.item_number.iter().collect(),
                vec![comment.body.as_str()],
            ),
            Output::CreatePullRequest(pull) => (vec![], vec![pull.body.as_str()]),
            Output::MarkPullRequestAsReadyForReview(ready) => (vec![], vec![ready.reason.as_str()]),
        };
        let mut ids: Vec<TemporaryId> = Vec::new();
        let named = refs
            .into_iter()
            .filter_map(|item| match item {
                ItemRef::Temporary(id) => Some(id.clone()),
                ItemRef::Number(_) => None,
            })
            .chain(texts.into_iter().flat_map(mentions));
        for id in named {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids
    }
}

/// The `temporary_id`s that `text` names as `#ID`, in order.
fn mentions(text: &str) -> Vec<TemporaryId> {
    let mut found = Vec::new();
    for (_, id) in mentioned(text) {
        if !found.contains(&id) {
            found.push(id);
        }
    }
    found
}

/// Each `#ID` of a `temporary_id` in `text`, with where its `#` is: one
/// that neither a letter or digit comes before nor a letter, digit or `_`
/// after.
fn mentioned(text: &str) -> Vec<(usize, TemporaryId)> {
    text.match_indices("#lw_")
        .filter_map(|(at, _)| {
            let word: String = text[at + 1..]
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            let boundary = !text[..at].ends_with(|c: char| c.is_ascii_alphanumeric());
            TemporaryId::named(&word)
                .filter(|_| boundary)
                .map(|id| (at, id))
        })
        .collect()
}

/// `text` with each `#ID` of a `temporary_id` that `filed` has as the
/// issue's number.
pub(super) fn with_numbers(text: &str, filed: &BTreeMap<TemporaryId, Number>) -> String {
    let mut written = String::new();
    let mut from = 0;
    for (at, id) in mentioned(text) {
        if let Some(number) = filed.get(&id) {
            written.push_str(&text[from..at]);
            written.push_str(&number.to_string());
            from = at + 1 + id.as_str().len();
        }
    }
    written.push_str(&text[from..]);
    written
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct CreateIssue {
    pub title: String,
    pub body: String,
    #[serde(default, deserialize_with = "one_or_many")]
    pub labels: Vec<String>,
    #[serde(default)]
    pub fields: Vec<IssueField>,
    #[serde(default, deserialize_with = "one_or_many")]
    pub blocked_by: Vec<ItemRef>,
    #[serde(default)]
    pub temporary_id: Option<TemporaryId>,
}

/// A field of an issue, by its name, with the value to give it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueField {
    pub name: String,
    pub value: FieldValue,
}

/// A field's value: a text, or a number as JSON gives it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FieldValue {
    Number(serde_json::Number),
    Text(String),
}

/// Where the `body` of an `update_issue` goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BodyOperation {
    /// In place of the old text.
    Replace,
    /// After it.
    Append,
    /// Before it.
    Prepend,
    /// In place of the part that an earlier `replace-island` wrote, or
    /// after the old text where there is none.
    ReplaceIsland,
}

impl BodyOperation {
    /// The operation named `name`, as the `operation` setting gives it.
    pub fn from_name(name: &str) -> Option<BodyOperation> {
        serde_json::from_value(Value::String(name.to_string())).ok()
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct UpdateIssue {
    #[serde(default)]
    pub status: Option<IssueState>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub issue_number: Option<ItemRef>,
    #[serde(default)]
    pub operation: Option<BodyOperation>,
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    #[serde(default)]
    pub assignees: Option<Vec<String>>,
    /// `None` where it gives none, [`MilestoneChange::Remove`] where it
    /// gives `null`.
    #[serde(default, deserialize_with = "milestone_change")]
    pub milestone: Option<MilestoneChange>,
}

/// What an `update_issue`'s `milestone` does: a number puts the issue in
/// that milestone, and `null` takes it out of its milestone.
fn milestone_change<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<MilestoneChange>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    if value.is_null() {
        return Ok(Some(MilestoneChange::Remove));
    }
    whole_number(&value)
        .map(|n| Some(MilestoneChange::Set(Number(n))))
        .ok_or_else(|| {
            serde::de::Error::custom(format!("{value} is neither a milestone's number nor null"))
        })
}

/// Why an issue is closed, as an output gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StateReason {
    Completed,
    NotPlanned,
    Duplicate,
}

impl StateReason {
    /// The reason named `name`, as the `state-reason` setting gives it.
    pub fn from_name(name: &str) -> Option<StateReason> {
        serde_json::from_value(Value::String(name.to_string())).ok()
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct CloseIssue {
    pub body: String,
    #[serde(default)]
    pub issue_number: Option<ItemRef>,
    #[serde(default)]
    pub duplicate_of: Option<ItemNumber>,
    #[serde(default)]
    pub state_reason: Option<StateReason>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct HideComment {
    pub comment_id: String,
    #[serde(default)]
    pub reason: Option<HideReason>,
}

/// A milestone, by its number or by its title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MilestoneRef {
    Number(Number),
    Title(String),
}

/// An `assign_milestone`, which names its milestone by number, or else
/// by title.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "GivenMilestone")]
pub struct AssignMilestone {
    pub issue_number: ItemRef,
    pub milestone: MilestoneRef,
}

#[derive(Deserialize)]
struct GivenMilestone {
    issue_number: ItemRef,
    #[serde(default)]
    milestone_number: Option<ItemNumber>,
    #[serde(default)]
    milestone_title: Option<String>,
}

impl TryFrom<GivenMilestone> for AssignMilestone {
    type Error = &'static str;

    fn try_from(given: GivenMilestone) -> Result<AssignMilestone, Self::Error> {
        let milestone = match (given.milestone_number, given.milestone_title) {
            (Some(ItemNumber(number)), _) => MilestoneRef::Number(number),
            (None, Some(title)) => MilestoneRef::Title(title),
            (None, None) => {
                return Err("it gives neither `milestone_number` nor `milestone_title`");
            }
        };
        Ok(AssignMilestone {
            issue_number: given.issue_number,
            milestone,
        })
    }
}

/// The accounts that an output's `assignees` and `assignee` name, each
/// once, in order, without a leading `@`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Accounts(Vec<Login>);

impl Accounts {
    fn named(assignees: Vec<String>, assignee: Option<String>) -> Accounts {
        let mut named: Vec<Login> = Vec::new();
        for login in assignees.into_iter().chain(assignee) {
            let login = Login::new(login.strip_prefix('@').unwrap_or(&login));
            if !named.contains(&login) {
                named.push(login);
            }
        }
        Accounts(named)
    }

    /// `logins`, each once, in order, without a leading `@`.
    pub fn of(logins: Vec<String>) -> Accounts {
        Accounts::named(logins, None)
    }

    pub fn logins(&self) -> &[Login] {
        &self.0
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(from = "GivenAccounts<ItemNumber>")]
pub struct AssignToUser {
    pub issue_number: ItemNumber,
    pub people: Accounts,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(from = "GivenAccounts<Option<ItemRef>>")]
pub struct UnassignFromUser {
    pub issue_number: Option<ItemRef>,
    pub people: Accounts,
}

#[derive(Deserialize)]
struct GivenAccounts<N> {
    issue_number: N,
    #[serde(default)]
    assignees: Vec<String>,
    #[serde(default)]
    assignee: Option<String>,
}

impl From<GivenAccounts<ItemNumber>> for AssignToUser {
    fn from(given: GivenAccounts<ItemNumber>) -> AssignToUser {
        AssignToUser {
            issue_number: given.issue_number,
            people: Accounts::named(given.assignees, given.assignee),
        }
    }
}

impl From<GivenAccounts<Option<ItemRef>>> for UnassignFromUser {
    fn from(given: GivenAccounts<Option<ItemRef>>) -> UnassignFromUser {
        UnassignFromUser {
            issue_number: given.issue_number,
            people: Accounts::named(given.assignees, given.assignee),
        }
    }
}

/// A `set_issue_type`: once checked, its type as the repository spells
/// it, `None` to clear it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SetIssueType {
    #[serde(default)]
    pub issue_number: Option<ItemRef>,
    #[serde(deserialize_with = "empty_is_none")]
    pub issue_type: Option<String>,
}

fn empty_is_none<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let text = String::deserialize(deserializer)?;
    Ok((!text.is_empty()).then_some(text))
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SetIssueStatus {
    #[serde(default)]
    pub issue_number: Option<ItemRef>,
    /// The status, by its name.
    pub status: String,
    #[serde(default)]
    pub duplicate_of: Option<ItemNumber>,
}

/// An issue field, by its name or by its ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldRef {
    Name(String),
    NodeId(String),
}

/// A `set_issue_field`, which names its field by name, or else by ID.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "GivenField")]
pub struct SetIssueField {
    pub issue_number: Option<ItemRef>,
    pub field: FieldRef,
    pub value: String,
}

#[derive(Deserialize)]
struct GivenField {
    #[serde(default)]
    issue_number: Option<ItemRef>,
    #[serde(default)]
    field_name: Option<String>,
    #[serde(default)]
    field_node_id: Option<String>,
    value: String,
}

impl TryFrom<GivenField> for SetIssueField {
    type Error = &'static str;

    fn try_from(given: GivenField) -> Result<SetIssueField, Self::Error> {
        let field = match (given.field_name, given.field_node_id) {
            (Some(name), _) => FieldRef::Name(name),
            (None, Some(id)) => FieldRef::NodeId(id),
            (None, None) => return Err("it gives neither `field_name` nor `field_node_id`"),
        };
        Ok(SetIssueField {
            issue_number: given.issue_number,
            field,
            value: given.value,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct LinkSubIssue {
    pub parent_issue_number: ItemRef,
    pub sub_issue_number: ItemRef,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct AddComment {
    pub body: String,
    #[serde(default)]
    pub item_number: Option<ItemRef>,
    #[serde(default)]
    pub comment_id: Option<CommentRef>,
}

/// A comment's ID, as the session was given it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommentRef(pub String);

impl<'de> Deserialize<'de> for CommentRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<CommentRef, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::String(text) => Ok(CommentRef(text)),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_)) => whole_number(&other)
                .map(|n| CommentRef(n.to_string()))
                .ok_or_else(|| serde::de::Error::custom(format!("{other} is not a comment's ID"))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Labels {
    pub labels: Vec<String>,
    #[serde(default)]
    pub item_number: Option<ItemRef>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct CreatePullRequest {
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PushToPullRequestBranch {
    #[serde(default)]
    pub pull_request_number: Option<ItemNumber>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct MarkReady {
    pub reason: String,
    #[serde(default)]
    pub pull_request_number: Option<ItemNumber>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct UpdatePullRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub operation: Option<BodyOperation>,
    /// Whether to bring the branch up to date with its base: `true` does
    /// so whatever the `update-branch` setting.
    #[serde(default)]
    pub update_branch: bool,
    #[serde(default)]
    pub pull_request_number: Option<ItemNumber>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ClosePullRequest {
    pub body: String,
    #[serde(default)]
    pub pull_request_number: Option<ItemNumber>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct MergePullRequest {
    #[serde(default)]
    pub pull_request_number: Option<ItemNumber>,
    #[serde(default)]
    pub merge_method: Option<MergeMethod>,
}

/// An `add_reviewer`: the accounts, without a leading `@`, and the teams
/// that it asks for a review.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct AddReviewer {
    #[serde(default, deserialize_with = "logins")]
    pub reviewers: Vec<Login>,
    #[serde(default)]
    pub team_reviewers: Vec<String>,
    #[serde(default)]
    pub pull_request_number: Option<ItemNumber>,
}

fn logins<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Login>, D::Error> {
    Ok(Accounts::of(Vec::<String>::deserialize(deserializer)?)
        .logins()
        .to_vec())
}

/// A line of a file, 1 or more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineNumber(pub u32);

impl<'de> Deserialize<'de> for LineNumber {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<LineNumber, D::Error> {
        let line = read_whole_number(deserializer, "a line's whole number")?;
        u32::try_from(line)
            .map(LineNumber)
            .map_err(|_| serde::de::Error::custom(format!("{line} is past a file's last line")))
    }
}

/// A `create_pull_request_review_comment`, whose `start_line`, where it
/// gives one, comes before its `line`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "GivenReviewComment")]
pub struct CreateReviewComment {
    pub path: String,
    pub line: u32,
    pub start_line: Option<u32>,
    /// `None` where it gives none, which its settings then give.
    pub side: Option<Side>,
    pub body: String,
    pub pull_request_number: Option<ItemNumber>,
}

#[derive(Deserialize)]
struct GivenReviewComment {
    path: String,
    line: LineNumber,
    body: String,
    #[serde(default)]
    pull_request_number: Option<ItemNumber>,
    #[serde(default)]
    start_line: Option<LineNumber>,
    #[serde(default)]
    side: Option<Side>,
}

impl TryFrom<GivenReviewComment> for CreateReviewComment {
    type Error = String;

    fn try_from(given: GivenReviewComment) -> Result<CreateReviewComment, Self::Error> {
        let LineNumber(line) = given.line;
        if let Some(LineNumber(start)) = given.start_line
            && start >= line
        {
            return Err(format!(
                "its `start_line` {start} does not come before its `line` {line}"
            ));
        }
        Ok(CreateReviewComment {
            path: given.path,
            line,
            start_line: given.start_line.map(|LineNumber(start)| start),
            side: given.side,
            body: given.body,
            pull_request_number: given.pull_request_number,
        })
    }
}

/// A `submit_pull_request_review`: a `COMMENT` where it gives no `event`,
/// and with a `body` where it asks for changes.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "GivenReview")]
pub struct SubmitReview {
    pub event: ReviewEvent,
    /// Empty where it gives none.
    pub body: String,
    pub pull_request_number: Option<ItemNumber>,
}

#[derive(Deserialize)]
struct GivenReview {
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    event: Option<ReviewEvent>,
    #[serde(default)]
    pull_request_number: Option<ItemNumber>,
}

impl TryFrom<GivenReview> for SubmitReview {
    type Error = &'static str;

    fn try_from(given: GivenReview) -> Result<SubmitReview, Self::Error> {
        let event = given.event.unwrap_or(ReviewEvent::Comment);
        let body = given.body.unwrap_or_default();
        if event == ReviewEvent::RequestChanges && body.trim().is_empty() {
            return Err("a review that asks for changes needs a `body`");
        }
        Ok(SubmitReview {
            event,
            body,
            pull_request_number: given.pull_request_number,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ReplyToReviewComment {
    pub comment_id: CommentRef,
    pub body: String,
    #[serde(default)]
    pub pull_request_number: Option<ItemNumber>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ResolveThread {
    pub thread_id: String,
}

/// The outputs that a result asks for, checked: each `output_id` and
/// `temporary_id` unique, each `depends-on` naming an earlier output, each
/// `temporary_id` named that of an earlier `create_issue`, and each output
/// within its `max`.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    requested: Vec<Requested>,
    order: Vec<usize>,
    /// The output that posts each review comment held for another: the
    /// `submit_pull_request_review` of its pull request, or else the last
    /// review comment of it in the order.
    posted_by: BTreeMap<usize, usize>,
    /// The review comments that post, as a `COMMENT` review, the comments
    /// held for their pull request, there being no
    /// `submit_pull_request_review` for it.
    posting: BTreeSet<usize>,
}

impl Asked {
    /// The outputs, in the order of the result.
    pub fn requested(&self) -> &[Requested] {
        &self.requested
    }

    /// The indices of the outputs in the order to make them: that of the
    /// result, but for a `submit_pull_request_review`, which comes after the
    /// review comments of its pull request, and the review comments of a
    /// pull request that no `submit_pull_request_review` is for, which come
    /// after the other outputs.
    pub fn order(&self) -> &[usize] {
        &self.order
    }

    /// Whether the review comment at `index` posts, as a `COMMENT` review,
    /// the comments held for its pull request with it.
    pub fn posts_review(&self, index: usize) -> bool {
        self.posting.contains(&index)
    }

    /// The indices of the outputs that need the output at `index` to have
    /// succeeded: those that name it in `depends-on`, those that name the
    /// `temporary_id` that it gives, and, for a review comment, the
    /// output that posts it.
    pub fn dependents(&self, index: usize) -> Vec<usize> {
        let at = &self.requested[index];
        (0..self.requested.len())
            .filter(|&other| {
                let other_one = &self.requested[other];
                at.output_id
                    .as_ref()
                    .is_some_and(|id| other_one.depends_on.contains(id))
                    || at
                        .output
                        .temporary_id()
                        .is_some_and(|id| other_one.output.names().contains(id))
                    || self.posted_by.get(&index) == Some(&other)
            })
            .collect()
    }

    /// The indices of the outputs that the output at `index` needs to have
    /// succeeded, by `depends-on` or by a `temporary_id` that it names.
    pub fn prerequisites(&self, index: usize) -> Vec<usize> {
        (0..self.requested.len())
            .filter(|&other| self.dependents(other).contains(&index))
            .collect()
    }

    /// Why the output at `index` fails without a try, where `succeeded`
    /// says which outputs succeeded: the first output that it needs that
    /// did not, by its `output_id`, or else by the `temporary_id` that it
    /// names. `None` where each succeeded.
    pub fn unmet(&self, index: usize, succeeded: &[bool]) -> Option<OutputError> {
        let at = &self.requested[index];
        let failed = |other: &Requested| {
            self.requested
                .iter()
                .position(|one| std::ptr::eq(one, other))
                .is_some_and(|other| !succeeded[other])
        };
        for id in &at.depends_on {
            if let Some(other) = self
                .requested
                .iter()
                .find(|one| one.output_id.as_ref() == Some(id))
                && failed(other)
            {
                return Some(OutputError::DidNotSucceed { id: id.clone() });
            }
        }
        for id in at.output.names() {
            if let Some(other) = self
                .requested
                .iter()
                .find(|one| one.output.temporary_id() == Some(&id))
                && failed(other)
            {
                return Some(OutputError::NotFiled { id });
            }
        }
        let held_failed = self
            .posted_by
            .iter()
            .any(|(&comment, &by)| by == index && !succeeded[comment]);
        held_failed.then_some(OutputError::CommentFailed)
    }

    /// Each output that the outputs at `failed` lead to through what needs
    /// them, those included, in the order of the result.
    pub fn with_dependents(&self, failed: &BTreeSet<usize>) -> BTreeSet<usize> {
        let mut reached = failed.clone();
        let mut queue: Vec<usize> = failed.iter().copied().collect();
        while let Some(index) = queue.pop() {
            for next in self.dependents(index) {
                if reached.insert(next) {
                    queue.push(next);
                }
            }
        }
        reached
    }
}

/// The outputs that `result`, which matched its stage's schema, asks for
/// from those of `can`, in the repository of `repo`.
///
/// # Errors
///
/// Every reason that they fail what only Linewright checks, in the order
/// of the result.
pub fn check(
    result: &Value,
    can: &Can,
    repo: &RepoFacts,
    run: &RunFacts,
) -> Result<Asked, Vec<Reason>> {
    let entries = match result.get("outputs") {
        None => &[][..],
        Some(Value::Array(entries)) => entries.as_slice(),
        Some(other) => {
            return Err(vec![Reason::Unreadable(format!(
                "`outputs` is {other}, not a list"
            ))]);
        }
    };
    let mut reasons = Vec::new();
    let mut requested = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        match Requested::deserialize(entry) {
            Ok(read) => requested.push(read),
            Err(error) => reasons.push(Reason::Unreadable(format!("`outputs[{index}]`: {error}"))),
        }
    }
    if !reasons.is_empty() {
        return Err(reasons);
    }
    let counts = tally(requested.iter().map(|one| one.output.name()));
    let named = named_per_item(&requested, can, run);
    for settings in can.iter() {
        let accounts = settings.output().counts_accounts();
        let count = if accounts { &named } else { &counts }
            .get(&settings.output())
            .copied()
            .unwrap_or_default();
        if count <= settings.max() {
            continue;
        }
        let (output, max) = (settings.output().name().to_string(), settings.max());
        reasons.push(if accounts {
            Reason::TooManyAccounts { output, count, max }
        } else {
            Reason::TooManyOutputs { output, count, max }
        });
    }
    for (name, count) in &counts {
        if can.get(*name).is_none() {
            reasons.push(Reason::Unreadable(format!(
                "it asks for {count} `{name}` outputs, which the stage cannot ask for"
            )));
        }
    }
    duplicates(
        "output_id",
        requested.iter().filter_map(|one| one.output_id.clone()),
        &mut reasons,
    );
    duplicates(
        "temporary_id",
        requested
            .iter()
            .filter_map(|one| one.output.temporary_id().map(|id| id.as_str().to_string())),
        &mut reasons,
    );
    let mut earlier: BTreeSet<&str> = BTreeSet::new();
    for one in &requested {
        for id in &one.depends_on {
            if !earlier.contains(id.as_str()) {
                reasons.push(Reason::UnknownDependency { id: id.clone() });
            }
        }
        earlier.extend(one.output_id.as_deref());
    }
    let mut filed: BTreeSet<&TemporaryId> = BTreeSet::new();
    for one in &requested {
        for id in one.output.names() {
            if !filed.contains(&id) {
                reasons.push(Reason::UnknownId {
                    id: id.as_str().to_string(),
                });
            }
        }
        filed.extend(one.output.temporary_id());
    }
    for one in &mut requested {
        if let Output::SetIssueType(set) = &mut one.output
            && let Some(given) = &set.issue_type
        {
            match repo.issue_type(given) {
                Some(spelled) => set.issue_type = Some(spelled.to_string()),
                None => {
                    let issue_type = given.clone();
                    reasons.push(match &repo.categories {
                        Categories::IssueTypes(types) if !types.is_empty() => Reason::UnknownType {
                            issue_type,
                            types: types.clone(),
                        },
                        Categories::IssueTypes(_) | Categories::Labels => {
                            Reason::NoTypes { issue_type }
                        }
                    });
                }
            }
        }
    }
    if !reasons.is_empty() {
        return Err(reasons);
    }
    let mut asked = Asked {
        requested,
        order: vec![],
        posted_by: BTreeMap::new(),
        posting: BTreeSet::new(),
    };
    let reviews: Vec<Option<(ReviewOf, InReview)>> = asked
        .requested
        .iter()
        .map(|one| review_of(&one.output, can, run))
        .collect();
    let needing = review_needs(&asked, &reviews);
    if !needing.is_empty() {
        return Err(needing);
    }
    order_reviews(&mut asked, &reviews);
    Ok(asked)
}

/// A reason for each review comment that needs, by `depends-on`, the
/// review that posts it, `reviews` saying which review each output is of.
fn review_needs(asked: &Asked, reviews: &[Option<(ReviewOf, InReview)>]) -> Vec<Reason> {
    let mut reasons = Vec::new();
    for (review, of) in reviews.iter().enumerate() {
        let Some((of, InReview::Review)) = of else {
            continue;
        };
        let needing = asked.with_dependents(&BTreeSet::from([review]));
        for comment in needing {
            if reviews[comment] == Some((*of, InReview::Comment)) {
                reasons.push(Reason::Unreadable(format!(
                    "`outputs[{comment}]`: a review comment needs the review that posts it, \
                     `outputs[{review}]`"
                )));
            }
        }
    }
    reasons
}

/// Orders `asked`'s outputs, `reviews` saying which review each is of:
/// a review after the comments of its pull request, and the comments of a
/// pull request that no review is for after the other outputs, the last of
/// them posting the others.
fn order_reviews(asked: &mut Asked, reviews: &[Option<(ReviewOf, InReview)>]) {
    let submitted: BTreeSet<ReviewOf> = reviews
        .iter()
        .filter_map(|review| match review {
            Some((of, InReview::Review)) => Some(*of),
            Some((_, InReview::Comment)) | None => None,
        })
        .collect();
    let unsubmitted = |index: usize| {
        reviews[index].is_some_and(|(of, is)| is == InReview::Comment && !submitted.contains(&of))
    };
    let count = asked.requested.len();
    let after: Vec<Vec<usize>> = (0..count)
        .map(|index| match reviews[index] {
            Some((of, InReview::Review)) => (0..count)
                .filter(|&other| reviews[other] == Some((of, InReview::Comment)))
                .collect(),
            Some((_, InReview::Comment)) if unsubmitted(index) => {
                let needing = asked.with_dependents(&BTreeSet::from([index]));
                (0..count)
                    .filter(|&other| !unsubmitted(other) && !needing.contains(&other))
                    .collect()
            }
            Some((_, InReview::Comment)) | None => vec![],
        })
        .collect();
    asked.order = order(asked, &after);
    let mut posts: BTreeMap<ReviewOf, usize> = BTreeMap::new();
    for &index in &asked.order {
        match reviews[index] {
            Some((of, InReview::Review)) => {
                posts.entry(of).or_insert(index);
            }
            Some((of, InReview::Comment)) if unsubmitted(index) => {
                posts.insert(of, index);
            }
            Some((_, InReview::Comment)) | None => {}
        }
    }
    asked.posting = posts
        .iter()
        .filter(|(of, _)| !submitted.contains(of))
        .map(|(_, &index)| index)
        .collect();
    for (index, review) in reviews.iter().enumerate() {
        if let Some((of, InReview::Comment)) = review
            && let Some(&by) = posts.get(of)
            && by != index
        {
            asked.posted_by.insert(index, by);
        }
    }
}

/// The pull request whose review a review comment or a review is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ReviewOf {
    /// The run's.
    Run,
    Number(Number),
}

/// What an output is of the review of a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InReview {
    /// A comment held for it.
    Comment,
    /// The review itself.
    Review,
}

/// Which review `output`, from `can`, of a run of `run` is of, with what it
/// is of it: `None` for an output that is neither a review comment nor a
/// review.
fn review_of(output: &Output, can: &Can, run: &RunFacts) -> Option<(ReviewOf, InReview)> {
    let (given, is) = match output {
        Output::CreatePullRequestReviewComment(comment) => {
            (comment.pull_request_number, InReview::Comment)
        }
        Output::SubmitPullRequestReview(review) => (review.pull_request_number, InReview::Review),
        Output::CreateIssue(_)
        | Output::UpdateIssue(_)
        | Output::CloseIssue(_)
        | Output::LinkSubIssue(_)
        | Output::AddComment(_)
        | Output::HideComment(_)
        | Output::AddLabels(_)
        | Output::RemoveLabels(_)
        | Output::AssignMilestone(_)
        | Output::AssignToUser(_)
        | Output::UnassignFromUser(_)
        | Output::SetIssueType(_)
        | Output::SetIssueStatus(_)
        | Output::SetIssueField(_)
        | Output::CreatePullRequest(_)
        | Output::PushToPullRequestBranch(_)
        | Output::MarkPullRequestAsReadyForReview(_)
        | Output::UpdatePullRequest(_)
        | Output::ClosePullRequest(_)
        | Output::MergePullRequest(_)
        | Output::AddReviewer(_)
        | Output::ReplyToPullRequestReviewComment(_)
        | Output::ResolvePullRequestReviewThread(_) => return None,
    };
    let number = match can
        .get(output.name())
        .map(super::settings::Settings::target)
    {
        Some(Target::Number(number)) => Some(number),
        Some(Target::Any) => given.map(|ItemNumber(n)| n),
        Some(Target::Triggering) | None => None,
    };
    let of = match number {
        Some(number) if run.pull != Some(number) => ReviewOf::Number(number),
        Some(_) | None => ReviewOf::Run,
    };
    Some((of, is))
}

/// An account or a team that an output asks for something of. Teams, as
/// accounts, compare whatever their case, as GitHub's slugs do.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Named {
    Account(Login),
    Team(Login),
}

/// How many of each of `names` there are.
fn tally(names: impl Iterator<Item = OutputName>) -> BTreeMap<OutputName, u32> {
    let mut counts: BTreeMap<OutputName, u32> = BTreeMap::new();
    for name in names {
        let counted = counts.entry(name).or_default();
        *counted = counted.saturating_add(1);
    }
    counts
}

/// How many accounts and teams the `assign_to_user` and the `add_reviewer`
/// outputs of `requested`, from `can`, in a run of `run`, name: each once
/// for each item that they write to, summed over the items. Outputs whose
/// item cannot be told, which fail when they are made, count as on one
/// item.
fn named_per_item(requested: &[Requested], can: &Can, run: &RunFacts) -> BTreeMap<OutputName, u32> {
    let mut per_item: BTreeSet<(OutputName, Option<Number>, Named)> = BTreeSet::new();
    for one in requested {
        let output = one.output.name();
        let item = can
            .get(output)
            .and_then(|settings| item_of(&one.output, settings, run, &Made::default()).ok());
        per_item.extend(
            one.output
                .accounts_and_teams()
                .into_iter()
                .map(|named| (output, item, named)),
        );
    }
    tally(per_item.into_iter().map(|(output, _, _)| output))
}

/// A reason for each value of `key` that two outputs share, once each.
fn duplicates(key: &str, ids: impl Iterator<Item = String>, reasons: &mut Vec<Reason>) {
    let mut seen = BTreeSet::new();
    let mut given = BTreeSet::new();
    for id in ids {
        if !seen.insert(id.clone()) && given.insert(id.clone()) {
            reasons.push(Reason::DuplicateId {
                key: key.to_string(),
                id,
            });
        }
    }
}

/// The order in which to make `asked`'s outputs: each as early as the
/// outputs that it needs, and those that it comes `after`, allow, those of
/// the result first where two can go. Outputs that need each other go in
/// the order of the result.
fn order(asked: &Asked, after: &[Vec<usize>]) -> Vec<usize> {
    let count = asked.requested.len();
    let needed: Vec<Vec<usize>> = (0..count)
        .map(|index| {
            let mut needed = asked.prerequisites(index);
            needed.extend(&after[index]);
            needed
        })
        .collect();
    let mut done = vec![false; count];
    let mut order = Vec::with_capacity(count);
    while order.len() < count {
        let next = (0..count)
            .find(|&index| !done[index] && needed[index].iter().all(|&need| done[need]))
            .or_else(|| (0..count).find(|&index| !done[index]))
            .expect("an output is left");
        done[next] = true;
        order.push(next);
    }
    order
}
