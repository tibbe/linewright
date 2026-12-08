//! The check of a result against the store: what to read for the outputs
//! that a result asks for, and the reasons that what the store shows gives
//! to send the result back, before any output is made.

use super::asked::{Asked, ItemRef, Output, Requested};
use super::names::SettingName;
use super::plan::{Made, OutputError, Reads, Shown, Unallowed, item_of, status_of, unallowed};
use super::settings::{Can, Settings, Target};
use crate::domain::Number;
use crate::store::operations::{Reason, RunFacts};

/// What the store must show for [`store_reasons`] to check `asked`, from
/// `can`: each item read once.
pub fn store_reads(asked: &Asked, can: &Can, run: &RunFacts) -> Reads {
    let mut reads = Reads::default();
    for checked in checks(asked, can, run) {
        match checked.names {
            Named::Comment(_) => {
                if let Some(pull) = checked.item()
                    && !reads.pulls.contains(&pull)
                {
                    reads.pulls.push(pull);
                }
            }
            Named::Thread(id) => {
                if !reads.threads.iter().any(|read| read == id) {
                    reads.threads.push(id.to_string());
                }
            }
            Named::Status(_)
                if checked.settings.flag(SettingName::AllowClose)
                    && checked.settings.flag(SettingName::AllowReopen) => {}
            Named::Status(_) => {
                reads.statuses = true;
                if let Some(ItemRef::Number(number)) = checked.item_ref()
                    && !reads.items.contains(&number)
                {
                    reads.items.push(number);
                }
            }
        }
    }
    reads
}

/// The reason for each output of `asked`, from `can`, that what `shown`
/// shows of [`store_reads`] fails, in the order of the result. What
/// `shown` lacks gives no reason: the output fails or skips as it is made.
pub fn store_reasons(asked: &Asked, can: &Can, run: &RunFacts, shown: &Shown) -> Vec<Reason> {
    checks(asked, can, run)
        .filter_map(|checked| checked.reason(shown))
        .collect()
}

/// An output that names what the store must show to check it, with the
/// settings and the run that tell its item.
struct Checked<'a> {
    requested: &'a Requested,
    settings: &'a Settings,
    run: &'a RunFacts,
    names: Named<'a>,
}

/// What an output names that the store must show.
enum Named<'a> {
    /// A review comment, by its ID.
    Comment(&'a str),
    /// A review thread, by its ID.
    Thread(&'a str),
    /// The status, by its name, that a `set_issue_status` gives its issue.
    Status(&'a str),
}

impl Checked<'_> {
    /// The item that the output writes to: `None` where it cannot be told.
    fn item(&self) -> Option<Number> {
        match self.item_ref()? {
            ItemRef::Number(number) => Some(number),
            ItemRef::Temporary(_) => None,
        }
    }

    /// The item that the output writes to, an issue that the result files
    /// among them: `None` where it cannot be told.
    fn item_ref(&self) -> Option<ItemRef> {
        match item_of(
            &self.requested.output,
            self.settings,
            self.run,
            &Made::default(),
        ) {
            Ok(number) => Some(ItemRef::Number(number)),
            Err(OutputError::NotFiled { id }) => Some(ItemRef::Temporary(id)),
            Err(
                OutputError::Store { .. }
                | OutputError::DidNotSucceed { .. }
                | OutputError::Lacks { .. }
                | OutputError::CommentFailed
                | OutputError::NothingToPush
                | OutputError::Refused { .. },
            ) => None,
        }
    }

    /// The reason that what `shown` shows gives to send the output back,
    /// if any.
    fn reason(&self, shown: &Shown) -> Option<Reason> {
        match self.names {
            Named::Comment(id) => {
                let pull = shown.pulls.get(&self.item()?)?;
                pull.thread_of(id)
                    .is_none()
                    .then(|| Reason::UnknownReviewComment { id: id.to_string() })
            }
            Named::Thread(id) => self.thread_reason(id, shown),
            Named::Status(name) => self.status_reason(name, shown),
        }
    }

    /// The reason to send back a `resolve_pull_request_review_thread` of
    /// the thread `id`, where it is no thread of the output's pull request,
    /// or with `target` `"*"` of any pull request of the repository.
    fn thread_reason(&self, id: &str, shown: &Shown) -> Option<Reason> {
        let thread = id.to_string();
        match (shown.threads.get(id)?, self.settings.target()) {
            (None, Target::Any) => Some(Reason::UnknownThreadAny { thread }),
            (Some(_), Target::Any) => None,
            (None, Target::Triggering | Target::Number(_)) => {
                Some(Reason::UnknownThread { thread })
            }
            (Some(shown), Target::Triggering | Target::Number(_)) => {
                (shown.pull != self.item()?).then_some(Reason::UnknownThread { thread })
            }
        }
    }

    /// The reason to send back a `set_issue_status` of the status `name`
    /// that would close its open issue without `allow-close`, or open its
    /// closed issue without `allow-reopen`, if it would. An issue that the
    /// result files is open.
    fn status_reason(&self, name: &str, shown: &Shown) -> Option<Reason> {
        let closes = status_of(name, shown).ok()?.category.closes();
        let issue = self.item_ref()?;
        let open = match &issue {
            ItemRef::Number(number) => shown.items.get(number)?.open,
            ItemRef::Temporary(_) => true,
        };
        let status = name.to_string();
        match (unallowed(open, closes, self.settings)?, issue) {
            (Unallowed::Closes, issue) => Some(Reason::StatusCloses { status, issue }),
            (Unallowed::Opens, ItemRef::Number(number)) => {
                Some(Reason::StatusReopens { status, number })
            }
            (Unallowed::Opens, ItemRef::Temporary(_)) => None,
        }
    }
}

/// Each output of `asked`, from `can`, that names what the store must
/// show to check it, in the order of the result.
fn checks<'a>(
    asked: &'a Asked,
    can: &'a Can,
    run: &'a RunFacts,
) -> impl Iterator<Item = Checked<'a>> {
    asked.requested().iter().filter_map(move |requested| {
        let names = match &requested.output {
            Output::ReplyToPullRequestReviewComment(reply) => Named::Comment(&reply.comment_id.0),
            Output::ResolvePullRequestReviewThread(resolve) => Named::Thread(&resolve.thread_id),
            Output::SetIssueStatus(set) => Named::Status(&set.status),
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
            | Output::SetIssueField(_)
            | Output::CreatePullRequest(_)
            | Output::PushToPullRequestBranch(_)
            | Output::MarkPullRequestAsReadyForReview(_)
            | Output::UpdatePullRequest(_)
            | Output::ClosePullRequest(_)
            | Output::MergePullRequest(_)
            | Output::AddReviewer(_)
            | Output::CreatePullRequestReviewComment(_)
            | Output::SubmitPullRequestReview(_) => return None,
        };
        Some(Checked {
            requested,
            settings: can.get(requested.output.name())?,
            run,
            names,
        })
    })
}
