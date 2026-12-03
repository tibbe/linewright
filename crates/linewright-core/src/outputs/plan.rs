//! What each output writes: the items that it must fit, and the writes
//! that make it, planned just before it is made.

use std::collections::BTreeMap;
use std::fmt;

use super::asked::Asked;
use super::asked::{
    Accounts, AddReviewer, AssignToUser, BodyOperation, ClosePullRequest, CreateReviewComment,
    FieldRef, FieldValue, IssueField, ItemNumber, ItemRef, MarkReady, MergePullRequest,
    MilestoneRef, Output, ReplyToReviewComment, Requested, StateReason, StatusRef, SubmitReview,
    TemporaryId, UnassignFromUser, UpdatePullRequest, with_numbers,
};
use super::names::{Needs, OutputName, SettingName};
use super::schema::glob_fits;
use super::settings::{Can, Settings, Target};
use crate::domain::{Check, CheckState, Item, Login, MergeMethod, Number, UpdateMethod};
use crate::store::changes::{Approval, ThreadIds};
use crate::store::json::{PullState, ReviewState};
use crate::store::operations::{
    CloseAs, FileIssue, IssueUpdate, OpenPull, Reason, RepoFacts, RunFacts, Write,
};
use crate::store::{
    HideReason, IssueFieldDefinition, IssueStatus, Milestone, NewReview, ReviewComment,
    ReviewEvent, Side, StatusCategory,
};

/// What the outputs of a result made so far that later ones use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Made {
    /// The issues filed, by their `temporary_id`.
    pub filed: BTreeMap<TemporaryId, Number>,
    /// Each issue filed blocked by the `temporary_id` of an issue not yet
    /// filed then, which it is linked to once that one is.
    pub blocked: Vec<(Number, TemporaryId)>,
    /// The review comments held so far for the review of each pull
    /// request, in order.
    pub held: BTreeMap<Number, Vec<ReviewComment>>,
}

impl Made {
    /// Takes in that `requested` filed the issue `number`.
    pub fn record_filed(&mut self, requested: &Requested, number: Number) {
        let Output::CreateIssue(issue) = &requested.output else {
            return;
        };
        for blocker in &issue.blocked_by {
            if let ItemRef::Temporary(id) = blocker
                && !self.filed.contains_key(id)
            {
                self.blocked.push((number, id.clone()));
            }
        }
        if let Some(id) = &issue.temporary_id {
            self.filed.insert(id.clone(), number);
        }
    }
}

impl Made {
    /// Holds `comment` for the review of the pull request `pull`: the
    /// writes that post the comments held for it as a `COMMENT` review
    /// where it `posts` them, and none otherwise.
    pub fn hold(&mut self, pull: Number, comment: ReviewComment, posts: bool) -> Vec<Write> {
        let held = self.held.entry(pull).or_default();
        held.push(comment);
        if !posts {
            return vec![];
        }
        vec![Write::Review {
            pull,
            review: NewReview {
                event: ReviewEvent::Comment,
                body: String::new(),
                comments: self.held.remove(&pull).unwrap_or_default(),
            },
        }]
    }

    /// Takes in that `writes` are made: the comments that a review of them
    /// posts are held no more.
    pub fn record_posted(&mut self, writes: &[Write]) {
        for write in writes {
            if let Write::Review { pull, .. } = write {
                self.held.remove(pull);
            }
        }
    }
}

/// The pull requests whose review comments and threads the outputs of
/// `asked`, from `can`, name, which [`unknown_references`] reads.
pub fn referenced_pulls(asked: &Asked, can: &Can, run: &RunFacts) -> Vec<Number> {
    let mut pulls = Vec::new();
    for (requested, _) in references(asked) {
        if let Some(pull) = referenced_pull(requested, can, run)
            && !pulls.contains(&pull)
        {
            pulls.push(pull);
        }
    }
    pulls
}

/// The pull request whose review comment or thread `requested`, from
/// `can`, names: `None` where it cannot be told.
fn referenced_pull(requested: &Requested, can: &Can, run: &RunFacts) -> Option<Number> {
    let settings = can.get(requested.output.name())?;
    item_of(&requested.output, settings, run, &Made::default()).ok()
}

/// The reason for each review comment and each thread that an output of
/// `asked`, from `can`, names and its pull request, as `shown` shows it,
/// does not have, in the order of the result.
pub fn unknown_references(asked: &Asked, can: &Can, run: &RunFacts, shown: &Shown) -> Vec<Reason> {
    let mut reasons = Vec::new();
    for (requested, reference) in references(asked) {
        let Some(pull) =
            referenced_pull(requested, can, run).and_then(|number| shown.pulls.get(&number))
        else {
            continue;
        };
        match reference {
            Reference::Comment(id) if pull.thread_of(id).is_none() => {
                reasons.push(Reason::UnknownReviewComment { id: id.to_string() });
            }
            Reference::Thread(id) if !pull.threads.iter().any(|thread| thread.id == id) => {
                reasons.push(Reason::UnknownThread {
                    thread: id.to_string(),
                });
            }
            Reference::Comment(_) | Reference::Thread(_) => {}
        }
    }
    reasons
}

