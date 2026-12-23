use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;

use super::changes::{
    self, Approval, BranchPush, Changes, CommitCi, Compared, Cursor, Happened, ItemRead,
    MergeState, Mergeable, PushId, PushReads, Reviewer, StatusRead, StoreIssue, StorePull,
    SuiteRead, ThreadIds, Watched,
};
use super::hour_of;
use super::json::{
    self, CommentJson, IssueJson, NonEmpty, PullFieldsJson, ReviewJson, StatusState, ThreadJson,
};
use super::{
    AnyItem, AttachError, Blob, BranchUpdate, Categories, HideReason, IssueChange, IssueDetails,
    IssueFieldDefinition, IssueRead, IssueStatus, Milestone, MilestoneChange, NewIssue, NewPull,
    NewReview, PeoplesPullRead, PostedReview, Property, PushError, PushMode, RecordedItem,
    RecordedProperties, RequestFailed, Resource, ReviewEvent, Store, ThreadShown, holds,
};
use crate::task::{IssueState, Task, TaskItem, TaskItemKind, TaskPull, TaskPullState};
use linewright_core::checks::{
    ACTIONS_APP, Check, CheckAnswers, CheckResource, CommitChecks, JobId, Reporter,
};
use linewright_core::clock::Clock;
use linewright_core::domain::{
    Assignment, CheckState, ChecksRead, CloseAs, ClosedItem, ClosingPull, Comment, CommentId,
    Filed, Issue, IssueCloseReason, IssueClosing, IssueEvent, ItemKind, Labeling, Linked, Login,
    MergeMethod, MergeMethods, Mergeability, MergedPull, Number, OpenChange, Openness, Parent,
    Pull, PullHeld, PullSigns, PullState, Push, Rebaseability, Repo, Required, Requirement, Review,
    ReviewDecision, ReviewState, SubIssue, SubIssueState, Thread, Timestamp, UndoneCloses,
    UpdateMethod, Windows, closing_references, label, pull_events,
};
use linewright_core::git::{self, Merged};
use linewright_core::outputs::{FieldValue, IssueField};
use linewright_core::workflow_run::{AttemptConclusion, AttemptId, CompletedAttempt};

mod history;
mod statuses;

use history::{MergeOf, NewCommit, Replayed, Signature};
use statuses::{Named, OpenStatus};

/// The directory, under the store's root, that keeps the attachments.
const ATTACHMENTS: &str = "attachments";

pub struct Seed {
    pub repo: Repo,
    pub default_branch: String,
    pub linewright: Login,
    pub issue_types: Option<Vec<String>>,
    pub linear_history: bool,
    /// The branch rules require a pull request's branch up to date with the
    /// default branch before it merges.
    pub requires_up_to_date: bool,
    pub allowed_merge_methods: MergeMethods,
}

pub struct LocalStore {
    root: PathBuf,
    repository: PathBuf,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

struct State {
    repo: Repo,
    default_branch: String,
    linewright: Login,
    issue_types: Option<Vec<String>>,
    linear_history: bool,
    requires_up_to_date: bool,
    allowed_merge_methods: MergeMethods,
    /// Each label by name, with its description: `None` for one created by
    /// labeling an item, as GitHub gives it none.
    labels: BTreeMap<String, Option<String>>,
    next_number: u64,
    issues: BTreeMap<Number, IssueRecord>,
    pulls: BTreeMap<Number, PullRecord>,
    items_read: usize,
    unreadable: Option<String>,
    /// Fails the reads of items, but not those of Linewright's files.
    items_unreadable: Option<String>,
    /// Fails the reads of [`Store::any_item`] alone.
    any_items_unreadable: Option<String>,
    /// Fails the reads of a pull request and of its head alone
    /// ([`Store::pull`], [`Store::pull_head`], [`Store::head_checks`]).
    pulls_unreadable: Option<String>,
    /// The items that [`Store::any_item`] read, in the order of the reads.
    any_items_read: Vec<Number>,
    /// The reads of [`Store::any_item`] in flight.
    any_items_in_flight: usize,
    /// The most reads of [`Store::any_item`] that were in flight at once
    /// since [`LocalStore::take_most_any_items_in_flight`] last took it.
    most_any_items_in_flight: usize,
    /// Fails [`Store::record_items`].
    unrecordable: Option<String>,
    /// Fails the listing of each directory it holds, with its reason.
    unlistable: BTreeMap<String, String>,
    before_recording: Option<Box<dyn FnOnce() + Send>>,
    pushes_refused: Option<PushRefusal>,
    /// Each push's branch and the commit it pushed, in order.
    pushed: Vec<(String, String)>,
    attachments_refused: Option<AttachRefusal>,
    /// GitHub tokens that cannot read the repository.
    unreadable_by: Vec<String>,
    /// People GitHub would refuse to assign, such as those without access.
    unassignable: Vec<Login>,
    after_comment: Option<Box<dyn FnOnce() + Send>>,
    after_labeling: Option<AfterLabeling>,
    pause: Option<Pause>,
    /// Each completed attempt of a workflow run, by its id.
    attempts: BTreeMap<AttemptId, CompletedAttempt>,
    /// The names of the issue fields that the repository has.
    issue_fields: BTreeSet<String>,
    milestones: Vec<Milestone>,
    /// Each hidden comment, by its ID, with why it is hidden.
    hidden: BTreeMap<String, HideReason>,
    /// Every push to a branch, by anyone, oldest first.
    branch_pushes: Vec<BranchPush>,
    /// Each check suite that completed, by its ID.
    suites: BTreeMap<u64, SuiteRead>,
    /// Each commit's status, by the commit and its name.
    commit_statuses: BTreeMap<(String, String), StatusRead>,
    /// The commits whose CI is still running.
    ci_running: BTreeSet<String>,
    /// The commits whose CI [`Store::commits_ci`] read, in the order of the
    /// reads.
    ci_read: Vec<String>,
    /// How many reads of each kind it served.
    reads: ReadCounts,
    /// How many store calls it answered.
    requests: usize,
    /// The checks that every base branch requires.
    required_checks: Required,
}

/// How many reads of the pushes, the workflow runs and the CI a
/// [`LocalStore`] served, as GitHub would have been sent them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadCounts {
    /// Listings of the pushes to the repository's branches.
    pub pushes: usize,
    /// Listings of the completed attempts of workflow runs.
    pub attempts: usize,
    /// Reads of the heads of the open pull requests.
    pub open_heads: usize,
    /// Reads of commits' CI.
    pub commits_ci: usize,
    /// Reads of the checks on a pull request's head.
    pub head_checks: usize,
    /// Comparisons of a push's heads.
    pub comparisons: usize,
}

/// A write of Linewright's that [`LocalStore::pause_after`] can pause a
/// store call after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Write {
    AddLabel {
        number: Number,
        label: String,
    },
    RemoveLabel {
        number: Number,
        label: String,
    },
    Unassign {
        number: Number,
    },
    AssignPeople {
        number: Number,
    },
    Comment {
        number: Number,
    },
    /// The filing of an issue titled `title`.
    CreateIssue {
        title: String,
    },
    OpenPull {
        head: String,
    },
    Push {
        branch: String,
    },
    /// An upload of the attachment named `name`.
    Attach {
        name: String,
    },
    /// A clone of `branch`, written to the clone's directory.
    Clone {
        branch: String,
    },
    /// A fetch into a clone.
    Fetch,
}

/// A commit for [`LocalStore::write_commits`] to write: the files it writes,
/// the paths it removes and its message.
struct CommitToWrite<'a> {
    files: &'a [(&'a str, &'a [u8])],
    removed: &'a [&'a str],
    message: &'a str,
}

/// How [`LocalStore::refuse_attachments`] has GitHub refuse an upload.
#[derive(Clone, Debug)]
pub enum AttachRefusal {
    /// Over the file itself, for `reason`.
    File(String),
    /// Over Linewright's token, for `reason`.
    Token(String),
}

/// The store's end of a [`Paused`].
struct Pause {
    after: Write,
    reached: oneshot::Sender<()>,
    released: oneshot::Receiver<Released>,
}

/// How a [`Paused`] store call returns once released.
enum Released {
    Ok,
    /// With an error, the write still applied, as when GitHub's answer to a
    /// write is lost.
    Failed,
}

/// A store call paused after a write, from [`LocalStore::pause_after`].
/// Dropping it releases the call.
pub struct Paused {
    reached: oneshot::Receiver<()>,
    release: oneshot::Sender<Released>,
}

impl Paused {
    /// Returns once the write has landed.
    pub async fn reached(&mut self) {
        (&mut self.reached)
            .await
            .expect("the paused write is reached before the store is dropped or paused elsewhere");
    }

    /// Lets the paused store call return.
    pub fn release(self) {
        let _ = self.release.send(Released::Ok);
    }

    /// Lets the paused store call return an error, its write applied.
    pub fn fail(self) {
        let _ = self.release.send(Released::Failed);
    }
}

/// What to run once Linewright next adds `label` to `number`.
struct AfterLabeling {
    number: Number,
    label: String,
    then: Box<dyn FnOnce() + Send>,
}

#[derive(Clone, Serialize)]
struct IssueRecord {
    /// Its `open` is [`IssueRecord::is_open`]'s.
    #[serde(flatten)]
    issue: Issue,
    /// Its issue type, by name.
    issue_type: Option<String>,
    /// The number of its milestone.
    milestone: Option<Number>,
    /// The issue that it is marked as a duplicate of.
    duplicate_of: Option<Number>,
    /// The values of its issue fields, by name.
    fields: BTreeMap<String, FieldValue>,
    blocked_by: Vec<Number>,
    sub_issues: Vec<Added>,
    /// Whether it is open or closed, with its status.
    life: Life,
}

/// Whether an issue is open or closed, with what each state carries.
#[derive(Clone, Serialize)]
enum Life {
    Open { status: OpenStatus },
    Closed(Closing),
}

impl Life {
    /// The state of a new or reopened issue: open, with the status GitHub
    /// gives it.
    fn opened() -> Self {
        Life::Open {
            status: OpenStatus::default(),
        }
    }
}

/// A sub-issue, with who added it, where known.
#[derive(Clone, Serialize)]
struct Added {
    number: Number,
    by: Option<Login>,
}

#[derive(Clone, Serialize)]
struct Closing {
    at: Timestamp,
    /// Who closed it: `None` where the store names no one.
    by: Option<Login>,
    /// The pull request whose merge closed the issue.
    merged_by: Option<Number>,
    reason: IssueCloseReason,
}

impl IssueRecord {
    /// Its closing, while it is closed.
    fn closing(&self) -> Option<&Closing> {
        match &self.life {
            Life::Open { .. } => None,
            Life::Closed(closing) => Some(closing),
        }
    }

    /// Its status: its open status while it is open, and its close
    /// reason's while it is closed.
    fn status(&self) -> IssueStatus {
        match &self.life {
            Life::Open { status } => status.status(),
            Life::Closed(closing) => statuses::closed(closing.reason),
        }
    }

    /// Its closing, as the store reads it, while it is closed.
    fn issue_closing(&self) -> Option<IssueClosing> {
        self.closing().map(|closing| IssueClosing {
            at: closing.at,
            merged_by: closing.merged_by,
            reason: Some(closing.reason),
        })
    }
}

/// A run of a check, with its log. Of two runs of one check, the one with
/// the higher job is the later where GitHub Actions reported them, and else
/// the one listed later.
#[derive(Clone, Serialize)]
pub struct CheckRecord {
    pub check: Check,
    pub log: String,
}

/// GitHub's answers about the check runs, the commit statuses and the
/// workflow runs of `records`, as GitHub gives them: each check run is of a
/// check suite of its own, which a workflow run has where a job reported
/// it. A job's run has the job's ID, and every other run the position of
/// its record, from 1, as do its suite and its workflow run.
fn check_answers(records: &[CheckRecord]) -> CheckAnswers {
    let mut answers = CheckAnswers::default();
    for (position, CheckRecord { check, .. }) in (1u64..).zip(records) {
        let url = check.url.as_ref().map(url::Url::as_str);
        let (id, app) = match &check.reporter {
            Reporter::Job {
                job,
                workflow,
                event,
            } => {
                answers.workflow_runs.push(json!({
                    "id": position,
                    "check_suite_id": position,
                    "workflow_id": workflow,
                    "event": event,
                }));
                (
                    job.0.get(),
                    json!({"id": ACTIONS_APP.0, "slug": ACTIONS_APP.1}),
                )
            }
            Reporter::App(app) => (position, json!({"id": app, "slug": "app"})),
            Reporter::NoApp => (position, Value::Null),
            Reporter::Status => {
                answers.statuses.push(json!({
                    "id": position,
                    "context": check.name,
                    "state": match check.state {
                        CheckState::Running => "pending",
                        CheckState::Passed => "success",
                        CheckState::Failed => "failure",
                    },
                    "description": check.description,
                    "target_url": url,
                }));
                continue;
            }
        };
        let (status, conclusion) = match check.state {
            CheckState::Running => ("in_progress", None),
            CheckState::Passed => ("completed", Some("success")),
            CheckState::Failed => ("completed", Some("failure")),
        };
        answers.check_runs.push(json!({
            "id": id,
            "name": check.name,
            "status": status,
            "conclusion": conclusion,
            "details_url": url,
            "html_url": url,
            "output": {"title": check.description},
            "app": app,
            "check_suite": {"id": position},
        }));
    }
    answers
}

/// GitHub's answers about the checks of `records` on `commit`, as GitHub
/// gives them and a task keeps them, each by its REST path.
fn check_resources(commit: &git::CommitId, records: &[CheckRecord]) -> [(String, Value); 3] {
    let answers = check_answers(records);
    [
        (
            CheckResource::CheckRuns.path(commit),
            json!({
                "total_count": answers.check_runs.len(),
                "check_runs": answers.check_runs,
            }),
        ),
        (
            CheckResource::Status.path(commit),
            json!({
                "sha": commit,
                "total_count": answers.statuses.len(),
                "statuses": answers.statuses,
            }),
        ),
        (
            CheckResource::WorkflowRuns.path(commit),
            json!({
                "total_count": answers.workflow_runs.len(),
                "workflow_runs": answers.workflow_runs,
            }),
        ),
    ]
}

/// What a pull request's merge did to the branch it merged into.
#[derive(Clone, Serialize)]
struct MergeRecord {
    before: String,
    after: String,
    /// How many commits the pull request held, as GitHub counts them.
    commits: u64,
    /// Who merged it: `None` for one seeded from a task, which does not say.
    by: Option<Login>,
}

/// What a review of a pull request was posted on, and with.
#[derive(Clone, Serialize)]
struct Reviewed {
    head: String,
    /// The texts of its comments, in order.
    comments: Vec<String>,
}

#[derive(Clone, Serialize)]
struct PullRecord {
    number: Number,
    title: String,
    body: String,
    author: Login,
    created_at: Timestamp,
    updated_at: Timestamp,
    /// The branch it merges into: the default branch unless
    /// [`LocalStore::retarget`] changed it.
    base_ref: String,
    head_ref: String,
    state: PullState,
    labels: Vec<String>,
    /// Oldest first.
    labelings: Vec<Labeling>,
    assignees: Vec<Login>,
    /// Oldest first.
    assignments: Vec<Assignment>,
    pushes: Vec<Push>,
    comments: Vec<Comment>,
    reviews: Vec<Review>,
    /// The head that each of `reviews` was posted on, with the texts of its
    /// comments, in their order.
    reviewed: Vec<Reviewed>,
    threads: Vec<Thread>,
    requested_reviewers: Vec<Login>,
    /// The slugs of the teams that a review is requested of.
    requested_teams: Vec<String>,
    /// Whether the branch rules require a review of it, which gives it a
    /// review decision.
    review_ruled: bool,
    blocked: Option<Vec<Requirement>>,
    merge_state_pending: bool,
    refused: Option<String>,
    /// By head commit: a push starts the head's checks afresh.
    checks: BTreeMap<String, Vec<CheckRecord>>,
    /// The head commit the task it was seeded from gave it, which a
    /// recording of it gives while the repository lacks its branch.
    seeded_head: Option<git::CommitId>,
    /// By head commit, the names of the workflows whose runs on it are
    /// unfinished or wait for approval.
    unfinished: BTreeMap<String, Vec<String>>,
    merge: Option<MergeRecord>,
    files: Vec<String>,
    /// Its closes without a merge, reopenings, markings ready for review,
    /// review requests and entries to and exits from the merge queue, oldest
    /// first.
    transitions: Vec<Happened>,
}

impl LocalStore {
    pub async fn create(root: &Path, seed: Seed, clock: Arc<dyn Clock>) -> Result<LocalStore> {
        tokio::fs::create_dir_all(root).await?;
        let repository = root.canonicalize()?.join("repo.git");
        LocalStore::init(root, &repository, seed, clock).await
    }

