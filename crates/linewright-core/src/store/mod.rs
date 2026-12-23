#[cfg(feature = "test-utils")]
pub mod attempts_read;
pub mod board_items;
pub mod branch_glob;
pub mod changes;
pub mod events;
pub mod filters;
#[cfg(feature = "test-utils")]
pub mod fixtures;
mod glob;
pub mod json;
pub mod local;
pub mod observed;
pub mod operations;
pub mod path_glob;
pub mod properties;
pub mod schemas;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::checks::{CheckAnswers, CheckResource, CommitChecks, JobId};
use crate::domain::{
    ChecksRead, CloseAs, CommentId, Issue, IssueClosing, Item, Login, Marking, MergeMethod,
    MergeMethods, MergedPull, Number, Pull, Repo, Timestamp, UpdateMethod, Windows, label,
};
pub use crate::domain::{IssueRead, PeoplesPullRead};
use crate::git::CommitId;
use crate::redaction::Redaction;
use crate::workflow_run::{AttemptId, CompletedAttempt};
use changes::{Changes, CommitCi, Compared, Cursor, ItemRead, Watched};
pub use properties::{Properties, Property, RecordedProperties};

/// In `gh`'s order (<https://cli.github.com/manual/gh_help_environment>).
pub const TOKEN_VARIABLES: [&str; 2] = ["GH_TOKEN", "GITHUB_TOKEN"];

/// The token agent sessions are given in place of Linewright's.
pub const SESSION_TOKEN_VARIABLE: &str = "LINEWRIGHT_SESSION_GITHUB_TOKEN";

