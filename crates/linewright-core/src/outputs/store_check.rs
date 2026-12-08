//! The check of a result against the store: what to read for the outputs
//! that a result asks for, and the reasons that what the store shows gives
//! to send the result back, before any output is made.

use super::asked::{Asked, Output, Requested};
use super::plan::{Made, Reads, Shown, item_of};
use super::settings::Can;
use crate::domain::Number;
use crate::store::operations::{Reason, RunFacts};

/// What the store must show for [`store_reasons`] to check `asked`, from
/// `can`: each item read once.
pub fn store_reads(asked: &Asked, can: &Can, run: &RunFacts) -> Reads {
    let mut reads = Reads::default();
    for (requested, _) in references(asked) {
        if let Some(pull) = referenced_pull(requested, can, run)
            && !reads.pulls.contains(&pull)
        {
            reads.pulls.push(pull);
        }
    }
    reads
}

/// The reason for each output of `asked`, from `can`, that what `shown`
/// shows of [`store_reads`] fails, in the order of the result. What
/// `shown` lacks gives no reason: the output fails or skips as it is made.
pub fn store_reasons(asked: &Asked, can: &Can, run: &RunFacts, shown: &Shown) -> Vec<Reason> {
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

/// The pull request whose review comment or thread `requested`, from
/// `can`, names: `None` where it cannot be told.
fn referenced_pull(requested: &Requested, can: &Can, run: &RunFacts) -> Option<Number> {
    let settings = can.get(requested.output.name())?;
    item_of(&requested.output, settings, run, &Made::default()).ok()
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