    /// The model of GitHub that the task `task` was captured from: its
    /// repository copied to `repository` as a bare repository; its items
    /// as the records, without the events GitHub keeps of them; its
    /// properties as the repository's; each of Linewright's labels present;
    /// and the next issue or pull request numbered above its items.
    pub async fn from_task(
        root: &Path,
        repository: &Path,
        task: &Task,
        clock: Arc<dyn Clock>,
    ) -> Result<LocalStore> {
        let properties = task.properties();
        let settings = &properties.settings;
        let seed = Seed {
            repo: settings.repo.clone(),
            default_branch: settings.default_branch.clone(),
            linewright: properties.identity.login.clone(),
            issue_types: match &settings.categories {
                Categories::IssueTypes(types) => Some(types.clone()),
                Categories::Labels => None,
            },
            linear_history: settings.linear_history,
            requires_up_to_date: false,
            allowed_merge_methods: settings.allowed_merge_methods.clone(),
        };
        let store = LocalStore::init(root, repository, seed, clock).await?;
        let task_repository = url(task.repository())?;
        git::git(
            &store.repository,
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                task_repository,
                "refs/heads/*:refs/heads/*",
            ],
        )
        .await
        .context("copying the task's repository")?;
        store.state().seed(task.items());
        Ok(store)
    }

    /// A store with no items, whose repository is the bare repository it
    /// makes at `repository`.
    async fn init(
        root: &Path,
        repository: &Path,
        seed: Seed,
        clock: Arc<dyn Clock>,
    ) -> Result<LocalStore> {
        tokio::fs::create_dir_all(root).await?;
        let root = root.canonicalize()?;
        let (Some(parent), Some(file_name)) = (repository.parent(), repository.file_name()) else {
            bail!("{} is not a repository's path", repository.display());
        };
        tokio::fs::create_dir_all(parent).await?;
        let bare = parent.canonicalize()?.join(file_name);
        let path = url(&bare)?;
        // Loose refs are files, and macOS's file systems are case-insensitive
        // by default: <https://git-scm.com/docs/git-init#Documentation/git-init.txt---ref-formatformat>,
        // <https://support.apple.com/guide/disk-utility/file-system-formats-dsku19ed921c/mac>
        git::git(
            &root,
            &[
                "init",
                "--quiet",
                "--bare",
                "--ref-format=reftable",
                "-b",
                &seed.default_branch,
                path,
            ],
        )
        .await
        .context("the local store needs git 2.45 or later")?;
        Ok(LocalStore {
            root,
            repository: bare,
            clock,
            state: Mutex::new(State {
                repo: seed.repo,
                default_branch: seed.default_branch,
                linewright: seed.linewright,
                issue_types: seed.issue_types,
                linear_history: seed.linear_history,
                requires_up_to_date: seed.requires_up_to_date,
                allowed_merge_methods: seed.allowed_merge_methods,
                labels: BTreeMap::new(),
                next_number: 1,
                issues: BTreeMap::new(),
                pulls: BTreeMap::new(),
                items_read: 0,
                unreadable: None,
                items_unreadable: None,
                any_items_unreadable: None,
                pulls_unreadable: None,
                any_items_read: vec![],
                any_items_in_flight: 0,
                most_any_items_in_flight: 0,
                unrecordable: None,
                unlistable: BTreeMap::new(),
                before_recording: None,
                pushes_refused: None,
                pushed: vec![],
                attachments_refused: None,
                unreadable_by: vec![],
                unassignable: vec![],
                after_comment: None,
                after_labeling: None,
                pause: None,
                attempts: BTreeMap::new(),
                issue_fields: BTreeSet::new(),
                milestones: vec![],
                hidden: BTreeMap::new(),
                branch_pushes: vec![],
                suites: BTreeMap::new(),
                commit_statuses: BTreeMap::new(),
                ci_running: BTreeSet::new(),
                ci_read: vec![],
                reads: ReadCounts::default(),
                requests: 0,
                required_checks: Required::Read(BTreeSet::new()),
            }),
        })
    }

    pub fn repository(&self) -> PathBuf {
        self.repository.clone()
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .expect("the local store's lock is not poisoned")
    }

    fn now(&self) -> Timestamp {
        self.clock.now()
    }

    pub async fn commit(
        &self,
        author: &str,
        branch: &str,
        files: &[(&str, &str)],
        message: &str,
    ) -> Result<String> {
        let files: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(path, text)| (*path, text.as_bytes()))
            .collect();
        self.commit_bytes(author, branch, &files, message).await
    }

    /// As [`LocalStore::commit`], with files that need not be text.
    pub async fn commit_bytes(
        &self,
        author: &str,
        branch: &str,
        files: &[(&str, &[u8])],
        message: &str,
    ) -> Result<String> {
        self.write_commit(author, branch, files, &[], message).await
    }

    /// Commits each of `commits`, its text files and its message, on
    /// `branch`, in order, and pushes them in one push. Returns the commits,
    /// oldest first. Fails where `commits` is empty.
    pub async fn push_commits(
        &self,
        author: &str,
        branch: &str,
        commits: &[(&[(&str, &str)], &str)],
    ) -> Result<Vec<String>> {
        let files: Vec<Vec<(&str, &[u8])>> = commits
            .iter()
            .map(|(files, _)| {
                files
                    .iter()
                    .map(|(path, text)| (*path, text.as_bytes()))
                    .collect()
            })
            .collect();
        let written: Vec<CommitToWrite<'_>> = commits
            .iter()
            .zip(&files)
            .map(|((_, message), files)| CommitToWrite {
                files,
                removed: &[],
                message,
            })
            .collect();
        self.write_commits(author, branch, &written).await
    }

    /// Commits the removal of the files at `paths` on `branch`.
    pub async fn remove(
        &self,
        author: &str,
        branch: &str,
        paths: &[&str],
        message: &str,
    ) -> Result<String> {
        self.write_commit(author, branch, &[], paths, message).await
    }

    async fn write_commit(
        &self,
        author: &str,
        branch: &str,
        files: &[(&str, &[u8])],
        removed: &[&str],
        message: &str,
    ) -> Result<String> {
        let written = CommitToWrite {
            files,
            removed,
            message,
        };
        let mut commits = self.write_commits(author, branch, &[written]).await?;
        commits.pop().context("one commit written")
    }

    /// Writes each of `commits` on `branch`, in order, and records them as
    /// one push by `author`. Returns the commits, oldest first. Fails where
    /// `commits` is empty.
    async fn write_commits(
        &self,
        author: &str,
        branch: &str,
        commits: &[CommitToWrite<'_>],
    ) -> Result<Vec<String>> {
        let default_branch = self.state().default_branch.clone();
        let before = self.rev(branch).await.ok();
        let mut written = vec![];
        for commit in commits {
            written.push(
                history::write_commit(
                    &self.repository(),
                    NewCommit {
                        branch,
                        default_branch: &default_branch,
                        author,
                        message: commit.message,
                        files: commit.files,
                        removed: commit.removed,
                    },
                )
                .await?,
            );
        }
        let head = written.last().context("no commit to push")?;
        self.record_push(branch, &Login::new(author), before, head);
        Ok(written)
    }

    pub fn open_issue(&self, author: &str, title: &str, body: &str, labels: &[&str]) -> Number {
        let now = self.now();
        let mut state = self.state();
        let number = state.take_number();
        state.issues.insert(
            number,
            IssueRecord {
                issue: Issue {
                    number,
                    title: title.into(),
                    body: body.into(),
                    author: Login::new(author),
                    open: true,
                    created_at: now,
                    updated_at: now,
                    labels: labels.iter().map(ToString::to_string).collect(),
                    assignees: vec![],
                    comments: vec![],
                    blocked_by: vec![],
                    sub_issues: vec![],
                    parent: None,
                    filed: None,
                    closed_by: vec![],
                    events: labels
                        .iter()
                        .map(|l| IssueEvent::Labeled {
                            label: l.to_string(),
                            by: Some(Login::new(author)),
                            at: now,
                        })
                        .collect(),
                },
                issue_type: None,
                milestone: None,
                duplicate_of: None,
                fields: BTreeMap::new(),
                blocked_by: vec![],
                sub_issues: vec![],
                life: Life::opened(),
            },
        );
        number
    }

    pub fn comment_as(&self, author: &str, number: Number, body: &str) -> Result<CommentId> {
        let now = self.now();
        let comment = Comment {
            author: Login::new(author),
            body: body.into(),
            created_at: now,
        };
        let mut state = self.state();
        let comments = match state.item_written(number, now)? {
            Written::Issue(record) => &mut record.issue.comments,
            Written::Pull(pull) => &mut pull.comments,
        };
        comments.push(comment);
        Ok(comment_id(number, comments.len()))
    }

    /// Gives the repository the issue field `name`.
    pub fn define_issue_field(&self, name: &str) {
        self.state().issue_fields.insert(name.to_string());
    }

    /// Gives the repository the milestone titled `title`, and returns its
    /// number.
    pub fn create_milestone(&self, title: &str) -> Number {
        let mut state = self.state();
        let number = Number(state.milestones.len() as u64 + 1);
        state.milestones.push(Milestone {
            number,
            title: title.to_string(),
        });
        number
    }

    /// The values of the issue #`number`'s fields, by name.
    pub fn field_values(&self, number: Number) -> Result<BTreeMap<String, FieldValue>> {
        Ok(self.state().issue_mut(number)?.fields.clone())
    }

    /// `actor` adds issue #`child` to #`parent`'s sub-issues, which moves
    /// neither issue's time of last update.
    pub fn add_sub_issue_as(&self, actor: &str, parent: Number, child: Number) -> Result<()> {
        self.state().add_sub_issue(parent, child, Login::new(actor))
    }

    /// `actor` labels the issue or pull request #`number` `label`.
    pub fn label_as(&self, actor: &str, number: Number, label: &str) -> Result<()> {
        let now = self.now();
        self.state()
            .add_label(number, label, &Login::new(actor), now)
    }

    pub fn unlabel_as(&self, number: Number, label: &str) -> Result<()> {
        let now = self.now();
        self.state().remove_label(number, label, now)
    }

    /// `actor` assigns `login` to the issue or pull request #`number`.
    pub fn assign_as(&self, actor: &str, number: Number, login: &str) -> Result<()> {
        let now = self.now();
        self.state()
            .assign(number, &Login::new(login), &Login::new(actor), now)
    }

    /// `actor` unassigns `login` from the issue or pull request #`number`.
    pub fn unassign_as(&self, actor: &str, number: Number, login: &str) -> Result<()> {
        let now = self.now();
        self.state()
            .unassign(number, &Login::new(login), &Login::new(actor), now)
    }

    /// As GitHub closes it by default.
    pub fn close_issue_as_completed(&self, issue: Number) -> Result<()> {
        self.close_issue_as(issue, IssueCloseReason::Completed)
    }

    pub fn close_issue_as(&self, issue: Number, reason: IssueCloseReason) -> Result<()> {
        self.close_issue_by(None, issue, reason)
    }

    /// `actor`, or where `None` an account the store names no more, closes
    /// the issue for `reason`.
    pub fn close_issue_by(
        &self,
        actor: Option<&str>,
        issue: Number,
        reason: IssueCloseReason,
    ) -> Result<()> {
        let now = self.now();
        self.state()
            .issue_written(issue, now)?
            .close(now, actor.map(Login::new), None, reason);
        Ok(())
    }

    pub fn reopen_issue_as(&self, issue: Number) -> Result<()> {
        let now = self.now();
        let mut state = self.state();
        state.issue_written(issue, now)?.reopen(now);
        Ok(())
    }

    pub async fn merge_change(
        &self,
        author: &str,
        title: &str,
        body: &str,
        files: &[(&str, &str)],
    ) -> Result<Number> {
        let branch = format!("change-{}", self.state().next_number);
        let default_branch = self.state().default_branch.clone();
        let before = self.rev(&default_branch).await?;
        let after = self.commit(author, &branch, files, title).await?;
        history::move_ref(&self.repository(), &default_branch, &after, &before).await?;
        self.record_push(
            &default_branch,
            &Login::new(author),
            Some(before.clone()),
            &after,
        );
        let now = self.now();
        let mut state = self.state();
        let number = state.take_number();
        let record = PullRecord {
            state: PullState::Merged { at: now },
            merge: Some(MergeRecord {
                before,
                after,
                commits: 1,
                by: Some(Login::new(author)),
            }),
            files: files.iter().map(|(path, _)| path.to_string()).collect(),
            ..PullRecord::new(
                &state,
                number,
                title,
                body,
                Login::new(author),
                &branch,
                now,
            )
        };
        state.pulls.insert(number, record);
        Ok(number)
    }

    pub async fn merge_pull(&self, pr: Number) -> Result<()> {
        self.merge_and_close(pr, "maintainer", MergeMethod::Merge)
            .await
    }

    /// As [`LocalStore::merge_pull`], up to GitHub closing the issues it
    /// closes, which it does moments after the merge.
    pub async fn merge_pull_before_its_issues_close(&self, pr: Number) -> Result<()> {
        self.merge_as(pr, "maintainer", MergeMethod::Merge).await?;
        Ok(())
    }

    /// Has #`pr` merge into `base`, a branch the repository holds, as
    /// changing a pull request's base does
    /// (<https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/proposing-changes-to-your-work-with-pull-requests/changing-the-base-branch-of-a-pull-request>).
    pub fn retarget(&self, pr: Number, base: &str) -> Result<()> {
        let now = self.now();
        self.state().pull_written(pr, now)?.base_ref = base.into();
        Ok(())
    }

    /// As GitHub merges
    /// (<https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/about-merge-methods-on-github>),
    /// returning when it merged.
    async fn merge_as(&self, pr: Number, by: &str, method: MergeMethod) -> Result<Timestamp> {
        let (head_ref, title, base_ref, owner) = {
            let state = self.state();
            let record = state.pull(pr)?;
            (
                record.head_ref.clone(),
                record.title.clone(),
                record.base_ref.clone(),
                state.repo.owner().to_string(),
            )
        };
        let before = self.rev(&base_ref).await?;
        let repo = self.repository();
        let pull_commits = format!("{before}..{head_ref}");
        let commits = git::git(&repo, &["rev-list", "--count", &pull_commits]).await?;
        let now = self.now();
        let after = history::merge(
            &repo,
            MergeOf {
                into: &base_ref,
                before: &before,
                owner: &owner,
                head: &head_ref,
                method,
                by,
                title: &title,
                pr,
                at: now,
            },
        )
        .await?;
        let files = self.changed_files(&before, &after).await?;
        self.record_push(&base_ref, &Login::new(by), Some(before.clone()), &after);
        let mut state = self.state();
        let record = state.pull_written(pr, now)?;
        record.state = PullState::Merged { at: now };
        record.merge = Some(MergeRecord {
            before,
            after,
            commits: commits.trim().parse()?,
            by: Some(Login::new(by)),
        });
        record.files = files;
        Ok(now)
    }

    /// As [`LocalStore::merge_as`], then GitHub closing the issues #`pr`
    /// closes.
    async fn merge_and_close(&self, pr: Number, by: &str, method: MergeMethod) -> Result<()> {
        let merged_at = self.merge_as(pr, by, method).await?;
        self.close_issues_merged_by(pr, merged_at)
    }

    /// As GitHub closes the issues a pull request closes once it merged
    /// into the default branch, and only then, at `now`
    /// (<https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/linking-a-pull-request-to-an-issue>).
    fn close_issues_merged_by(&self, pr: Number, now: Timestamp) -> Result<()> {
        let mut state = self.state();
        let record = state.pull(pr)?;
        if record.base_ref != state.default_branch {
            return Ok(());
        }
        let merger = record.merge.as_ref().and_then(|merge| merge.by.clone());
        for issue in closing_references(&record.body) {
            if let Ok(issue) = state.issue_written(issue, now) {
                issue.close(now, merger.clone(), Some(pr), IssueCloseReason::Completed);
            }
        }
        Ok(())
    }

    /// Has the branch rules block the pull request's merge until `requires`
    /// is met, leaving when it was last updated as it was.
    pub fn block_merge(&self, pr: Number, requires: Vec<Requirement>) {
        if let Some(record) = self.state().pulls.get_mut(&pr) {
            record.blocked = Some(requires);
        }
    }

    /// Has the branch rules require a review of the pull request.
    pub fn require_review(&self, pr: Number) {
        if let Some(record) = self.state().pulls.get_mut(&pr) {
            record.review_ruled = true;
        }
    }

    pub fn allow_merge(&self, pr: Number) {
        if let Some(record) = self.state().pulls.get_mut(&pr) {
            record.blocked = None;
        }
    }

    pub fn pend_merge_state(&self, pr: Number) {
        if let Some(record) = self.state().pulls.get_mut(&pr) {
            record.merge_state_pending = true;
        }
    }

    pub fn work_out_merge_state(&self, pr: Number) {
        if let Some(record) = self.state().pulls.get_mut(&pr) {
            record.merge_state_pending = false;
        }
    }

    pub fn refuse_merges(&self, pr: Number, reason: &str) {
        if let Some(record) = self.state().pulls.get_mut(&pr) {
            record.refused = Some(reason.to_string());
        }
    }

    /// `output` is what `git push` reports.
    pub fn refuse_pushes(&self, output: &str) {
        self.refuse_pushes_after(0, output);
    }

    /// Lets the next `count` pushes through, then refuses each, `output`
    /// being what `git push` reports.
    pub fn refuse_pushes_after(&self, count: usize, output: &str) {
        self.state().pushes_refused = Some(PushRefusal {
            let_through: count,
            output: output.to_string(),
        });
    }

    /// The commits pushed to `branch`, oldest first.
    pub fn pushed_to(&self, branch: &str) -> Vec<String> {
        self.state()
            .pushed
            .iter()
            .filter(|(pushed, _)| pushed == branch)
            .map(|(_, commit)| commit.clone())
            .collect()
    }

    pub fn accept_pushes(&self) {
        self.state().pushes_refused = None;
    }

    /// Refuses every upload of an attachment from now on, as `refusal`
    /// says.
    pub fn refuse_attachments(&self, refusal: AttachRefusal) {
        self.state().attachments_refused = Some(refusal);
    }

    pub fn accept_attachments(&self) {
        self.state().attachments_refused = None;
    }

    /// Refuses to let `token` read the repository.
    pub fn refuse_reads_by(&self, token: &str) {
        self.state().unreadable_by.push(token.to_string());
    }

    /// Refuses to assign `login` to anything from now on.
    pub fn refuse_to_assign(&self, login: &str) {
        self.state().unassignable.push(Login::new(login));
    }

    /// Runs `then` as the next [`Store::record_items`] begins, before it
    /// reads anything.
    pub fn before_recording(&self, then: impl FnOnce() + Send + 'static) {
        self.state().before_recording = Some(Box::new(then));
    }

    pub fn after_linewrights_next_comment(&self, then: impl FnOnce() + Send + 'static) {
        self.state().after_comment = Some(Box::new(then));
    }

    /// Runs `then` once Linewright next adds `label` to `number`.
    pub fn after_labeling(
        &self,
        number: Number,
        label: &str,
        then: impl FnOnce() + Send + 'static,
    ) {
        self.state().after_labeling = Some(AfterLabeling {
            number,
            label: label.to_string(),
            then: Box::new(then),
        });
    }

    /// Pauses the store call that next makes `write`, once the write is
    /// applied, until the returned [`Paused`] is released. A refused push or
    /// upload pauses too, before it returns its refusal. One pause is set at a
    /// time: a second replaces the first.
    pub fn pause_after(&self, write: Write) -> Paused {
        let (reached, on_reached) = oneshot::channel();
        let (release, released) = oneshot::channel();
        self.state().pause = Some(Pause {
            after: write,
            reached,
            released,
        });
        Paused {
            reached: on_reached,
            release,
        }
    }

    /// Waits for the pause set on `write`, if any, to be released, and fails
    /// if it is released failing.
    async fn paused(&self, write: Write) -> Result<()> {
        let pause = {
            let mut state = self.state();
            match state.pause.take() {
                Some(pause) if pause.after == write => Some(pause),
                other => {
                    state.pause = other;
                    None
                }
            }
        };
        let Some(pause) = pause else {
            return Ok(());
        };
        let _ = pause.reached.send(());
        match pause.released.await {
            Ok(Released::Failed) => Err(github_failing(&format!(
                "the store call failed after {:?}",
                pause.after
            ))),
            Ok(Released::Ok) | Err(_) => Ok(()),
        }
    }

    pub fn accept_merges(&self, pr: Number) {
        if let Some(record) = self.state().pulls.get_mut(&pr) {
            record.refused = None;
        }
    }

    pub async fn open_pull_as(
        &self,
        author: &str,
        branch: &str,
        title: &str,
        body: &str,
        files: &[(&str, &str)],
    ) -> Result<Number> {
        self.commit(author, branch, files, title).await?;
        let now = self.now();
        let mut state = self.state();
        let number = state.take_number();
        let record = PullRecord {
            state: PullState::Open { draft: false },
            ..PullRecord::new(&state, number, title, body, Login::new(author), branch, now)
        };
        state.pulls.insert(number, record);
        Ok(number)
    }

    /// Opens a draft pull request from `head` as Linewright, as Linewright
    /// opens one.
    pub fn open_linewrights_pull(&self, head: &str, title: &str, body: &str) -> Number {
        let now = self.now();
        let mut state = self.state();
        let number = state.take_number();
        let author = state.linewright.clone();
        let record = PullRecord::new(&state, number, title, body, author, head, now);
        state.pulls.insert(number, record);
        number
    }

    pub fn close_pull_as(&self, pr: Number) -> Result<()> {
        self.close_pull_by(None, pr)
    }

    /// `actor`, or where `None` an account the store names no more, closes
    /// the pull request without a merge.
    pub fn close_pull_by(&self, actor: Option<&str>, pr: Number) -> Result<()> {
        let now = self.now();
        let mut state = self.state();
        let record = state.pull_written(pr, now)?;
        if matches!(record.state, PullState::Closed { .. }) {
            return Ok(());
        }
        record.state = PullState::Closed { at: now };
        record.transitions.push(Happened::Closed {
            by: actor.map(Login::new),
            at: now,
        });
        Ok(())
    }

    /// Each `inline` (path, body) opens a thread. The review is on the
    /// pull request's current head.
    pub async fn review_as(
        &self,
        author: &str,
        pr: Number,
        state: ReviewState,
        body: &str,
        inline: &[(&str, &str)],
    ) -> Result<()> {
        let head_ref = self.state().pull(pr)?.head_ref.clone();
        let head = self.rev(&head_ref).await.unwrap_or_default();
        let now = self.now();
        let mut store = self.state();
        let record = store.pull_written(pr, now)?;
        let review = Review {
            author: Login::new(author),
            state,
            body: body.into(),
            submitted_at: now,
        };
        let comments = inline
            .iter()
            .map(|(path, comment)| (path.to_string(), comment.to_string()));
        record.reviewed(review, head, comments);
        Ok(())
    }

    /// The slugs of the teams that a review of the pull request is
    /// requested of.
    pub fn requested_teams(&self, pr: Number) -> Vec<String> {
        self.state()
            .pulls
            .get(&pr)
            .map(|p| p.requested_teams.clone())
            .unwrap_or_default()
    }

    /// On the pull request's current head.
    pub async fn set_checks(&self, pr: Number, checks: Vec<CheckRecord>) -> Result<()> {
        let head_ref = self.state().pull(pr)?.head_ref.clone();
        let head = self.rev(&head_ref).await?;
        let now = self.now();
        self.state()
            .pull_written(pr, now)?
            .checks
            .insert(head, checks);
        Ok(())
    }

    /// Makes `names` the workflows whose runs on the pull request's current
    /// head are unfinished or wait for approval: none where it is empty.
    pub async fn set_unfinished_workflows(&self, pr: Number, names: &[&str]) -> Result<()> {
        let head_ref = self.state().pull(pr)?.head_ref.clone();
        let head = self.rev(&head_ref).await?;
        let now = self.now();
        self.state()
            .pull_written(pr, now)?
            .unfinished
            .insert(head, names.iter().map(ToString::to_string).collect());
        Ok(())
    }

    /// Has every base branch require the checks `required`, or makes which
    /// they are unreadable.
    pub fn set_required_checks(&self, required: Required) {
        self.state().required_checks = required;
    }

    pub fn create_label(&self, name: &str) {
        self.state().labels.insert(name.to_string(), None);
    }

    /// Whether the repository has a label spelled exactly `name`.
    pub fn has_label(&self, name: &str) -> bool {
        self.state().labels.contains_key(name)
    }

    pub fn label_description(&self, name: &str) -> Option<String> {
        self.state().labels.get(name).cloned().flatten()
    }

    pub fn issue(&self, number: Number) -> Option<Issue> {
        let state = self.state();
        state.issues.get(&number).map(|r| state.issue_view(r))
    }

    pub fn issues(&self) -> Vec<Issue> {
        let state = self.state();
        state.issues.values().map(|r| state.issue_view(r)).collect()
    }

    pub fn pull_labels(&self, pr: Number) -> Vec<String> {
        self.state()
            .pulls
            .get(&pr)
            .map(|p| p.labels.clone())
            .unwrap_or_default()
    }

    pub fn pull_assignees(&self, pr: Number) -> Vec<Login> {
        self.state()
            .pulls
            .get(&pr)
            .map(|p| p.assignees.clone())
            .unwrap_or_default()
    }

    pub fn requested_reviewers(&self, pr: Number) -> Vec<Login> {
        self.state()
            .pulls
            .get(&pr)
            .map(|p| p.requested_reviewers.clone())
            .unwrap_or_default()
    }

    pub async fn pull_read(&self, pr: Number) -> Pull {
        self.pull_view(pr).await.expect("the pull request exists")
    }

    pub fn pulls(&self) -> Vec<Number> {
        self.state().pulls.keys().copied().collect()
    }

    pub fn items_read(&self) -> usize {
        self.state().items_read
    }

    /// Fails the reads of items and of Linewright's files, saying `reason`.
    pub fn fail_reads(&self, reason: &str) {
        self.state().unreadable = Some(reason.into());
    }

    /// Fails the reads of items, while the reads of Linewright's files go on.
    pub fn fail_item_reads(&self, reason: &str) {
        self.state().items_unreadable = Some(reason.into());
    }

    /// Fails each read of an item whatever its kind ([`Store::any_item`]),
    /// while the reads of what changed go on.
    pub fn fail_any_item_reads(&self, reason: &str) {
        self.state().any_items_unreadable = Some(reason.into());
    }

    /// Fails each read of a pull request and of its head, while the reads
    /// of what changed and of items go on.
    pub fn fail_pull_reads(&self, reason: &str) {
        self.state().pulls_unreadable = Some(reason.into());
    }

    /// The items read whatever their kind ([`Store::any_item`]), in the
    /// order of the reads.
    pub fn any_items_read(&self) -> Vec<Number> {
        self.state().any_items_read.clone()
    }

    /// The most reads of an item whatever its kind ([`Store::any_item`])
    /// that were in flight at once since it was last taken, and counts
    /// afresh from here.
    pub fn take_most_any_items_in_flight(&self) -> usize {
        std::mem::take(&mut self.state().most_any_items_in_flight)
    }

    /// Fails each read of items as GitHub's REST API gives them.
    pub fn fail_recording(&self, reason: &str) {
        self.state().unrecordable = Some(reason.into());
    }

    /// Fails each listing of the files under `dir`, saying `reason`, until
    /// [`LocalStore::restore_listing`].
    pub fn fail_listing(&self, dir: &str, reason: &str) {
        self.state().unlistable.insert(dir.into(), reason.into());
    }

    pub fn restore_listing(&self, dir: &str) {
        self.state().unlistable.remove(dir);
    }

    /// Keeps `attempt` as a completed attempt of a workflow run of the
    /// repository.
    pub fn complete_attempt(&self, attempt: CompletedAttempt) {
        self.state().attempts.insert(attempt.id, attempt);
    }

    pub fn restore_reads(&self) {
        let mut state = self.state();
        state.unreadable = None;
        state.items_unreadable = None;
        state.any_items_unreadable = None;
        state.pulls_unreadable = None;
    }

    /// The head of the branch of the pull request #`number`.
    async fn branch_head(&self, number: Number) -> Result<git::CommitId> {
        let head_ref = self.state().pull(number)?.head_ref.clone();
        Ok(git::CommitId::from(self.rev(&head_ref).await?.as_str()))
    }

    fn pull_readable(&self) -> Result<()> {
        match &self.state().pulls_unreadable {
            Some(reason) => Err(github_failing(reason)),
            None => Ok(()),
        }
    }

    fn readable(&self) -> Result<()> {
        match &self.state().unreadable {
            Some(reason) => Err(github_failing(reason)),
            None => Ok(()),
        }
    }

    fn read_item(&self) -> Result<()> {
        self.readable()?;
        let mut state = self.state();
        if let Some(reason) = &state.items_unreadable {
            return Err(github_failing(reason));
        }
        state.items_read += 1;
        Ok(())
    }

    pub async fn file(&self, branch: &str, path: &str) -> Result<String> {
        Store::read_file(self, branch, path)
            .await?
            .with_context(|| format!("{branch} has no {path}"))
    }

    async fn rev(&self, rev: &str) -> Result<String> {
        Ok(git::git(&self.repository(), &["rev-parse", rev])
            .await?
            .trim()
            .to_string())
    }

    async fn changed_files(&self, before: &str, after: &str) -> Result<Vec<String>> {
        Ok(
            git::git(&self.repository(), &["diff", "--name-only", before, after])
                .await?
                .lines()
                .map(str::to_string)
                .collect(),
        )
    }

    /// The commits of `head` that `base` lacks, oldest first.
    async fn commits_between(&self, base: &str, head: &str) -> Result<Vec<String>> {
        let range = format!("{base}..{head}");
        Ok(
            git::git(&self.repository(), &["rev-list", "--reverse", &range])
                .await?
                .lines()
                .map(str::to_string)
                .collect(),
        )
    }

    /// What a push from `before` to `after` changes, as
    /// [`Store::compare_push`] gives it, counted among the comparisons: as
    /// GitHub compares `before...after`, from where the two fork
    /// (<https://docs.github.com/en/rest/commits/commits#compare-two-commits>).
    async fn compare(&self, before: Option<&str>, after: &str) -> Compared {
        self.state().reads.comparisons += 1;
        let default_branch = self.state().default_branch.clone();
        async {
            let base = match before {
                Some(before) => before.to_string(),
                None => self.rev(&default_branch).await?,
            };
            let paths = self.changed_paths(&base, after).await?;
            let commits = self.commits_between(&base, after).await?;
            anyhow::Ok(Compared::New { paths, commits })
        }
        .await
        .unwrap_or_else(|_| Compared::uncomparable())
    }

    /// The pushes to branches, oldest first, as a webhook delivers each.
    pub fn branch_pushes(&self) -> Vec<BranchPush> {
        self.state().branch_pushes.clone()
    }

    /// Records `by`'s push of `commit` to `branch`, whose head was `before`,
    /// `None` for a new branch.
    fn record_push(&self, branch: &str, by: &Login, before: Option<String>, commit: &str) {
        let now = self.now();
        let mut state = self.state();
        state.branch_pushes.push(BranchPush {
            id: PushId {
                branch: branch.to_string(),
                before,
                after: commit.to_string(),
            },
            by: Some(by.clone()),
            at: now,
        });
        for pull in state.pulls.values_mut() {
            if pull.head_ref == branch && matches!(pull.state, PullState::Open { .. }) {
                pull.pushes.push(Push {
                    by: by.clone(),
                    at: now,
                });
                pull.transitions.push(Happened::HeadPushed {
                    commit: commit.to_string(),
                    by: Some(by.clone()),
                    at: now,
                });
                pull.updated_at = now;
            }
        }
    }

    /// Completes a check suite on `commit`, of `branch`, with `conclusion`,
    /// that `by` caused, which the store links to `pulls`.
    pub fn complete_check_suite(
        &self,
        commit: &str,
        branch: Option<&str>,
        conclusion: AttemptConclusion,
        by: &str,
        pulls: &[Number],
    ) -> SuiteRead {
        let now = self.now();
        let mut state = self.state();
        let id = state.suites.keys().next_back().map_or(1, |last| last + 1);
        let suite = SuiteRead {
            id,
            commit: commit.to_string(),
            branch: branch.map(str::to_string),
            conclusion,
            completed_at: now,
            by: Some(Login::new(by)),
            pulls: pulls.to_vec(),
        };
        state.suites.insert(id, suite.clone());
        suite
    }

    /// `by` gives `commit` the status `context` of `state`, in place of any
    /// it had of that name.
    pub fn set_commit_status(&self, commit: &str, context: &str, state: StatusState, by: &str) {
        let now = self.now();
        self.state().commit_statuses.insert(
            (commit.to_string(), context.to_string()),
            StatusRead {
                commit: commit.to_string(),
                context: context.to_string(),
                state,
                at: now,
                by: Some(Login::new(by)),
            },
        );
    }

    /// Has the CI of `commit` run, as with a check suite that has a check
    /// run and has not completed, while `running`, and settle otherwise.
    pub fn set_ci_running(&self, commit: &str, running: bool) {
        let mut state = self.state();
        if running {
            state.ci_running.insert(commit.to_string());
        } else {
            state.ci_running.remove(commit);
        }
    }

    /// The commits whose CI [`Store::commits_ci`] read, in the order of the
    /// reads.
    pub fn ci_read(&self) -> Vec<String> {
        self.state().ci_read.clone()
    }

    /// How many reads of each kind it has served.
    pub fn reads(&self) -> ReadCounts {
        self.state().reads
    }

    /// How many store calls it has answered, Linewright's writes among
    /// them: each is at least one request that GitHub would have been sent.
    pub fn requests(&self) -> usize {
        self.state().requests
    }

    fn requested(&self) {
        self.state().requests += 1;
    }

    /// Has `transition` happen to the pull request: a reopening opens it
    /// again, a marking ready makes it no draft, and a review request adds
    /// the reviewer to those asked.
    fn transition(&self, pr: Number, transition: Happened) -> Result<()> {
        let now = self.now();
        let mut state = self.state();
        let record = state.pull_written(pr, now)?;
        match &transition {
            Happened::Reopened { .. } => record.state = PullState::Open { draft: false },
            Happened::ReadyForReview { .. } => {
                if let PullState::Open { draft } = &mut record.state {
                    *draft = false;
                }
            }
            Happened::ReviewRequested { reviewer, .. } => match reviewer {
                Reviewer::Account(login) if !record.requested_reviewers.contains(login) => {
                    record.requested_reviewers.push(login.clone());
                }
                Reviewer::Team(team) if !record.requested_teams.contains(team) => {
                    record.requested_teams.push(team.clone());
                }
                Reviewer::Account(_) | Reviewer::Team(_) => {}
            },
            Happened::Labeled { .. }
            | Happened::Assigned { .. }
            | Happened::Closed { .. }
            | Happened::Enqueued { .. }
            | Happened::Dequeued { .. }
            | Happened::HeadPushed { .. } => {}
        }
        record.transitions.push(transition);
        Ok(())
    }

    /// `actor` opens the closed pull request again.
    pub fn reopen_pull_as(&self, actor: &str, pr: Number) -> Result<()> {
        let at = self.now();
        let by = Some(Login::new(actor));
        self.transition(pr, Happened::Reopened { by, at })
    }

    /// `actor` marks the draft pull request ready for review.
    pub fn mark_ready_as(&self, actor: &str, pr: Number) -> Result<()> {
        let at = self.now();
        let by = Some(Login::new(actor));
        self.transition(pr, Happened::ReadyForReview { by, at })
    }

    /// `actor` asks `reviewer` for a review of the pull request.
    pub fn request_review_as(&self, actor: &str, pr: Number, reviewer: Reviewer) -> Result<()> {
        let at = self.now();
        let by = Some(Login::new(actor));
        self.transition(pr, Happened::ReviewRequested { reviewer, by, at })
    }

    /// `actor` adds the pull request to the merge queue.
    pub fn enqueue_as(&self, actor: &str, pr: Number) -> Result<()> {
        let at = self.now();
        let by = Some(Login::new(actor));
        self.transition(pr, Happened::Enqueued { by, at })
    }

    /// `actor` removes the pull request from the merge queue unmerged.
    pub fn dequeue_as(&self, actor: &str, pr: Number) -> Result<()> {
        let at = self.now();
        let by = Some(Login::new(actor));
        self.transition(pr, Happened::Dequeued { by, at })
    }

    async fn pull_view(&self, number: Number) -> Result<Pull> {
        let (record, default_branch, requires_up_to_date) = {
            let state = self.state();
            let default_branch = state.default_branch.clone();
            (
                state.pull(number)?.clone(),
                default_branch,
                state.requires_up_to_date,
            )
        };
        let head_sha = self.rev(&record.head_ref).await.unwrap_or_default();
        let up_to_date = match record.state {
            PullState::Open { .. } => git::git(
                &self.repository(),
                &[
                    "merge-base",
                    "--is-ancestor",
                    &default_branch,
                    &record.head_ref,
                ],
            )
            .await
            .is_ok(),
            PullState::Merged { .. } | PullState::Closed { .. } => false,
        };
        let mergeability = match record.state {
            PullState::Open { .. } if record.merge_state_pending => Mergeability::Unknown,
            PullState::Open { draft } => {
                let found = self
                    .mergeability(&default_branch, &record.head_ref, up_to_date)
                    .await?;
                match (found, &record.blocked) {
                    (Mergeability::Conflicting, _) => Mergeability::Conflicting,
                    _ if draft => Mergeability::Draft,
                    (_, Some(requires)) => Mergeability::Blocked {
                        requires: requires.clone(),
                    },
                    (Mergeability::Behind, None) if !requires_up_to_date => Mergeability::Clean,
                    (found, None) => found,
                }
            }
            PullState::Merged { .. } | PullState::Closed { .. } => Mergeability::Clean,
        };
        let rebaseability = match record.state {
            PullState::Open { .. } => {
                self.rebaseability(&default_branch, &record.head_ref, up_to_date)
                    .await?
            }
            PullState::Merged { .. } | PullState::Closed { .. } => Rebaseability::Unknown,
        };
        let checks = record.checks_on(&git::CommitId::from(head_sha.as_str()))?;
        let review_decision = record.review_decision();
        let undone_closes = record.undone_closes();
        Ok(Pull {
            number,
            closes: closing_references(&record.body),
            title: record.title,
            body: record.body,
            author: record.author,
            created_at: record.created_at,
            updated_at: record.updated_at,
            base_ref: record.base_ref,
            head_ref: record.head_ref,
            head_sha,
            state: record.state,
            undone_closes,
            pushes: record.pushes,
            mergeability,
            rebaseability,
            checks: checks.into_checks(),
            comments: record.comments,
            reviews: record.reviews,
            threads: record.threads,
            labels: record.labels,
            labelings: record.labelings,
            assignees: record.assignees,
            assignments: record.assignments,
            review_decision,
            review_requests: record.requested_reviewers,
        })
    }

    /// Pull request #`number` as [`Store::changes`] reads it.
    async fn store_pull(&self, number: Number) -> Result<StorePull> {
        let pull = self.pull_view(number).await?;
        let (url, merged_by, files, transitions, requested) = {
            let state = self.state();
            let record = state.pull(number)?;
            let requested = record
                .requested_reviewers
                .iter()
                .cloned()
                .map(Reviewer::Account)
                .chain(record.requested_teams.iter().cloned().map(Reviewer::Team))
                .collect::<Vec<_>>();
            (
                state.item_url(ItemKind::PullRequest, number),
                record.merge.as_ref().and_then(|merge| merge.by.clone()),
                record.files.clone(),
                record.transitions.clone(),
                requested,
            )
        };
        let base_commit = self.rev(&pull.base_ref).await.ok();
        let paths = match (&pull.state, &base_commit) {
            (PullState::Merged { .. }, _) | (_, None) => files,
            (PullState::Open { .. } | PullState::Closed { .. }, Some(base)) => {
                self.changed_paths(base, &pull.head_sha).await?
            }
        };
        let mut timeline: Vec<Happened> = pull
            .labelings
            .iter()
            .map(|labeling| Happened::Labeled {
                label: labeling.label.clone(),
                by: labeling.by.clone(),
                at: labeling.at,
            })
            .chain(pull.assignments.iter().filter_map(|change| match change {
                Assignment::Assigned {
                    assignee,
                    actor,
                    at,
                } => Some(Happened::Assigned {
                    assignee: assignee.clone(),
                    by: Some(actor.clone()),
                    at: *at,
                }),
                Assignment::Unassigned { .. } => None,
            }))
            .chain(transitions)
            .collect();
        timeline.sort_by_key(Happened::at);
        let draft = matches!(pull.state, PullState::Open { draft: true });
        let (mergeable, merge_state) = match &pull.mergeability {
            Mergeability::Conflicting => (Mergeable::Conflicting, MergeState::Dirty),
            Mergeability::Unknown => (Mergeable::Unknown, MergeState::Unknown),
            Mergeability::Draft => (Mergeable::Mergeable, MergeState::Draft),
            Mergeability::Behind => (Mergeable::Mergeable, MergeState::Behind),
            Mergeability::Blocked { .. } => (Mergeable::Mergeable, MergeState::Blocked),
            Mergeability::Clean => (Mergeable::Mergeable, MergeState::Clean),
        };
        let (approvals, review_threads, review_comments) = {
            let state = self.state();
            let record = state.pull(number)?;
            let approvals = record
                .reviews
                .iter()
                .zip(&record.reviewed)
                .filter(|(review, _)| review.state == ReviewState::Approved)
                .map(|(review, reviewed)| Approval {
                    by: review.author.clone(),
                    commit: reviewed.head.clone(),
                })
                .collect();
            let threads = record
                .threads
                .iter()
                .map(|t| ThreadIds {
                    id: t.id.clone(),
                    resolved: t.resolved,
                    comments: (1..=t.comments.len())
                        .map(|i| review_comment_id(&t.id, i))
                        .collect(),
                })
                .collect();
            let review_comments = record
                .reviewed
                .iter()
                .enumerate()
                .map(|(i, reviewed)| (review_id(number, i), reviewed.comments.clone()))
                .collect();
            (approvals, threads, review_comments)
        };
        let comment = |id: String, c: &Comment| comment_json(&url, id, c);
        let comments = issue_comments(&url, number, &pull.comments);
        let reviews = pull
            .reviews
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                Some(ReviewJson {
                    id: review_id(number, i),
                    author: r.author.clone(),
                    state: match r.state {
                        ReviewState::Approved => json::ReviewState::Approved,
                        ReviewState::ChangesRequested => json::ReviewState::ChangesRequested,
                        ReviewState::Commented => json::ReviewState::Commented,
                        ReviewState::Dismissed => return None,
                    },
                    body: r.body.clone(),
                    created_at: r.submitted_at,
                })
            })
            .collect();
        let threads = pull
            .threads
            .iter()
            .filter(|t| !t.resolved)
            .filter_map(|t| {
                let thread_comments = t
                    .comments
                    .iter()
                    .enumerate()
                    .map(|(i, c)| comment(review_comment_id(&t.id, i + 1), c))
                    .collect();
                Some(ThreadJson {
                    id: t.id.clone(),
                    path: t.path.clone(),
                    line: None,
                    outdated: false,
                    comments: NonEmpty::from_vec(thread_comments)?,
                })
            })
            .collect();
        let merged = match pull.state {
            PullState::Merged { at } => Some(changes::Merged { at, by: merged_by }),
            PullState::Open { .. } | PullState::Closed { .. } => None,
        };
        Ok(StorePull {
            json: PullFieldsJson {
                number,
                url,
                state: match pull.state {
                    PullState::Open { .. } => json::PullState::Open,
                    PullState::Merged { .. } => json::PullState::Merged,
                    PullState::Closed { .. } => json::PullState::Closed,
                },
                is_draft: draft,
                title: pull.title,
                body: pull.body,
                author: pull.author,
                head: pull.head_ref,
                base: pull.base_ref,
                comments,
                reviews,
                threads,
            },
            created_at: pull.created_at,
            updated_at: pull.updated_at,
            openness: match pull.state {
                PullState::Open { .. } => Openness::Open,
                PullState::Merged { at } | PullState::Closed { at } => Openness::Closed { at },
            },
            assignees: pull.assignees,
            labels: pull.labels,
            head_commit: pull.head_sha,
            base_commit,
            paths,
            timeline,
            requested,
            merged,
            mergeable,
            merge_state,
            approvals,
            review_threads,
            review_comments,
        })
    }

    /// The paths of the files that `head` changes from where it forked from
    /// `base`.
    async fn changed_paths(&self, base: &str, head: &str) -> Result<Vec<String>> {
        if head.is_empty() {
            return Ok(vec![]);
        }
        let repo = self.repository();
        let fork = git::git(&repo, &["merge-base", base, head]).await?;
        let changed = git::git(&repo, &["diff", "--name-only", "-z", fork.trim(), head]).await?;
        Ok(changed
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// How `head` merges into the default branch by git alone: `Behind`
    /// wherever it is behind, whatever the branch rules require.
    /// `up_to_date` says whether `head` contains the default branch.
    async fn mergeability(
        &self,
        default_branch: &str,
        head: &str,
        up_to_date: bool,
    ) -> Result<Mergeability> {
        let repo = self.repository();
        if up_to_date {
            return Ok(Mergeability::Clean);
        }
        Ok(
            match git::merge_tree(&repo, None, default_branch, head).await? {
                Merged::Clean(_) => Mergeability::Behind,
                Merged::Conflicted(_) => Mergeability::Conflicting,
            },
        )
    }

    /// Whether the commits of `head` replay onto the default branch without
    /// a conflict, as a rebase merge replays them: a merge commit that
    /// resolved a conflict is dropped, and its resolution with it.
    /// `up_to_date` says whether `head` contains the default branch.
    async fn rebaseability(
        &self,
        default_branch: &str,
        head: &str,
        up_to_date: bool,
    ) -> Result<Rebaseability> {
        let repo = self.repository();
        let range = format!("{default_branch}..{head}");
        let merges = git::git(&repo, &["rev-list", "--merges", "--count", &range]).await?;
        if up_to_date && merges.trim() == "0" {
            return Ok(Rebaseability::Rebaseable);
        }
        Ok(
            match history::replay(&repo, default_branch, head, Signature::of("rebaser")).await? {
                Replayed::Onto(_) => Rebaseability::Rebaseable,
                Replayed::Conflict => Rebaseability::NotRebaseable,
            },
        )
    }
}

/// The ID of the review at `index`, from 0, of the pull request `pr`.
fn review_id(pr: Number, index: usize) -> String {
    format!("PRR_{}-{}", pr.0, index + 1)
}

/// The ID of the `nth` comment, from 1, of the review thread `thread`.
fn review_comment_id(thread: &str, nth: usize) -> String {
    format!("PRRC_{thread}-{nth}")
}

/// The bodies of `comments` that `author` posted at or after `since`.
fn bodies_since(comments: &[Comment], author: &Login, since: Timestamp) -> Vec<String> {
    comments
        .iter()
        .filter(|comment| comment.author == *author && comment.created_at >= since)
        .map(|comment| comment.body.clone())
        .collect()
}

/// Which of `comments`, counting from 1, is the latest by `author` among the
/// latest hundred: `None` where none of them is by `author`.
fn latest_by(comments: &[Comment], author: &Login) -> Option<usize> {
    let first = comments.len().saturating_sub(LATEST_COMMENTS);
    comments[first..]
        .iter()
        .rposition(|comment| comment.author == *author)
        .map(|index| first + index + 1)
}

/// How many of an item's latest comments
/// [`Store::latest_linewright_comment`] looks among.
const LATEST_COMMENTS: usize = 100;

/// `comments`, those of the item #`number` at `url`, each with an ID of its
/// own.
fn issue_comments(url: &str, number: Number, comments: &[Comment]) -> Vec<CommentJson> {
    comments
        .iter()
        .enumerate()
        .map(|(i, c)| comment_json(url, comment_id(number, i + 1).0, c))
        .collect()
}

/// The ID of the `nth` comment, counting from 1, of the item #`number`.
fn comment_id(number: Number, nth: usize) -> CommentId {
    CommentId(format!("IC_{}-{nth}", number.0))
}

/// `comment`, on the item at `url`, with the ID `id`.
fn comment_json(url: &str, id: String, comment: &Comment) -> CommentJson {
    CommentJson {
        url: format!("{url}#issuecomment-{id}"),
        id,
        author: comment.author.clone(),
        body: comment.body.clone(),
        created_at: comment.created_at,
    }
}

/// The URL of the local store's repository at `repo`.
fn url(repo: &Path) -> Result<&str> {
    repo.to_str().context("the local store's path is UTF-8")
}

/// How the local store refuses pushes: it lets the next `let_through`
/// through, then refuses each with `output`, what `git push` reports.
#[derive(Clone)]
struct PushRefusal {
    let_through: usize,
    output: String,
}

impl State {
    /// The label `name`, as the repository spells it: GitHub matches label
    /// names regardless of case
    /// (<https://docs.github.com/en/rest/issues/labels#get-a-label>).
    fn label(&self, name: &str) -> Option<String> {
        self.labels
            .keys()
            .find(|label| label.to_lowercase() == name.to_lowercase())
            .cloned()
    }

    /// Creates the label `name`, without a description, unless the
    /// repository has it, as labeling an item with it does
    /// (<https://docs.github.com/en/rest/issues/labels#add-labels-to-an-issue>).
    fn ensure_label(&mut self, name: &str) {
        if self.label(name).is_none() {
            self.labels.insert(name.into(), None);
        }
    }

    /// Holds `items` as GitHub holds them, every one of Linewright's
    /// labels, and the next number above the items'.
    fn seed(&mut self, items: &[TaskItem]) {
        for label in label::ALL {
            self.labels
                .insert(label.name.to_string(), Some(label.description.to_string()));
        }
        for item in items {
            for label in &item.labels {
                self.ensure_label(label);
            }
        }
        for item in items {
            match &item.kind {
                TaskItemKind::Issue(state) => {
                    let record = IssueRecord {
                        issue: Issue {
                            number: item.number,
                            title: item.title.clone(),
                            body: item.body.clone(),
                            author: item.author.clone(),
                            open: *state == IssueState::Open,
                            created_at: item.created_at,
                            updated_at: item.updated_at,
                            labels: item.labels.clone(),
                            assignees: item.assignees.clone(),
                            comments: item.comments.clone(),
                            blocked_by: vec![],
                            sub_issues: vec![],
                            parent: None,
                            events: vec![],
                            filed: None,
                            closed_by: vec![],
                        },
                        issue_type: item.issue_type.clone(),
                        milestone: None,
                        duplicate_of: None,
                        fields: BTreeMap::new(),
                        blocked_by: item.blocked_by.clone(),
                        sub_issues: items
                            .iter()
                            .filter(|child| matches!(child.kind, TaskItemKind::Issue(_)))
                            .filter(|child| child.parent == Some(item.number))
                            .map(|child| Added {
                                number: child.number,
                                by: None,
                            })
                            .collect(),
                        life: match *state {
                            IssueState::Open => Life::opened(),
                            IssueState::Closed { at, reason } => Life::Closed(Closing {
                                at,
                                by: None,
                                merged_by: None,
                                reason,
                            }),
                        },
                    };
                    self.issues.insert(item.number, record);
                }
                TaskItemKind::Pull(TaskPull {
                    base,
                    head,
                    state,
                    checks,
                }) => {
                    let (state, merge) = match state {
                        TaskPullState::Open { draft } => (PullState::Open { draft: *draft }, None),
                        TaskPullState::Closed { at } => (PullState::Closed { at: *at }, None),
                        TaskPullState::Merged { at, merge } => {
                            (PullState::Merged { at: *at }, Some(merge))
                        }
                    };
                    let record = PullRecord {
                        base_ref: base.clone(),
                        updated_at: item.updated_at,
                        state,
                        labels: item.labels.clone(),
                        assignees: item.assignees.clone(),
                        comments: item.comments.clone(),
                        merge: merge.map(|merge| MergeRecord {
                            before: merge.before.to_string(),
                            after: merge.after.to_string(),
                            commits: merge.commits,
                            by: None,
                        }),
                        files: merge.map(|merge| merge.files.clone()).unwrap_or_default(),
                        checks: checks
                            .iter()
                            .map(|checks| {
                                let records = checks
                                    .iter()
                                    .map(|check| CheckRecord {
                                        check: check.clone(),
                                        log: String::new(),
                                    })
                                    .collect();
                                (checks.commit().to_string(), records)
                            })
                            .collect(),
                        seeded_head: checks.as_ref().map(|checks| checks.commit().clone()),
                        transitions: match state {
                            PullState::Closed { at } => vec![Happened::Closed { by: None, at }],
                            PullState::Open { .. } | PullState::Merged { .. } => vec![],
                        },
                        ..PullRecord::new(
                            self,
                            item.number,
                            &item.title,
                            &item.body,
                            item.author.clone(),
                            head,
                            item.created_at,
                        )
                    };
                    self.pulls.insert(item.number, record);
                }
            }
        }
        let highest = items.iter().map(|item| item.number.0).max().unwrap_or(0);
        self.next_number = highest + 1;
    }

    fn take_number(&mut self) -> Number {
        let number = Number(self.next_number);
        self.next_number += 1;
        number
    }

    /// The issue #`number`, written to at `now`, which moves when it was
    /// last updated as GitHub's `updatedAt` moves on every write.
    fn issue_written(&mut self, number: Number, now: Timestamp) -> Result<&mut IssueRecord> {
        self.item_written(number, now)?
            .issue()
            .with_context(|| format!("no issue {number}"))
    }

    /// The item and the index among its comments of the comment whose ID
    /// is `id`, as [`issue_comments`] gives it.
    fn comment_at(&mut self, id: &str) -> Result<(Number, usize)> {
        let (number, index) = id
            .strip_prefix("IC_")
            .and_then(|rest| rest.split_once('-'))
            .and_then(|(number, index)| Some((number.parse().ok()?, index.parse::<usize>().ok()?)))
            .with_context(|| format!("there is no comment `{id}`"))?;
        let count = match self.item_mut(Number(number))? {
            Written::Issue(record) => record.issue.comments.len(),
            Written::Pull(pull) => pull.comments.len(),
        };
        if !(1..=count).contains(&index) {
            bail!("there is no comment `{id}`");
        }
        Ok((Number(number), index - 1))
    }

    /// The issue #`number`, with its time of last update left where it
    /// was.
    fn issue_mut(&mut self, number: Number) -> Result<&mut IssueRecord> {
        self.issues
            .get_mut(&number)
            .with_context(|| format!("no issue {number}"))
    }

    /// The pull request #`number`, written to at `now`, as
    /// [`State::issue_written`].
    fn pull_written(&mut self, number: Number, now: Timestamp) -> Result<&mut PullRecord> {
        self.item_written(number, now)?
            .pull()
            .with_context(|| format!("no pull request {number}"))
    }

    /// The issue or pull request #`number`, written to at `now`, as
    /// [`State::issue_written`].
    fn item_written(&mut self, number: Number, now: Timestamp) -> Result<Written<'_>> {
        let mut item = self.item_mut(number)?;
        item.write(now);
        Ok(item)
    }

    /// The issue or pull request #`number`, written to only once
    /// [`Written::write`] says so.
    fn item_mut(&mut self, number: Number) -> Result<Written<'_>> {
        if let Some(record) = self.issues.get_mut(&number) {
            return Ok(Written::Issue(record));
        }
        self.pulls
            .get_mut(&number)
            .map(Written::Pull)
            .with_context(|| format!("no issue or pull request {number}"))
    }

    /// The comments of the issue or pull request #`number`, oldest first.
    fn comments(&self, number: Number) -> Result<&[Comment]> {
        match (self.issues.get(&number), self.pulls.get(&number)) {
            (Some(record), _) => Ok(&record.issue.comments),
            (None, Some(pull)) => Ok(&pull.comments),
            (None, None) => bail!("no issue or pull request {number}"),
        }
    }

    fn pull(&self, number: Number) -> Result<&PullRecord> {
        self.pulls
            .get(&number)
            .with_context(|| format!("no pull request {number}"))
    }

    fn linked(&self, numbers: &[Number]) -> Vec<Linked> {
        numbers
            .iter()
            .map(|&number| Linked {
                number,
                open: self.issues.get(&number).is_some_and(IssueRecord::is_open),
            })
            .collect()
    }

    /// The address of #`number`, of `kind`, on GitHub.
    fn item_url(&self, kind: ItemKind, number: Number) -> String {
        let path = match kind {
            ItemKind::Issue => "issues",
            ItemKind::PullRequest => "pull",
        };
        format!("https://github.com/{}/{path}/{}", self.repo, number.0)
    }

    /// The issue `record` as [`Store::changes`] reads it.
    fn store_issue(&self, record: &IssueRecord) -> StoreIssue {
        let issue = self.issue_view(record);
        let url = self.item_url(ItemKind::Issue, issue.number);
        let mut timeline = issue
            .events
            .iter()
            .filter_map(|event| match event {
                IssueEvent::Labeled { label, by, at } => Some(Happened::Labeled {
                    label: label.clone(),
                    by: by.clone(),
                    at: *at,
                }),
                IssueEvent::Assignment(Assignment::Assigned {
                    assignee,
                    actor,
                    at,
                }) => Some(Happened::Assigned {
                    assignee: assignee.clone(),
                    by: Some(actor.clone()),
                    at: *at,
                }),
                IssueEvent::Assignment(Assignment::Unassigned { .. })
                | IssueEvent::Unlabeled { .. }
                | IssueEvent::Reopened { .. }
                | IssueEvent::Commented { .. } => None,
            })
            .chain(record.closing().map(|closing| Happened::Closed {
                by: closing.by.clone(),
                at: closing.at,
            }))
            .collect::<Vec<_>>();
        timeline.sort_by_key(Happened::at);
        StoreIssue {
            json: IssueJson {
                number: issue.number,
                url: url.clone(),
                state: if issue.open {
                    json::IssueState::Open
                } else {
                    json::IssueState::Closed
                },
                title: issue.title,
                body: issue.body,
                author: issue.author,
                labels: issue.labels,
                parent: issue.parent.map(|p| p.number),
                comments: issue_comments(&url, issue.number, &issue.comments),
            },
            created_at: issue.created_at,
            updated_at: issue.updated_at,
            openness: record
                .closing()
                .map_or(Openness::Open, |closing| Openness::Closed {
                    at: closing.at,
                }),
            assignees: issue.assignees,
            timeline,
        }
    }

    fn issue_view(&self, record: &IssueRecord) -> Issue {
        let issue = &record.issue;
        Issue {
            open: record.is_open(),
            blocked_by: self.linked(&record.blocked_by),
            sub_issues: record
                .sub_issues
                .iter()
                .map(|Added { number, by }| {
                    let sub_issue = &self.issues[number];
                    SubIssue {
                        number: *number,
                        author: sub_issue.issue.author.clone(),
                        added_by: by.clone(),
                        state: match sub_issue.closing() {
                            None => SubIssueState::Open,
                            Some(closing) => SubIssueState::Closed {
                                at: Some(closing.at),
                            },
                        },
                    }
                })
                .collect(),
            parent: self
                .issues
                .values()
                .find(|r| r.sub_issues.iter().any(|a| a.number == issue.number))
                .map(|r| Parent::new(r.issue.number, self.filed(&r.issue))),
            filed: self.filed(issue),
            closed_by: self
                .pulls
                .values()
                .filter(|p| p.closes(issue.number))
                .map(|p| ClosingPull {
                    number: p.number,
                    author: p.author.clone(),
                    state: p.state,
                    updated_at: p.updated_at,
                    base_ref: p.base_ref.clone(),
                })
                .collect(),
            ..issue.clone()
        }
    }

    /// Among which pull requests a snapshot holds #`record`, as GitHub's
    /// does: a person's while it is open, as [`PullSigns::held`] tells, and
    /// Linewright's while it is open or closes an issue the snapshot holds.
    fn pull_held(&self, record: &PullRecord) -> Option<PullHeld> {
        let events = record.events();
        let held = record.signs(&events).held(&self.linewright)?;
        let closes_held = || {
            self.issues.iter().any(|(&number, issue)| {
                record.closes(number) && holds(&self.issue_view(issue), &self.linewright)
            })
        };
        (record.is_open() || (held == PullHeld::Linewrights && closes_held())).then_some(held)
    }

    /// The issue as the snapshot holds it among its closed items: `None`
    /// when it is open.
    fn closed_issue(&self, record: &IssueRecord) -> Option<ClosedItem> {
        Some(ClosedItem::of_issue(
            &self.issue_view(record),
            record.issue_closing()?,
        ))
    }

    fn spec_change_issues_of(&self, spec_change: Number) -> Vec<Number> {
        self.issues
            .values()
            .map(|record| &record.issue)
            .filter(|issue| self.filed(issue).and_then(Filed::spec_change) == Some(spec_change))
            .map(|issue| issue.number)
            .collect()
    }

    /// #`number` as GitHub's REST API gives it, as far as the store
    /// records it: a pull request with its head from `heads`, by its
    /// number, and GitHub's answers about the checks on that head.
    fn recorded_item(
        &self,
        number: Number,
        heads: &BTreeMap<Number, git::CommitId>,
    ) -> Result<RecordedItem> {
        let path = |resource: Resource| resource.path(number);
        let mut resources = BTreeMap::new();
        let comments = match self.issues.get(&number) {
            Some(record) => {
                resources.insert(path(Resource::Issue), self.issue_resource(record));
                if let Some(parent) = self.parent_of(number) {
                    resources.insert(path(Resource::Parent), self.issue_resource(parent));
                }
                let blockers = record
                    .blocked_by
                    .iter()
                    .filter_map(|blocker| self.issues.get(blocker))
                    .map(|blocker| self.issue_resource(blocker))
                    .collect();
                resources.insert(path(Resource::BlockedBy), Value::Array(blockers));
                &record.issue.comments
            }
            None => {
                let record = self.pull(number)?;
                resources.insert(path(Resource::Issue), self.pull_issue_resource(record));
                resources.insert(path(Resource::BlockedBy), Value::Array(vec![]));
                let mut pull = self.pull_resource(record);
                if let Some(head) = heads.get(&number) {
                    pull["head"]["sha"] = json!(head);
                    let records = record
                        .checks
                        .get(head.as_str())
                        .map_or(&[][..], Vec::as_slice);
                    resources.extend(check_resources(head, records));
                }
                resources.insert(path(Resource::Pull), pull);
                &record.comments
            }
        };
        let comments = comments.iter().map(comment_resource).collect();
        resources.insert(path(Resource::Comments), Value::Array(comments));
        Ok(RecordedItem { number, resources })
    }

    fn parent_of(&self, number: Number) -> Option<&IssueRecord> {
        self.issues
            .values()
            .find(|r| r.sub_issues.iter().any(|a| a.number == number))
    }

    fn api_url(&self, path: &str) -> String {
        format!("https://api.github.com/repos/{}/{path}", self.repo)
    }

    /// <https://docs.github.com/en/rest/issues/issues#get-an-issue>
    fn issue_resource(&self, record: &IssueRecord) -> Value {
        let issue = &record.issue;
        let completed = record
            .sub_issues
            .iter()
            .filter(|added| !self.issues[&added.number].is_open())
            .count();
        let total = record.sub_issues.len();
        let blocking: Vec<&IssueRecord> = self
            .issues
            .values()
            .filter(|other| other.blocked_by.contains(&issue.number))
            .collect();
        let open_blockers = record
            .blocked_by
            .iter()
            .filter(|b| self.issues.get(b).is_some_and(IssueRecord::is_open))
            .count();
        let mut resource = self.item_fields(&record.shared());
        resource.extend([
            (
                "state_reason".into(),
                json!(record.closing().map(|closing| state_reason(closing.reason))),
            ),
            (
                "type".into(),
                json!(record.issue_type.as_ref().map(|name| json!({"name": name}))),
            ),
            (
                "parent_issue_url".into(),
                json!(
                    self.parent_of(issue.number)
                        .map(|parent| { self.api_url(&Resource::Issue.path(parent.issue.number)) })
                ),
            ),
            (
                "sub_issues_summary".into(),
                json!({
                    "total": total,
                    "completed": completed,
                    "percent_completed": (completed * 100).checked_div(total).unwrap_or(0),
                }),
            ),
            (
                "issue_dependencies_summary".into(),
                json!({
                    "blocked_by": open_blockers,
                    "total_blocked_by": record.blocked_by.len(),
                    "blocking": blocking.iter().filter(|other| other.is_open()).count(),
                    "total_blocking": blocking.len(),
                }),
            ),
        ]);
        Value::Object(resource)
    }

    /// A pull request as the issues API gives it
    /// (<https://docs.github.com/en/rest/issues/issues#get-an-issue>).
    fn pull_issue_resource(&self, record: &PullRecord) -> Value {
        let mut resource = self.item_fields(&record.shared(Resource::Issue));
        resource.insert(
            "pull_request".into(),
            json!({
                "url": self.api_url(&Resource::Pull.path(record.number)),
                "merged_at": pull_merged_at(record.state).map(github_time),
            }),
        );
        Value::Object(resource)
    }

    /// <https://docs.github.com/en/rest/pulls/pulls#get-a-pull-request>
    fn pull_resource(&self, record: &PullRecord) -> Value {
        let mut resource = self.item_fields(&record.shared(Resource::Pull));
        resource.extend([
            (
                "draft".into(),
                json!(matches!(record.state, PullState::Open { draft: true })),
            ),
            (
                "merged".into(),
                json!(pull_merged_at(record.state).is_some()),
            ),
            (
                "merged_at".into(),
                json!(pull_merged_at(record.state).map(github_time)),
            ),
            (
                "requested_reviewers".into(),
                json!(
                    record
                        .requested_reviewers
                        .iter()
                        .map(user)
                        .collect::<Vec<_>>()
                ),
            ),
            (
                "merge_commit_sha".into(),
                json!(record.merge.as_ref().map(|merge| &merge.after)),
            ),
            ("head".into(), json!({"ref": record.head_ref})),
            ("base".into(), json!({"ref": record.base_ref})),
        ]);
        if let Some(merge) = &record.merge {
            resource.insert("commits".into(), json!(merge.commits));
        }
        Value::Object(resource)
    }

    /// The fields an issue's and a pull request's resources share.
    fn item_fields(&self, item: &Shared<'_>) -> serde_json::Map<String, Value> {
        let labels: Vec<Value> = item
            .labels
            .iter()
            .map(|name| json!({"name": name}))
            .collect();
        let assignees: Vec<Value> = item.assignees.iter().map(user).collect();
        [
            ("url", json!(self.api_url(&item.path))),
            ("number", json!(item.number.0)),
            ("title", json!(item.title)),
            ("body", json!(item.body)),
            ("user", user(item.author)),
            ("labels", json!(labels)),
            ("state", json!(if item.open { "open" } else { "closed" })),
            ("assignees", json!(assignees)),
            ("comments", json!(item.comments)),
            ("created_at", json!(github_time(item.created_at))),
            ("updated_at", json!(github_time(item.updated_at))),
            ("closed_at", json!(item.closed_at.map(github_time))),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect()
    }

    fn filed(&self, issue: &Issue) -> Option<Filed> {
        Filed::read(&issue.author, &issue.title, &issue.body, &self.linewright)
    }

    /// `by` adds #`child` to #`parent`'s sub-issues, which moves neither
    /// issue's time of last update.
    fn add_sub_issue(&mut self, parent: Number, child: Number, by: Login) -> Result<()> {
        self.issue_mut(child)?;
        let added = Added {
            number: child,
            by: Some(by),
        };
        let sub_issues = &mut self.issue_mut(parent)?.sub_issues;
        if !sub_issues.iter().any(|sub| sub.number == child) {
            sub_issues.push(added);
        }
        Ok(())
    }

    fn add_label(&mut self, number: Number, label: &str, by: &Login, now: Timestamp) -> Result<()> {
        match self.item_mut(number)? {
            Written::Issue(record) if !record.issue.has_label(label) => {
                let issue = &mut record.issue;
                issue.updated_at = now;
                issue.labels.push(label.into());
                issue.events.push(IssueEvent::Labeled {
                    label: label.into(),
                    by: Some(by.clone()),
                    at: now,
                });
            }
            Written::Pull(pull) if !pull.has_label(label) => {
                pull.updated_at = now;
                pull.labels.push(label.into());
                pull.labelings.push(Labeling {
                    label: label.into(),
                    by: Some(by.clone()),
                    at: now,
                });
            }
            Written::Issue(_) | Written::Pull(_) => {}
        }
        Ok(())
    }

    fn remove_label(&mut self, number: Number, label: &str, now: Timestamp) -> Result<()> {
        match self.item_mut(number)? {
            Written::Issue(record) if record.issue.has_label(label) => {
                let issue = &mut record.issue;
                issue.updated_at = now;
                issue.labels.retain(|l| l != label);
                issue.events.push(IssueEvent::Unlabeled {
                    label: label.into(),
                    at: now,
                });
            }
            Written::Pull(pull) if pull.has_label(label) => {
                pull.updated_at = now;
                pull.labels.retain(|l| l != label);
            }
            Written::Issue(_) | Written::Pull(_) => {}
        }
        Ok(())
    }

    fn assign(
        &mut self,
        number: Number,
        login: &Login,
        actor: &Login,
        now: Timestamp,
    ) -> Result<()> {
        let assigned = Assignment::Assigned {
            assignee: login.clone(),
            actor: actor.clone(),
            at: now,
        };
        self.change_assignees(number, assigned, now)
    }

    fn unassign(
        &mut self,
        number: Number,
        login: &Login,
        actor: &Login,
        now: Timestamp,
    ) -> Result<()> {
        let unassigned = Assignment::Unassigned {
            assignee: login.clone(),
            actor: actor.clone(),
            at: now,
        };
        self.change_assignees(number, unassigned, now)
    }

    /// Records `change` on the issue or pull request #`number` at `now`,
    /// unless it changes nothing.
    fn change_assignees(
        &mut self,
        number: Number,
        change: Assignment,
        now: Timestamp,
    ) -> Result<()> {
        let mut item = self.item_mut(number)?;
        let changed = match &mut item {
            Written::Issue(record) => changed(&mut record.issue.assignees, &change),
            Written::Pull(pull) => changed(&mut pull.assignees, &change),
        };
        if !changed {
            return Ok(());
        }
        item.write(now);
        match item {
            Written::Issue(record) => record.issue.events.push(IssueEvent::Assignment(change)),
            Written::Pull(pull) => pull.assignments.push(change),
        }
        Ok(())
    }
}