/// `time` rounded down to the hour, which a bound on the runs listed is,
/// so that the polls of the hour list them at the same URL.
pub fn hour_of(time: Timestamp) -> Timestamp {
    use chrono::{DurationRound as _, TimeDelta};
    time.duration_trunc(TimeDelta::hours(1))
        .expect("an hour divides a time")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub login: Login,
    pub name: String,
    pub email: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Categories {
    IssueTypes(Vec<String>),
    Labels,
}

impl Categories {
    pub fn names(&self) -> Vec<String> {
        match self {
            Categories::IssueTypes(types) => types.clone(),
            Categories::Labels => vec![
                crate::domain::label::BUG.into(),
                crate::domain::label::ENHANCEMENT.into(),
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoSettings {
    pub repo: Repo,
    pub default_branch: String,
    pub allowed_merge_methods: MergeMethods,
    /// The default branch requires linear history, which refuses merge
    /// commits.
    pub linear_history: bool,
    pub categories: Categories,
}

impl RepoSettings {
    /// The settings GitHub gives.
    pub fn new(
        repo: Repo,
        default_branch: String,
        linear_history: bool,
        allowed_merge_methods: MergeMethods,
        categories: Categories,
    ) -> Self {
        RepoSettings {
            repo,
            default_branch,
            allowed_merge_methods,
            linear_history,
            categories,
        }
    }
}

/// What [`Store::update_branch`] did to a pull request's branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BranchUpdate {
    /// It moved the branch to this head, which the store's reads show.
    Updated(CommitId),
    /// It wrote nothing, as the branch already held the base, at this head
    /// as read.
    Current(CommitId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PushMode {
    Replace,
    Lease { expected: String },
}

#[derive(Debug, thiserror::Error)]
pub enum PushError {
    #[error("GitHub refused the push for a missing permission: {reason}")]
    MissingPermission { reason: String },
    #[error("GitHub's push protection refused the push over a secret: {secrets}")]
    PushProtection { secrets: FoundSecrets },
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

impl PushError {
    pub fn from_git(error: anyhow::Error) -> PushError {
        let output = format!("{error:#}");
        if let Some(reason) = missing_permission(&output) {
            return PushError::MissingPermission { reason };
        }
        match found_secrets(&output) {
            Some(secrets) => PushError::PushProtection { secrets },
            None => PushError::Failed(error),
        }
    }
}

/// A request to GitHub that failed, after its retry where it had one, and
/// whose fault it was. It is in the chain of every error of a request the
/// store sends; [`RequestFailed::in_chain`] finds it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{error}")]
pub struct RequestFailed {
    pub by: FailedBy,
    /// What GitHub gave.
    pub error: String,
}

/// Whose fault a [`RequestFailed`] was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailedBy {
    /// GitHub at that moment: it gave no answer, answered with a server
    /// error, or limited the requests' rate.
    GitHub,
    /// The request: GitHub refused it, and would refuse it again.
    Request,
}

impl RequestFailed {
    /// GitHub failing a request, giving `error`.
    pub fn github(error: impl Into<String>) -> RequestFailed {
        RequestFailed {
            by: FailedBy::GitHub,
            error: error.into(),
        }
    }

    /// GitHub refusing a request, giving `error`.
    pub fn refused(error: impl Into<String>) -> RequestFailed {
        RequestFailed {
            by: FailedBy::Request,
            error: error.into(),
        }
    }

    /// The outermost failed request in `error`'s chain, if any.
    pub fn in_chain(error: &anyhow::Error) -> Option<&RequestFailed> {
        error.chain().find_map(|cause| cause.downcast_ref())
    }
}

/// Why the store did not attach a file.
#[derive(Debug, thiserror::Error)]
pub enum AttachError {
    /// GitHub refuses the file itself, such as for its size or type.
    #[error("GitHub refused the file: {reason}")]
    RefusedFile { reason: String },
    /// GitHub refuses Linewright's token.
    #[error("GitHub refused Linewright's token: {reason}")]
    RefusedToken { reason: String },
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// A secret GitHub's push protection found in a commit pushed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundSecret {
    /// The secret's type, as GitHub names it, such as `GitHub Personal
    /// Access Token`.
    pub kind: String,
    /// The commit's full name.
    pub commit: String,
    /// The file, followed by `:` and the line, as GitHub gives it.
    pub path: String,
}

/// The secrets GitHub's push protection found in a push, at least one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundSecrets(Vec<FoundSecret>);

impl FoundSecrets {
    /// The secrets `found`, unless there are none.
    pub fn new(found: Vec<FoundSecret>) -> Option<FoundSecrets> {
        (!found.is_empty()).then_some(FoundSecrets(found))
    }

    pub fn iter(&self) -> impl Iterator<Item = &FoundSecret> {
        self.0.iter()
    }

    /// The secrets, with `redaction` applied to what GitHub says of them.
    #[must_use]
    pub fn redacted(&self, redaction: &Redaction) -> FoundSecrets {
        FoundSecrets(
            self.iter()
                .map(|secret| FoundSecret {
                    kind: redaction.apply(&secret.kind),
                    commit: redaction.apply(&secret.commit),
                    path: redaction.apply(&secret.path),
                })
                .collect(),
        )
    }
}

impl std::fmt::Display for FoundSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let found: Vec<String> = self
            .iter()
            .map(|s| format!("{} in the commit `{}`, at `{}`", s.kind, s.commit, s.path))
            .collect();
        write!(f, "{}", found.join("; "))
    }
}

/// The secrets named in the output of a `git push` GitHub's push protection
/// refused, each under a `—— <type> ——` heading with its `- commit:` and
/// `path:` locations
/// (<https://docs.github.com/code-security/secret-scanning/working-with-secret-scanning-and-push-protection/working-with-push-protection-from-the-command-line>).
/// A refusal that names none is not recognized.
fn found_secrets(output: &str) -> Option<FoundSecrets> {
    let mut lines = output
        .lines()
        .map(str::trim)
        .map(|line| line.strip_prefix("remote:").unwrap_or(line).trim());
    lines.find(|line| line.ends_with("GITHUB PUSH PROTECTION"))?;
    let mut found = vec![];
    let mut kind = "";
    let mut commit = None;
    for line in lines {
        if let Some(heading) = line.strip_prefix("——") {
            kind = heading.trim_matches(|c: char| c == '—' || c.is_whitespace());
        } else if let Some(name) = line.strip_prefix("- commit:") {
            commit = Some(name.trim());
        } else if let Some(path) = line.strip_prefix("path:")
            && let Some(commit) = commit.take()
            && !kind.is_empty()
        {
            found.push(FoundSecret {
                kind: kind.to_string(),
                commit: commit.to_string(),
                path: path.trim().to_string(),
            });
        }
    }
    FoundSecrets::new(found)
}

/// GitHub's reason in the output of a `git push` it refused because the
/// token lacks a permission: a protected file such as a workflow, reported as
/// ` ! [remote rejected] <ref> -> <branch> (refusing to allow … without …)`,
/// or no write access to the repository, reported as `remote: Permission to
/// <repo> denied to <user>.`. Refusals that do not name a missing permission
/// are not recognized.
pub fn missing_permission(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        if let Some(at) = line.find("[remote rejected] ") {
            let (_, reason) = line[at..].split_once(" (")?;
            let reason = reason.trim_end().strip_suffix(')').unwrap_or(reason);
            return (reason.starts_with("refusing to allow ") && reason.contains(" without "))
                .then(|| reason.to_string());
        }
        let at = line.find("remote: Permission to ")?;
        let reason = line[at..].strip_prefix("remote: ")?.trim_end();
        reason.contains(" denied to ").then(|| reason.to_string())
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnyItem {
    HeldIssue(Box<Issue>),
    LeftOutIssue(Box<Issue>),
    /// A closed issue, with its closing.
    ClosedIssue {
        issue: Box<Issue>,
        closing: IssueClosing,
    },
    /// A pull request open, or closed without merging.
    Pull(Box<Pull>),
    Merged {
        pull: Box<MergedPull>,
        /// The issues Linewright opened for it, if it is a spec change.
        spec_change_issues: Vec<Number>,
    },
}

/// Whether a snapshot holds open `issue`: whether `linewright` may manage it
/// ([`Issue::candidate`]) as an issue marked for Linewright, whatever its
/// labels, with the pull requests GitHub says close it.
pub fn holds(issue: &Issue, linewright: &Login) -> bool {
    issue.open && issue.candidate(linewright, &issue.closed_by, Marking::Marked)
}

impl AnyItem {
    /// `issue`, held or left out as [`holds`] tells.
    pub fn issue(issue: Issue, linewright: &Login) -> AnyItem {
        if holds(&issue, linewright) {
            AnyItem::HeldIssue(Box::new(issue))
        } else {
            AnyItem::LeftOutIssue(Box::new(issue))
        }
    }

    pub fn number(&self) -> Number {
        match self {
            AnyItem::HeldIssue(issue)
            | AnyItem::LeftOutIssue(issue)
            | AnyItem::ClosedIssue { issue, .. } => issue.number,
            AnyItem::Pull(pull) => pull.number,
            AnyItem::Merged { pull, .. } => pull.number,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            AnyItem::HeldIssue(issue)
            | AnyItem::LeftOutIssue(issue)
            | AnyItem::ClosedIssue { issue, .. } => &issue.title,
            AnyItem::Pull(pull) => &pull.title,
            AnyItem::Merged { pull, .. } => &pull.title,
        }
    }

    pub fn item(&self) -> Item {
        match self {
            AnyItem::HeldIssue(_) | AnyItem::LeftOutIssue(_) | AnyItem::ClosedIssue { .. } => {
                Item::Issue(self.number())
            }
            AnyItem::Pull(_) | AnyItem::Merged { .. } => Item::Pull(self.number()),
        }
    }

    /// As [`Issue::is_stalled`].
    pub fn is_stalled(&self) -> bool {
        match self {
            AnyItem::HeldIssue(issue)
            | AnyItem::LeftOutIssue(issue)
            | AnyItem::ClosedIssue { issue, .. } => issue.is_stalled(),
            AnyItem::Pull(pull) => pull.is_stalled(),
            AnyItem::Merged { pull, .. } => pull.is_stalled(),
        }
    }
}

/// A file's contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blob {
    Text(String),
    /// Not text, such as an image.
    Binary,
    /// Too large for the store to give.
    TooLarge,
}

impl Blob {
    /// The file holding `bytes`, read as text only when it is UTF-8.
    pub fn from_bytes(bytes: Vec<u8>) -> Blob {
        String::from_utf8(bytes).map_or(Blob::Binary, Blob::Text)
    }

    /// The file holding `bytes`, as GitHub reads it from a repository:
    /// binary when it holds a NUL byte, as git judges it
    /// (<https://git-scm.com/docs/gitattributes#_marking_files_as_binary>),
    /// and otherwise text, decoded as Latin-1 where it is not UTF-8.
    pub fn as_github_reads(bytes: Vec<u8>) -> Blob {
        if bytes.contains(&0) {
            return Blob::Binary;
        }
        match String::from_utf8(bytes) {
            Ok(text) => Blob::Text(text),
            Err(error) => Blob::Text(error.into_bytes().into_iter().map(char::from).collect()),
        }
    }

    /// The file's text, or why it cannot be read as text.
    pub fn text(self) -> Result<String, &'static str> {
        match self {
            Blob::Text(text) => Ok(text),
            Blob::Binary => Err("it is not text"),
            Blob::TooLarge => Err("it is too large to read"),
        }
    }
}

/// The `X-GitHub-Api-Version` GitHub's REST resources are read with
/// (<https://docs.github.com/en/rest/about-the-rest-api/api-versions>).
pub const API_VERSION: &str = "2022-11-28";

/// An issue or pull request as GitHub's REST API gives it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RecordedItem {
    pub number: Number,
    /// GitHub's answer for each [`Resource`] the item has, by its path,
    /// unchanged.
    pub resources: BTreeMap<String, serde_json::Value>,
}

/// One of an item's REST resources a [`RecordedItem`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    /// <https://docs.github.com/en/rest/issues/issues#get-an-issue>
    Issue,
    /// Every page joined into one array
    /// (<https://docs.github.com/en/rest/issues/comments#list-issue-comments>).
    Comments,
    /// Only where it has a parent
    /// (<https://docs.github.com/en/rest/issues/sub-issues#get-parent-issue>).
    Parent,
    /// Every page joined into one array
    /// (<https://docs.github.com/en/rest/issues/issue-dependencies#list-dependencies-an-issue-is-blocked-by>).
    BlockedBy,
    /// Only for a pull request
    /// (<https://docs.github.com/en/rest/pulls/pulls#get-a-pull-request>).
    Pull,
}

impl Resource {
    /// Its REST path under the repository for item #`number`, such as
    /// `issues/7/comments`.
    pub fn path(self, number: Number) -> String {
        let n = number.0;
        match self {
            Resource::Issue => format!("issues/{n}"),
            Resource::Comments => format!("issues/{n}/comments"),
            Resource::Parent => format!("issues/{n}/parent"),
            Resource::BlockedBy => format!("issues/{n}/dependencies/blocked_by"),
            Resource::Pull => format!("pulls/{n}"),
        }
    }
}

impl RecordedItem {
    /// The item's `resource`, if it has it.
    pub fn resource(&self, resource: Resource) -> Option<&serde_json::Value> {
        self.resources.get(&resource.path(self.number))
    }

    /// GitHub's answers about the checks on `head`, where the item holds
    /// both its check runs and its status: with no workflow runs where it
    /// holds none.
    ///
    /// # Errors
    ///
    /// Where one lacks its list.
    pub fn check_answers(&self, head: &CommitId) -> Result<Option<CheckAnswers>, String> {
        let answer = |resource: CheckResource| self.resources.get(&resource.path(head));
        match (
            answer(CheckResource::CheckRuns),
            answer(CheckResource::Status),
        ) {
            (Some(check_runs), Some(status)) => {
                CheckAnswers::of(check_runs, status, answer(CheckResource::WorkflowRuns))
                    .map(Some)
                    .map_err(|e| format!("{}'s checks on {head} do not read: {e}", self.number))
            }
            _ => Ok(None),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewIssue {
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
}

/// The changes to make to an issue at once: each field that is `None`
/// stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueChange {
    pub title: Option<String>,
    pub body: Option<String>,
    /// Opens or closes it, closed as completed.
    pub state: Option<json::IssueState>,
    /// Its labels, in place of those it has.
    pub labels: Option<Vec<String>>,
    /// Its assignees, in place of those it has.
    pub assignees: Option<Vec<Login>>,
    /// What to do with its milestone.
    pub milestone: Option<MilestoneChange>,
}

/// What a write does with an issue's milestone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MilestoneChange {
    /// Puts the issue in the milestone of this number.
    Set(Number),
    /// Takes the issue out of its milestone.
    Remove,
}

/// The text that a journalled [`MilestoneChange::Remove`] is. A
/// [`MilestoneChange::Set`] is the milestone's number.
const REMOVE_MILESTONE: &str = "remove";

impl Serialize for MilestoneChange {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            MilestoneChange::Set(number) => number.serialize(serializer),
            MilestoneChange::Remove => serializer.serialize_str(REMOVE_MILESTONE),
        }
    }
}

