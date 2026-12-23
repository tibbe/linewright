//! Issues, as Linewright opens and changes them and reads them back.
//!
//! The sandbox is a personal repository, and those have no issue types
//! (<https://docs.github.com/en/issues/tracking-your-work-with-issues/configuring-issues/managing-issue-types-in-an-organization>),
//! so [`Store::set_issue_type`] has no contract, and nor do issue fields,
//! which are an organization's
//! (<https://docs.github.com/en/rest/orgs/issue-fields>), but where the
//! repository lacks them. Issue statuses, in public preview, are on every
//! repository, and GitHub says to match a status on its ID or category,
//! never on its name, which may change
//! (<https://docs.github.com/en/rest/issues/issues>).
//!
//! [`Store::set_issue_type`]: linewright_core::store::Store::set_issue_type

use anyhow::{Result, anyhow, bail, ensure};
use linewright_core::domain::{
    Assignment, CloseAs, ClosedKind, CommentId, Issue, IssueCloseReason, IssueClosing, IssueEvent,
    Linked, Login, Number, SubIssue, SubIssueState,
};
use linewright_core::outputs::{FieldValue, IssueField};
use linewright_core::store::changes::ItemRead;
use linewright_core::store::json::IssueState;
use linewright_core::store::{
    AnyItem, HideReason, IssueChange, IssueDetails, IssueRead, IssueStatus, MilestoneChange,
    NewIssue, StatusCategory,
};

use crate::check::{contracts, equal};
use crate::sandbox::Sandbox;

contracts![
    a_created_issue_reads_back_as_linewright_opened_it,
    an_added_label_is_on_the_issue_with_who_added_it,
    a_label_added_twice_is_on_the_issue_once,
    a_removed_label_is_off_the_issue_with_its_removal_recorded,
    removing_a_label_the_issue_lacks_changes_nothing,
    a_comment_reads_back_as_linewrights,
    a_comment_edited_by_its_id_reads_back_with_its_new_body,
    a_posted_comment_is_given_by_the_id_its_item_reads_back_with,
    an_issue_without_comments_has_no_latest_linewright_comment,
    linewrights_latest_comment_is_the_one_it_posted_last,
    an_issue_field_that_the_repository_lacks_is_refused,
    a_repository_of_a_person_has_no_issue_fields,
    an_update_changes_what_it_gives_and_reads_back,
    an_update_that_removes_the_milestone_reads_back_none,
    an_update_that_closes_and_reopens_reads_back_so,
    an_update_with_a_milestone_the_repository_lacks_is_refused,
    the_milestones_are_listed_with_their_titles,
    an_issue_marked_as_a_duplicate_names_the_issue_it_duplicates,
    a_closed_issue_closed_as_a_duplicate_names_the_issue_it_duplicates,
    a_hidden_comment_reads_back_hidden_for_its_reason,
    a_new_issue_has_a_backlog_status_and_no_milestone_type_duplicate_or_hidden_comment,
    linewright_assigned_is_an_assignee_it_assigned_itself,
    linewright_unassigned_is_no_longer_an_assignee,
    linewright_assigned_among_the_people_is_not_refused,
    an_edited_body_reads_back,
    an_issue_closed_as_completed_reads_back_closed_as_completed,
    an_issue_closed_as_not_planned_reads_back_closed_as_not_planned,
    an_issue_closed_as_a_duplicate_reads_back_closed_as_a_duplicate,
    the_issue_statuses_are_githubs_by_id_and_category_in_its_order,
    an_issue_closed_as_completed_has_a_completed_status,
    an_issue_closed_as_not_planned_has_a_not_planned_status,
    an_issue_closed_as_a_duplicate_has_a_duplicate_status,
    an_update_that_closes_an_issue_gives_it_a_completed_status,
    a_reopened_issue_has_a_backlog_status,
    an_open_status_set_on_an_open_issue_reads_back,
    the_draft_status_set_on_an_open_issue_reads_back,
    an_open_status_set_on_a_closed_issue_reads_back_and_reopens_it,
    a_closing_status_set_on_an_open_issue_reads_back_and_closes_it_for_its_reason,
    a_sub_issue_and_its_parent_name_each_other_with_who_added_it,
    a_removed_sub_issue_and_its_parent_no_longer_name_each_other,
    a_blocker_is_listed_open_until_it_closes,
    a_sub_issue_added_twice_is_one_sub_issue,
    a_blocker_added_twice_is_one_blocker,
    no_issue_is_read_for_a_number_the_store_lacks,
    every_write_linewright_makes_to_an_issue_moves_when_it_was_last_updated,
    linking_issues_leaves_when_each_was_last_updated,
];

/// Opens an issue, as Linewright, titled for `what`.
async fn open(sandbox: &Sandbox, what: &str) -> Result<Number> {
    sandbox
        .store()
        .create_issue(NewIssue {
            title: sandbox.unique(what),
            body: format!("Opened to check {what}."),
            labels: vec![],
        })
        .await
}

async fn linewright(sandbox: &Sandbox) -> Result<Login> {
    Ok(sandbox.store().identity().await?.login)
}

/// The open issue #`number`, as [`Store::issue`] reads it.
async fn held(sandbox: &Sandbox, number: Number) -> Result<Issue> {
    match sandbox.store().issue(number).await? {
        IssueRead::Held { issue, .. } => Ok(*issue),
        other @ (IssueRead::LeftOut { .. } | IssueRead::Closed(_) | IssueRead::Gone) => {
            bail!("{number} is not held: {other:?}")
        }
    }
}