/// A review comment or a thread that an output names, by its ID.
enum Reference<'a> {
    Comment(&'a str),
    Thread(&'a str),
}

/// Each output of `asked` that names a review comment or a thread, with
/// what it names.
fn references(asked: &Asked) -> impl Iterator<Item = (&Requested, Reference<'_>)> {
    asked
        .requested()
        .iter()
        .filter_map(|requested| match &requested.output {
            Output::ReplyToPullRequestReviewComment(reply) => {
                Some((requested, Reference::Comment(&reply.comment_id.0)))
            }
            Output::ResolvePullRequestReviewThread(resolve) => {
                Some((requested, Reference::Thread(&resolve.thread_id)))
            }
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
            | Output::CreatePullRequestReviewComment(_)
            | Output::SubmitPullRequestReview(_) => None,
        })
}

/// What becomes of an output whose push found nothing to push, by its
/// `if-no-changes`: done, with a warning unless `ignore`.
///
/// # Errors
///
/// [`OutputError::NothingToPush`] where it is `error`.
pub fn nothing_to_push(settings: &Settings) -> Result<Option<String>, OutputError> {
    match settings.text(SettingName::IfNoChanges) {
        Some("error") => Err(OutputError::NothingToPush),
        Some("ignore") => Ok(None),
        _ => Ok(Some("there was nothing to push".to_string())),
    }
}

/// Why an output was not made.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "why", rename_all = "kebab-case")]
pub enum OutputError {
    /// The store's error, as it gives it.
    Store { error: String },
    /// The output depends on the output `id`, which did not succeed.
    DidNotSucceed { id: String },
    /// The output names the issue of the `temporary_id` `id`, which was not
    /// filed.
    NotFiled { id: TemporaryId },
    /// The run lacks what the output writes to.
    Lacks { needs: Needs },
    /// A review comment that the output posts did not succeed.
    CommentFailed,
    /// There was nothing to push, and `if-no-changes` is `error`.
    NothingToPush,
    /// What the output gives cannot be made, for `reason`.
    Refused { reason: String },
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OutputError::Store { error } => f.write_str(error),
            OutputError::DidNotSucceed { id } => write!(f, "`{id}` did not succeed"),
            OutputError::NotFiled { id } => write!(f, "the issue `{id}` was not filed"),
            OutputError::Lacks { needs } => f.write_str(match needs {
                Needs::Item => "the run has no item",
                Needs::Issue => "the run's item is not an issue",
                Needs::Branch => "the run has no branch",
                Needs::Pull => "the run has no pull request",
            }),
            OutputError::NothingToPush => f.write_str("there is nothing to push"),
            OutputError::CommentFailed => {
                f.write_str("a review comment that it posts did not succeed")
            }
            OutputError::Refused { reason } => f.write_str(reason),
        }
    }
}

/// What an item must be for an output to be made, from its settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Required {
    pub item: Number,
    /// Labels that it must all have.
    pub labels: Vec<String>,
    /// How its title must start.
    pub title_prefix: Option<String>,
    /// The login of the account that must have opened it.
    pub author: Option<String>,
}

/// An item as the store shows it, as [`Required::fits`] and [`plan`] read
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemShown {
    pub labels: Vec<String>,
    pub title: String,
    pub body: String,
    pub author: Login,
    pub open: bool,
    /// The IDs of its comments, of the latest hundred at least.
    pub comments: Vec<String>,
}

impl Required {
    /// Why `shown`, its item as the store shows it, does not fit it: `None`
    /// where it fits.
    pub fn fits(&self, shown: &ItemShown) -> Option<String> {
        let item = self.item;
        if let Some(missing) = self.labels.iter().find(|label| {
            !shown
                .labels
                .iter()
                .any(|has| has.eq_ignore_ascii_case(label))
        }) {
            return Some(format!("{item} does not have the label `{missing}`"));
        }
        if let Some(prefix) = &self.title_prefix
            && !shown.title.starts_with(prefix.as_str())
        {
            return Some(format!(
                "the title of {item} does not start with `{prefix}`"
            ));
        }
        if let Some(author) = &self.author
            && !shown.author.as_str().eq_ignore_ascii_case(author)
        {
            return Some(format!("{item} was not opened by `{author}`"));
        }
        None
    }
}

/// What the items that `requested` writes to must be, by `settings`.
///
/// # Errors
///
/// Where the item that it writes to cannot be told.
pub fn requirements(
    requested: &Requested,
    settings: &Settings,
    run: &RunFacts,
    made: &Made,
) -> Result<Vec<Required>, OutputError> {
    let required = |item: Number, labels: SettingName, prefix: SettingName| Required {
        item,
        labels: settings.texts(labels).to_vec(),
        title_prefix: settings.text(prefix).map(str::to_string),
        author: settings
            .text(SettingName::RequiredAuthor)
            .map(str::to_string),
    };
    let all = match &requested.output {
        Output::CreateIssue(_) | Output::CreatePullRequest(_) => vec![],
        Output::LinkSubIssue(link) => {
            let (parent, sub) = link_of(link, settings, run, made)?;
            vec![
                required(
                    parent,
                    SettingName::ParentRequiredLabels,
                    SettingName::ParentTitlePrefix,
                ),
                required(
                    sub,
                    SettingName::SubRequiredLabels,
                    SettingName::SubTitlePrefix,
                ),
            ]
        }
        Output::HideComment(_) => vec![],
        other @ (Output::UpdateIssue(_)
        | Output::CloseIssue(_)
        | Output::AddComment(_)
        | Output::AddLabels(_)
        | Output::RemoveLabels(_)
        | Output::AssignMilestone(_)
        | Output::AssignToUser(_)
        | Output::UnassignFromUser(_)
        | Output::SetIssueType(_)
        | Output::SetIssueStatus(_)
        | Output::SetIssueField(_)
        | Output::PushToPullRequestBranch(_)
        | Output::MarkPullRequestAsReadyForReview(_)
        | Output::UpdatePullRequest(_)
        | Output::ClosePullRequest(_)
        | Output::MergePullRequest(_)
        | Output::AddReviewer(_)
        | Output::CreatePullRequestReviewComment(_)
        | Output::SubmitPullRequestReview(_)
        | Output::ReplyToPullRequestReviewComment(_)
        | Output::ResolvePullRequestReviewThread(_)) => {
            let item = item_of(other, settings, run, made)?;
            vec![required(
                item,
                SettingName::RequiredLabels,
                SettingName::RequiredTitlePrefix,
            )]
        }
    };
    Ok(all
        .into_iter()
        .filter(|one| !one.labels.is_empty() || one.title_prefix.is_some() || one.author.is_some())
        .collect())
}