impl<'de> Deserialize<'de> for MilestoneChange {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Written {
            Set(Number),
            Text(String),
        }
        match Written::deserialize(deserializer)? {
            Written::Set(number) => Ok(MilestoneChange::Set(number)),
            Written::Text(text) if text == REMOVE_MILESTONE => Ok(MilestoneChange::Remove),
            Written::Text(text) => Err(serde::de::Error::custom(format!(
                "`{text}` is neither a milestone's number nor `{REMOVE_MILESTONE}`"
            ))),
        }
    }
}

/// A milestone of the repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Milestone {
    pub number: Number,
    pub title: String,
}

/// A review thread, as [`Store::review_thread`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadShown {
    /// The pull request that it is a thread of.
    pub pull: Number,
    pub resolved: bool,
}

/// A status that the repository's issues can have, apart from whether
/// they are open.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueStatus {
    pub id: u64,
    pub name: String,
    pub category: StatusCategory,
}

/// What a status says of its issue: whether it is open, and why it is
/// closed where it is not ([`StatusCategory::closes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusCategory {
    Backlog,
    Planned,
    Started,
    Completed,
    NotPlanned,
    Duplicate,
}

impl StatusCategory {
    /// Whether an issue with a status of it is closed.
    pub fn closes(self) -> bool {
        matches!(
            self,
            StatusCategory::Completed | StatusCategory::NotPlanned | StatusCategory::Duplicate
        )
    }
}