/// The events of `issue` that label or unlabel it `label`.
fn labelings<'a>(issue: &'a Issue, label: &str) -> Vec<&'a IssueEvent> {
    issue
        .events
        .iter()
        .filter(|event| match event {
            IssueEvent::Labeled { label: l, .. } | IssueEvent::Unlabeled { label: l, .. } => {
                l == label
            }
            IssueEvent::Reopened { .. }
            | IssueEvent::Commented { .. }
            | IssueEvent::Assignment(_) => false,
        })
        .collect()
}

/// The changes to `issue`'s assignees.
fn assignments(issue: &Issue) -> Vec<&Assignment> {
    issue
        .events
        .iter()
        .filter_map(|event| match event {
            IssueEvent::Assignment(assignment) => Some(assignment),
            IssueEvent::Labeled { .. }
            | IssueEvent::Unlabeled { .. }
            | IssueEvent::Reopened { .. }
            | IssueEvent::Commented { .. } => None,
        })
        .collect()
}

async fn a_created_issue_reads_back_as_linewright_opened_it(sandbox: Sandbox) -> Result<()> {
    let label = sandbox.new_label("filed", "Made by a contract").await?;
    let title = sandbox.unique("created");

    let number = sandbox
        .store()
        .create_issue(NewIssue {
            title: title.clone(),
            body: "Created by a contract.".into(),
            labels: vec![label.clone()],
        })
        .await?;

    let linewright = linewright(&sandbox).await?;
    let issue = sandbox
        .eventually(async || {
            let issue = held(&sandbox, number).await?;
            match labelings(&issue, &label)[..] {
                [IssueEvent::Labeled { by, .. }] => {
                    equal("who labeled it", by, &Some(linewright.clone()))?;
                }
                ref events => bail!("labeled by {events:?}"),
            }
            Ok(issue)
        })
        .await?;
    equal("the number", &issue.number, &number)?;
    equal("the title", &issue.title, &title)?;
    equal("the body", issue.body.as_str(), "Created by a contract.")?;
    equal("the author", &issue.author, &linewright)?;
    ensure!(issue.open, "it is closed");
    equal("the labels", &issue.labels, &vec![label.clone()])?;
    equal("the assignees", &issue.assignees.len(), &0)?;
    equal("the comments", &issue.comments.len(), &0)?;
    equal("the blockers", &issue.blocked_by.len(), &0)?;
    equal("the sub-issues", &issue.sub_issues.len(), &0)?;
    equal("the parent", &issue.parent, &None)?;
    ensure!(
        issue.created_at <= issue.updated_at,
        "updated before created"
    );
    let any = sandbox.store().any_item(number).await?;
    equal("any item", &any, &Some(AnyItem::HeldIssue(Box::new(issue))))
}

async fn an_added_label_is_on_the_issue_with_who_added_it(sandbox: Sandbox) -> Result<()> {
    let label = sandbox.new_label("added", "Made by a contract").await?;
    let number = open(&sandbox, "add-label").await?;

    sandbox.store().add_label(number, &label).await?;

    let linewright = linewright(&sandbox).await?;
    sandbox
        .eventually(async || {
            let issue = held(&sandbox, number).await?;
            equal("the labels", &issue.labels, &vec![label.clone()])?;
            match labelings(&issue, &label)[..] {
                [IssueEvent::Labeled { by, .. }] => {
                    equal("who labeled it", by, &Some(linewright.clone()))
                }
                ref events => bail!("labeled by {events:?}"),
            }
        })
        .await
}

async fn a_label_added_twice_is_on_the_issue_once(sandbox: Sandbox) -> Result<()> {
    let label = sandbox.new_label("twice", "Made by a contract").await?;
    let number = open(&sandbox, "label-twice").await?;

    sandbox.store().add_label(number, &label).await?;
    sandbox.store().add_label(number, &label).await?;

    sandbox
        .eventually(async || {
            let issue = held(&sandbox, number).await?;
            equal("the labels", &issue.labels, &vec![label.clone()])?;
            equal("the labelings", &labelings(&issue, &label).len(), &1)
        })
        .await
}

async fn a_removed_label_is_off_the_issue_with_its_removal_recorded(
    sandbox: Sandbox,
) -> Result<()> {
    let label = sandbox.new_label("removed", "Made by a contract").await?;
    let number = open(&sandbox, "remove-label").await?;
    sandbox.store().add_label(number, &label).await?;

    sandbox.store().remove_label(number, &label).await?;

    sandbox
        .eventually(async || {
            let issue = held(&sandbox, number).await?;
            equal("the labels", &issue.labels.len(), &0)?;
            match labelings(&issue, &label)[..] {
                [
                    IssueEvent::Labeled { .. },
                    ref then_maybe_labeled_again @ ..,
                ] if then_maybe_labeled_again
                    .iter()
                    .any(|event| matches!(event, IssueEvent::Unlabeled { .. })) =>
                {
                    Ok(())
                }
                ref events => bail!("labeled and unlabeled by {events:?}"),
            }
        })
        .await
}

async fn removing_a_label_the_issue_lacks_changes_nothing(sandbox: Sandbox) -> Result<()> {
    let label = sandbox.new_label("lacked", "Made by a contract").await?;
    let number = open(&sandbox, "remove-lacked").await?;

    sandbox.store().remove_label(number, &label).await?;

    let issue = held(&sandbox, number).await?;
    equal("the labels", &issue.labels.len(), &0)?;
    equal("the labelings", &labelings(&issue, &label).len(), &0)
}

