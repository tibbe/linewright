use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow};

use crate::store::operations::{
    Doubt, FileIssue, Label, Missing, OpenPull, Reason, RunFacts, Write, WriteError, Written,
};
use linewright_core::attachments::{self, Resolved};
use linewright_core::domain::{Number, PullState, Timestamp};
use linewright_core::git::{self, CommitId};
use linewright_core::store::changes::ItemRead;
use linewright_core::store::json::IssueState;
use linewright_core::store::{
    AttachError, BranchUpdate, IssueChange, NewIssue, NewPull, NewReview, PushError, PushMode,
    Store,
};

/// Does `write` through `store`, at most once: where the store is already as
/// the write would make it, the write is done without a request that
/// changes it, and a write in `doubt` is first looked up by what it made.
/// Markdown that it posts has its attachments uploaded first.
pub async fn execute(
    store: &dyn Store,
    write: &Write,
    run: &RunFacts,
    doubt: Doubt,
) -> Result<Written, WriteError> {
    match write {
        Write::Comment { on, body } => comment(store, *on, body, run, doubt).await,
        Write::EditComment { comment, body } => {
            let body = uploaded(store, body, run).await?;
            retried(store.edit_comment(comment, &body).await)?;
            Ok(Written::Done)
        }
        Write::FileIssue(issue) => file(store, issue, run, doubt).await,
        Write::LinkSubIssue { parent, sub } => {
            retried(store.add_sub_issue(*parent, *sub).await)?;
            Ok(Written::Done)
        }
        Write::CloseIssue { issue, close_as } => {
            let read = retried(store.item(*issue).await)?;
            let open = match read {
                Some(ItemRead::Issue(read)) => read.json.state == IssueState::Open,
                Some(ItemRead::Pull(_)) | None => {
                    return Err(WriteError::Fail(anyhow!("there is no issue {issue}")));
                }
            };
            let close = match close_as.duplicate_of() {
                Some(of) => {
                    if !matches!(retried(store.item(of).await)?, Some(ItemRead::Issue(_))) {
                        return Err(WriteError::Fail(anyhow!("there is no issue {of}")));
                    }
                    open || retried(store.issue_details(*issue).await)?.duplicate_of != Some(of)
                }
                None => open,
            };
            if close {
                retried(store.close_issue(*issue, *close_as).await)?;
            }
            Ok(Written::Done)
        }
        Write::UpdateIssue(update) => {
            let labels = match &update.labels {
                Some(labels) => Some(labels_to_add(store, labels).await?),
                None => None,
            };
            let body = match &update.body {
                Some(body) => Some(uploaded(store, body, run).await?),
                None => None,
            };
            let change = IssueChange {
                title: update.title.clone(),
                body,
                state: update.state,
                labels,
                assignees: update.assignees.clone(),
                milestone: update.milestone,
            };
            retried(store.update_issue(update.issue, &change).await)?;
            Ok(Written::Done)
        }
        Write::HideComment { comment, reason } => {
            retried(store.hide_comment(comment, *reason).await)?;
            Ok(Written::Done)
        }
        Write::ClosePull { pull } => {
            if is_open(store, *pull).await? {
                retried(store.close_pull(*pull).await)?;
            }
            Ok(Written::Done)
        }
        Write::AddLabel { on, label } => {
            if !to_add(store, label).await? {
                return Err(lacks_label(&label.name));
            }
            retried(store.add_label(*on, &label.name).await)?;
            Ok(Written::Done)
        }
        Write::RemoveLabel { on, label } => {
            retried(store.remove_label(*on, label).await)?;
            Ok(Written::Done)
        }
        Write::SetType { issue, issue_type } => {
            retried(store.set_issue_type(*issue, issue_type.as_deref()).await)?;
            Ok(Written::Done)
        }
        Write::SetStatus {
            issue,
            status,
            duplicate_of,
            ..
        } => {
            retried(
                store
                    .set_issue_status(*issue, &status.name, *duplicate_of)
                    .await,
            )?;
            Ok(Written::Done)
        }
        Write::SetField { issue, field } => {
            retried(
                store
                    .set_issue_fields(*issue, std::slice::from_ref(field))
                    .await,
            )?;
            Ok(Written::Done)
        }
        Write::Assign { on, people } => {
            let refused = retried(store.assign_people(*on, people).await)?;
            if let Some(person) = refused.first() {
                return Err(WriteError::Fail(anyhow!(
                    "the store refused to assign `{person}` to {on}"
                )));
            }
            Ok(Written::Done)
        }
        Write::Unassign { on, people } => {
            retried(store.unassign_people(*on, people).await)?;
            Ok(Written::Done)
        }
        Write::Push { branch, base } => push(store, branch, base.as_deref(), run, doubt).await,
        Write::PushToPull { pull } => {
            let read = retried(store.pull(*pull).await)?;
            if !matches!(read.state, PullState::Open { .. }) {
                return Err(WriteError::Fail(anyhow!(
                    "the pull request {pull} is not open"
                )));
            }
            match push(store, &read.head_ref, None, run, doubt).await? {
                Written::Pushed { .. } => Ok(Written::Done),
                other @ (Written::Done
                | Written::Filed { .. }
                | Written::Opened { .. }
                | Written::Moved { .. }
                | Written::Took { .. }
                | Written::Unchanged { .. }) => Ok(other),
            }
        }
        Write::OpenPull(pull) => open(store, pull, run, doubt).await,
        Write::EditBody { pull, body } => {
            let body = uploaded(store, body, run).await?;
            retried(store.edit_body(*pull, &body).await)?;
            Ok(Written::Done)
        }
        Write::EditTitle { pull, title } => {
            retried(store.edit_title(*pull, title).await)?;
            Ok(Written::Done)
        }
        Write::UpdateBranch { pull, method } => {
            let update = retried(store.update_branch(*pull, *method).await)?;
            if run.pull != Some(*pull) {
                return Ok(Written::Done);
            }
            let followed = match (&run.clone, &update) {
                (Some(clone), BranchUpdate::Updated(head) | BranchUpdate::Current(head)) => {
                    taken_up(store, clone, head).await?
                }
                (None, _) => true,
            };
            Ok(match (update, followed) {
                (BranchUpdate::Updated(head), true) => Written::Pushed { head },
                (BranchUpdate::Updated(head), false) => Written::Moved { head },
                (BranchUpdate::Current(head), true) => Written::Took { head },
                (BranchUpdate::Current(_), false) => Written::Done,
            })
        }
        Write::Ready { pull } => {
            ready(store, *pull).await?;
            Ok(Written::Done)
        }
        Write::Merge { pull, method, head } => {
            let read = retried(store.pull(*pull).await)?;
            match read.state {
                PullState::Merged { .. } => {}
                PullState::Closed { .. } => {
                    return Err(WriteError::Fail(anyhow!(
                        "the pull request {pull} is closed without a merge"
                    )));
                }
                PullState::Open { .. } => {
                    retried(store.merge(*pull, head, *method).await)?;
                }
            }
            Ok(Written::Done)
        }
        Write::Reply { pull, thread, body } => reply(store, *pull, thread, body, run, doubt).await,
        Write::Resolve { pull, thread } => {
            retried(store.resolve_thread(*pull, thread).await)?;
            Ok(Written::Done)
        }
        Write::RequestReview {
            pull,
            reviewers,
            teams,
        } => {
            retried(store.request_review(*pull, reviewers, teams).await)?;
            Ok(Written::Done)
        }
        Write::Review { pull, review } => submit(store, *pull, review, run, doubt).await,
    }
}