/// An issue field of the repository, which an issue can be given a value
/// of.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueFieldDefinition {
    pub name: String,
    /// Its ID, as a session may be given it.
    pub node_id: String,
}

/// Why a comment is hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum HideReason {
    Spam,
    Abuse,
    OffTopic,
    Outdated,
    Resolved,
    LowQuality,
}

impl HideReason {
    /// The reason named `name`, as an output gives it, such as `OFF_TOPIC`.
    pub fn from_name(name: &str) -> Option<HideReason> {
        serde_json::from_value(serde_json::Value::String(name.to_string())).ok()
    }

    /// Its name, such as `OFF_TOPIC`.
    pub fn name(self) -> &'static str {
        match self {
            HideReason::Spam => "SPAM",
            HideReason::Abuse => "ABUSE",
            HideReason::OffTopic => "OFF_TOPIC",
            HideReason::Outdated => "OUTDATED",
            HideReason::Resolved => "RESOLVED",
            HideReason::LowQuality => "LOW_QUALITY",
        }
    }
}

/// What of an issue its JSON leaves out and outputs set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueDetails {
    /// The number of its milestone.
    pub milestone: Option<Number>,
    /// The name of its type.
    pub issue_type: Option<String>,
    /// The name of its status.
    pub status: Option<String>,
    /// The issue that it is marked as a duplicate of.
    pub duplicate_of: Option<Number>,
    /// The IDs of its hidden comments, among the latest hundred at least,
    /// oldest first, with why each is hidden.
    pub hidden: Vec<(String, HideReason)>,
}