async fn a_comment_reads_back_as_linewrights(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "comment").await?;

    sandbox
        .store()
        .comment(number, "A contract's comment.")
        .await?;

    let issue = held(&sandbox, number).await?;
    let linewright = linewright(&sandbox).await?;
    match &issue.comments[..] {
        [comment] => {
            equal("the author", &comment.author, &linewright)?;
            equal("the body", comment.body.as_str(), "A contract's comment.")?;
            ensure!(
                comment.created_at >= issue.created_at,
                "commented before the issue was opened"
            );
            Ok(())
        }
        comments => bail!("the comments are {comments:?}"),
    }
}

async fn a_comment_edited_by_its_id_reads_back_with_its_new_body(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "an edited comment").await?;
    sandbox
        .store()
        .comment(number, "A contract's comment.")
        .await?;
    let id = match sandbox.store().item(number).await? {
        Some(ItemRead::Issue(issue)) => match &issue.json.comments[..] {
            [comment] => comment.id.clone(),
            comments => bail!("the comments are {comments:?}"),
        },
        other => bail!("read {other:?}"),
    };

    sandbox.store().edit_comment(&id, "Edited.").await?;

    sandbox
        .eventually(async || {
            let issue = held(&sandbox, number).await?;
            let bodies: Vec<&str> = issue.comments.iter().map(|c| c.body.as_str()).collect();
            equal("the comments", &bodies, &vec!["Edited."])
        })
        .await
}

/// The IDs of the comments of the issue #`number`, as its JSON gives them.
async fn comment_ids(sandbox: &Sandbox, number: Number) -> Result<Vec<CommentId>> {
    match sandbox.store().item(number).await? {
        Some(ItemRead::Issue(issue)) => Ok(issue
            .json
            .comments
            .iter()
            .map(|comment| CommentId(comment.id.clone()))
            .collect()),
        other => bail!("read {other:?}"),
    }
}

async fn a_posted_comment_is_given_by_the_id_its_item_reads_back_with(
    sandbox: Sandbox,
) -> Result<()> {
    let number = open(&sandbox, "a comment's ID").await?;

    let id = sandbox
        .store()
        .comment(number, "A contract's comment.")
        .await?;

    sandbox
        .eventually(async || {
            equal(
                "the comments",
                &comment_ids(&sandbox, number).await?,
                &vec![id.clone()],
            )
        })
        .await
}

async fn an_issue_without_comments_has_no_latest_linewright_comment(
    sandbox: Sandbox,
) -> Result<()> {
    let number = open(&sandbox, "no latest comment").await?;

    let latest = sandbox.store().latest_linewright_comment(number).await?;

    equal("the latest comment", &latest, &None)
}

async fn linewrights_latest_comment_is_the_one_it_posted_last(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "the latest comment").await?;
    sandbox.store().comment(number, "The first.").await?;
    sandbox.tick().await;
    let last = sandbox.store().comment(number, "The second.").await?;

    sandbox
        .eventually(async || {
            let latest = sandbox.store().latest_linewright_comment(number).await?;
            equal("the latest comment", &latest, &Some(last.clone()))
        })
        .await
}

async fn an_issue_field_that_the_repository_lacks_is_refused(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "an issue field").await?;

    let set = sandbox
        .store()
        .set_issue_fields(
            number,
            &[IssueField {
                name: "Contract size".into(),
                value: FieldValue::Text("Large".into()),
            }],
        )
        .await;

    match set {
        Ok(()) => bail!("the field was set"),
        Err(error) => equal(
            "the error",
            error.to_string().as_str(),
            "the repository has no issue field `Contract size`",
        ),
    }
}

async fn linewright_assigned_is_an_assignee_it_assigned_itself(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "assign").await?;

    sandbox.store().assign(number).await?;

    let linewright = linewright(&sandbox).await?;
    sandbox
        .eventually(async || {
            let issue = held(&sandbox, number).await?;
            equal("the assignees", &issue.assignees, &vec![linewright.clone()])?;
            match assignments(&issue)[..] {
                [
                    Assignment::Assigned {
                        assignee, actor, ..
                    },
                ] => {
                    equal("the assignee", assignee, &linewright)?;
                    equal("who assigned it", actor, &linewright)
                }
                ref changes => bail!("the assignments are {changes:?}"),
            }
        })
        .await
}

async fn linewright_unassigned_is_no_longer_an_assignee(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "unassign").await?;
    sandbox.store().assign(number).await?;

    sandbox.store().unassign(number).await?;

    let linewright = linewright(&sandbox).await?;
    sandbox
        .eventually(async || {
            let issue = held(&sandbox, number).await?;
            equal("the assignees", &issue.assignees.len(), &0)?;
            match assignments(&issue)[..] {
                [
                    Assignment::Assigned { .. },
                    Assignment::Unassigned {
                        assignee, actor, ..
                    },
                ] => {
                    equal("the unassignee", assignee, &linewright)?;
                    equal("who unassigned it", actor, &linewright)
                }
                ref changes => bail!("the assignments are {changes:?}"),
            }
        })
        .await
}

async fn linewright_assigned_among_the_people_is_not_refused(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "assign-people").await?;
    let linewright = linewright(&sandbox).await?;

    let refused = sandbox
        .store()
        .assign_people(number, std::slice::from_ref(&linewright))
        .await?;

    equal("those refused", &refused, &vec![])?;
    let issue = held(&sandbox, number).await?;
    equal("the assignees", &issue.assignees, &vec![linewright])
}