/// An issue's or a pull request's record, to write to.
enum Written<'a> {
    Issue(&'a mut IssueRecord),
    Pull(&'a mut PullRecord),
}

impl<'a> Written<'a> {
    /// Moves when it was last updated to `now`, as a write does.
    fn write(&mut self, now: Timestamp) {
        match self {
            Written::Issue(record) => record.issue.updated_at = now,
            Written::Pull(pull) => pull.updated_at = now,
        }
    }

    fn issue(self) -> Option<&'a mut IssueRecord> {
        match self {
            Written::Issue(record) => Some(record),
            Written::Pull(_) => None,
        }
    }

    fn pull(self) -> Option<&'a mut PullRecord> {
        match self {
            Written::Pull(pull) => Some(pull),
            Written::Issue(_) => None,
        }
    }
}

/// Applies `change` to `assignees`, returning whether it changed them.
fn changed(assignees: &mut Vec<Login>, change: &Assignment) -> bool {
    let assignee = change.assignee();
    let assigned = assignees.contains(assignee);
    match change {
        Assignment::Assigned { .. } if !assigned => assignees.push(assignee.clone()),
        Assignment::Unassigned { .. } if assigned => assignees.retain(|a| a != assignee),
        Assignment::Assigned { .. } | Assignment::Unassigned { .. } => return false,
    }
    true
}