/// The first label that `writes` give and the repository lacks, of those
/// that are not created where missing.
///
/// # Errors
///
/// Where the store cannot say whether it has a label.
pub async fn lacking_label(store: &dyn Store, writes: &[Write]) -> anyhow::Result<Option<String>> {
    for write in writes {
        let labels: &[Label] = match write {
            Write::AddLabel { label, .. } => std::slice::from_ref(label),
            Write::FileIssue(issue) => &issue.labels,
            Write::UpdateIssue(update) => update.labels.as_deref().unwrap_or_default(),
            Write::OpenPull(pull) => &pull.labels,
            Write::Comment { .. }
            | Write::EditComment { .. }
            | Write::LinkSubIssue { .. }
            | Write::CloseIssue { .. }
            | Write::ClosePull { .. }
            | Write::RemoveLabel { .. }
            | Write::SetType { .. }
            | Write::SetStatus { .. }
            | Write::SetField { .. }
            | Write::HideComment { .. }
            | Write::Assign { .. }
            | Write::Unassign { .. }
            | Write::Push { .. }
            | Write::PushToPull { .. }
            | Write::EditBody { .. }
            | Write::EditTitle { .. }
            | Write::UpdateBranch { .. }
            | Write::Ready { .. }
            | Write::Merge { .. }
            | Write::Reply { .. }
            | Write::Resolve { .. }
            | Write::RequestReview { .. }
            | Write::Review { .. } => &[],
        };
        for label in labels {
            if label.missing == Missing::Fail && !store.label_exists(&label.name).await? {
                return Ok(Some(label.name.clone()));
            }
        }
    }
    Ok(None)
}