async fn an_edited_body_reads_back(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "edit-body").await?;

    sandbox
        .store()
        .edit_body(number, "Edited by a contract.")
        .await?;

    let issue = held(&sandbox, number).await?;
    equal("the body", issue.body.as_str(), "Edited by a contract.")
}

/// Closes an issue opened for `what` as `close_as` says, and checks that both
/// [`Store::issue`] and [`Store::any_item`] read it back closed so.
async fn closed_as(sandbox: Sandbox, what: &str, close_as: CloseAs) -> Result<()> {
    let number = open(&sandbox, what).await?;
    let reason = close_as.reason();

    sandbox.store().close_issue(number, close_as).await?;

    match sandbox.store().issue(number).await? {
        IssueRead::Closed(closed) => {
            equal("the number", &closed.number, &number)?;
            match closed.kind {
                ClosedKind::Issue {
                    reason: read,
                    merged_by,
                    ..
                } => {
                    equal("the reason", &read, &Some(reason))?;
                    equal("the merge that closed it", &merged_by, &None)?;
                }
                ClosedKind::Pull { .. } => bail!("read as a pull request"),
            }
        }
        other @ (IssueRead::Held { .. } | IssueRead::LeftOut { .. } | IssueRead::Gone) => {
            bail!("{number} is not read closed: {other:?}")
        }
    }
    match sandbox.store().any_item(number).await? {
        Some(AnyItem::ClosedIssue { issue, closing }) => {
            ensure!(!issue.open, "the issue is open");
            let IssueClosing {
                at,
                merged_by,
                reason: read,
            } = closing;
            equal("the reason", &read, &Some(reason))?;
            equal("the merge that closed it", &merged_by, &None)?;
            ensure!(at >= issue.created_at, "closed before it was opened");
            Ok(())
        }
        other => bail!("{number} is not any closed item: {other:?}"),
    }
}

async fn an_issue_closed_as_completed_reads_back_closed_as_completed(
    sandbox: Sandbox,
) -> Result<()> {
    closed_as(sandbox, "completed", CloseAs::Completed).await
}

async fn an_issue_closed_as_not_planned_reads_back_closed_as_not_planned(
    sandbox: Sandbox,
) -> Result<()> {
    closed_as(sandbox, "not-planned", CloseAs::NotPlanned).await
}

async fn an_issue_closed_as_a_duplicate_reads_back_closed_as_a_duplicate(
    sandbox: Sandbox,
) -> Result<()> {
    closed_as(sandbox, "duplicate", CloseAs::Duplicate { of: None }).await
}

/// The repository's status of `category`: the first, where it has more.
async fn status_of(sandbox: &Sandbox, category: StatusCategory) -> Result<IssueStatus> {
    sandbox
        .store()
        .issue_statuses()
        .await?
        .into_iter()
        .find(|status| status.category == category)
        .ok_or_else(|| anyhow!("the repository has no status of category {category:?}"))
}

/// The repository's status with the ID `id`.
async fn status_by_id(sandbox: &Sandbox, id: u64) -> Result<IssueStatus> {
    sandbox
        .store()
        .issue_statuses()
        .await?
        .into_iter()
        .find(|status| status.id == id)
        .ok_or_else(|| anyhow!("the repository has no status with the ID {id}"))
}

/// The issue #`number`'s status, found by its name in the repository's
/// statuses: `None` where it has none.
async fn issue_status(sandbox: &Sandbox, number: Number) -> Result<Option<IssueStatus>> {
    let Some(name) = sandbox.store().issue_details(number).await?.status else {
        return Ok(None);
    };
    let statuses = sandbox.store().issue_statuses().await?;
    match statuses.iter().find(|status| status.name == name) {
        Some(status) => Ok(Some(status.clone())),
        None => bail!("the status `{name}` is not among the repository's: {statuses:?}"),
    }
}

/// The ID of the status Backlog, which GitHub gives new and reopened
/// issues
/// (<https://docs.github.com/en/rest/issues/issues#create-an-issue>,
/// <https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/about-issue-statuses>).
const BACKLOG_ID: u64 = 2;

/// The ID of the status Draft, an open issue's, of the category backlog
/// (<https://docs.github.com/en/rest/issues/issues#update-an-issue>).
const DRAFT_ID: u64 = 0;

/// The statuses as `GET /repos/{owner}/{repo}/planning-statuses` gave them
/// on 2026-12-15. They are in public preview, and GitHub may add more
/// (<https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/about-issue-statuses>).
async fn the_issue_statuses_are_githubs_by_id_and_category_in_its_order(
    sandbox: Sandbox,
) -> Result<()> {
    let statuses = sandbox.store().issue_statuses().await?;

    let listed: Vec<_> = statuses
        .iter()
        .map(|status| (status.id, status.category))
        .collect();
    equal(
        "the statuses",
        &listed,
        &vec![
            (DRAFT_ID, StatusCategory::Backlog),
            (BACKLOG_ID, StatusCategory::Backlog),
            (3, StatusCategory::Planned),
            (4, StatusCategory::Started),
            (8, StatusCategory::Started),
            (5, StatusCategory::Completed),
            (6, StatusCategory::NotPlanned),
            (7, StatusCategory::Duplicate),
        ],
    )
}