/// What the store must show for [`plan`] to plan an output.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reads {
    /// The items to read.
    pub items: Vec<Number>,
    /// Whether to read the repository's milestones.
    pub milestones: bool,
    /// Whether to read the repository's issue statuses.
    pub statuses: bool,
    /// Whether to read the repository's issue fields.
    pub fields: bool,
    /// The pull requests to read in full.
    pub pulls: Vec<Number>,
}

/// What the store shows, as [`Reads`] asks for it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub items: BTreeMap<Number, ItemShown>,
    pub milestones: Vec<Milestone>,
    pub statuses: Vec<IssueStatus>,
    pub fields: Vec<IssueFieldDefinition>,
    pub pulls: BTreeMap<Number, PullShown>,
}

/// A pull request as the store shows it, as [`plan`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullShown {
    pub state: PullState,
    pub draft: bool,
    /// The branch that it is to merge into.
    pub base: String,
    /// The branch that it is opened from.
    pub head: String,
    /// The commit at the head of its branch.
    pub head_commit: String,
    /// Whether it conflicts with its base: `None` while the store has not
    /// worked it out.
    pub conflicting: Option<bool>,
    /// Who reviewed it, with what each review concluded, oldest first;
    /// dismissed reviews left out.
    pub reviews: Vec<(Login, ReviewState)>,
    pub approvals: Vec<Approval>,
    /// The checks on its head.
    pub checks: Vec<Check>,
    pub threads: Vec<ThreadIds>,
}

impl PullShown {
    /// Why it may not be merged by an output of `settings`, if it may not.
    fn why_unmergeable(&self, number: Number, settings: &Settings) -> Option<String> {
        if self.draft {
            return Some(format!("{number} is a draft"));
        }
        if self.conflicting == Some(true) {
            return Some(format!("{number} conflicts with its base branch"));
        }
        let mut latest: Vec<(&Login, ReviewState)> = Vec::new();
        for (by, state) in &self.reviews {
            if *state == ReviewState::Commented {
                continue;
            }
            match latest
                .iter_mut()
                .find(|(known, _)| known.as_str().eq_ignore_ascii_case(by.as_str()))
            {
                Some(known) => known.1 = *state,
                None => latest.push((by, *state)),
            }
        }
        if let Some((by, _)) = latest
            .iter()
            .find(|(_, state)| *state == ReviewState::ChangesRequested)
        {
            return Some(format!("a review of `{by}` asks for changes to {number}"));
        }
        if self.threads.iter().any(|thread| !thread.resolved) {
            return Some(format!("{number} has a review thread that is not resolved"));
        }
        if !globs_fit(settings.texts(SettingName::AllowedBaseBranches), &self.base) {
            return Some(format!(
                "`allowed-base-branches` does not allow the base branch `{}` of {number}",
                self.base
            ));
        }
        if settings.has(SettingName::AllowedBranches)
            && !globs_fit(settings.texts(SettingName::AllowedBranches), &self.head)
        {
            return Some(format!(
                "`allowed-branches` does not allow the branch `{}` of {number}",
                self.head
            ));
        }
        if let Some(check) = settings
            .texts(SettingName::RequiredChecks)
            .iter()
            .find(|name| {
                !self
                    .checks
                    .iter()
                    .any(|check| &check.name == *name && check.state == CheckState::Passed)
            })
        {
            return Some(format!(
                "the check `{check}` has not succeeded on the head of {number}"
            ));
        }
        let approvers = settings.texts(SettingName::RequiredApprovers);
        if !approvers.is_empty()
            && !self.approvals.iter().any(|approval| {
                approval.commit == self.head_commit
                    && approvers
                        .iter()
                        .any(|login| login.eq_ignore_ascii_case(approval.by.as_str()))
            })
        {
            let named: Vec<String> = approvers.iter().map(|login| format!("`{login}`")).collect();
            return Some(format!(
                "none of {} has approved the head of {number}",
                named.join(", ")
            ));
        }
        None
    }

    /// The thread that holds the review comment `id`.
    fn thread_of(&self, id: &str) -> Option<&ThreadIds> {
        self.threads
            .iter()
            .find(|thread| thread.comments.iter().any(|comment| comment == id))
    }
}

