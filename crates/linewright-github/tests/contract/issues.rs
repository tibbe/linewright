//! Issues, as Linewright opens and changes them and reads them back.
//!
//! The sandbox is a personal repository, and those have no issue types
//! (<https://docs.github.com/en/issues/tracking-your-work-with-issues/configuring-issues/managing-issue-types-in-an-organization>),
//! so [`Store::set_issue_type`] has no contract.
//!
//! [`Store::set_issue_type`]: linewright_core::store::Store::set_issue_type

use anyhow::{Context, Result, bail, ensure};
use linewright_core::domain::{
    Assignment, ClosedKind, Issue, IssueCloseReason, IssueClosing, IssueEvent, Linked, Login,
    Number, Opening, Scope, SpecChangeIssue, SubIssue, SubIssueState, Windows,
};
use linewright_core::store::{AnyItem, IssueRead, NewIssue};

use crate::check::{contracts, equal};
use crate::sandbox::{Sandbox, recent};

contracts![
    a_created_issue_reads_back_as_linewright_opened_it,
    a_snapshot_holds_an_issue_linewright_opened,
    an_added_label_is_on_the_issue_with_who_added_it,
    a_label_added_twice_is_on_the_issue_once,
    a_removed_label_is_off_the_issue_with_its_removal_recorded,
    removing_a_label_the_issue_lacks_changes_nothing,
    a_comment_reads_back_as_linewrights,
    linewright_assigned_is_an_assignee_it_assigned_itself,
    linewright_unassigned_is_no_longer_an_assignee,
    linewright_assigned_among_the_people_is_not_refused,
    an_edited_body_reads_back,
    an_issue_closed_as_completed_reads_back_closed_as_completed,
    an_issue_closed_as_not_planned_reads_back_closed_as_not_planned,
    an_issue_closed_as_a_duplicate_reads_back_closed_as_a_duplicate,
    a_snapshot_holds_an_issue_closed_within_its_windows,
    a_snapshot_holds_a_spec_changes_issue_closed,
    a_sub_issue_and_its_parent_name_each_other_with_who_added_it,
    a_removed_sub_issue_and_its_parent_no_longer_name_each_other,
    a_snapshot_holds_who_opened_a_held_tickets_parent_it_does_not_hold,
    a_blocker_is_listed_open_until_it_closes,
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

async fn a_snapshot_holds_an_issue_linewright_opened(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "snapshot").await?;

    let read = held(&sandbox, number).await?;
    sandbox
        .eventually(async || {
            let snapshot = sandbox
                .store()
                .snapshot(recent(), &Scope::default())
                .await?;
            match snapshot.issues.iter().find(|issue| issue.number == number) {
                Some(issue) => equal("the issue", issue, &read),
                None => bail!("the snapshot does not hold {number}"),
            }
        })
        .await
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

/// Closes an issue opened for `what` with `reason`, and checks that both
/// [`Store::issue`] and [`Store::any_item`] read it back closed so.
async fn closed_as(sandbox: Sandbox, what: &str, reason: IssueCloseReason) -> Result<()> {
    let number = open(&sandbox, what).await?;

    sandbox.store().close_issue(number, reason).await?;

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
    closed_as(sandbox, "completed", IssueCloseReason::Completed).await
}

async fn an_issue_closed_as_not_planned_reads_back_closed_as_not_planned(
    sandbox: Sandbox,
) -> Result<()> {
    closed_as(sandbox, "not-planned", IssueCloseReason::NotPlanned).await
}

async fn an_issue_closed_as_a_duplicate_reads_back_closed_as_a_duplicate(
    sandbox: Sandbox,
) -> Result<()> {
    closed_as(sandbox, "duplicate", IssueCloseReason::Duplicate).await
}

async fn a_snapshot_holds_an_issue_closed_within_its_windows(sandbox: Sandbox) -> Result<()> {
    let number = open(&sandbox, "closed-snapshot").await?;
    sandbox
        .store()
        .close_issue(number, IssueCloseReason::Completed)
        .await?;

    let IssueRead::Closed(read) = sandbox.store().issue(number).await? else {
        bail!("{number} is not read closed");
    };
    sandbox
        .eventually(async || {
            let snapshot = sandbox
                .store()
                .snapshot(recent(), &Scope::default())
                .await?;
            ensure!(
                snapshot.issues.iter().all(|issue| issue.number != number),
                "the snapshot holds {number} open"
            );
            match snapshot.closed.iter().find(|item| item.number == number) {
                Some(closed) => equal("the closed issue", closed, &*read),
                None => bail!("the snapshot does not hold {number} closed"),
            }
        })
        .await
}

/// A spec change's issue is found again by its title and the link its body
/// begins with, closed as well as open, so that the spec change is not
/// taken up again. The spec change it links need not exist for the link to be
/// read.
async fn a_snapshot_holds_a_spec_changes_issue_closed(sandbox: Sandbox) -> Result<()> {
    let spec_change = Number(1);
    let number = sandbox
        .store()
        .create_issue(NewIssue {
            title: spec_change_title(&sandbox.unique("spec-change")),
            body: spec_change_body(spec_change),
            labels: vec![],
        })
        .await?;
    sandbox
        .store()
        .close_issue(number, IssueCloseReason::Completed)
        .await?;

    sandbox
        .eventually(async || {
            let snapshot = sandbox
                .store()
                .snapshot(recent(), &Scope::default())
                .await?;
            let expected = SpecChangeIssue {
                number,
                spec_change,
            };
            ensure!(
                snapshot.spec_change_issues.contains(&expected),
                "the snapshot holds {:?}, not {expected:?}",
                snapshot.spec_change_issues
            );
            Ok(())
        })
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

/// The parent of a ticket the snapshot holds, closed before its windows
/// opened, is held as its opening: Linewright opened it for nothing.
async fn a_snapshot_holds_who_opened_a_held_tickets_parent_it_does_not_hold(
    sandbox: Sandbox,
) -> Result<()> {
    let parent = open(&sandbox, "opened-for parent").await?;
    let ticket = open(&sandbox, "opened-for ticket").await?;
    sandbox.store().add_sub_issue(parent, ticket).await?;
    sandbox
        .store()
        .close_issue(parent, IssueCloseReason::Completed)
        .await?;

    let linewright = linewright(&sandbox).await?;
    let none = chrono::TimeDelta::zero();
    let after_the_close = Windows::at(
        chrono::Utc::now() + chrono::TimeDelta::minutes(1),
        none,
        none,
    );
    sandbox
        .eventually(async || {
            let snapshot = sandbox
                .store()
                .snapshot(after_the_close, &Scope::default())
                .await?;
            let held = snapshot.issue(ticket);
            equal(
                "the ticket's parent",
                &held.and_then(|t| t.parent).map(|p| p.number),
                &Some(parent),
            )?;
            ensure!(
                snapshot.closed_item(parent).is_none(),
                "the snapshot holds {parent} closed"
            );
            let opening = snapshot.openings.iter().find(|o| o.number == parent);
            equal(
                "the parent's opening",
                &opening,
                &Some(&Opening {
                    number: parent,
                    author: linewright.clone(),
                    opened_for: vec![],
                }),
            )
        })
        .await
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
        .close_issue(blocker, IssueCloseReason::Completed)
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
    store
        .close_issue(issue, IssueCloseReason::NotPlanned)
        .await?;
    written("a close").await
}

/// Adding a blocker, adding a sub-issue and removing it each leave both
/// issues' time of last update where it was.
async fn linking_issues_leaves_when_each_was_last_updated(sandbox: Sandbox) -> Result<()> {
    let one = open(&sandbox, "linked").await?;
    let other = open(&sandbox, "linked-other").await?;
    let store = sandbox.store();
    let updated = async || {
        let snapshot = store.snapshot(recent(), &Scope::default()).await?;
        [one, other]
            .map(|number| {
                snapshot
                    .updated_at(number)
                    .with_context(|| format!("the snapshot does not hold {number}"))
                    .map(|at| (number, at))
            })
            .into_iter()
            .collect::<Result<Vec<_>>>()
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

/// The title of a spec change's issue, as an earlier release filed it.
fn spec_change_title(pr_title: &str) -> String {
    format!("Spec change: {pr_title}")
}

/// The body of spec change `pr`'s issue, as an earlier release filed it.
fn spec_change_body(pr: Number) -> String {
    format!("Opened for the spec change in {pr}.\n")
}