/// Waits until the issue #`number`'s status is of `category`.
pub(crate) async fn has_status_of(
    sandbox: &Sandbox,
    number: Number,
    category: StatusCategory,
) -> Result<()> {
    sandbox
        .eventually(async || {
            equal(
                "the status's category",
                &issue_status(sandbox, number)
                    .await?
                    .map(|status| status.category),
                &Some(category),
            )
        })
        .await
}

/// Waits until the issue #`number`'s status has the ID `id`.
async fn has_status(sandbox: &Sandbox, number: Number, id: u64) -> Result<()> {
    sandbox
        .eventually(async || {
            equal(
                "the status's ID",
                &issue_status(sandbox, number).await?.map(|status| status.id),
                &Some(id),
            )
        })
        .await
}

/// Closes an issue opened for `what` as `close_as`, and checks that its
/// status reads back of `category`.
async fn closed_with_status(
    sandbox: Sandbox,
    what: &str,
    close_as: CloseAs,
    category: StatusCategory,
) -> Result<()> {
    let number = open(&sandbox, what).await?;

    sandbox.store().close_issue(number, close_as).await?;

    has_status_of(&sandbox, number, category).await
}

async fn an_issue_closed_as_completed_has_a_completed_status(sandbox: Sandbox) -> Result<()> {
    closed_with_status(
        sandbox,
        "completed status",
        CloseAs::Completed,
        StatusCategory::Completed,
    )
    .await
}

async fn an_issue_closed_as_not_planned_has_a_not_planned_status(sandbox: Sandbox) -> Result<()> {
    closed_with_status(
        sandbox,
        "not-planned status",
        CloseAs::NotPlanned,
        StatusCategory::NotPlanned,
    )
    .await
}

async fn an_issue_closed_as_a_duplicate_has_a_duplicate_status(sandbox: Sandbox) -> Result<()> {
    closed_with_status(
        sandbox,
        "duplicate status",
        CloseAs::Duplicate { of: None },
        StatusCategory::Duplicate,
    )
    .await
}

async fn an_update_that_closes_an_issue_gives_it_a_completed_status(
    sandbox: Sandbox,
) -> Result<()> {
    let number = open(&sandbox, "an update's status").await?;

    sandbox
        .store()
        .update_issue(
            number,
            &IssueChange {
                state: Some(IssueState::Closed),
                ..IssueChange::default()
            },
        )
        .await?;

    has_status_of(&sandbox, number, StatusCategory::Completed).await
}

/// GitHub gives a reopened issue the status Backlog, whatever it had
/// before it was closed
/// (<https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/about-issue-statuses>).
async fn a_reopened_issue_has_a_backlog_status(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "a reopened status").await?;
    let planned = status_of(&sandbox, StatusCategory::Planned).await?;
    sandbox
        .store()
        .set_issue_status(number, &planned.name, None)
        .await?;
    has_status_of(&sandbox, number, StatusCategory::Planned).await?;
    sandbox
        .store()
        .close_issue(number, CloseAs::Completed)
        .await?;
    has_status_of(&sandbox, number, StatusCategory::Completed).await?;

    sandbox
        .store()
        .update_issue(
            number,
            &IssueChange {
                state: Some(IssueState::Open),
                ..IssueChange::default()
            },
        )
        .await?;

    has_status(&sandbox, number, BACKLOG_ID).await
}

/// Waits until the issue #`number` reads back with `status`, and open, or
/// closed for `reason` where it is given.
async fn reads_back_with(
    sandbox: &Sandbox,
    number: Number,
    status: &IssueStatus,
    reason: Option<IssueCloseReason>,
) -> Result<()> {
    sandbox
        .eventually(async || {
            let details = sandbox.store().issue_details(number).await?;
            equal("the status", &details.status, &Some(status.name.clone()))?;
            match (sandbox.store().issue(number).await?, reason) {
                (IssueRead::Held { .. } | IssueRead::LeftOut { open: true }, None) => Ok(()),
                (IssueRead::Closed(closed), Some(reason)) => match closed.kind {
                    ClosedKind::Issue { reason: read, .. } => {
                        equal("the reason", &read, &Some(reason))
                    }
                    ClosedKind::Pull { .. } => bail!("read as a pull request"),
                },
                (read, reason) => bail!("{number} is read {read:?}, not closed for {reason:?}"),
            }
        })
        .await
}

async fn an_open_status_set_on_an_open_issue_reads_back(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "an open status").await?;
    let planned = status_of(&sandbox, StatusCategory::Planned).await?;

    sandbox
        .store()
        .set_issue_status(number, &planned.name, None)
        .await?;

    reads_back_with(&sandbox, number, &planned, None).await
}

/// GitHub accepts the status Draft, which keeps an issue open
/// (<https://docs.github.com/en/rest/issues/issues#update-an-issue>).
async fn the_draft_status_set_on_an_open_issue_reads_back(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "a draft status").await?;
    let draft = status_by_id(&sandbox, DRAFT_ID).await?;

    sandbox
        .store()
        .set_issue_status(number, &draft.name, None)
        .await?;

    reads_back_with(&sandbox, number, &draft, None).await
}

async fn an_open_status_set_on_a_closed_issue_reads_back_and_reopens_it(
    sandbox: Sandbox,
) -> Result<()> {
    let number = open(&sandbox, "a reopening status").await?;
    sandbox
        .store()
        .close_issue(number, CloseAs::Completed)
        .await?;
    has_status_of(&sandbox, number, StatusCategory::Completed).await?;
    let started = status_of(&sandbox, StatusCategory::Started).await?;

    sandbox
        .store()
        .set_issue_status(number, &started.name, None)
        .await?;

    reads_back_with(&sandbox, number, &started, None).await
}