/// What [`plan`] needs the store to show to plan `requested`, with
/// `settings`.
///
/// # Errors
///
/// Where the item that it writes to cannot be told, or the run lacks it.
pub fn reads(
    requested: &Requested,
    settings: &Settings,
    run: &RunFacts,
    made: &Made,
) -> Result<Reads, OutputError> {
    let item = || item_of(&requested.output, settings, run, made);
    Ok(match &requested.output {
        Output::UpdateIssue(update) => Reads {
            items: if update.body.is_some()
                && settings.flag(SettingName::Body)
                && body_operation(update.operation, settings, BodyOperation::Append)
                    != BodyOperation::Replace
            {
                vec![item()?]
            } else {
                vec![]
            },
            milestones: matches!(update.milestone, Some(MilestoneRef::Title(_))),
            ..Reads::default()
        },
        Output::AssignMilestone(assign) => Reads {
            milestones: matches!(assign.milestone, MilestoneRef::Title(_)),
            ..Reads::default()
        },
        Output::HideComment(_) if settings.target() != Target::Any => Reads {
            items: vec![item()?],
            ..Reads::default()
        },
        Output::SetIssueStatus(_) => Reads {
            items: vec![item()?],
            statuses: true,
            ..Reads::default()
        },
        Output::SetIssueField(set) => Reads {
            fields: matches!(set.field, FieldRef::NodeId(_)),
            ..Reads::default()
        },
        Output::UpdatePullRequest(update) => Reads {
            items: if update.body.is_some()
                && settings.flag(SettingName::Body)
                && body_operation(update.operation, settings, BodyOperation::Replace)
                    != BodyOperation::Replace
            {
                vec![item()?]
            } else {
                vec![]
            },
            ..Reads::default()
        },
        Output::MergePullRequest(_)
        | Output::ReplyToPullRequestReviewComment(_)
        | Output::ResolvePullRequestReviewThread(_) => Reads {
            pulls: vec![item()?],
            ..Reads::default()
        },
        Output::CreateIssue(_)
        | Output::CloseIssue(_)
        | Output::LinkSubIssue(_)
        | Output::AddComment(_)
        | Output::HideComment(_)
        | Output::AddLabels(_)
        | Output::RemoveLabels(_)
        | Output::AssignToUser(_)
        | Output::UnassignFromUser(_)
        | Output::SetIssueType(_)
        | Output::CreatePullRequest(_)
        | Output::PushToPullRequestBranch(_)
        | Output::MarkPullRequestAsReadyForReview(_)
        | Output::ClosePullRequest(_)
        | Output::AddReviewer(_)
        | Output::CreatePullRequestReviewComment(_)
        | Output::SubmitPullRequestReview(_) => Reads::default(),
    })
}

/// What making an output comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Planned {
    /// These writes, in order.
    Writes(Vec<Write>),
    /// No write: the output is skipped, for this reason.
    Skip(String),
    /// No write: the comment is held for the review of the pull request
    /// `pull`.
    Held {
        pull: Number,
        comment: ReviewComment,
    },
}