/// What an issue's and a pull request's resources share, for
/// [`State::item_fields`].
struct Shared<'a> {
    path: String,
    number: Number,
    title: &'a str,
    body: &'a str,
    author: &'a Login,
    labels: &'a [String],
    assignees: &'a [Login],
    comments: usize,
    open: bool,
    created_at: Timestamp,
    updated_at: Timestamp,
    closed_at: Option<Timestamp>,
}

/// A time as GitHub's REST API writes it, to the second.
fn github_time(at: Timestamp) -> String {
    at.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn user(login: &Login) -> Value {
    json!({"login": login.as_str()})
}

fn state_reason(reason: IssueCloseReason) -> &'static str {
    match reason {
        IssueCloseReason::Completed => "completed",
        IssueCloseReason::NotPlanned => "not_planned",
        IssueCloseReason::Duplicate => "duplicate",
    }
}

/// <https://docs.github.com/en/rest/issues/comments#get-an-issue-comment>
fn comment_resource(comment: &Comment) -> Value {
    json!({
        "body": comment.body,
        "user": user(&comment.author),
        "created_at": github_time(comment.created_at),
        "updated_at": github_time(comment.created_at),
    })
}

fn pull_merged_at(state: PullState) -> Option<Timestamp> {
    match state {
        PullState::Merged { at } => Some(at),
        PullState::Open { .. } | PullState::Closed { .. } => None,
    }
}