async fn a_closing_status_set_on_an_open_issue_reads_back_and_closes_it_for_its_reason(
    sandbox: Sandbox,
) -> Result<()> {
    let number = open(&sandbox, "a closing status").await?;
    let not_planned = status_of(&sandbox, StatusCategory::NotPlanned).await?;

    sandbox
        .store()
        .set_issue_status(number, &not_planned.name, None)
        .await?;

    reads_back_with(
        &sandbox,
        number,
        &not_planned,
        Some(IssueCloseReason::NotPlanned),
    )
    .await
}

async fn a_sub_issue_and_its_parent_name_each_other_with_who_added_it(
    sandbox: Sandbox,
) -> Result<()> {
    let parent = open(&sandbox, "parent").await?;
    let child = open(&sandbox, "child").await?;

    sandbox.store().add_sub_issue(parent, child).await?;

    let linewright = linewright(&sandbox).await?;
    let expected = SubIssue {
        number: child,
        author: linewright.clone(),
        added_by: Some(linewright.clone()),
        state: SubIssueState::Open,
    };
    let sub_issues = held(&sandbox, parent).await?.sub_issues;
    let unknown = SubIssue {
        added_by: None,
        ..expected.clone()
    };
    ensure!(
        sub_issues == [expected.clone()] || sub_issues == [unknown.clone()],
        "the sub-issues is {sub_issues:?}, not [{expected:?}] or [{unknown:?}]"
    );
    sandbox
        .eventually(async || {
            equal(
                "the sub-issues",
                &held(&sandbox, parent).await?.sub_issues,
                &vec![expected.clone()],
            )
        })
        .await?;
    let read = held(&sandbox, child).await?.parent;
    equal("the parent", &read.map(|p| p.number), &Some(parent))
}

async fn a_removed_sub_issue_and_its_parent_no_longer_name_each_other(
    sandbox: Sandbox,
) -> Result<()> {
    let parent = open(&sandbox, "parent").await?;
    let removed = open(&sandbox, "removed child").await?;
    let kept = open(&sandbox, "kept child").await?;
    sandbox.store().add_sub_issue(parent, removed).await?;
    sandbox.store().add_sub_issue(parent, kept).await?;

    sandbox.store().remove_sub_issue(parent, removed).await?;

    let left: Vec<Number> = held(&sandbox, parent)
        .await?
        .sub_issues
        .iter()
        .map(|s| s.number)
        .collect();
    equal("the sub-issues", &left, &vec![kept])?;
    let read = held(&sandbox, removed).await?.parent;
    equal("the parent", &read.map(|p| p.number), &None)
}

async fn a_blocker_is_listed_open_until_it_closes(sandbox: Sandbox) -> Result<()> {
    let issue = open(&sandbox, "blocked").await?;
    let blocker = open(&sandbox, "blocker").await?;

    sandbox.store().add_blocked_by(issue, blocker).await?;

    let open_blocker = Linked {
        number: blocker,
        open: true,
    };
    equal(
        "the blockers",
        &held(&sandbox, issue).await?.blocked_by,
        &vec![open_blocker],
    )?;
    sandbox
        .store()
        .close_issue(blocker, CloseAs::Completed)
        .await?;
    let closed_blocker = Linked {
        number: blocker,
        open: false,
    };
    equal(
        "the blockers",
        &held(&sandbox, issue).await?.blocked_by,
        &vec![closed_blocker],
    )
}

async fn a_sub_issue_added_twice_is_one_sub_issue(sandbox: Sandbox) -> Result<()> {
    let parent = open(&sandbox, "parent-twice").await?;
    let child = open(&sandbox, "child-twice").await?;

    sandbox.store().add_sub_issue(parent, child).await?;
    sandbox.tick().await;
    sandbox.store().add_sub_issue(parent, child).await?;

    sandbox
        .eventually(async || {
            let numbers: Vec<Number> = held(&sandbox, parent)
                .await?
                .sub_issues
                .iter()
                .map(|sub| sub.number)
                .collect();
            equal("the sub-issues", &numbers, &vec![child])
        })
        .await
}

async fn a_blocker_added_twice_is_one_blocker(sandbox: Sandbox) -> Result<()> {
    let issue = open(&sandbox, "blocked-twice").await?;
    let blocker = open(&sandbox, "blocker-twice").await?;

    sandbox.store().add_blocked_by(issue, blocker).await?;
    sandbox.tick().await;
    sandbox.store().add_blocked_by(issue, blocker).await?;

    equal(
        "the blockers",
        &held(&sandbox, issue).await?.blocked_by,
        &vec![Linked {
            number: blocker,
            open: true,
        }],
    )
}

async fn no_issue_is_read_for_a_number_the_store_lacks(sandbox: Sandbox) -> Result<()> {
    let lacked = Number(999_999_999);

    equal(
        "the issue",
        &sandbox.store().issue(lacked).await?,
        &IssueRead::Gone,
    )
}