/// `result`, with a failure of the store as one that a retry could change.
fn retried<T>(result: anyhow::Result<T>) -> Result<T, WriteError> {
    result.map_err(WriteError::Retry)
}

/// How long before a write began it may be stamped in the store: GitHub
/// stamps what it makes in whole seconds, by its own clock
/// (<https://docs.github.com/en/rest/using-the-rest-api/timezones-and-the-rest-api>).
const CLOCK_SLACK: chrono::TimeDelta = chrono::TimeDelta::minutes(1);

/// The earliest time at which the store may have stamped what a write begun
/// `at` made.
fn stamped_since(at: Timestamp) -> Timestamp {
    at - CLOCK_SLACK
}

async fn is_open(store: &dyn Store, pull: Number) -> Result<bool, WriteError> {
    let read = retried(store.pull(pull).await)?;
    Ok(matches!(read.state, PullState::Open { .. }))
}

/// Marks the pull request ready for review, unless it is already.
async fn ready(store: &dyn Store, pull: Number) -> Result<(), WriteError> {
    let read = retried(store.pull(pull).await)?;
    if read.state == (PullState::Open { draft: true }) {
        retried(store.mark_ready(pull).await)?;
    }
    Ok(())
}

/// Whether `label` can be added: where the repository lacks it, only if it
/// is created then.
async fn to_add(store: &dyn Store, label: &Label) -> Result<bool, WriteError> {
    match label.missing {
        Missing::Create => Ok(true),
        Missing::Fail => retried(store.label_exists(&label.name).await),
    }
}

/// The names of `labels`, each of which can be added.
///
/// # Errors
///
/// A failure where the repository lacks one that is not created.
async fn labels_to_add(store: &dyn Store, labels: &[Label]) -> Result<Vec<String>, WriteError> {
    let mut names = vec![];
    for label in labels {
        if !to_add(store, label).await? {
            return Err(lacks_label(&label.name));
        }
        names.push(label.name.clone());
    }
    Ok(names)
}

fn lacks_label(name: &str) -> WriteError {
    WriteError::Fail(anyhow!("the repository has no label `{name}`"))
}

/// The Markdown `text` of a write, with the references to attachments that
/// it holds judged.
struct Markdown<'a> {
    text: &'a str,
    resolved: Option<Resolved>,
}