fn pull_closed_at(state: PullState) -> Option<Timestamp> {
    match state {
        PullState::Merged { at } | PullState::Closed { at } => Some(at),
        PullState::Open { .. } => None,
    }
}

impl IssueRecord {
    /// What its resource shares with a pull request's.
    fn shared(&self) -> Shared<'_> {
        let issue = &self.issue;
        Shared {
            path: Resource::Issue.path(issue.number),
            number: issue.number,
            title: &issue.title,
            body: &issue.body,
            author: &issue.author,
            labels: &issue.labels,
            assignees: &issue.assignees,
            comments: issue.comments.len(),
            open: self.is_open(),
            created_at: issue.created_at,
            updated_at: issue.updated_at,
            closed_at: self.closing().map(|closing| closing.at),
        }
    }

    fn is_open(&self) -> bool {
        self.closing().is_none()
    }

    fn reopen(&mut self, at: Timestamp) {
        self.life = Life::opened();
        self.issue.events.push(IssueEvent::Reopened { at });
    }

    fn close(
        &mut self,
        at: Timestamp,
        by: Option<Login>,
        merged_by: Option<Number>,
        reason: IssueCloseReason,
    ) {
        self.life = Life::Closed(Closing {
            at,
            by,
            merged_by,
            reason,
        });
    }
}