/// What makes `requested`, with `settings`, where the store shows `shown`,
/// as [`reads`] asks.
///
/// # Errors
///
/// Where the item that it writes to cannot be told, the run lacks it, or
/// what it gives is not in the store.
pub fn plan(
    requested: &Requested,
    settings: &Settings,
    run: &RunFacts,
    repo: &RepoFacts,
    made: &Made,
    shown: &Shown,
) -> Result<Planned, OutputError> {
    let text = |text: &str| with_numbers(text, &made.filed);
    let item = || item_of(&requested.output, settings, run, made);
    let writes = match &requested.output {
        Output::UpdateIssue(update) => {
            let issue = item()?;
            let body = match &update.body {
                Some(body) if settings.flag(SettingName::Body) => {
                    let operation =
                        body_operation(update.operation, settings, BodyOperation::Append);
                    let old = match operation {
                        BodyOperation::Replace => "",
                        BodyOperation::Append
                        | BodyOperation::Prepend
                        | BodyOperation::ReplaceIsland => &shown_item(shown, issue)?.body,
                    };
                    Some(edited(old, &text(body), operation))
                }
                Some(_) | None => None,
            };
            let milestone = match &update.milestone {
                Some(milestone) => Some(milestone_of(milestone, shown)?),
                None => None,
            };
            let write = IssueUpdate {
                issue,
                title: update
                    .title
                    .clone()
                    .filter(|_| settings.flag(SettingName::Title)),
                body,
                state: update.status.filter(|_| settings.flag(SettingName::Status)),
                labels: update
                    .labels
                    .as_ref()
                    .map(|labels| labels.iter().map(|name| repo.label(name, false)).collect()),
                assignees: update.assignees.as_ref().map(|logins| {
                    let mut people = Accounts::of(logins.clone()).logins().to_vec();
                    if holds(run, issue) && !people.contains(&repo.linewright) {
                        people.push(repo.linewright.clone());
                    }
                    people
                }),
                milestone,
            };
            if write.changes_nothing() {
                vec![]
            } else {
                vec![Write::UpdateIssue(write)]
            }
        }
        Output::CloseIssue(close) => {
            let issue = item()?;
            let reason = close.state_reason.unwrap_or_else(|| {
                settings
                    .text(SettingName::StateReason)
                    .and_then(StateReason::from_name)
                    .unwrap_or(StateReason::Completed)
            });
            let close_as = match reason {
                StateReason::Completed => CloseAs::Completed,
                StateReason::NotPlanned => CloseAs::NotPlanned,
                StateReason::Duplicate => CloseAs::Duplicate {
                    of: close.duplicate_of.map(|ItemNumber(n)| n),
                },
            };
            let mut writes = Vec::new();
            if settings.flag(SettingName::AllowBody) && !close.body.trim().is_empty() {
                writes.push(Write::Comment {
                    on: issue,
                    body: text(&close.body),
                });
            }
            writes.push(Write::CloseIssue { issue, close_as });
            writes
        }
        Output::HideComment(hide) => {
            if settings.target() != Target::Any {
                let on = item()?;
                if !shown_item(shown, on)?.comments.contains(&hide.comment_id) {
                    return Err(OutputError::Refused {
                        reason: format!("the comment `{}` is not on {on}", hide.comment_id),
                    });
                }
            }
            let reason = hide.reason.unwrap_or(HideReason::Spam);
            if settings.has(SettingName::AllowedReasons)
                && !settings
                    .texts(SettingName::AllowedReasons)
                    .iter()
                    .any(|allowed| allowed == reason.name())
            {
                return Ok(Planned::Skip(format!(
                    "`allowed-reasons` lacks the reason `{}`",
                    reason.name()
                )));
            }
            vec![Write::HideComment {
                comment: hide.comment_id.clone(),
                reason,
            }]
        }
        Output::AssignMilestone(assign) => {
            let issue = item()?;
            vec![Write::UpdateIssue(IssueUpdate {
                milestone: Some(milestone_of(&assign.milestone, shown)?),
                ..IssueUpdate::of(issue)
            })]
        }
        Output::AssignToUser(AssignToUser { people, .. }) => {
            let on = item()?;
            match people.logins() {
                [] => vec![],
                people => vec![Write::Assign {
                    on,
                    people: people.to_vec(),
                }],
            }
        }
        Output::UnassignFromUser(UnassignFromUser { people, .. }) => {
            let on = item()?;
            let people: Vec<Login> = people
                .logins()
                .iter()
                .filter(|person| !(holds(run, on) && **person == repo.linewright))
                .cloned()
                .collect();
            if people.is_empty() {
                vec![]
            } else {
                vec![Write::Unassign { on, people }]
            }
        }
        Output::SetIssueType(set) => vec![Write::SetType {
            issue: item()?,
            issue_type: set.issue_type.clone(),
        }],
        Output::SetIssueStatus(set) => {
            let issue = item()?;
            let status = status_of(&set.status, shown)?;
            if settings.has(SettingName::Allowed)
                && !globs_fit(settings.texts(SettingName::Allowed), &status.name)
            {
                return Ok(Planned::Skip(format!(
                    "`allowed` does not allow the status `{}`",
                    status.name
                )));
            }
            let closes = status.category.closes();
            let open = shown_item(shown, issue)?.open;
            let duplicate_of = match status.category {
                StatusCategory::Duplicate => set.duplicate_of.map(|ItemNumber(n)| n),
                StatusCategory::Backlog
                | StatusCategory::Planned
                | StatusCategory::Started
                | StatusCategory::Completed
                | StatusCategory::NotPlanned => None,
            };
            if open && closes && !settings.flag(SettingName::AllowClose) {
                return Ok(Planned::Skip(format!(
                    "the status `{}` would close {issue}, and `allow-close` is false",
                    status.name
                )));
            }
            if !open && !closes && !settings.flag(SettingName::AllowReopen) {
                return Ok(Planned::Skip(format!(
                    "the status `{}` would reopen {issue}, and `allow-reopen` is false",
                    status.name
                )));
            }
            vec![Write::SetStatus {
                issue,
                status: status.clone(),
                duplicate_of,
            }]
        }
        Output::SetIssueField(set) => {
            let issue = item()?;
            let name = match &set.field {
                FieldRef::Name(name) => name.clone(),
                FieldRef::NodeId(id) => shown
                    .fields
                    .iter()
                    .find(|field| &field.node_id == id)
                    .map(|field| field.name.clone())
                    .ok_or_else(|| OutputError::Refused {
                        reason: format!("the repository has no issue field with the ID `{id}`"),
                    })?,
            };
            if settings.has(SettingName::AllowedFields)
                && !settings.texts(SettingName::AllowedFields).contains(&name)
            {
                return Ok(Planned::Skip(format!(
                    "`allowed-fields` lacks the field `{name}`"
                )));
            }
            vec![Write::SetField {
                issue,
                field: IssueField {
                    name,
                    value: FieldValue::Text(set.value.clone()),
                },
            }]
        }
        Output::UpdatePullRequest(update) => {
            let pull = item()?;
            let mut writes = Vec::new();
            if update.update_branch || settings.flag(SettingName::UpdateBranch) {
                writes.push(Write::UpdateBranch {
                    pull,
                    method: UpdateMethod::Merge,
                });
            }
            if let Some(title) = update
                .title
                .as_ref()
                .filter(|_| settings.flag(SettingName::Title))
            {
                writes.push(Write::EditTitle {
                    pull,
                    title: title.clone(),
                });
            }
            if let Some(body) = update
                .body
                .as_ref()
                .filter(|_| settings.flag(SettingName::Body))
            {
                let operation = body_operation(update.operation, settings, BodyOperation::Replace);
                let old = match operation {
                    BodyOperation::Replace => "",
                    BodyOperation::Append
                    | BodyOperation::Prepend
                    | BodyOperation::ReplaceIsland => &shown_item(shown, pull)?.body,
                };
                writes.push(Write::EditBody {
                    pull,
                    body: edited(old, &text(body), operation),
                });
            }
            writes
        }
        Output::ClosePullRequest(close) => {
            let pull = item()?;
            let body = if settings.flag(SettingName::AllowBody) && !close.body.trim().is_empty() {
                Some(text(&close.body))
            } else {
                settings.text(SettingName::Comment).map(str::to_string)
            };
            let mut writes: Vec<Write> = body
                .map(|body| Write::Comment { on: pull, body })
                .into_iter()
                .collect();
            writes.push(Write::ClosePull { pull });
            writes
        }
        Output::MergePullRequest(merge) => {
            let number = item()?;
            let pull = shown_pull(shown, number)?;
            match pull.state {
                PullState::Merged => return Ok(Planned::Writes(vec![])),
                PullState::Closed => {
                    return Err(OutputError::Refused {
                        reason: format!("{number} is closed without a merge"),
                    });
                }
                PullState::Open => {}
            }
            if let Some(why) = pull.why_unmergeable(number, settings) {
                return Ok(Planned::Skip(why));
            }
            let method = merge.merge_method.unwrap_or(MergeMethod::Merge);
            if !repo.merge_methods.contains(method) {
                return Err(OutputError::Refused {
                    reason: format!("the repository does not allow the merge method `{method}`"),
                });
            }
            vec![Write::Merge {
                pull: number,
                method,
                head: pull.head_commit.clone(),
            }]
        }
        Output::AddReviewer(add) => {
            let pull = item()?;
            if add.reviewers.is_empty() && add.team_reviewers.is_empty() {
                vec![]
            } else {
                vec![Write::RequestReview {
                    pull,
                    reviewers: add.reviewers.clone(),
                    teams: add.team_reviewers.clone(),
                }]
            }
        }
        Output::CreatePullRequestReviewComment(given) => {
            let side = given
                .side
                .or_else(|| settings.text(SettingName::Side).and_then(Side::from_name))
                .unwrap_or(Side::Right);
            return Ok(Planned::Held {
                pull: item()?,
                comment: ReviewComment {
                    path: given.path.clone(),
                    line: given.line,
                    start_line: given.start_line,
                    side,
                    body: text(&given.body),
                },
            });
        }
        Output::SubmitPullRequestReview(review) => {
            let pull = item()?;
            vec![Write::Review {
                pull,
                review: NewReview {
                    event: review.event,
                    body: text(&review.body),
                    comments: made.held.get(&pull).cloned().unwrap_or_default(),
                },
            }]
        }
        Output::ReplyToPullRequestReviewComment(reply) => {
            let number = item()?;
            let thread = shown_pull(shown, number)?
                .thread_of(&reply.comment_id.0)
                .ok_or_else(|| OutputError::Refused {
                    reason: format!(
                        "no review comment of {number} has the ID `{}`",
                        reply.comment_id.0
                    ),
                })?;
            vec![Write::Reply {
                pull: number,
                thread: thread.id.clone(),
                body: text(&reply.body),
            }]
        }
        Output::ResolvePullRequestReviewThread(resolve) => {
            let number = item()?;
            let thread = shown_pull(shown, number)?
                .threads
                .iter()
                .find(|thread| thread.id == resolve.thread_id)
                .ok_or_else(|| OutputError::Refused {
                    reason: format!("no thread of {number} has the ID `{}`", resolve.thread_id),
                })?;
            if thread.resolved {
                vec![]
            } else {
                vec![Write::Resolve {
                    pull: number,
                    thread: thread.id.clone(),
                }]
            }
        }
        Output::CreateIssue(issue) => {
            let mut names: Vec<String> = issue.labels.clone();
            names.extend(settings.texts(SettingName::Labels).iter().cloned());
            let mut labels: Vec<_> = Vec::new();
            for name in &names {
                if !labels
                    .iter()
                    .any(|label: &crate::store::operations::Label| &label.name == name)
                {
                    labels.push(repo.label(name, false));
                }
            }
            if let Some(required) = &repo.required_label
                && !names.contains(required)
            {
                labels.push(repo.label(required, true));
            }
            let mut blocked_by = Vec::new();
            for blocker in &issue.blocked_by {
                match blocker {
                    ItemRef::Number(number) => blocked_by.push(*number),
                    ItemRef::Temporary(id) => blocked_by.extend(made.filed.get(id)),
                }
            }
            vec![Write::FileIssue(FileIssue {
                temporary_id: issue.temporary_id.clone(),
                title: format!(
                    "{}{}",
                    settings.text(SettingName::TitlePrefix).unwrap_or_default(),
                    issue.title
                ),
                body: text(&issue.body),
                labels,
                assignees: settings
                    .texts(SettingName::Assignees)
                    .iter()
                    .map(|login| Login::new(login.strip_prefix('@').unwrap_or(login)))
                    .collect(),
                fields: issue.fields.clone(),
                blocked_by,
                blocks: match &issue.temporary_id {
                    Some(id) => made
                        .blocked
                        .iter()
                        .filter(|(_, blocker)| blocker == id)
                        .map(|(blocked, _)| *blocked)
                        .collect(),
                    None => vec![],
                },
            })]
        }
        Output::LinkSubIssue(link) => {
            let (parent, sub) = link_of(link, settings, run, made)?;
            vec![Write::LinkSubIssue { parent, sub }]
        }
        Output::AddComment(comment) => match &comment.comment_id {
            Some(id)
                if settings.target() == Target::Any
                    && settings
                        .texts(SettingName::AllowsCommentIds)
                        .contains(&id.0) =>
            {
                vec![Write::EditComment {
                    comment: id.0.clone(),
                    body: text(&comment.body),
                }]
            }
            _ => vec![Write::Comment {
                on: item_of(&requested.output, settings, run, made)?,
                body: text(&comment.body),
            }],
        },
        Output::AddLabels(given) => {
            let on = item_of(&requested.output, settings, run, made)?;
            let create = settings.flag(SettingName::CreateIfMissing);
            given
                .labels
                .iter()
                .map(|name| Write::AddLabel {
                    on,
                    label: repo.label(name, create),
                })
                .collect()
        }
        Output::RemoveLabels(given) => {
            let on = item_of(&requested.output, settings, run, made)?;
            given
                .labels
                .iter()
                .map(|label| Write::RemoveLabel {
                    on,
                    label: label.clone(),
                })
                .collect()
        }
        Output::CreatePullRequest(pull) => {
            let branch = run.branch.clone().ok_or(OutputError::Lacks {
                needs: Needs::Branch,
            })?;
            let mut names: Vec<String> = pull.labels.clone();
            for name in settings.texts(SettingName::Labels) {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
            let mut labels: Vec<_> = names.iter().map(|name| repo.label(name, false)).collect();
            if let Some(required) = &repo.required_label
                && !names.contains(required)
            {
                labels.push(repo.label(required, true));
            }
            let mut body = text(&pull.body);
            if settings.flag(SettingName::AutoCloseIssue)
                && let Some(Item::Issue(issue)) = run.item
            {
                body = format!("{}\n\nFixes {issue}", body.trim_end());
            }
            vec![
                Write::Push {
                    branch: branch.clone(),
                    base: Some(repo.default_branch.clone()),
                },
                Write::OpenPull(OpenPull {
                    branch,
                    title: format!(
                        "{}{}",
                        settings.text(SettingName::TitlePrefix).unwrap_or_default(),
                        pull.title
                    ),
                    body,
                    draft: settings.flag(SettingName::Draft),
                    labels,
                    reviewers: settings
                        .texts(SettingName::Reviewers)
                        .iter()
                        .map(|login| Login::new(login.strip_prefix('@').unwrap_or(login)))
                        .collect(),
                }),
            ]
        }
        Output::PushToPullRequestBranch(_) => {
            let pull = item_of(&requested.output, settings, run, made)?;
            match (run.pull, &run.branch) {
                (Some(own), Some(branch)) if own == pull => vec![Write::Push {
                    branch: branch.clone(),
                    base: None,
                }],
                _ => vec![Write::PushToPull { pull }],
            }
        }
        Output::MarkPullRequestAsReadyForReview(ready) => {
            let pull = item_of(&requested.output, settings, run, made)?;
            vec![
                Write::Ready { pull },
                Write::Comment {
                    on: pull,
                    body: text(&ready.reason),
                },
            ]
        }
    };
    Ok(Planned::Writes(writes))
}

/// The line that starts what a `replace-island` writes in a body.
const ISLAND_START: &str = "<!-- linewright:island -->";
/// The line that ends it.
const ISLAND_END: &str = "<!-- /linewright:island -->";

/// The `operation` that an output gives as `given`, by its settings where
/// it gives none, and else `default`.
fn body_operation(
    given: Option<BodyOperation>,
    settings: &Settings,
    default: BodyOperation,
) -> BodyOperation {
    given
        .or_else(|| {
            settings
                .text(SettingName::Operation)
                .and_then(BodyOperation::from_name)
        })
        .unwrap_or(default)
}

/// The body `old` with `text` put in it by `operation`.
fn edited(old: &str, text: &str, operation: BodyOperation) -> String {
    let joined =
        |first: &str, second: &str| match (first.trim_end().is_empty(), second.trim().is_empty()) {
            (true, _) => second.to_string(),
            (false, true) => first.to_string(),
            (false, false) => format!("{}\n\n{second}", first.trim_end()),
        };
    match operation {
        BodyOperation::Replace => text.to_string(),
        BodyOperation::Append => joined(old, text),
        BodyOperation::Prepend => joined(text, old),
        BodyOperation::ReplaceIsland => {
            let island = format!("{ISLAND_START}\n{text}\n{ISLAND_END}");
            match old.find(ISLAND_START).and_then(|start| {
                old[start..]
                    .find(ISLAND_END)
                    .map(|end| (start, start + end + ISLAND_END.len()))
            }) {
                Some((start, end)) => format!("{}{island}{}", &old[..start], &old[end..]),
                None => joined(old, &island),
            }
        }
    }
}

/// Whether the run holds #`number`, which Linewright stays assigned to.
fn holds(run: &RunFacts, number: Number) -> bool {
    run.item.map(Item::number) == Some(number) || run.pull == Some(number)
}

/// The item #`number` as `shown` holds it.
fn shown_item(shown: &Shown, number: Number) -> Result<&ItemShown, OutputError> {
    shown
        .items
        .get(&number)
        .ok_or_else(|| OutputError::Refused {
            reason: format!("there is no item {number}"),
        })
}

/// The pull request #`number` as `shown` holds it.
fn shown_pull(shown: &Shown, number: Number) -> Result<&PullShown, OutputError> {
    shown
        .pulls
        .get(&number)
        .ok_or_else(|| OutputError::Refused {
            reason: format!("there is no pull request {number}"),
        })
}

/// The number of the milestone that `milestone` names, by its title in
/// `shown` where it gives no number.
fn milestone_of(milestone: &MilestoneRef, shown: &Shown) -> Result<Number, OutputError> {
    match milestone {
        MilestoneRef::Number(number) => Ok(*number),
        MilestoneRef::Title(title) => shown
            .milestones
            .iter()
            .find(|known| known.title == *title)
            .map(|known| known.number)
            .ok_or_else(|| {
                let titles: Vec<String> = shown
                    .milestones
                    .iter()
                    .map(|known| format!("`{}`", known.title))
                    .collect();
                OutputError::Refused {
                    reason: if titles.is_empty() {
                        format!("the repository has no milestone `{title}`, and no milestones")
                    } else {
                        format!(
                            "the repository has no milestone `{title}`: its milestones are {}",
                            titles.join(", ")
                        )
                    },
                }
            }),
    }
}

/// The status that `status` names in `shown`, by its ID, or by its name
/// whatever its case.
fn status_of<'a>(status: &StatusRef, shown: &'a Shown) -> Result<&'a IssueStatus, OutputError> {
    shown
        .statuses
        .iter()
        .find(|known| match status {
            StatusRef::Id(id) => known.id == *id,
            StatusRef::Name(name) => known.name.trim().eq_ignore_ascii_case(name.trim()),
        })
        .ok_or_else(|| OutputError::Refused {
            reason: format!("the repository has no issue status `{status}`"),
        })
}