impl<'a> Markdown<'a> {
    /// `text`, its references to the session's attachments judged; refused
    /// where one fails the tests of an attachment.
    fn of(text: &'a str, run: &RunFacts) -> Result<Markdown<'a>, WriteError> {
        let resolved = match &run.attachments {
            Some(dir) => Some(
                attachments::resolve(dir, &[text], &run.secrets)
                    .map_err(|refusal| WriteError::SendBack(Reason::Attachment(refusal)))?,
            ),
            None => None,
        };
        Ok(Markdown { text, resolved })
    }

    /// Whether `posted` is this text, as it is posted with any URLs in place
    /// of its references to attachments.
    fn posted_as(&self, posted: &str) -> bool {
        let Some(resolved) = self.resolved.as_ref().filter(|r| !r.files().is_empty()) else {
            return posted == self.text;
        };
        let urls: BTreeMap<PathBuf, String> = resolved
            .files()
            .iter()
            .map(|file| (file.path().to_path_buf(), ANY_URL.to_string()))
            .collect();
        let mut pattern = self.text.to_string();
        resolved.rewrite(&mut [&mut pattern], &urls);
        fits(&pattern, posted)
    }

    /// The text with each attachment uploaded and its URL in place of its
    /// references.
    async fn upload(self, store: &dyn Store) -> Result<String, WriteError> {
        let mut text = self.text.to_string();
        let Some(resolved) = self.resolved else {
            return Ok(text);
        };
        let mut urls = BTreeMap::new();
        for file in resolved.files() {
            let url = store
                .attach(file.path(), file.name(), file.content_type())
                .await
                .map_err(|error| match error {
                    AttachError::RefusedFile { reason } => {
                        WriteError::SendBack(Reason::AttachmentRefused {
                            file: file.path().display().to_string(),
                            reason,
                        })
                    }
                    AttachError::RefusedToken { reason } => WriteError::Fail(anyhow!(
                        "GitHub refused Linewright's token the upload of the attachment `{}` \
                         ({reason}). Linewright's token needs write access to the repository, \
                         in a classic or fine-grained personal access token, to attach files to \
                         what it posts",
                        file.name()
                    )),
                    AttachError::Failed(error) => WriteError::Retry(error),
                })?;
            urls.insert(file.path().to_path_buf(), url);
        }
        resolved.rewrite(&mut [&mut text], &urls);
        Ok(text)
    }
}

/// What stands for any URL in a pattern of [`fits`].
const ANY_URL: &str = "\u{0}";

/// Whether `text` is `pattern` with a URL, a run of characters other than
/// white space, in place of each [`ANY_URL`].
fn fits(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split(ANY_URL);
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    let url = |gap: &str| !gap.is_empty() && !gap.contains(char::is_whitespace);
    for part in middle {
        let skip = rest.chars().next().map_or(0, char::len_utf8);
        let Some(at) = rest[skip..].find(part).map(|at| at + skip) else {
            return false;
        };
        if !url(&rest[..at]) {
            return false;
        }
        rest = &rest[at + part.len()..];
    }
    rest.strip_suffix(last).is_some_and(url)
}

/// `text` with its attachments uploaded.
async fn uploaded(store: &dyn Store, text: &str, run: &RunFacts) -> Result<String, WriteError> {
    Markdown::of(text, run)?.upload(store).await
}

async fn comment(
    store: &dyn Store,
    on: Number,
    body: &str,
    run: &RunFacts,
    doubt: Doubt,
) -> Result<Written, WriteError> {
    let markdown = Markdown::of(body, run)?;
    if let Doubt::Begun { at } = doubt {
        let posted = retried(store.linewright_comments(on, stamped_since(at)).await)?;
        if posted.iter().any(|posted| markdown.posted_as(posted)) {
            return Ok(Written::Done);
        }
    }
    let posting = markdown.upload(store).await?;
    retried(store.comment(on, &posting).await)?;
    Ok(Written::Done)
}

async fn file(
    store: &dyn Store,
    issue: &FileIssue,
    run: &RunFacts,
    doubt: Doubt,
) -> Result<Written, WriteError> {
    let markdown = Markdown::of(&issue.body, run)?;
    let found = match doubt {
        Doubt::Fresh => None,
        Doubt::Begun { at } => retried(
            store
                .linewright_issues(&issue.title, stamped_since(at))
                .await,
        )?
        .into_iter()
        .find(|number| !run.filed.contains(number)),
    };
    let number = match found {
        Some(number) => number,
        None => {
            let labels = labels_to_add(store, &issue.labels).await?;
            let body = markdown.upload(store).await?;
            retried(
                store
                    .create_issue(NewIssue {
                        title: issue.title.clone(),
                        body,
                        labels,
                    })
                    .await,
            )?
        }
    };
    if !issue.assignees.is_empty() {
        let refused = retried(store.assign_people(number, &issue.assignees).await)?;
        if !refused.is_empty() {
            tracing::warn!(issue = number.0, ?refused, "the store refused assignees");
        }
    }
    if !issue.fields.is_empty() {
        retried(store.set_issue_fields(number, &issue.fields).await)?;
    }
    let mut warnings = Vec::new();
    for &blocker in &issue.blocked_by {
        if let Err(error) = store.add_blocked_by(number, blocker).await {
            let warning =
                format!("{number} could not be marked as blocked by {blocker}: {error:#}");
            tracing::warn!(warning, "a link of a new issue failed");
            warnings.push(warning);
        }
    }
    Ok(Written::Filed {
        temporary_id: issue.temporary_id.clone(),
        number,
        warnings,
    })
}

/// Opens the pull request `opened`, or takes the open one of its branch as
/// the run's: as it is where the write did not open it, and finished, with
/// its labels and out of draft, where a write in doubt did.
async fn open(
    store: &dyn Store,
    opened: &OpenPull,
    run: &RunFacts,
    doubt: Doubt,
) -> Result<Written, WriteError> {
    let markdown = Markdown::of(&opened.body, run)?;
    let found = retried(store.open_pull_of(&opened.branch).await)?;
    let pull = match (found, doubt) {
        (Some(pull), Doubt::Fresh) => return Ok(Written::Opened { pull }),
        (Some(pull), Doubt::Begun { at }) => {
            let read = retried(store.pull(pull).await)?;
            if read.created_at < stamped_since(at) {
                return Ok(Written::Opened { pull });
            }
            pull
        }
        (None, _) => {
            let body = markdown.upload(store).await?;
            retried(
                store
                    .open_pull(NewPull {
                        head: opened.branch.clone(),
                        title: opened.title.clone(),
                        body,
                    })
                    .await,
            )?
        }
    };
    for label in labels_to_add(store, &opened.labels).await? {
        retried(store.add_label(pull, &label).await)?;
    }
    if !opened.reviewers.is_empty() {
        retried(store.request_review(pull, &opened.reviewers, &[]).await)?;
    }
    if !opened.draft {
        ready(store, pull).await?;
    }
    Ok(Written::Opened { pull })
}

async fn reply(
    store: &dyn Store,
    pull: Number,
    thread: &str,
    body: &str,
    run: &RunFacts,
    doubt: Doubt,
) -> Result<Written, WriteError> {
    let markdown = Markdown::of(body, run)?;
    let posted = match doubt {
        Doubt::Fresh => false,
        Doubt::Begun { at } => retried(
            store
                .linewright_replies(pull, thread, stamped_since(at))
                .await,
        )?
        .iter()
        .any(|posted| markdown.posted_as(posted)),
    };
    if !posted {
        let posting = markdown.upload(store).await?;
        retried(store.reply_in_thread(pull, thread, &posting).await)?;
    }
    Ok(Written::Done)
}

/// Posts `review` on the pull request, with the attachments of its texts
/// uploaded: a review in `doubt` is first looked up among Linewright's
/// reviews by its text.
async fn submit(
    store: &dyn Store,
    pull: Number,
    review: &NewReview,
    run: &RunFacts,
    doubt: Doubt,
) -> Result<Written, WriteError> {
    let markdown = Markdown::of(&review.body, run)?;
    let comments = review
        .comments
        .iter()
        .map(|comment| Markdown::of(&comment.body, run))
        .collect::<Result<Vec<_>, _>>()?;
    if let Doubt::Begun { at } = doubt {
        let posted = retried(store.linewright_reviews(pull, stamped_since(at)).await)?;
        let found = posted.iter().any(|posted| {
            markdown.posted_as(&posted.body)
                && posted.comments.len() == comments.len()
                && comments
                    .iter()
                    .zip(&posted.comments)
                    .all(|(comment, text)| comment.posted_as(text))
        });
        if found {
            return Ok(Written::Done);
        }
    }
    let mut posting = NewReview {
        body: markdown.upload(store).await?,
        ..review.clone()
    };
    for (comment, text) in posting.comments.iter_mut().zip(comments) {
        comment.body = text.upload(store).await?;
    }
    retried(store.submit_review(pull, &posting).await)?;
    Ok(Written::Done)
}

/// Pushes the head of the run's clone to `branch`, so that the store's
/// branch is the run's, refused where it holds a secret or would remove a
/// commit that someone else pushed since the run took the branch. Where
/// `base` is given, there is nothing to push where the run's branch holds
/// no commit that the store's `base` lacks; else, for a push not in
/// `doubt`, where the store's branch is already the run's.
async fn push(
    store: &dyn Store,
    branch: &str,
    base: Option<&str>,
    run: &RunFacts,
    doubt: Doubt,
) -> Result<Written, WriteError> {
    let clone = run
        .clone
        .as_deref()
        .ok_or_else(|| WriteError::Fail(anyhow!("the run has no clone to push from")))?;
    let head = retried(git::head(clone).await)?;
    retried(store.fetch(clone).await)?;
    let heads = retried(store.heads(&[branch.to_string()]).await)?;
    let theirs = heads.get(branch);
    if let Some(base) = base {
        let remote = format!("refs/remotes/origin/{base}");
        let ahead = retried(
            git::git(
                clone,
                &["rev-list", "--count", head.as_str(), "--not", &remote],
            )
            .await,
        )?;
        if ahead.trim() == "0" {
            return Ok(Written::Unchanged { head });
        }
    }
    if theirs == Some(&head) {
        return Ok(match (base, doubt) {
            (None, Doubt::Fresh) => Written::Unchanged { head },
            (Some(_), _) | (None, Doubt::Begun { .. }) => Written::Pushed { head },
        });
    }
    let additions = retried(git::additions(clone, head.as_str(), &["--remotes"]).await)?;
    if let Some(held) = run.secrets.held(&additions) {
        return Err(WriteError::SendBack(Reason::HeldCredential(held)));
    }
    let mode = match theirs {
        Some(theirs) => {
            let commits = pushed_over(clone, theirs, &head, run.taken.as_ref()).await?;
            if !commits.is_empty() {
                return Err(WriteError::SendBack(Reason::PushedOver { commits }));
            }
            PushMode::Lease {
                expected: theirs.to_string(),
            }
        }
        None => PushMode::Lease {
            expected: String::new(),
        },
    };
    match store.push(clone, &head, branch, mode).await {
        Ok(()) => Ok(Written::Pushed { head }),
        Err(PushError::PushProtection { secrets }) => {
            Err(WriteError::SendBack(Reason::PushedSecret(secrets)))
        }
        Err(error @ PushError::MissingPermission { .. }) => Err(WriteError::Fail(anyhow!(
            "{error}; grant Linewright's token that permission, then resume the run"
        ))),
        Err(PushError::Failed(error)) => Err(WriteError::Retry(error)),
    }
}

/// Brings the run's `clone` up to `head`, the head of its branch in the
/// store, and says whether it did: the run goes on from `head` where the
/// clone fast-forwards to it. A clone that holds commits of its own stays
/// as it is, and the run goes on from what it last took.
async fn taken_up(store: &dyn Store, clone: &Path, head: &CommitId) -> Result<bool, WriteError> {
    retried(store.fetch(clone).await)?;
    match git::git(clone, &["merge", "--ff-only", "--quiet", head.as_str()]).await {
        Ok(_) => Ok(true),
        Err(error) => {
            tracing::warn!(
                error = format!("{error:#}"),
                "the run's clone does not fast-forward to its updated branch"
            );
            Ok(false)
        }
    }
}

/// The commits on `theirs`, the store's head of the branch, that a push of
/// `head` would remove and that the run did not take with `taken`, oldest
/// first.
async fn pushed_over(
    clone: &Path,
    theirs: &CommitId,
    head: &CommitId,
    taken: Option<&CommitId>,
) -> Result<Vec<String>, WriteError> {
    let mut args = vec![
        "rev-list",
        "--reverse",
        theirs.as_str(),
        "--not",
        head.as_str(),
    ];
    args.extend(taken.map(CommitId::as_str));
    let listed = git::git(clone, &args)
        .await
        .context("listing the commits a push would remove")
        .map_err(WriteError::Retry)?;
    Ok(listed.lines().map(str::to_string).collect())
}