impl PullRecord {
    /// The checks on `commit` that it records: none where it records none.
    fn checks_on(&self, commit: &git::CommitId) -> Result<CommitChecks> {
        let records = self
            .checks
            .get(commit.as_str())
            .map_or(&[][..], Vec::as_slice);
        CommitChecks::read(commit.clone(), &check_answers(records)).map_err(anyhow::Error::msg)
    }

    /// Takes in `review`, posted on `head`, with a thread opened by each of
    /// `comments`, a path and a body.
    fn reviewed(
        &mut self,
        review: Review,
        head: String,
        comments: impl Iterator<Item = (String, String)>,
    ) {
        let mut texts = Vec::new();
        for (path, body) in comments {
            texts.push(body.clone());
            let id = format!("T{}-{}", self.number.0, self.threads.len() + 1);
            self.threads.push(Thread {
                id,
                path,
                resolved: false,
                comments: vec![Comment {
                    author: review.author.clone(),
                    body,
                    created_at: review.submitted_at,
                }],
            });
        }
        self.reviews.push(review);
        self.reviewed.push(Reviewed {
            head,
            comments: texts,
        });
    }

    /// Takes in `author`'s reply of `body` in the thread `thread`, at `at`
    /// on `head`: as GitHub does, a review of its own in the state
    /// `commented`, with an empty body, holding the reply
    /// (<https://docs.github.com/en/rest/pulls/comments#create-a-reply-for-a-review-comment>,
    /// whose answer gives the reply's `pull_request_review_id`). `None` where
    /// it has no such thread.
    fn replied(
        &mut self,
        thread: &str,
        author: Login,
        body: &str,
        head: String,
        at: Timestamp,
    ) -> Option<()> {
        let thread = self.threads.iter_mut().find(|t| t.id == thread)?;
        thread.comments.push(Comment {
            author: author.clone(),
            body: body.into(),
            created_at: at,
        });
        self.reviews.push(Review {
            author,
            state: ReviewState::Commented,
            body: String::new(),
            submitted_at: at,
        });
        self.reviewed.push(Reviewed {
            head,
            comments: vec![body.into()],
        });
        Some(())
    }

    /// What its resource at `resource` shares with an issue's.
    fn shared(&self, resource: Resource) -> Shared<'_> {
        Shared {
            path: resource.path(self.number),
            number: self.number,
            title: &self.title,
            body: &self.body,
            author: &self.author,
            labels: &self.labels,
            assignees: &self.assignees,
            comments: self.comments.len(),
            open: self.is_open(),
            created_at: self.created_at,
            updated_at: self.updated_at,
            closed_at: pull_closed_at(self.state),
        }
    }

    /// What tells whether Linewright worked it, or it asks for its work,
    /// with `events` its [`PullRecord::events`].
    fn signs<'a>(&'a self, events: &'a [IssueEvent]) -> PullSigns<'a> {
        PullSigns {
            author: &self.author,
            assignees: &self.assignees,
            events,
        }
    }

    fn is_open(&self) -> bool {
        matches!(self.state, PullState::Open { .. })
    }

    /// As GitHub decides it: none unless the rules require a review, then
    /// changes requested in a reviewer's latest review, else an approval,
    /// else a review required.
    fn review_decision(&self) -> Option<ReviewDecision> {
        if !self.review_ruled {
            return None;
        }
        let mut latest: BTreeMap<&Login, ReviewState> = BTreeMap::new();
        for review in &self.reviews {
            match review.state {
                ReviewState::Commented => {}
                ReviewState::Dismissed => {
                    latest.remove(&review.author);
                }
                state @ (ReviewState::Approved | ReviewState::ChangesRequested) => {
                    latest.insert(&review.author, state);
                }
            }
        }
        let any = |held: ReviewState| latest.values().any(|state| *state == held);
        Some(if any(ReviewState::ChangesRequested) {
            ReviewDecision::ChangesRequested
        } else if any(ReviewState::Approved) {
            ReviewDecision::Approved
        } else {
            ReviewDecision::ReviewRequired
        })
    }

    fn has_label(&self, label: &str) -> bool {
        self.labels.iter().any(|l| l == label)
    }

    fn closes(&self, number: Number) -> bool {
        closing_references(&self.body).contains(&number)
    }

    /// Its labelings, assignments and comments, oldest first.
    fn events(&self) -> Vec<IssueEvent> {
        pull_events(&self.labelings, &self.assignments, &self.comments)
    }

    /// The pull request as the snapshot holds it among the merged ones:
    /// `None` unless it merged into `default_branch`.
    fn merged(&self, default_branch: &str) -> Option<MergedPull> {
        let PullState::Merged { at } = self.state else {
            return None;
        };
        if self.base_ref != default_branch {
            return None;
        }
        Some(MergedPull {
            number: self.number,
            title: self.title.clone(),
            body: self.body.clone(),
            author: self.author.clone(),
            merged_at: at,
            undone_closes: self.undone_closes(),
            updated_at: self.updated_at,
            base_ref: self.base_ref.clone(),
            labels: self.labels.clone(),
            closes: closing_references(&self.body),
            files: self.files.clone(),
            assignees: self.assignees.clone(),
            events: self.events(),
            review_requests: self.requested_reviewers.clone(),
            reviewers: self.reviewers(),
        })
    }

    fn undone_closes(&self) -> UndoneCloses {
        let changes = self
            .transitions
            .iter()
            .filter_map(|happened| match happened {
                Happened::Closed { at, .. } => Some(OpenChange::Closed { at: *at }),
                Happened::Reopened { at, .. } => Some(OpenChange::Reopened { at: *at }),
                Happened::Labeled { .. }
                | Happened::Assigned { .. }
                | Happened::ReadyForReview { .. }
                | Happened::ReviewRequested { .. }
                | Happened::Enqueued { .. }
                | Happened::Dequeued { .. }
                | Happened::HeadPushed { .. } => None,
            });
        UndoneCloses::of(changes, self.state)
    }

    /// The authors of its reviews, each once, by login.
    fn reviewers(&self) -> Vec<Login> {
        let reviewers: BTreeSet<&Login> = self.reviews.iter().map(|r| &r.author).collect();
        reviewers.into_iter().cloned().collect()
    }

    /// A pull request into `state`'s default branch.
    fn new(
        state: &State,
        number: Number,
        title: &str,
        body: &str,
        author: Login,
        head_ref: &str,
        now: Timestamp,
    ) -> PullRecord {
        PullRecord {
            number,
            title: title.into(),
            body: body.into(),
            author,
            created_at: now,
            updated_at: now,
            base_ref: state.default_branch.clone(),
            head_ref: head_ref.into(),
            state: PullState::Open { draft: true },
            labels: vec![],
            labelings: vec![],
            assignees: vec![],
            assignments: vec![],
            pushes: vec![],
            comments: vec![],
            reviews: vec![],
            reviewed: vec![],
            threads: vec![],
            requested_reviewers: vec![],
            requested_teams: vec![],
            review_ruled: false,
            blocked: None,
            merge_state_pending: false,
            refused: None,
            checks: BTreeMap::new(),
            seeded_head: None,
            unfinished: BTreeMap::new(),
            merge: None,
            files: vec![],
            transitions: vec![],
        }
    }
}

/// GitHub failing a request, as the store stands in for it, saying `reason`.
fn github_failing(reason: &str) -> anyhow::Error {
    RequestFailed::github(reason).into()
}

#[async_trait]
impl Store for LocalStore {
    async fn check_reads(&self, token: &str) -> Result<()> {
        self.requested();
        if self.state().unreadable_by.iter().any(|t| t == token) {
            bail!("the token cannot read the repository: it needs read access to it");
        }
        Ok(())
    }

    /// GitHub's answers to an account that can push but is not an admin,
    /// cut to the fields Linewright reads.
    async fn record_properties(&self) -> Result<RecordedProperties> {
        self.requested();
        let state = self.state();
        let login = state.linewright.as_str();
        let issue_types = state.issue_types.as_ref().map(|types| {
            let nodes: Vec<Value> = types
                .iter()
                .map(|name| json!({"name": name, "isEnabled": true}))
                .collect();
            json!({"nodes": nodes})
        });
        let methods = &state.allowed_merge_methods;
        let rules = if state.linear_history {
            json!([{"type": "required_linear_history"}])
        } else {
            json!([])
        };
        Ok([
            (
                Property::Repository,
                json!({
                    "name": state.repo.name(),
                    "full_name": state.repo.to_string(),
                    "owner": {"login": state.repo.owner()},
                    "default_branch": state.default_branch,
                    "permissions": {
                        "admin": false, "maintain": false, "push": true, "triage": true,
                        "pull": true,
                    },
                }),
            ),
            (
                Property::Account,
                json!({"login": login, "id": history::user_id(login), "type": "User"}),
            ),
            (
                Property::IssueTypesAndMergeMethods,
                json!({"repository": {
                    "issueTypes": issue_types,
                    "mergeCommitAllowed": methods.contains(MergeMethod::Merge),
                    "squashMergeAllowed": methods.contains(MergeMethod::Squash),
                    "rebaseMergeAllowed": methods.contains(MergeMethod::Rebase),
                }}),
            ),
            (Property::Rules, rules),
            (Property::Protection, Value::Null),
        ]
        .into_iter()
        .collect())
    }

    async fn labels(&self) -> Result<Vec<label::RepoLabel>> {
        self.requested();
        Ok(self
            .state()
            .labels
            .iter()
            .map(|(name, description)| label::RepoLabel {
                name: name.clone(),
                description: description.clone(),
            })
            .collect())
    }

    /// GitHub refuses a label whose name another has, regardless of case
    /// (<https://docs.github.com/en/rest/issues/labels#create-a-label>).
    async fn create_label(&self, label: &label::Label) -> Result<()> {
        self.requested();
        let mut state = self.state();
        if let Some(taken) = state.label(label.name) {
            bail!("the repository has the label {taken}");
        }
        state
            .labels
            .insert(label.name.to_string(), Some(label.description.to_string()));
        Ok(())
    }

    async fn describe_label(&self, name: &str, description: &str) -> Result<()> {
        self.requested();
        let mut state = self.state();
        let spelled = state
            .label(name)
            .with_context(|| format!("no label {name}"))?;
        state.labels.insert(spelled, Some(description.to_string()));
        Ok(())
    }

    async fn label_exists(&self, name: &str) -> Result<bool> {
        self.requested();
        Ok(self.state().label(name).is_some())
    }

    async fn changes(&self, since: Option<Cursor>, watched: &Watched) -> Result<Changes> {
        self.requested();
        self.readable()?;
        let (issues, pulls, attempts, pushes) = {
            let mut state = self.state();
            if since.is_some() {
                state.reads.pushes += usize::from(watched.reads.pushes != PushReads::Skipped);
                state.reads.attempts += usize::from(watched.reads.attempts);
            }
            let changed = |updated_at: Timestamp| since.is_some_and(|since| updated_at >= since.0);
            let issues: Vec<Number> = state
                .issues
                .values()
                .filter(|r| changed(r.issue.updated_at))
                .map(|r| r.issue.number)
                .collect();
            let pulls: Vec<Number> = state
                .pulls
                .values()
                .filter(|p| {
                    let open = matches!(p.state, PullState::Open { .. });
                    changed(p.updated_at)
                        || watched.pulls.contains(&p.number)
                        || open && p.author == state.linewright
                })
                .map(|p| p.number)
                .collect();
            let attempts = state
                .attempts
                .values()
                .filter(|a| watched.reads.attempts && changed(a.completed_at))
                .cloned()
                .collect();
            let pushes: Vec<BranchPush> = state
                .branch_pushes
                .iter()
                .filter(|push| watched.reads.pushes == PushReads::Compared && changed(push.at))
                .cloned()
                .collect();
            (issues, pulls, attempts, pushes)
        };
        let mut read_pushes = vec![];
        for push in pushes {
            let compared = if watched.pushes.contains(&push.id) {
                Compared::Known
            } else {
                self.compare(push.id.before.as_deref(), &push.id.after)
                    .await
            };
            read_pushes.push(push.read(compared));
        }
        let mut items = vec![];
        for number in issues {
            self.read_item()?;
            let state = self.state();
            items.push(ItemRead::Issue(Box::new(
                state.store_issue(&state.issues[&number]),
            )));
        }
        for number in pulls {
            self.read_item()?;
            items.push(ItemRead::Pull(Box::new(self.store_pull(number).await?)));
        }
        Ok(Changes {
            items,
            pushes: read_pushes,
            suites: vec![],
            statuses: vec![],
            attempts,
            head_checks: vec![],
        })
    }

    async fn open_heads(&self) -> Result<BTreeMap<Number, String>> {
        self.requested();
        self.readable()?;
        self.state().reads.open_heads += 1;
        let open_refs: Vec<(Number, String)> = self
            .state()
            .pulls
            .iter()
            .filter(|(_, pull)| matches!(pull.state, PullState::Open { .. }))
            .map(|(number, pull)| (*number, pull.head_ref.clone()))
            .collect();
        let mut heads = BTreeMap::new();
        for (number, head_ref) in open_refs {
            if let Ok(head) = self.rev(&head_ref).await {
                heads.insert(number, head);
            }
        }
        Ok(heads)
    }

    async fn commits_ci(&self, commits: &BTreeSet<String>) -> Result<Vec<CommitCi>> {
        self.requested();
        self.readable()?;
        self.state().reads.commits_ci += 1;
        let mut held = vec![];
        for commit in commits {
            if self.rev(&format!("{commit}^{{commit}}")).await.is_ok() {
                held.push(commit);
            }
        }
        let mut state = self.state();
        state
            .ci_read
            .extend(held.iter().map(|commit| (*commit).clone()));
        Ok(held
            .into_iter()
            .map(|commit| CommitCi {
                commit: commit.clone(),
                suites: state
                    .suites
                    .values()
                    .filter(|suite| suite.commit == *commit)
                    .cloned()
                    .collect(),
                statuses: state
                    .commit_statuses
                    .values()
                    .filter(|status| status.commit == *commit)
                    .cloned()
                    .collect(),
                running: state.ci_running.contains(commit),
            })
            .collect())
    }

    async fn open_pulls(&self) -> Result<Vec<ItemRead>> {
        self.requested();
        self.readable()?;
        let open: Vec<Number> = self
            .state()
            .pulls
            .values()
            .filter(|pull| matches!(pull.state, PullState::Open { .. }))
            .map(|pull| pull.number)
            .collect();
        let mut read = vec![];
        for number in open {
            self.read_item()?;
            read.push(ItemRead::Pull(Box::new(self.store_pull(number).await?)));
        }
        Ok(read)
    }

    async fn compare_push(&self, before: Option<&str>, after: &str) -> Result<Compared> {
        self.requested();
        self.readable()?;
        Ok(self.compare(before, after).await)
    }

    async fn item(&self, number: Number) -> Result<Option<ItemRead>> {
        self.requested();
        self.read_item()?;
        let is_pull = {
            let state = self.state();
            if let Some(record) = state.issues.get(&number) {
                return Ok(Some(ItemRead::Issue(Box::new(state.store_issue(record)))));
            }
            state.pulls.contains_key(&number)
        };
        if !is_pull {
            return Ok(None);
        }
        Ok(Some(ItemRead::Pull(Box::new(
            self.store_pull(number).await?,
        ))))
    }

    async fn issue(&self, number: Number) -> Result<IssueRead> {
        self.requested();
        self.read_item()?;
        let (issue, pulls) = {
            let state = self.state();
            let Some(record) = state.issues.get(&number) else {
                return Ok(IssueRead::Gone);
            };
            if let Some(closed) = state.closed_issue(record) {
                return Ok(IssueRead::Closed(Box::new(closed)));
            }
            let issue = state.issue_view(record);
            let linewright = &state.linewright;
            let pulls: Vec<Number> = state
                .pulls
                .values()
                .filter(|p| &p.author == linewright && p.closes(number))
                .map(|p| p.number)
                .collect();
            (issue, pulls)
        };
        let mut views = vec![];
        for pr in pulls {
            views.push(self.pull_view(pr).await?);
        }
        Ok(IssueRead::Held {
            issue: Box::new(issue),
            pulls: views,
        })
    }

    async fn pull(&self, number: Number) -> Result<Pull> {
        self.requested();
        self.pull_readable()?;
        self.pull_view(number).await
    }

    async fn head_checks(&self, number: Number) -> Result<ChecksRead> {
        self.requested();
        self.state().reads.head_checks += 1;
        self.pull_readable()?;
        let head = self.branch_head(number).await?;
        let state = self.state();
        let record = state.pull(number)?;
        let checks = record.checks_on(&head)?;
        let unfinished = record
            .unfinished
            .get(head.as_str())
            .cloned()
            .unwrap_or_default();
        Ok(ChecksRead {
            checks,
            required: state.required_checks.clone(),
            unfinished,
        })
    }

    async fn job_log_excerpt(&self, job: JobId) -> Result<Option<String>> {
        self.requested();
        self.pull_readable()?;
        let state = self.state();
        let log = state
            .pulls
            .values()
            .flat_map(|pull| pull.checks.values().flatten())
            .find(|record| record.check.job() == Some(job))
            .map(|record| linewright_core::checks::job_log_excerpt(&record.log));
        Ok(log)
    }

    async fn commit_check_answers(&self, commit: &git::CommitId) -> Result<CheckAnswers> {
        self.requested();
        self.pull_readable()?;
        let state = self.state();
        let records = state
            .pulls
            .values()
            .find_map(|pull| pull.checks.get(commit.as_str()));
        Ok(check_answers(records.map_or(&[][..], Vec::as_slice)))
    }