/// What a review of a pull request concludes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReviewEvent {
    Approve,
    RequestChanges,
    Comment,
}

/// A side of a pull request's diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Side {
    /// The base's.
    Left,
    /// The head's.
    Right,
}

impl Side {
    /// The side named `name`, as a setting gives it, such as `LEFT`.
    pub fn from_name(name: &str) -> Option<Side> {
        serde_json::from_value(serde_json::Value::String(name.to_string())).ok()
    }
}

/// A comment of a review on lines of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewComment {
    pub path: String,
    /// The line, or the last line of several.
    pub line: u32,
    /// The first line, for a comment on several.
    #[serde(default)]
    pub start_line: Option<u32>,
    pub side: Side,
    pub body: String,
}

/// A review to post on a pull request, with its comments.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewReview {
    pub event: ReviewEvent,
    /// Empty where it has no text of its own.
    pub body: String,
    pub comments: Vec<ReviewComment>,
}

/// A review that Linewright posted, as the store lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostedReview {
    /// Empty where it has no text of its own.
    pub body: String,
    /// The texts of its comments, in order.
    pub comments: Vec<String>,
}

impl PostedReview {
    /// Whether it is `review`, posted as it is.
    pub fn is(&self, review: &NewReview) -> bool {
        self.body == review.body
            && self
                .comments
                .iter()
                .eq(review.comments.iter().map(|comment| &comment.body))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPull {
    pub head: String,
    pub title: String,
    pub body: String,
}

/// Where the repository is kept, such as GitHub.
///
/// Each method but `clone_repo`, `push`, `attach` and `merge` makes each of
/// its requests once more when it fails as a retry could end differently,
/// such as an answer lost to a closed connection. `create_issue`, `comment`, `open_pull`, `reply_in_thread`,
/// `submit_review`, `add_sub_issue` and `add_blocked_by` make what they make at most once,
/// even when an answer is lost: what the lost answer's request made stands in
/// for the retry.
#[async_trait]
pub trait Store: Send + Sync {
    /// Who Linewright acts as, as [`Properties::pushing_identity`] reads
    /// the recorded properties.
    async fn identity(&self) -> Result<Identity> {
        properties::read(&self.record_properties().await?)?.pushing_identity()
    }
    /// Fails, saying what it lacks, when `token` cannot read the repository.
    async fn check_reads(&self, token: &str) -> Result<()>;
    /// The settings the recorded properties read into.
    async fn settings(&self) -> Result<RepoSettings> {
        Ok(properties::read(&self.record_properties().await?)?.settings)
    }
    /// GitHub's answers about the repository and Linewright's account, as
    /// its API gives them, which [`properties::read`] reads.
    async fn record_properties(&self) -> Result<RecordedProperties>;
    /// Every label in the repository.
    async fn labels(&self) -> Result<Vec<label::RepoLabel>>;
    async fn create_label(&self, label: &label::Label) -> Result<()>;
    /// Sets the description of the label the repository spells `name`.
    async fn describe_label(&self, name: &str, description: &str) -> Result<()>;
    /// Whether the repository has the label `name`.
    async fn label_exists(&self, name: &str) -> Result<bool>;

    /// What changed since `since`: each issue and pull request updated at or
    /// after it, and each that a comment updated at or after it is on, with
    /// the completed attempts of workflow runs, those completed since it among
    /// them; and, whether they changed or not, Linewright's open pull requests
    /// and those of `watched`. With no `since`, only the latter. It reads no
    /// CI: [`Store::commits_ci`] does.
    async fn changes(&self, since: Option<Cursor>, watched: &Watched) -> Result<Changes>;
    /// Each open pull request, those from forks among them, with its head.
    async fn open_heads(&self) -> Result<BTreeMap<Number, String>>;
    /// Every open pull request, each as [`Store::item`] reads it.
    async fn open_pulls(&self) -> Result<Vec<ItemRead>>;
    /// What a push to a branch from `before` to `after` changes, as
    /// [`Compared::New`] gives it: for a new branch, with no `before`, from
    /// the default branch's head. Where the store cannot compare the two, as
    /// for a branch of a history of its own, both are empty.
    async fn compare_push(&self, before: Option<&str>, after: &str) -> Result<Compared>;
    /// The CI of each of `commits`, in no order, leaving out a commit that
    /// the repository lacks.
    async fn commits_ci(&self, commits: &BTreeSet<String>) -> Result<Vec<CommitCi>>;
    /// Issue or pull request #`number` as the store shows it now, open or
    /// not: `None` when the store has neither.
    async fn item(&self, number: Number) -> Result<Option<ItemRead>>;
    /// The issue as a snapshot taken now sees it, but a closed one whenever
    /// it closed: whether a snapshot holds it closed depends on the rest it
    /// holds ([`Snapshot::keeps_closed`](crate::domain::Snapshot::keeps_closed)).
    async fn issue(&self, number: Number) -> Result<IssueRead>;
    async fn pull(&self, number: Number) -> Result<Pull>;
    /// What the store shows of the checks on the head of the pull request
    /// #`number` now: the checks, those that its base branch requires and
    /// the runs of its CI that have not finished.
    async fn head_checks(&self, number: Number) -> Result<ChecksRead>;
    /// The excerpt of the log of the GitHub Actions job `job`, as
    /// [`job_log_excerpt`](crate::checks::job_log_excerpt) cuts it: `None`
    /// where the store gives no log of it, as for a job it does not have or
    /// whose log it no longer keeps.
    async fn job_log_excerpt(&self, job: JobId) -> Result<Option<String>>;
    /// What the store answers now, read with Linewright's own access,
    /// about the checks on `commit`: GitHub's answers about its check runs,
    /// its combined status and the workflow runs whose head it is, every
    /// page of each.
    async fn commit_check_answers(&self, commit: &CommitId) -> Result<CheckAnswers>;
    /// The checks on `commit` now, as [`Store::commit_check_answers`] gives
    /// them.
    async fn commit_checks(&self, commit: &CommitId) -> Result<CommitChecks> {
        let answers = self.commit_check_answers(commit).await?;
        CommitChecks::read(commit.clone(), &answers).map_err(anyhow::Error::msg)
    }
    /// The issue or pull request #`number`, open or not, whoever opened it:
    /// `None` when the store has neither.
    async fn any_item(&self, number: Number) -> Result<Option<AnyItem>>;
    /// The pull request as a snapshot taken now holds it among Linewright's pull
    /// requests: `None` when the snapshot leaves it out, as it does anyone else's
    /// and one the store does not have.
    async fn linewright_pull(&self, number: Number) -> Result<Option<Pull>>;
    /// The pull request #`number` as a snapshot taken now holds it among the
    /// people's pull requests, read in full only then, with the issues it
    /// closes while it is open, whoever opened it.
    async fn peoples_pull(&self, number: Number) -> Result<PeoplesPullRead>;
    /// The pull request as a snapshot taken now, over `windows`, holds it
    /// among the merged ones: `None` when the snapshot leaves it out of them,
    /// as it does one the store does not have.
    async fn merged_pull(&self, number: Number, windows: Windows) -> Result<Option<MergedPull>>;
    /// The pull request's changes to `paths`, as a unified diff.
    async fn diff(&self, pr: Number, paths: &[String]) -> Result<String>;
    /// Every completed attempt of every workflow run GitHub created at or
    /// after `created_since`, and perhaps of some created earlier, in no
    /// order. It never fetches an attempt of `known`, and need not give one.
    /// Fails when the runs or an attempt cannot be read.
    async fn completed_attempts(
        &self,
        created_since: Timestamp,
        known: &BTreeSet<AttemptId>,
    ) -> Result<Vec<CompletedAttempt>>;

    /// The contents of `path` at the head of `branch`, or `None` when it has
    /// no such file.
    async fn read_file(&self, branch: &str, path: &str) -> Result<Option<String>>;
    /// At the head of `branch`, each file of `paths` by its path, leaving out
    /// the paths at which it has no file.
    async fn read_files(&self, branch: &str, paths: &[String]) -> Result<BTreeMap<String, Blob>>;
    /// The path, relative to `dir`, of every file in the directory `dir` and
    /// its subdirectories at the head of `branch`, such as
    /// `prompts/follow-ups/result-error.md`: none when it has no such directory.
    async fn list_files(&self, branch: &str, dir: &str) -> Result<Vec<String>>;
    /// Clones the repository into `dir` at `branch`, with each `config`
    /// setting, such as `user.name`, written to the clone's config.
    async fn clone_repo(&self, dir: &Path, branch: &str, config: &[(&str, &str)]) -> Result<()>;
    /// Brings the remote-tracking refs of the clone in `dir` up to date
    /// with the repository's branches, dropping those of branches it no
    /// longer has.
    async fn fetch(&self, dir: &Path) -> Result<()>;
    /// Pushes `commit`, such as `HEAD`, of the clone in `dir` to `branch`.
    async fn push(
        &self,
        dir: &Path,
        commit: &crate::git::CommitId,
        branch: &str,
        mode: PushMode,
    ) -> Result<(), PushError>;
    /// Uploads `file` as an attachment of the repository's Markdown, named
    /// `name`, and returns the URL to put in place of its path.
    async fn attach(
        &self,
        file: &Path,
        name: &str,
        content_type: &str,
    ) -> Result<String, AttachError>;
    /// The branches of `branches` the repository has, with their heads.
    async fn heads(&self, branches: &[String]) -> Result<BTreeMap<String, CommitId>>;
    /// Deletes `branch`, if the repository has it.
    async fn delete_branch(&self, branch: &str) -> Result<()>;

    async fn add_label(&self, number: Number, label: &str) -> Result<()>;
    /// Removes the label if the issue or pull request has it.
    async fn remove_label(&self, number: Number, label: &str) -> Result<()>;
    /// Adds Linewright as an assignee of the issue or pull request.
    async fn assign(&self, number: Number) -> Result<()>;
    async fn unassign(&self, number: Number) -> Result<()>;
    /// Assigns `people` to the issue, as Linewright, and returns those of
    /// them GitHub refused to assign.
    async fn assign_people(&self, issue: Number, people: &[Login]) -> Result<Vec<Login>>;
    /// Unassigns `people` from the issue, as Linewright.
    async fn unassign_people(&self, issue: Number, people: &[Login]) -> Result<()>;
    /// Posts `body` as a comment on the issue or pull request, as
    /// Linewright, and returns the posted comment's ID: that of the comment
    /// already posted, where a retry finds it so.
    async fn comment(&self, number: Number, body: &str) -> Result<CommentId>;
    /// Puts `body` in place of the text of the comment whose ID is `id`, as
    /// a session is given it.
    async fn edit_comment(&self, id: &str, body: &str) -> Result<()>;
    async fn create_issue(&self, issue: NewIssue) -> Result<Number>;
    async fn edit_body(&self, number: Number, body: &str) -> Result<()>;
    /// Puts `title` in place of the pull request's title.
    async fn edit_title(&self, pr: Number, title: &str) -> Result<()>;
    /// Closes the issue, as Linewright, for the reason that `close_as`
    /// gives. Closed as a duplicate of an issue `of`, it reads back from
    /// [`Store::issue_details`] as a duplicate of `of`, which must be an
    /// issue of the repository. An issue that is already closed stays
    /// closed: closed as a duplicate of `of`, it takes the reason and the
    /// link to `of`, and closed otherwise, it is left as it is.
    async fn close_issue(&self, issue: Number, close_as: CloseAs) -> Result<()>;
    /// Gives the issue the type `issue_type`, one of the repository's, or
    /// no type where it is `None`.
    async fn set_issue_type(&self, issue: Number, issue_type: Option<&str>) -> Result<()>;
    /// Makes each change of `change` to the issue, as Linewright, creating
    /// a label that the repository lacks. A milestone that it lacks is an
    /// error.
    async fn update_issue(&self, issue: Number, change: &IssueChange) -> Result<()>;
    /// Hides the comment whose ID is `id`, as a session is given it, for
    /// `reason`.
    async fn hide_comment(&self, id: &str, reason: HideReason) -> Result<()>;
    /// Every milestone of the repository, open or closed.
    async fn milestones(&self) -> Result<Vec<Milestone>>;
    /// Every status that the repository's issues can have.
    async fn issue_statuses(&self) -> Result<Vec<IssueStatus>>;
    /// Gives the issue the status named `status`, one of
    /// [`Store::issue_statuses`], which opens or closes it as its category
    /// says, with `duplicate_of` as the issue that it duplicates.
    async fn set_issue_status(
        &self,
        issue: Number,
        status: &str,
        duplicate_of: Option<Number>,
    ) -> Result<()>;
    /// Every issue field of the repository: none for a repository of a
    /// person.
    async fn issue_fields(&self) -> Result<Vec<IssueFieldDefinition>>;
    /// What of the issue #`number` its JSON leaves out.
    async fn issue_details(&self, number: Number) -> Result<IssueDetails>;
    /// Gives `issue` each of `fields`, by its name; an error where the
    /// repository has no field of a name.
    async fn set_issue_fields(
        &self,
        issue: Number,
        fields: &[crate::outputs::IssueField],
    ) -> Result<()>;
    /// Adds issue #`child` to #`parent`'s sub-issues, leaving both issues'
    /// time of last update where it was. Does nothing where #`child` is
    /// already one of them.
    async fn add_sub_issue(&self, parent: Number, child: Number) -> Result<()>;
    /// Removes issue #`child` from #`parent`'s sub-issues, leaving both
    /// issues' time of last update where it was.
    async fn remove_sub_issue(&self, parent: Number, child: Number) -> Result<()>;
    /// Records that #`issue` is blocked by #`blocker`, leaving both issues'
    /// time of last update where it was. Does nothing where it is recorded
    /// already.
    async fn add_blocked_by(&self, issue: Number, blocker: Number) -> Result<()>;

    /// Opens a draft pull request into the default branch.
    async fn open_pull(&self, pull: NewPull) -> Result<Number>;
    async fn mark_ready(&self, pr: Number) -> Result<()>;
    /// Closes the pull request unmerged.
    async fn close_pull(&self, pr: Number) -> Result<()>;
    /// Requests a review of the pull request from `reviewers` and the teams
    /// of the slugs `teams`, and succeeds without requesting any when GitHub
    /// refuses the request, as it does for a reviewer who is not a
    /// collaborator.
    async fn request_review(&self, pr: Number, reviewers: &[Login], teams: &[String])
    -> Result<()>;
    /// Posts `review` on the pull request, as Linewright, on its head. Fails
    /// where the store refuses it, as it refuses a review that approves or
    /// asks for changes to a pull request of Linewright's, one without text
    /// or comments that does not approve, or a comment on a file that the
    /// pull request does not change.
    async fn submit_review(&self, pr: Number, review: &NewReview) -> Result<()>;
    /// The reviews that Linewright posted on the pull request at or after
    /// `since`, of its latest hundred, oldest first.
    async fn linewright_reviews(&self, pr: Number, since: Timestamp) -> Result<Vec<PostedReview>>;
    /// Merges the pull request into its base branch with `method`, as
    /// Linewright, if its head is still the commit `head`.
    async fn merge(&self, pr: Number, head: &str, method: MergeMethod) -> Result<()>;
    async fn reply_in_thread(&self, pr: Number, thread: &str, body: &str) -> Result<()>;
    /// Has the store bring the pull request's branch up to date with the
    /// default branch by `method`, as Linewright: rebased onto it, or with it
    /// merged in, and says what it did: [`BranchUpdate::Updated`] with the
    /// branch's head once the store has made the update and its reads of the
    /// pull request show it (a store that makes it in the background waits
    /// for it, and fails where it does not land in time), or
    /// [`BranchUpdate::Current`] with the head as read, writing nothing,
    /// where the branch already holds the default branch's head. Fails where
    /// the branch does not update without a conflict.
    async fn update_branch(&self, pr: Number, method: UpdateMethod) -> Result<BranchUpdate>;
    /// The open pull request from `branch` of the repository, whoever opened
    /// it: `None` where there is none.
    async fn open_pull_of(&self, branch: &str) -> Result<Option<Number>>;
    /// The bodies of the comments that Linewright posted on the issue or pull
    /// request #`number` at or after `since`, oldest first.
    async fn linewright_comments(&self, number: Number, since: Timestamp) -> Result<Vec<String>>;
    /// The ID of Linewright's latest comment on the issue or pull request
    /// #`number`, among its latest hundred comments: `None` where it has
    /// none of them.
    async fn latest_linewright_comment(&self, number: Number) -> Result<Option<CommentId>>;
    /// The issues titled `title` that Linewright opened at or after `since`,
    /// oldest first.
    async fn linewright_issues(&self, title: &str, since: Timestamp) -> Result<Vec<Number>>;
    /// The bodies of Linewright's replies in the review thread `thread` of
    /// the pull request, posted at or after `since`, oldest first. Fails
    /// when there is no such thread.
    async fn linewright_replies(
        &self,
        pr: Number,
        thread: &str,
        since: Timestamp,
    ) -> Result<Vec<String>>;
    /// Resolves the review thread `thread` of the pull request. It doesn't
    /// move when the pull request was last updated, as GitHub doesn't. Fails
    /// when there is no such pull request or thread.
    async fn resolve_thread(&self, pr: Number, thread: &str) -> Result<()>;
    /// The review thread whose ID is `id`, as a session is given it:
    /// `None` where it is no review thread of a pull request of the
    /// repository.
    async fn review_thread(&self, id: &str) -> Result<Option<ThreadShown>>;

    /// Each issue or pull request of `numbers` as GitHub's REST API gives it,
    /// read with [`API_VERSION`]; fails when the store lacks one.
    async fn record_items(&self, numbers: &BTreeSet<Number>) -> Result<Vec<RecordedItem>>;
    /// Creates at `bare` a bare repository whose branches are `heads`, each
    /// set to its commit with that commit's history and nothing else. Fails,
    /// naming the commit, when the repository lacks one, having set no
    /// branch.
    async fn fetch_commits(&self, bare: &Path, heads: &BTreeMap<String, CommitId>) -> Result<()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test_log::test]
    fn a_push_githubs_push_protection_refuses_names_each_secret_by_its_type_commit_and_path() {
        let output = include_str!("fixtures/push-protection.txt");
        let error = PushError::from_git(anyhow::anyhow!(
            "git push --quiet origin HEAD:refs/heads/344-send-the-result-back-to-the-session-when \
             --force failed: {output}"
        ));

        let PushError::PushProtection { secrets } = error else {
            panic!("not recognized as push protection: {error:?}");
        };
        assert_eq!(
            secrets.iter().collect::<Vec<_>>(),
            [&FoundSecret {
                kind: "GitHub Personal Access Token".to_string(),
                commit: "8479b4565e1a22d92de1bb6edb317cdc4dc64212".to_string(),
                path: "tests/integration/push_protection.rs:22".to_string(),
            }]
        );
    }
}