/// A link between issues is not among these writes:
/// [`linking_issues_leaves_when_each_was_last_updated`] holds what one does.
async fn every_write_linewright_makes_to_an_issue_moves_when_it_was_last_updated(
    sandbox: Sandbox,
) -> Result<()> {
    let issue = open(&sandbox, "updated").await?;
    let label = sandbox.new_label("updated", "Made by a contract").await?;
    let owner = sandbox.reviewer();
    let store = sandbox.store();

    let mut last = sandbox
        .eventually(async || sandbox.updated_at(issue).await)
        .await?;
    let mut written = async |what: &str| {
        let moved = sandbox
            .eventually(async || {
                let now = sandbox.updated_at(issue).await?;
                ensure!(now > last, "{what} left it at {now}, not after {last}");
                Ok(now)
            })
            .await?;
        last = moved;
        sandbox.tick().await;
        anyhow::Ok(())
    };
    sandbox.tick().await;
    store.comment(issue, "A contract's comment.").await?;
    written("a comment").await?;
    store.add_label(issue, &label).await?;
    written("a label").await?;
    store.remove_label(issue, &label).await?;
    written("a label removed").await?;
    store.assign(issue).await?;
    written("an assignment").await?;
    store.unassign(issue).await?;
    written("an unassignment").await?;
    let refused = store
        .assign_people(issue, std::slice::from_ref(&owner))
        .await?;
    equal("those refused", &refused, &vec![])?;
    written("the owner assigned").await?;
    store
        .unassign_people(issue, std::slice::from_ref(&owner))
        .await?;
    written("the owner unassigned").await?;
    store.edit_body(issue, "Edited by a contract.").await?;
    written("an edit").await?;
    store.close_issue(issue, CloseAs::NotPlanned).await?;
    written("a close").await
}

/// Adding a blocker, adding a sub-issue and removing it each leave both
/// issues' time of last update where it was.
async fn linking_issues_leaves_when_each_was_last_updated(sandbox: Sandbox) -> Result<()> {
    let one = open(&sandbox, "linked").await?;
    let other = open(&sandbox, "linked-other").await?;
    let store = sandbox.store();
    let updated = async || {
        let mut times = vec![];
        for number in [one, other] {
            times.push((number, sandbox.updated_at(number).await?));
        }
        anyhow::Ok(times)
    };
    let before = sandbox.eventually(updated).await?;
    let unmoved = async |what: &str| {
        sandbox
            .throughout(async || {
                for ((number, was), (_, now)) in before.iter().zip(updated().await?) {
                    ensure!(now == *was, "{what} moved {number} from {was} to {now}");
                }
                Ok(())
            })
            .await
    };
    let linked_as_sub_issue = async |linked: bool| {
        sandbox
            .eventually(async || {
                let parent = held(&sandbox, one).await?.parent.map(|p| p.number);
                equal("the parent", &parent, &linked.then_some(other))?;
                let children: Vec<Number> = held(&sandbox, other)
                    .await?
                    .sub_issues
                    .iter()
                    .map(|s| s.number)
                    .collect();
                equal(
                    "the sub-issues",
                    &children,
                    &linked.then_some(one).into_iter().collect(),
                )
            })
            .await
    };
    sandbox.tick().await;

    store.add_blocked_by(one, other).await?;
    sandbox
        .eventually(async || {
            let blockers = held(&sandbox, one).await?.blocked_by;
            ensure!(
                blockers.iter().any(|b| b.number == other),
                "the blocker is not read back: {blockers:?}"
            );
            Ok(())
        })
        .await?;
    unmoved("a blocker").await?;
    store.add_sub_issue(other, one).await?;
    linked_as_sub_issue(true).await?;
    unmoved("a sub-issue").await?;
    store.remove_sub_issue(other, one).await?;
    linked_as_sub_issue(false).await?;
    unmoved("a sub-issue removed").await
}

async fn a_repository_of_a_person_has_no_issue_fields(sandbox: Sandbox) -> Result<()> {
    let fields = sandbox.store().issue_fields().await?;

    equal("the issue fields", &fields, &vec![])
}

async fn an_update_changes_what_it_gives_and_reads_back(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "an update").await?;
    let kept = sandbox.new_label("kept", "Made by a contract").await?;
    let dropped = sandbox.new_label("dropped", "Made by a contract").await?;
    sandbox.store().add_label(number, &dropped).await?;
    let (milestone, _) = sandbox.new_milestone("update").await?;
    let owner = sandbox.reviewer();
    let title = sandbox.unique("updated");

    sandbox
        .store()
        .update_issue(
            number,
            &IssueChange {
                title: Some(title.clone()),
                body: Some("Updated by a contract.".into()),
                state: None,
                labels: Some(vec![kept.clone()]),
                assignees: Some(vec![owner.clone()]),
                milestone: Some(MilestoneChange::Set(milestone)),
            },
        )
        .await?;

    sandbox
        .eventually(async || {
            let issue = held(&sandbox, number).await?;
            equal("the title", &issue.title, &title)?;
            equal("the body", issue.body.as_str(), "Updated by a contract.")?;
            equal("the labels", &issue.labels, &vec![kept.clone()])?;
            equal("the assignees", &issue.assignees, &vec![owner.clone()])?;
            let details = sandbox.store().issue_details(number).await?;
            equal("the milestone", &details.milestone, &Some(milestone))
        })
        .await
}

async fn an_update_that_removes_the_milestone_reads_back_none(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "an update removing the milestone").await?;
    let (milestone, _) = sandbox.new_milestone("removed").await?;
    let milestone_change = |change| IssueChange {
        milestone: Some(change),
        ..IssueChange::default()
    };
    sandbox
        .store()
        .update_issue(number, &milestone_change(MilestoneChange::Set(milestone)))
        .await?;

    sandbox
        .store()
        .update_issue(number, &milestone_change(MilestoneChange::Remove))
        .await?;

    sandbox
        .eventually(async || {
            let details = sandbox.store().issue_details(number).await?;
            equal("the milestone", &details.milestone, &None)
        })
        .await
}