    async fn any_item(&self, number: Number) -> Result<Option<AnyItem>> {
        self.requested();
        self.state().any_items_read.push(number);
        let _in_flight = ItemInFlight::begin(self).await;
        if let Some(reason) = &self.state().any_items_unreadable {
            return Err(github_failing(reason));
        }
        self.read_item()?;
        {
            let state = self.state();
            if let Some(record) = state.issues.get(&number) {
                if let Some(closing) = record.issue_closing() {
                    return Ok(Some(AnyItem::ClosedIssue {
                        issue: Box::new(state.issue_view(record)),
                        closing,
                    }));
                }
                return Ok(Some(AnyItem::issue(
                    state.issue_view(record),
                    &state.linewright,
                )));
            }
            let Some(record) = state.pulls.get(&number) else {
                return Ok(None);
            };
            if let Some(merged) = record.merged(&state.default_branch) {
                return Ok(Some(AnyItem::Merged {
                    pull: Box::new(merged),
                    spec_change_issues: state.spec_change_issues_of(number),
                }));
            }
        }
        Ok(Some(AnyItem::Pull(Box::new(self.pull_view(number).await?))))
    }

    async fn linewright_pull(&self, number: Number) -> Result<Option<Pull>> {
        self.requested();
        self.read_item()?;
        let held = {
            let state = self.state();
            let Some(record) = state.pulls.get(&number) else {
                return Ok(None);
            };
            state.pull_held(record) == Some(PullHeld::Linewrights)
        };
        if !held {
            return Ok(None);
        }
        Ok(Some(self.pull_view(number).await?))
    }

    async fn peoples_pull(&self, number: Number) -> Result<PeoplesPullRead> {
        self.requested();
        self.read_item()?;
        let (closes, peoples) = {
            let state = self.state();
            let Some(record) = state.pulls.get(&number).filter(|p| p.is_open()) else {
                return Ok(PeoplesPullRead::default());
            };
            let peoples = state.pull_held(record) == Some(PullHeld::Peoples);
            (closing_references(&record.body), peoples)
        };
        let pull = if peoples {
            Some(self.pull_view(number).await?)
        } else {
            None
        };
        Ok(PeoplesPullRead { closes, pull })
    }

    async fn merged_pull(&self, number: Number, windows: Windows) -> Result<Option<MergedPull>> {
        self.requested();
        self.read_item()?;
        let state = self.state();
        let Some(record) = state.pulls.get(&number) else {
            return Ok(None);
        };
        Ok(record
            .merged(&state.default_branch)
            .filter(|merged| windows.holds_merged(merged.merged_at, merged.updated_at)))
    }

    async fn diff(&self, pr: Number, paths: &[String]) -> Result<String> {
        self.requested();
        if paths.is_empty() {
            return Ok(String::new());
        }
        let (merge, head_ref, default_branch) = {
            let state = self.state();
            let default_branch = state.default_branch.clone();
            let record = state.pull(pr)?;
            (
                record.merge.clone(),
                record.head_ref.clone(),
                default_branch,
            )
        };
        let range = match merge {
            Some(MergeRecord { before, after, .. }) => format!("{before}..{after}"),
            None => format!("{default_branch}...{head_ref}"),
        };
        let mut args = vec!["diff".to_string(), range, "--".into()];
        args.extend(paths.iter().cloned());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        git::git(&self.repository(), &args).await
    }

    async fn completed_attempts(
        &self,
        created_since: Timestamp,
        known: &BTreeSet<AttemptId>,
    ) -> Result<Vec<CompletedAttempt>> {
        self.requested();
        self.readable()?;
        let mut state = self.state();
        state.reads.attempts += 1;
        Ok(state
            .attempts
            .values()
            .filter(|attempt| attempt.run_created_at >= hour_of(created_since))
            .filter(|attempt| !known.contains(&attempt.id))
            .cloned()
            .collect())
    }

    async fn read_file(&self, branch: &str, path: &str) -> Result<Option<String>> {
        self.requested();
        let object = format!("{branch}:{path}");
        let repository = self.repository();
        match git::object(&repository, &object).await? {
            None => Ok(None),
            Some((kind, contents)) if kind == "blob" => {
                Ok(Some(String::from_utf8_lossy(&contents).into_owned()))
            }
            Some(_) => git::git(&repository, &["show", &object]).await.map(Some),
        }
    }

    async fn read_files(&self, branch: &str, paths: &[String]) -> Result<BTreeMap<String, Blob>> {
        self.requested();
        self.readable()?;
        let mut read = BTreeMap::new();
        if paths.is_empty() {
            return Ok(read);
        }
        let repository = self.repository();
        let mut args = vec!["ls-tree", "-r", "-z", branch, "--"];
        args.extend(paths.iter().map(String::as_str));
        // Each entry is `<mode> <type> <object>\t<name>`
        // (<https://git-scm.com/docs/git-ls-tree#_output_format>).
        let listing = git::git(&repository, &args).await?;
        for line in listing.split('\0') {
            let Some((meta, path)) = line.split_once('\t') else {
                continue;
            };
            let mut meta = meta.split(' ');
            let (Some("blob"), Some(object)) = (meta.nth(1), meta.next()) else {
                continue;
            };
            if paths.iter().any(|asked| asked == path) {
                let bytes = git::git_bytes(&repository, &["cat-file", "blob", object]).await?;
                read.insert(path.to_string(), Blob::as_github_reads(bytes));
            }
        }
        Ok(read)
    }

    async fn list_files(&self, branch: &str, dir: &str) -> Result<Vec<String>> {
        self.requested();
        self.readable()?;
        if let Some(reason) = self.state().unlistable.get(dir) {
            return Err(github_failing(reason));
        }
        let repository = self.repository();
        // Each entry is `<mode> <type> <object>\t<name>`
        // (<https://git-scm.com/docs/git-ls-tree#_output_format>).
        let prefix = format!("{dir}/");
        let listing =
            match git::git(&repository, &["ls-tree", "-r", "-z", branch, "--", &prefix]).await {
                Ok(listing) => listing,
                Err(error) => {
                    if git::git(&repository, &["cat-file", "-e", branch])
                        .await
                        .is_err()
                    {
                        return Ok(vec![]);
                    }
                    return Err(error);
                }
            };
        Ok(listing
            .split('\0')
            .filter_map(|entry| {
                let (meta, path) = entry.split_once('\t')?;
                let path = path.strip_prefix(&prefix)?;
                (meta.split(' ').nth(1) == Some("blob")).then(|| path.to_string())
            })
            .collect())
    }

    async fn clone_repo(&self, dir: &Path, branch: &str, config: &[(&str, &str)]) -> Result<()> {
        self.requested();
        git::clone(url(&self.repository())?, dir, branch, config, &[]).await?;
        self.paused(Write::Clone {
            branch: branch.into(),
        })
        .await
    }

    async fn fetch(&self, dir: &Path) -> Result<()> {
        self.requested();
        git::fetch(dir, &[]).await?;
        self.paused(Write::Fetch).await
    }

    async fn fetch_commits(
        &self,
        bare: &Path,
        heads: &BTreeMap<String, git::CommitId>,
    ) -> Result<()> {
        self.requested();
        self.readable()?;
        git::fetch_commits(url(&self.repository())?, bare, heads, &[]).await
    }

    async fn push(
        &self,
        dir: &Path,
        commit: &git::CommitId,
        branch: &str,
        mode: PushMode,
    ) -> Result<(), PushError> {
        self.requested();
        let refused = match &mut self.state().pushes_refused {
            Some(refusal) if refusal.let_through > 0 => {
                refusal.let_through -= 1;
                None
            }
            Some(refusal) => Some(refusal.output.clone()),
            None => None,
        };
        if let Some(output) = refused {
            self.paused(Write::Push {
                branch: branch.into(),
            })
            .await
            .map_err(PushError::Failed)?;
            return Err(PushError::from_git(anyhow::anyhow!(
                "git push failed: {output}"
            )));
        }
        let before = self.rev(branch).await.ok();
        let refspec = format!("{commit}:refs/heads/{branch}");
        let lease;
        let mut args = vec!["push", "--quiet", "origin", &refspec];
        match &mode {
            PushMode::Replace => args.push("--force"),
            PushMode::Lease { expected } => {
                lease = format!("--force-with-lease=refs/heads/{branch}:{expected}");
                args.push(&lease);
            }
        }
        git::git(dir, &args).await.map_err(PushError::from_git)?;
        let pushed = (branch.to_string(), commit.to_string());
        self.state().pushed.push(pushed);
        let linewright = self.state().linewright.clone();
        self.record_push(branch, &linewright, before, &commit.to_string());
        self.paused(Write::Push {
            branch: branch.into(),
        })
        .await
        .map_err(PushError::Failed)
    }

    /// Keeps each attachment once, named by its content's hash, and gives
    /// its path under the store's root.
    async fn attach(
        &self,
        file: &Path,
        name: &str,
        _content_type: &str,
    ) -> Result<String, AttachError> {
        self.requested();
        let refused = self.state().attachments_refused.clone();
        if let Some(refusal) = refused {
            self.paused(Write::Attach { name: name.into() }).await?;
            return Err(match refusal {
                AttachRefusal::File(reason) => AttachError::RefusedFile { reason },
                AttachRefusal::Token(reason) => AttachError::RefusedToken { reason },
            });
        }
        let bytes = tokio::fs::read(file)
            .await
            .with_context(|| format!("reading {}", file.display()))?;
        let mut kept = hex::encode(Sha256::digest(&bytes));
        if let Some(extension) = Path::new(name).extension() {
            kept = format!("{kept}.{}", extension.to_string_lossy());
        }
        let dir = self.root.join(ATTACHMENTS);
        let path = dir.join(&kept);
        if !tokio::fs::try_exists(&path)
            .await
            .context("reading the attachments")?
        {
            tokio::fs::create_dir_all(&dir)
                .await
                .context("keeping an attachment")?;
            tokio::fs::write(&path, bytes)
                .await
                .context("keeping an attachment")?;
        }
        self.paused(Write::Attach { name: name.into() }).await?;
        Ok(format!("{ATTACHMENTS}/{kept}"))
    }

    async fn heads(&self, branches: &[String]) -> Result<BTreeMap<String, git::CommitId>> {
        self.requested();
        self.readable()?;
        let refs = git::git(
            &self.repository(),
            &[
                "for-each-ref",
                "--format=%(refname:lstrip=2)%09%(objectname)",
                "refs/heads",
            ],
        )
        .await?;
        Ok(refs
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .filter(|(name, _)| branches.iter().any(|branch| branch == name))
            .map(|(name, head)| (name.to_string(), git::CommitId::from(head)))
            .collect())
    }

    async fn delete_branch(&self, branch: &str) -> Result<()> {
        self.requested();
        history::delete_branch(&self.repository(), branch).await
    }

    async fn add_label(&self, number: Number, label: &str) -> Result<()> {
        self.requested();
        let now = self.now();
        let then = {
            let mut state = self.state();
            let linewright = state.linewright.clone();
            state.ensure_label(label);
            state.add_label(number, label, &linewright, now)?;
            match state.after_labeling.take() {
                Some(hook) if hook.number == number && hook.label == label => Some(hook.then),
                other => {
                    state.after_labeling = other;
                    None
                }
            }
        };
        if let Some(then) = then {
            then();
        }
        self.paused(Write::AddLabel {
            number,
            label: label.into(),
        })
        .await?;
        Ok(())
    }

    async fn remove_label(&self, number: Number, label: &str) -> Result<()> {
        self.requested();
        let now = self.now();
        self.state().remove_label(number, label, now)?;
        self.paused(Write::RemoveLabel {
            number,
            label: label.into(),
        })
        .await?;
        Ok(())
    }

    async fn assign(&self, number: Number) -> Result<()> {
        self.requested();
        let now = self.now();
        let mut state = self.state();
        let linewright = state.linewright.clone();
        state.assign(number, &linewright, &linewright, now)
    }

    async fn unassign(&self, number: Number) -> Result<()> {
        self.requested();
        let now = self.now();
        {
            let mut state = self.state();
            let linewright = state.linewright.clone();
            state.unassign(number, &linewright, &linewright, now)?;
        }
        self.paused(Write::Unassign { number }).await?;
        Ok(())
    }

    async fn assign_people(&self, issue: Number, people: &[Login]) -> Result<Vec<Login>> {
        self.requested();
        let now = self.now();
        let mut refused = vec![];
        {
            let mut state = self.state();
            let linewright = state.linewright.clone();
            for person in people {
                if state.unassignable.contains(person) {
                    refused.push(person.clone());
                } else {
                    state.assign(issue, person, &linewright, now)?;
                }
            }
        }
        self.paused(Write::AssignPeople { number: issue }).await?;
        Ok(refused)
    }

    async fn unassign_people(&self, issue: Number, people: &[Login]) -> Result<()> {
        self.requested();
        let now = self.now();
        let mut state = self.state();
        let linewright = state.linewright.clone();
        for person in people {
            state.unassign(issue, person, &linewright, now)?;
        }
        Ok(())
    }

    async fn comment(&self, number: Number, body: &str) -> Result<CommentId> {
        self.requested();
        let linewright = self.state().linewright.clone();
        let id = self.comment_as(linewright.as_str(), number, body)?;
        let then = self.state().after_comment.take();
        if let Some(then) = then {
            then();
        }
        self.paused(Write::Comment { number }).await?;
        Ok(id)
    }

    async fn create_issue(&self, issue: NewIssue) -> Result<Number> {
        self.requested();
        let linewright = {
            let mut state = self.state();
            for label in &issue.labels {
                state.ensure_label(label);
            }
            state.linewright.clone()
        };
        let labels: Vec<&str> = issue.labels.iter().map(String::as_str).collect();
        let number = self.open_issue(linewright.as_str(), &issue.title, &issue.body, &labels);
        self.paused(Write::CreateIssue { title: issue.title })
            .await?;
        Ok(number)
    }

    async fn edit_body(&self, number: Number, body: &str) -> Result<()> {
        self.requested();
        let now = self.now();
        match self.state().item_written(number, now)? {
            Written::Issue(record) => record.issue.body = body.into(),
            Written::Pull(pull) => pull.body = body.into(),
        }
        Ok(())
    }

    async fn edit_title(&self, pr: Number, title: &str) -> Result<()> {
        self.requested();
        let now = self.now();
        self.state().pull_written(pr, now)?.title = title.into();
        Ok(())
    }

    async fn close_issue(&self, issue: Number, close_as: CloseAs) -> Result<()> {
        self.requested();
        let now = self.now();
        let mut state = self.state();
        let reason = close_as.reason();
        let by = Some(state.linewright.clone());
        let Some(of) = close_as.duplicate_of() else {
            if state.issue_mut(issue)?.is_open() {
                state
                    .issue_written(issue, now)?
                    .close(now, by, None, reason);
            }
            return Ok(());
        };
        state.issue_mut(of)?;
        let record = state.issue_written(issue, now)?;
        match &mut record.life {
            Life::Closed(closing) => closing.reason = reason,
            Life::Open { .. } => record.close(now, by, None, reason),
        }
        record.duplicate_of = Some(of);
        Ok(())
    }

    async fn set_issue_type(&self, issue: Number, issue_type: Option<&str>) -> Result<()> {
        self.requested();
        let now = self.now();
        let mut state = self.state();
        if let Some(name) = issue_type
            && !state
                .issue_types
                .as_ref()
                .is_some_and(|types| types.iter().any(|known| known == name))
        {
            bail!("the repository has no issue type `{name}`");
        }
        state.issue_written(issue, now)?.issue_type = issue_type.map(str::to_string);
        Ok(())
    }

    async fn update_issue(&self, issue: Number, change: &IssueChange) -> Result<()> {
        self.requested();
        let now = self.now();
        let mut state = self.state();
        let linewright = state.linewright.clone();
        if let Some(MilestoneChange::Set(milestone)) = change.milestone
            && !state
                .milestones
                .iter()
                .any(|known| known.number == milestone)
        {
            bail!("the repository has no milestone {milestone}");
        }
        let record = state.issue_written(issue, now)?;
        if let Some(title) = &change.title {
            record.issue.title.clone_from(title);
        }
        if let Some(body) = &change.body {
            record.issue.body.clone_from(body);
        }
        match change.milestone {
            Some(MilestoneChange::Set(milestone)) => record.milestone = Some(milestone),
            Some(MilestoneChange::Remove) => record.milestone = None,
            None => {}
        }
        let had_labels = record.issue.labels.clone();
        let had_assignees = record.issue.assignees.clone();
        match change.state {
            Some(json::IssueState::Closed) if record.is_open() => {
                record.close(
                    now,
                    Some(linewright.clone()),
                    None,
                    IssueCloseReason::Completed,
                );
            }
            Some(json::IssueState::Open) if !record.is_open() => record.reopen(now),
            Some(json::IssueState::Open | json::IssueState::Closed) | None => {}
        }
        if let Some(labels) = &change.labels {
            for label in had_labels.iter().filter(|had| !labels.contains(had)) {
                state.remove_label(issue, label, now)?;
            }
            for label in labels {
                state.ensure_label(label);
                state.add_label(issue, label, &linewright, now)?;
            }
        }
        if let Some(assignees) = &change.assignees {
            for person in had_assignees.iter().filter(|had| !assignees.contains(had)) {
                state.unassign(issue, person, &linewright, now)?;
            }
            let assignable: Vec<Login> = assignees
                .iter()
                .filter(|person| !state.unassignable.contains(person))
                .cloned()
                .collect();
            for person in &assignable {
                state.assign(issue, person, &linewright, now)?;
            }
        }
        Ok(())
    }

    async fn hide_comment(&self, id: &str, reason: HideReason) -> Result<()> {
        self.requested();
        let mut state = self.state();
        state.comment_at(id)?;
        state.hidden.insert(id.to_string(), reason);
        Ok(())
    }

    async fn milestones(&self) -> Result<Vec<Milestone>> {
        self.requested();
        Ok(self.state().milestones.clone())
    }

    async fn issue_statuses(&self) -> Result<Vec<IssueStatus>> {
        self.requested();
        Ok(statuses::listed())
    }