/// Whether one of `globs` matches the whole of `name`, as the schema of
/// the output matches it.
fn globs_fit(globs: &[String], name: &str) -> bool {
    globs.iter().any(|glob| glob_fits(glob, name))
}

/// The item that `output` writes to, by its `target`.
fn item_of(
    output: &Output,
    settings: &Settings,
    run: &RunFacts,
    made: &Made,
) -> Result<Number, OutputError> {
    let given: Option<ItemRef> = match output {
        Output::AddComment(comment) => comment.item_number.map(|ItemNumber(n)| ItemRef::Number(n)),
        Output::AddLabels(labels) | Output::RemoveLabels(labels) => labels.item_number.clone(),
        Output::UpdateIssue(super::asked::UpdateIssue { issue_number, .. })
        | Output::CloseIssue(super::asked::CloseIssue { issue_number, .. })
        | Output::UnassignFromUser(UnassignFromUser { issue_number, .. })
        | Output::SetIssueType(super::asked::SetIssueType { issue_number, .. })
        | Output::SetIssueStatus(super::asked::SetIssueStatus { issue_number, .. })
        | Output::SetIssueField(super::asked::SetIssueField { issue_number, .. }) => {
            issue_number.clone()
        }
        Output::AssignMilestone(assign) => Some(assign.issue_number.clone()),
        Output::AssignToUser(assign) => Some(ItemRef::Number(assign.issue_number.0)),
        Output::PushToPullRequestBranch(push) => push
            .pull_request_number
            .map(|ItemNumber(n)| ItemRef::Number(n)),
        Output::MarkPullRequestAsReadyForReview(MarkReady {
            pull_request_number,
            ..
        })
        | Output::UpdatePullRequest(UpdatePullRequest {
            pull_request_number,
            ..
        })
        | Output::ClosePullRequest(ClosePullRequest {
            pull_request_number,
            ..
        })
        | Output::MergePullRequest(MergePullRequest {
            pull_request_number,
            ..
        })
        | Output::AddReviewer(AddReviewer {
            pull_request_number,
            ..
        })
        | Output::CreatePullRequestReviewComment(CreateReviewComment {
            pull_request_number,
            ..
        })
        | Output::SubmitPullRequestReview(SubmitReview {
            pull_request_number,
            ..
        })
        | Output::ReplyToPullRequestReviewComment(ReplyToReviewComment {
            pull_request_number,
            ..
        }) => pull_request_number.map(|ItemNumber(n)| ItemRef::Number(n)),
        Output::CreateIssue(_)
        | Output::LinkSubIssue(_)
        | Output::HideComment(_)
        | Output::CreatePullRequest(_)
        | Output::ResolvePullRequestReviewThread(_) => None,
    };
    let needs = output.name().writes_to().unwrap_or(Needs::Item);
    target(settings.target(), given.as_ref(), needs, run, made)
}