async fn an_update_that_closes_and_reopens_reads_back_so(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "an update closing").await?;
    let state = |state| IssueChange {
        state: Some(state),
        ..IssueChange::default()
    };

    sandbox
        .store()
        .update_issue(number, &state(IssueState::Closed))
        .await?;
    match sandbox.store().issue(number).await? {
        IssueRead::Closed(closed) => match closed.kind {
            ClosedKind::Issue { reason, .. } => {
                equal("the reason", &reason, &Some(IssueCloseReason::Completed))?;
            }
            ClosedKind::Pull { .. } => bail!("read as a pull request"),
        },
        other @ (IssueRead::Held { .. } | IssueRead::LeftOut { .. } | IssueRead::Gone) => {
            bail!("{number} is not read closed: {other:?}")
        }
    }
    sandbox
        .store()
        .update_issue(number, &state(IssueState::Open))
        .await?;

    held(&sandbox, number).await.map(|_| ())
}

async fn an_update_with_a_milestone_the_repository_lacks_is_refused(
    sandbox: Sandbox,
) -> Result<()> {
    let number = open(&sandbox, "a lacked milestone").await?;

    let updated = sandbox
        .store()
        .update_issue(
            number,
            &IssueChange {
                milestone: Some(MilestoneChange::Set(Number(999_999))),
                ..IssueChange::default()
            },
        )
        .await;

    ensure!(updated.is_err(), "the milestone was set");
    let details = sandbox.store().issue_details(number).await?;
    equal("the milestone", &details.milestone, &None)
}

async fn the_milestones_are_listed_with_their_titles(sandbox: Sandbox) -> Result<()> {
    let (number, title) = sandbox.new_milestone("listed").await?;

    let milestones = sandbox.store().milestones().await?;

    let listed = milestones
        .iter()
        .find(|milestone| milestone.number == number);
    equal(
        "the milestone's title",
        &listed.map(|milestone| milestone.title.as_str()),
        &Some(title.as_str()),
    )
}

async fn an_issue_marked_as_a_duplicate_names_the_issue_it_duplicates(
    sandbox: Sandbox,
) -> Result<()> {
    let original = open(&sandbox, "an original").await?;
    let duplicate = open(&sandbox, "a duplicate").await?;

    sandbox
        .store()
        .close_issue(duplicate, CloseAs::Duplicate { of: Some(original) })
        .await?;

    read_as_duplicate(&sandbox, duplicate, original).await
}

/// Closing an issue that is already closed as a duplicate of another links
/// it to the other, without reopening it.
async fn a_closed_issue_closed_as_a_duplicate_names_the_issue_it_duplicates(
    sandbox: Sandbox,
) -> Result<()> {
    let original = open(&sandbox, "an original of a closed issue").await?;
    let duplicate = open(&sandbox, "a closed duplicate").await?;
    sandbox
        .store()
        .close_issue(duplicate, CloseAs::Completed)
        .await?;

    sandbox
        .store()
        .close_issue(duplicate, CloseAs::Duplicate { of: Some(original) })
        .await?;

    read_as_duplicate(&sandbox, duplicate, original).await
}

/// Checks that `duplicate` reads back closed as a duplicate of `original`.
async fn read_as_duplicate(sandbox: &Sandbox, duplicate: Number, original: Number) -> Result<()> {
    sandbox
        .eventually(async || {
            let details = sandbox.store().issue_details(duplicate).await?;
            equal(
                "the issue it duplicates",
                &details.duplicate_of,
                &Some(original),
            )?;
            match sandbox.store().any_item(duplicate).await? {
                Some(AnyItem::ClosedIssue { closing, .. }) => equal(
                    "the reason",
                    &closing.reason,
                    &Some(IssueCloseReason::Duplicate),
                ),
                other => bail!("{duplicate} is not a closed issue: {other:?}"),
            }
        })
        .await
}

async fn a_hidden_comment_reads_back_hidden_for_its_reason(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "a hidden comment").await?;
    sandbox.store().comment(number, "Hide me.").await?;
    sandbox.store().comment(number, "Keep me.").await?;
    let id = match sandbox.store().item(number).await? {
        Some(ItemRead::Issue(issue)) => match &issue.json.comments[..] {
            [hidden, _] => hidden.id.clone(),
            comments => bail!("the comments are {comments:?}"),
        },
        other => bail!("read {other:?}"),
    };

    sandbox
        .store()
        .hide_comment(&id, HideReason::Outdated)
        .await?;

    sandbox
        .eventually(async || {
            let details = sandbox.store().issue_details(number).await?;
            equal(
                "the hidden comments",
                &details.hidden,
                &vec![(id.clone(), HideReason::Outdated)],
            )
        })
        .await
}

/// GitHub gives a new issue the status Backlog
/// (<https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/about-issue-statuses>).
async fn a_new_issue_has_a_backlog_status_and_no_milestone_type_duplicate_or_hidden_comment(
    sandbox: Sandbox,
) -> Result<()> {
    let number = open(&sandbox, "no details").await?;

    has_status(&sandbox, number, BACKLOG_ID).await?;
    let details = sandbox.store().issue_details(number).await?;
    equal(
        "the details but the status",
        &IssueDetails {
            status: None,
            ..details
        },
        &IssueDetails::default(),
    )
}