    async fn set_issue_status(
        &self,
        issue: Number,
        status: &str,
        duplicate_of: Option<Number>,
    ) -> Result<()> {
        self.requested();
        let now = self.now();
        let mut state = self.state();
        let linewright = state.linewright.clone();
        let named = statuses::named(status)
            .with_context(|| format!("the repository has no issue status `{status}`"))?;
        if let Some(of) = duplicate_of {
            state.issue_mut(of)?;
        }
        let record = state.issue_written(issue, now)?;
        match named {
            Named::Open(open) => {
                if !record.is_open() {
                    record.reopen(now);
                }
                record.life = Life::Open { status: open };
            }
            Named::Closed(reason) => {
                if reason == IssueCloseReason::Duplicate {
                    record.duplicate_of = duplicate_of;
                }
                match &mut record.life {
                    Life::Closed(closing) => closing.reason = reason,
                    Life::Open { .. } => record.close(now, Some(linewright), None, reason),
                }
            }
        }
        Ok(())
    }

    async fn issue_fields(&self) -> Result<Vec<IssueFieldDefinition>> {
        self.requested();
        Ok(self
            .state()
            .issue_fields
            .iter()
            .map(|name| IssueFieldDefinition {
                name: name.clone(),
                node_id: format!("IFT_{name}"),
            })
            .collect())
    }

    async fn issue_details(&self, number: Number) -> Result<IssueDetails> {
        self.requested();
        self.read_item()?;
        let mut state = self.state();
        let record = state.issue_mut(number)?.clone();
        let status = Some(record.status().name);
        let hidden = (1..=record.issue.comments.len())
            .map(|index| comment_id(number, index).0)
            .filter_map(|id| state.hidden.get(&id).map(|reason| (id, *reason)))
            .collect();
        Ok(IssueDetails {
            milestone: record.milestone,
            issue_type: record.issue_type,
            status,
            duplicate_of: record.duplicate_of,
            hidden,
        })
    }

    async fn set_issue_fields(&self, issue: Number, fields: &[IssueField]) -> Result<()> {
        self.requested();
        let now = self.now();
        let mut state = self.state();
        if let Some(missing) = fields
            .iter()
            .find(|field| !state.issue_fields.contains(&field.name))
        {
            bail!("the repository has no issue field `{}`", missing.name);
        }
        let record = state.issue_written(issue, now)?;
        for field in fields {
            record
                .fields
                .insert(field.name.clone(), field.value.clone());
        }
        Ok(())
    }

    async fn edit_comment(&self, id: &str, body: &str) -> Result<()> {
        self.requested();
        let now = self.now();
        let mut state = self.state();
        let (number, index) = state.comment_at(id)?;
        let comments = match state.item_written(number, now)? {
            Written::Issue(record) => &mut record.issue.comments,
            Written::Pull(pull) => &mut pull.comments,
        };
        comments[index].body = body.to_string();
        Ok(())
    }

    async fn add_sub_issue(&self, parent: Number, child: Number) -> Result<()> {
        self.requested();
        let mut state = self.state();
        let linewright = state.linewright.clone();
        state.add_sub_issue(parent, child, linewright)
    }

    async fn remove_sub_issue(&self, parent: Number, child: Number) -> Result<()> {
        self.requested();
        let mut state = self.state();
        state.issue_mut(child)?;
        let record = state.issue_mut(parent)?;
        let before = record.sub_issues.len();
        record.sub_issues.retain(|added| added.number != child);
        if record.sub_issues.len() == before {
            bail!("#{child} is not a sub-issue of #{parent}");
        }
        Ok(())
    }

    async fn add_blocked_by(&self, issue: Number, blocker: Number) -> Result<()> {
        self.requested();
        let mut state = self.state();
        state.issue_mut(blocker)?;
        let blocked_by = &mut state.issue_mut(issue)?.blocked_by;
        if !blocked_by.contains(&blocker) {
            blocked_by.push(blocker);
        }
        Ok(())
    }

    async fn open_pull(&self, pull: NewPull) -> Result<Number> {
        self.requested();
        if git::git(
            &self.repository(),
            &["rev-parse", "--verify", "--quiet", &pull.head],
        )
        .await
        .is_err()
        {
            bail!("no branch {}", pull.head);
        }
        let number = self.open_linewrights_pull(&pull.head, &pull.title, &pull.body);
        self.paused(Write::OpenPull { head: pull.head }).await?;
        Ok(number)
    }

    async fn mark_ready(&self, pr: Number) -> Result<()> {
        self.requested();
        let (linewright, draft) = {
            let state = self.state();
            let draft = matches!(state.pull(pr)?.state, PullState::Open { draft: true });
            (state.linewright.clone(), draft)
        };
        if draft {
            self.mark_ready_as(linewright.as_str(), pr)?;
        }
        Ok(())
    }

    async fn close_pull(&self, pr: Number) -> Result<()> {
        self.requested();
        let linewright = self.state().linewright.clone();
        self.close_pull_by(Some(linewright.as_str()), pr)
    }

    async fn request_review(
        &self,
        pr: Number,
        reviewers: &[Login],
        teams: &[String],
    ) -> Result<()> {
        self.requested();
        let linewright = self.state().linewright.clone();
        self.state().pull(pr)?;
        let asked = reviewers
            .iter()
            .cloned()
            .map(Reviewer::Account)
            .chain(teams.iter().cloned().map(Reviewer::Team));
        for reviewer in asked {
            self.request_review_as(linewright.as_str(), pr, reviewer)?;
        }
        Ok(())
    }

    async fn submit_review(&self, pr: Number, review: &NewReview) -> Result<()> {
        self.requested();
        let pull = self.store_pull(pr).await?;
        let linewright = self.state().linewright.clone();
        if pull.json.author == linewright && review.event != ReviewEvent::Comment {
            bail!("Linewright cannot approve or ask for changes to its own pull request {pr}");
        }
        if review.event != ReviewEvent::Approve
            && review.body.trim().is_empty()
            && review.comments.is_empty()
        {
            bail!("a review of {pr} that does not approve needs a body or a comment");
        }
        if let Some(comment) = review
            .comments
            .iter()
            .find(|comment| !pull.paths.contains(&comment.path))
        {
            bail!("{pr} does not change `{}`", comment.path);
        }
        let now = self.now();
        let mut state = self.state();
        let record = state.pull_written(pr, now)?;
        let posted = Review {
            author: linewright,
            state: match review.event {
                ReviewEvent::Approve => ReviewState::Approved,
                ReviewEvent::RequestChanges => ReviewState::ChangesRequested,
                ReviewEvent::Comment => ReviewState::Commented,
            },
            body: review.body.clone(),
            submitted_at: now,
        };
        let comments = review
            .comments
            .iter()
            .map(|comment| (comment.path.clone(), comment.body.clone()));
        record.reviewed(posted, pull.head_commit, comments);
        Ok(())
    }

    async fn linewright_reviews(&self, pr: Number, since: Timestamp) -> Result<Vec<PostedReview>> {
        self.requested();
        self.readable()?;
        let state = self.state();
        let record = state.pull(pr)?;
        Ok(record
            .reviews
            .iter()
            .zip(&record.reviewed)
            .filter(|(review, _)| review.author == state.linewright && review.submitted_at >= since)
            .map(|(review, reviewed)| PostedReview {
                body: review.body.clone(),
                comments: reviewed.comments.clone(),
            })
            .collect())
    }

    async fn merge(&self, pr: Number, head: &str, method: MergeMethod) -> Result<()> {
        self.requested();
        let (state, head_ref, blocked, refused) = {
            let state = self.state();
            let record = state.pull(pr)?;
            (
                record.state,
                record.head_ref.clone(),
                record.blocked.is_some(),
                record.refused.clone(),
            )
        };
        if blocked {
            bail!("the branch rules block merging {pr}");
        }
        if let Some(reason) = refused {
            bail!("{reason}");
        }
        match state {
            PullState::Open { draft: false } => {}
            PullState::Open { draft: true } => bail!("{pr} is a draft"),
            PullState::Merged { .. } | PullState::Closed { .. } => bail!("{pr} is not open"),
        }
        if self.rev(&head_ref).await? != head {
            bail!("the head of {pr} is no longer {head}");
        }
        // GitHub merges no pull request that conflicts, by any method:
        // <https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/addressing-merge-conflicts/about-merge-conflicts>
        if self.pull_view(pr).await?.mergeability == Mergeability::Conflicting {
            bail!("{pr} has merge conflicts");
        }
        if !self.state().allowed_merge_methods.contains(method) {
            bail!("the repository doesn't allow the merge method `{method}`");
        }
        let linewright = self.state().linewright.clone();
        self.merge_and_close(pr, linewright.as_str(), method).await
    }

    async fn reply_in_thread(&self, pr: Number, thread: &str, body: &str) -> Result<()> {
        self.requested();
        let head_ref = self.state().pull(pr)?.head_ref.clone();
        let head = self.rev(&head_ref).await.unwrap_or_default();
        let now = self.now();
        let mut state = self.state();
        let linewright = state.linewright.clone();
        state
            .pull_written(pr, now)?
            .replied(thread, linewright, body, head, now)
            .with_context(|| format!("no thread {thread} on {pr}"))
    }

    async fn update_branch(&self, pr: Number, method: UpdateMethod) -> Result<BranchUpdate> {
        self.requested();
        let (head_ref, base_ref, linewright) = {
            let state = self.state();
            let record = state.pull(pr)?;
            (
                record.head_ref.clone(),
                record.base_ref.clone(),
                state.linewright.clone(),
            )
        };
        let repo = self.repository();
        let head = self.rev(&head_ref).await?;
        let base = self.rev(&base_ref).await?;
        if git::git(&repo, &["merge-base", "--is-ancestor", &base, &head])
            .await
            .is_ok()
        {
            return Ok(BranchUpdate::Current(git::CommitId::from(head.as_str())));
        }
        let updated = match method {
            UpdateMethod::Rebase => {
                let committer = Signature::of(linewright.as_str());
                match history::replay(&repo, &base, &head, committer).await? {
                    Replayed::Onto(updated) => updated,
                    Replayed::Conflict => {
                        bail!(
                            "the commits of {head_ref} don't rebase onto {base_ref} without conflicts"
                        )
                    }
                }
            }
            UpdateMethod::Merge => {
                history::merge_into(&repo, &head, &base, linewright.as_str()).await?
            }
        };
        history::move_ref(&repo, &head_ref, &updated, &head).await?;
        self.record_push(&head_ref, &linewright, Some(head), &updated);
        Ok(BranchUpdate::Updated(git::CommitId::from(updated.as_str())))
    }

    async fn open_pull_of(&self, branch: &str) -> Result<Option<Number>> {
        self.requested();
        self.readable()?;
        Ok(self
            .state()
            .pulls
            .values()
            .find(|pull| pull.head_ref == branch && matches!(pull.state, PullState::Open { .. }))
            .map(|pull| pull.number))
    }

    async fn linewright_comments(&self, number: Number, since: Timestamp) -> Result<Vec<String>> {
        self.requested();
        self.readable()?;
        let state = self.state();
        let comments = state.comments(number)?;
        Ok(bodies_since(comments, &state.linewright, since))
    }

    async fn latest_linewright_comment(&self, number: Number) -> Result<Option<CommentId>> {
        self.requested();
        self.readable()?;
        let state = self.state();
        let comments = state.comments(number)?;
        Ok(latest_by(comments, &state.linewright).map(|nth| comment_id(number, nth)))
    }

    async fn linewright_issues(&self, title: &str, since: Timestamp) -> Result<Vec<Number>> {
        self.requested();
        self.readable()?;
        let state = self.state();
        Ok(state
            .issues
            .values()
            .filter(|record| {
                record.issue.author == state.linewright
                    && record.issue.created_at >= since
                    && record.issue.title == title
            })
            .map(|record| record.issue.number)
            .collect())
    }

    async fn linewright_replies(
        &self,
        pr: Number,
        thread: &str,
        since: Timestamp,
    ) -> Result<Vec<String>> {
        self.requested();
        self.readable()?;
        let state = self.state();
        let thread = state
            .pull(pr)?
            .threads
            .iter()
            .find(|t| t.id == thread)
            .with_context(|| format!("no thread {thread} on {pr}"))?;
        Ok(bodies_since(&thread.comments, &state.linewright, since))
    }

    async fn review_thread(&self, id: &str) -> Result<Option<ThreadShown>> {
        self.requested();
        self.readable()?;
        let state = self.state();
        Ok(state.pulls.values().find_map(|pull| {
            pull.threads
                .iter()
                .find(|thread| thread.id == id)
                .map(|thread| ThreadShown {
                    pull: pull.number,
                    resolved: thread.resolved,
                })
        }))
    }

    async fn resolve_thread(&self, pr: Number, thread: &str) -> Result<()> {
        self.requested();
        let mut state = self.state();
        let thread = state
            .item_mut(pr)?
            .pull()
            .with_context(|| format!("no pull request {pr}"))?
            .threads
            .iter_mut()
            .find(|t| t.id == thread)
            .with_context(|| format!("no thread {thread} on {pr}"))?;
        thread.resolved = true;
        Ok(())
    }

    async fn record_items(&self, numbers: &BTreeSet<Number>) -> Result<Vec<RecordedItem>> {
        self.requested();
        let before = self.state().before_recording.take();
        if let Some(before) = before {
            before();
        }
        self.readable()?;
        let pulls: Vec<(Number, String, Option<git::CommitId>)> = {
            let state = self.state();
            numbers
                .iter()
                .filter_map(|&number| state.pulls.get(&number).map(|pull| (number, pull)))
                .map(|(number, pull)| (number, pull.head_ref.clone(), pull.seeded_head.clone()))
                .collect()
        };
        let mut heads = BTreeMap::new();
        for (number, head_ref, seeded_head) in pulls {
            let head = match (self.rev(&head_ref).await, seeded_head) {
                (Ok(head), _) => Some(git::CommitId::from(head.as_str())),
                (Err(_), seeded_head) => seeded_head,
            };
            heads.extend(head.map(|head| (number, head)));
        }
        let state = self.state();
        if let Some(reason) = &state.unrecordable {
            return Err(github_failing(reason));
        }
        numbers
            .iter()
            .map(|&number| state.recorded_item(number, &heads))
            .collect()
    }
}

/// A read of [`Store::any_item`] in flight, until it is dropped.
struct ItemInFlight<'a> {
    store: &'a LocalStore,
}

impl ItemInFlight<'_> {
    /// Begins a read, and yields once, as a read over the network waits for
    /// its answer, so that reads made at once are in flight together.
    async fn begin(store: &LocalStore) -> ItemInFlight<'_> {
        {
            let mut state = store.state();
            state.any_items_in_flight += 1;
            state.most_any_items_in_flight = state
                .most_any_items_in_flight
                .max(state.any_items_in_flight);
        }
        tokio::task::yield_now().await;
        ItemInFlight { store }
    }
}

impl Drop for ItemInFlight<'_> {
    fn drop(&mut self) {
        self.store.state().any_items_in_flight -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use linewright_core::clock::SystemClock;
    use linewright_core::store::attempts_read::{self as read, LINEWRIGHT, REGISTER};

    #[test_log::test(tokio::test)]
    async fn linewrights_latest_comment_is_looked_for_among_the_latest_hundred_alone() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::testing::local_store(
            dir.path(),
            &crate::testing::Repository::default(),
            Arc::new(linewright_core::testing::FakeClock::new()),
        )
        .await;
        let issue = store.open_issue("person", "An issue", "", &[]);
        store.comment(issue, "The first.").await.unwrap();
        let second = store.comment(issue, "The second.").await.unwrap();
        for _ in 0..99 {
            store.comment_as("person", issue, "A person's.").unwrap();
        }

        let among_the_hundred = store.latest_linewright_comment(issue).await.unwrap();
        store.comment_as("person", issue, "A person's.").unwrap();
        let past_the_hundred = store.latest_linewright_comment(issue).await.unwrap();

        assert_eq!(among_the_hundred, Some(second));
        assert_eq!(past_the_hundred, None);
    }

    /// A local store of `repo` holding `attempts`, with the directory it
    /// keeps it in.
    async fn holding(
        repo: &str,
        attempts: Vec<CompletedAttempt>,
    ) -> (LocalStore, tempfile::TempDir) {
        let repo: Repo = repo.parse().unwrap();
        let root = tempfile::tempdir().unwrap();
        let store = LocalStore::create(
            root.path(),
            Seed {
                repo,
                default_branch: "main".into(),
                linewright: Login::new("linewright"),
                issue_types: None,
                linear_history: false,
                requires_up_to_date: false,
                allowed_merge_methods: MergeMethods::all(),
            },
            Arc::new(SystemClock),
        )
        .await
        .unwrap_or_else(|e| panic!("creating the local store: {e:#}"));
        for attempt in attempts {
            store.complete_attempt(attempt);
        }
        (store, root)
    }

    #[test_log::test(tokio::test)]
    async fn every_attempt_of_a_run_re_run_three_times_is_read() {
        let (store, _root) = holding(LINEWRIGHT, read::re_run_three_times()).await;

        read::every_attempt_of_a_run_re_run_three_times_is_read(&store).await;
    }

    #[test_log::test(tokio::test)]
    async fn a_forks_run_on_a_branch_named_main_reads_with_no_branch() {
        let (store, _root) = holding(REGISTER, vec![read::fork_run_on_main()]).await;

        read::the_attempt_is_read(&store, read::fork_run_on_main()).await;
    }

    #[test_log::test(tokio::test)]
    async fn a_conclusion_outside_the_nine_reads_as_other() {
        let (store, _root) = holding(REGISTER, vec![read::concluded_outside_the_nine()]).await;

        read::the_attempt_is_read(&store, read::concluded_outside_the_nine()).await;
    }

    #[test_log::test(tokio::test)]
    async fn a_poll_with_nothing_new_reads_the_same() {
        let (store, _root) = holding(LINEWRIGHT, read::re_run_three_times()).await;

        read::a_poll_with_nothing_new_reads_the_same(&store).await;
    }

    #[test_log::test(tokio::test)]
    async fn a_read_failed_as_github_would_fail_it_says_github_failed() {
        let (store, _root) = holding(LINEWRIGHT, vec![]).await;
        store.fail_reads("502 Bad Gateway");

        let error = store.any_item(Number(7)).await.unwrap_err();

        assert_eq!(
            RequestFailed::in_chain(&error),
            Some(&RequestFailed::github("502 Bad Gateway"))
        );
    }
}