/// The parent and the sub-issue of `link`.
fn link_of(
    link: &super::asked::LinkSubIssue,
    settings: &Settings,
    run: &RunFacts,
    made: &Made,
) -> Result<(Number, Number), OutputError> {
    let parent = target(
        settings.target(),
        Some(&link.parent_issue_number),
        Needs::Issue,
        run,
        made,
    )?;
    let sub = resolved(&link.sub_issue_number, made)?;
    Ok((parent, sub))
}

/// The item that `target` names, where the agent gives `given` and the
/// output writes to `needs` of its run.
fn target(
    target: Target,
    given: Option<&ItemRef>,
    needs: Needs,
    run: &RunFacts,
    made: &Made,
) -> Result<Number, OutputError> {
    match target {
        Target::Number(number) => Ok(number),
        Target::Any => match given {
            Some(item) => resolved(item, made),
            None => triggering(needs, run),
        },
        Target::Triggering => triggering(needs, run),
    }
}

fn triggering(needs: Needs, run: &RunFacts) -> Result<Number, OutputError> {
    let lacks = || OutputError::Lacks { needs };
    match needs {
        Needs::Item => run.item.map(Item::number).ok_or_else(lacks),
        Needs::Issue => match run.item {
            Some(Item::Issue(number)) => Ok(number),
            Some(Item::Pull(_)) | None => Err(lacks()),
        },
        Needs::Pull | Needs::Branch => run.pull.ok_or_else(lacks),
    }
}

fn resolved(item: &ItemRef, made: &Made) -> Result<Number, OutputError> {
    match item {
        ItemRef::Number(number) => Ok(*number),
        ItemRef::Temporary(id) => made
            .filed
            .get(id)
            .copied()
            .ok_or_else(|| OutputError::NotFiled { id: id.clone() }),
    }
}

impl OutputName {
    /// What of its run an output with `settings` writes to, `None` where
    /// its run need have none of them.
    pub fn needs(self, settings: &Settings) -> Option<Needs> {
        match (self, settings.target()) {
            (OutputName::CreatePullRequest, _) => Some(Needs::Branch),
            (_, Target::Triggering) => self.writes_to(),
            (_, Target::Any | Target::Number(_)) => None,
        }
    }
}
