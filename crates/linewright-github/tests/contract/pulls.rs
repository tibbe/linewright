//! Pull requests, as Linewright opens, readies, edits, reviews and closes
//! them and reads them back.
//!
//! A review is asked of a team only in a repository of an organization, and
//! a pull request is approved only by an account other than the one that
//! opened it, so neither has a contract until the sandbox has them.

use anyhow::{Context, Result, bail, ensure};
use linewright_core::domain::{
    Assignment, CheckState, CommentId, Mergeability, Number, Pull, PullState, Rebaseability,
    Required, Thread,
};
use linewright_core::store::changes::{ItemRead, StorePull, ThreadIds};
use linewright_core::store::json;
use linewright_core::store::{
    AnyItem, IssueRead, NewPull, NewReview, PeoplesPullRead, PostedReview, PushMode, ReviewComment,
    ReviewEvent, Side, ThreadShown,
};

use crate::check::{contracts, equal};
use crate::sandbox::{
    NewCommit, Opened, Sandbox, commit, recent, undoes_the_close_before_its_one_reopening,
};

contracts![
    an_opened_pull_request_is_a_draft_of_linewrights_into_the_default_branch,
    a_pull_request_marked_ready_is_no_longer_a_draft,
    a_draft_reads_with_a_draft_merge_state,
    a_closed_pull_request_reads_back_closed_unmerged,
    a_pull_request_closed_reopened_and_closed_again_reads_with_its_first_close_undone,
    a_pull_request_lists_the_issues_it_closes,
    a_push_to_a_pull_requests_branch_is_listed_with_who_pushed_it,
    a_pull_request_read_again_lists_its_assignments,
    opening_a_pull_request_from_a_missing_branch_is_refused,
    no_pull_request_is_read_for_a_number_the_store_lacks,
    linewright_assigning_and_unassigning_the_owner_lists_both_by_linewright_when,
    unassigning_the_owner_from_a_pull_request_not_assigned_to_them_records_nothing,
    closing_a_pull_request_moves_when_it_was_last_updated,
    a_reply_in_a_thread_reads_back_as_linewrights_last_comment_in_it,
    a_resolved_thread_reads_back_resolved,
    a_thread_read_by_its_id_names_its_pull_request,
    a_resolved_thread_is_read_among_the_threads_with_its_comments,
    a_title_edited_reads_back,
    linewrights_latest_comment_on_a_pull_request_is_the_one_it_posted_last,
    a_review_with_comments_reads_back_as_linewrights_with_a_thread_for_each,
    a_review_that_approves_linewrights_own_pull_request_is_refused,
    a_failed_check_reads_among_the_checks_on_the_pull_requests_head,
    a_failed_checks_job_log_excerpt_holds_what_the_job_printed,
    a_job_the_store_lacks_has_no_log_excerpt,
    every_write_to_a_pull_request_moves_when_it_was_last_updated,
];

/// Pushes a branch named for `what`, adding a file of its own, and opens a
/// pull request from it.
async fn opened(sandbox: &Sandbox, what: &str) -> Result<Opened> {
    let path = added(sandbox, what);
    let branch = sandbox
        .push_branch(
            what,
            &[NewCommit {
                message: "Add a file",
                files: &[(&path, b"added\n")],
            }],
        )
        .await?;
    sandbox.open_pull(branch, what).await
}

/// The file [`opened`] adds for `what`.
fn added(sandbox: &Sandbox, what: &str) -> String {
    format!("{}.txt", sandbox.unique(what))
}

/// `pull`, with whether it merges or rebases unknown, which GitHub works out
/// in the background
/// (<https://docs.github.com/en/rest/pulls/pulls#get-a-pull-request>).
fn worked_out(pull: &Pull) -> Pull {
    Pull {
        mergeability: Mergeability::Unknown,
        rebaseability: Rebaseability::Unknown,
        ..pull.clone()
    }
}

/// The pull request #`pr`, once its head is `head`.
async fn at(sandbox: &Sandbox, pr: Number, head: &str) -> Result<Pull> {
    sandbox
        .eventually(async || {
            let pull = sandbox.store().pull(pr).await?;
            equal("the head", pull.head_sha.as_str(), head)?;
            Ok(pull)
        })
        .await
}

async fn an_opened_pull_request_is_a_draft_of_linewrights_into_the_default_branch(
    sandbox: Sandbox,
) -> Result<()> {
    let branch = sandbox
        .push_branch(
            "open",
            &[NewCommit {
                message: "Add a file",
                files: &[("opened.txt", b"opened\n")],
            }],
        )
        .await?;
    let title = sandbox.unique("opened");

    let pr = sandbox
        .store()
        .open_pull(NewPull {
            head: branch.name.clone(),
            title: title.clone(),
            body: "Opened by a contract.".into(),
        })
        .await?;
    sandbox.made_pull(pr);

    let linewright = sandbox.store().identity().await?.login;
    let default_branch = sandbox.default_branch().await?;
    let pull = at(&sandbox, pr, &branch.head).await?;
    equal("the number", &pull.number, &pr)?;
    equal("the title", &pull.title, &title)?;
    equal("the body", pull.body.as_str(), "Opened by a contract.")?;
    equal("the author", &pull.author, &linewright)?;
    equal("the base", &pull.base_ref, &default_branch)?;
    equal("the head branch", &pull.head_ref, &branch.name)?;
    equal("the state", &pull.state, &PullState::Open { draft: true })?;
    equal("the issues it closes", &pull.closes, &vec![])?;
    equal("the labels", &pull.labels, &Vec::<String>::new())?;
    equal("the assignees", &pull.assignees, &vec![])?;
    equal("the comments", &pull.comments, &vec![])?;
    equal("the reviews", &pull.reviews, &vec![])?;
    ensure!(pull.created_at <= pull.updated_at, "updated before created");
    let pull = worked_out(&pull);
    let read = sandbox.store().linewright_pull(pr).await?;
    equal(
        "Linewright's pull request",
        &read.as_ref().map(worked_out),
        &Some(pull.clone()),
    )?;
    match sandbox.store().any_item(pr).await? {
        Some(AnyItem::Pull(any)) => equal("any item", &worked_out(&any), &pull),
        other => bail!("any item is {other:?}"),
    }
}

async fn a_draft_reads_with_a_draft_merge_state(sandbox: Sandbox) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "draft-merge-state").await?;

    sandbox
        .eventually(async || {
            let pull = sandbox.store().pull(pr).await?;
            equal(
                "whether it merges",
                &pull.mergeability,
                &Mergeability::Draft,
            )
        })
        .await
}

async fn a_pull_request_marked_ready_is_no_longer_a_draft(sandbox: Sandbox) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "ready").await?;

    sandbox.store().mark_ready(pr).await?;

    sandbox
        .eventually(async || {
            let pull = sandbox.store().pull(pr).await?;
            equal("the state", &pull.state, &PullState::Open { draft: false })
        })
        .await
}

async fn a_closed_pull_request_reads_back_closed_unmerged(sandbox: Sandbox) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "close").await?;

    sandbox.store().close_pull(pr).await?;

    sandbox
        .eventually(async || {
            let pull = sandbox.store().pull(pr).await?;
            let PullState::Closed { at } = pull.state else {
                bail!("the state is {:?}", pull.state);
            };
            ensure!(at >= pull.created_at, "closed before it was opened");
            let merged = sandbox.store().merged_pull(pr, recent()).await?;
            equal("the merged pull request", &merged, &None)?;
            let peoples = sandbox.store().peoples_pull(pr).await?;
            equal(
                "the people's pull request",
                &peoples,
                &PeoplesPullRead::default(),
            )?;
            let read = sandbox.store().linewright_pull(pr).await?;
            equal("Linewright's pull request", &read, &None)?;
            match sandbox.store().any_item(pr).await? {
                Some(AnyItem::Pull(any)) => equal("any item", &any.state, &pull.state),
                other => bail!("any item is {other:?}"),
            }
        })
        .await
}

async fn a_pull_request_closed_reopened_and_closed_again_reads_with_its_first_close_undone(
    sandbox: Sandbox,
) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "closed-again").await?;

    sandbox.store().close_pull(pr).await?;
    sandbox.tick().await;
    sandbox.reopen_pull(pr).await?;
    sandbox.tick().await;
    sandbox.store().close_pull(pr).await?;

    sandbox
        .eventually(async || {
            let timeline = read(&sandbox, pr).await?.timeline;
            let pull = sandbox.store().pull(pr).await?;
            ensure!(
                matches!(pull.state, PullState::Closed { .. }),
                "the state is {:?}",
                pull.state
            );
            undoes_the_close_before_its_one_reopening(&pull.undone_closes, &timeline)?;
            match sandbox.store().any_item(pr).await? {
                Some(AnyItem::Pull(any)) => equal(
                    "any item's undone closes",
                    &any.undone_closes,
                    &pull.undone_closes,
                ),
                other => bail!("any item is {other:?}"),
            }
        })
        .await
}

async fn a_pull_request_lists_the_issues_it_closes(sandbox: Sandbox) -> Result<()> {
    let (issue, Opened { pr, .. }) = sandbox.open_pull_closing_an_issue("closes").await?;

    sandbox
        .eventually(async || {
            let pull = sandbox.store().pull(pr).await?;
            equal("the issues it closes", &pull.closes, &vec![issue])?;
            let peoples = sandbox.store().peoples_pull(pr).await?;
            equal(
                "the issues it closes, read as the people's",
                &peoples.closes,
                &vec![issue],
            )?;
            equal("the people's pull request", &peoples.pull, &None)?;
            match sandbox.store().issue(issue).await? {
                IssueRead::Held { pulls, .. } => {
                    let numbers: Vec<Number> = pulls.iter().map(|p| p.number).collect();
                    equal("the pull requests closing the issue", &numbers, &vec![pr])
                }
                other @ (IssueRead::LeftOut { .. } | IssueRead::Closed(_) | IssueRead::Gone) => {
                    bail!("{issue} is not held: {other:?}")
                }
            }
        })
        .await
}

async fn a_push_to_a_pull_requests_branch_is_listed_with_who_pushed_it(
    sandbox: Sandbox,
) -> Result<()> {
    let Opened { branch, pr } = opened(&sandbox, "pushes").await?;
    let opened_at = at(&sandbox, pr, &branch.head).await?.created_at;
    let clone = sandbox.clone(&branch.name).await?;
    let head = commit(
        &clone,
        &[NewCommit {
            message: "Change it",
            files: &[("pushed.txt", b"pushed\n")],
        }],
    )
    .await?;

    let expected = branch.head.clone();
    sandbox
        .push(&clone, &branch.name, PushMode::Lease { expected })
        .await?;

    let linewright = sandbox.store().identity().await?.login;
    at(&sandbox, pr, &head).await?;
    sandbox
        .eventually(async || {
            let pull = sandbox.store().pull(pr).await?;
            let since: Vec<_> = pull.pushes.iter().filter(|p| p.at >= opened_at).collect();
            match since[..] {
                [push] => equal("who pushed", &push.by, &linewright),
                ref pushes => bail!("the pushes since it opened are {pushes:?}"),
            }
        })
        .await
}

async fn a_pull_request_read_again_lists_its_assignments(sandbox: Sandbox) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "assigned").await?;
    sandbox.store().assign(pr).await?;
    sandbox.store().unassign(pr).await?;

    sandbox.store().assign(pr).await?;

    let linewright = sandbox.store().identity().await?.login;
    sandbox
        .eventually(async || {
            let read = sandbox
                .store()
                .linewright_pull(pr)
                .await?
                .with_context(|| format!("{pr} is not read as Linewright's"))?;
            equal("the assignees", &read.assignees, &vec![linewright.clone()])?;
            let changes: Vec<_> = read
                .assignments
                .iter()
                .map(|change| match change {
                    Assignment::Assigned {
                        assignee, actor, ..
                    } => (true, assignee, actor),
                    Assignment::Unassigned {
                        assignee, actor, ..
                    } => (false, assignee, actor),
                })
                .collect();
            let by = (&linewright, &linewright);
            equal(
                "the assignments",
                &changes,
                &vec![(true, by.0, by.1), (false, by.0, by.1), (true, by.0, by.1)],
            )
        })
        .await
}

async fn opening_a_pull_request_from_a_missing_branch_is_refused(sandbox: Sandbox) -> Result<()> {
    let opened = sandbox
        .store()
        .open_pull(NewPull {
            head: sandbox.unique("no-such-branch"),
            title: sandbox.unique("missing-branch"),
            body: "Opened by a contract.".into(),
        })
        .await;

    match opened {
        Ok(pr) => {
            sandbox.made_pull(pr);
            bail!("{pr} opened")
        }
        Err(_) => Ok(()),
    }
}

async fn no_pull_request_is_read_for_a_number_the_store_lacks(sandbox: Sandbox) -> Result<()> {
    let lacked = Number(999_999_999);

    let store = sandbox.store();
    equal("any item", &store.any_item(lacked).await?, &None)?;
    equal(
        "Linewright's pull request",
        &store.linewright_pull(lacked).await?,
        &None,
    )?;
    equal(
        "the people's pull request",
        &store.peoples_pull(lacked).await?,
        &PeoplesPullRead::default(),
    )?;
    equal(
        "the merged pull request",
        &store.merged_pull(lacked, recent()).await?,
        &None,
    )
}

/// The changes to #`pr`'s assignees, once there are `count` of them.
async fn assigned(sandbox: &Sandbox, pr: Number, count: usize) -> Result<Vec<Assignment>> {
    sandbox
        .eventually(async || {
            let assignments = sandbox.store().pull(pr).await?.assignments;
            equal("the assignments", &assignments.len(), &count)
                .context(format!("the assignments are {assignments:?}"))?;
            Ok(assignments)
        })
        .await
}

#[expect(
    clippy::disallowed_methods,
    reason = "GitHub's own lag, which only the real time waits out"
)]
async fn linewright_assigning_and_unassigning_the_owner_lists_both_by_linewright_when(
    sandbox: Sandbox,
) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "assign-owner").await?;
    let owner = sandbox.reviewer();
    let store = sandbox.store();

    let before_assigning = chrono::Utc::now();
    let refused = store
        .assign_people(pr, std::slice::from_ref(&owner))
        .await?;
    let after_assigning = chrono::Utc::now();
    sandbox.tick().await;
    let before_unassigning = chrono::Utc::now();
    store
        .unassign_people(pr, std::slice::from_ref(&owner))
        .await?;
    let unafter_assigning = chrono::Utc::now();

    equal("those refused", &refused, &vec![])?;
    let linewright = store.identity().await?.login;
    let changes = assigned(&sandbox, pr, 2).await?;
    equal("the assignees", &store.pull(pr).await?.assignees, &vec![])?;
    match &changes[..] {
        [
            Assignment::Assigned {
                assignee,
                actor,
                at: first,
            },
            Assignment::Unassigned {
                assignee: unassignee,
                actor: unassigner,
                at: second,
            },
        ] => {
            equal("the assignee", assignee, &owner)?;
            equal("who assigned them", actor, &linewright)?;
            equal("the unassignee", unassignee, &owner)?;
            equal("who unassigned them", unassigner, &linewright)?;
            sandbox.stamped_between("the assignment", *first, before_assigning, after_assigning)?;
            sandbox.stamped_between(
                "the unassignment",
                *second,
                before_unassigning,
                unafter_assigning,
            )
        }
        changes => bail!("the assignments are {changes:?}"),
    }
}

/// GitHub's timeline lags, so the absence of an event is checked by
/// waiting on the one that follows it.
async fn unassigning_the_owner_from_a_pull_request_not_assigned_to_them_records_nothing(
    sandbox: Sandbox,
) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "unassign-unassigned").await?;
    let owner = sandbox.reviewer();

    sandbox
        .store()
        .unassign_people(pr, std::slice::from_ref(&owner))
        .await?;
    sandbox.tick().await;
    sandbox.store().assign(pr).await?;

    let linewright = sandbox.store().identity().await?.login;
    match &assigned(&sandbox, pr, 1).await?[..] {
        [
            Assignment::Assigned {
                assignee, actor, ..
            },
        ] => {
            equal("the assignee", assignee, &linewright)?;
            equal("who assigned it", actor, &linewright)
        }
        changes => bail!("the assignments are {changes:?}"),
    }
}

async fn closing_a_pull_request_moves_when_it_was_last_updated(sandbox: Sandbox) -> Result<()> {
    let Opened { branch, pr } = opened(&sandbox, "close-updated").await?;
    let before = at(&sandbox, pr, &branch.head).await?.updated_at;
    sandbox.tick().await;

    sandbox.store().close_pull(pr).await?;

    sandbox
        .eventually(async || {
            let pull = sandbox.store().pull(pr).await?;
            ensure!(
                matches!(pull.state, PullState::Closed { .. }),
                "the state is {:?}",
                pull.state
            );
            ensure!(
                pull.updated_at > before,
                "closing left it at {}, not after {before}",
                pull.updated_at
            );
            Ok(())
        })
        .await
}

/// The thread `id` on #`pr`, once `check` passes on it.
async fn thread(
    sandbox: &Sandbox,
    pr: Number,
    id: &str,
    check: impl Fn(&Thread) -> Result<()>,
) -> Result<Thread> {
    sandbox
        .eventually(async || {
            let threads = sandbox.store().pull(pr).await?.threads;
            let thread = threads
                .into_iter()
                .find(|thread| thread.id == id)
                .with_context(|| format!("{pr} lists no thread {id}"))?;
            check(&thread)?;
            Ok(thread)
        })
        .await
}

/// A reply in a thread is a review of its own, in the state `commented`,
/// with an empty body
/// (<https://docs.github.com/en/rest/pulls/comments#create-a-reply-for-a-review-comment>).
async fn a_reply_in_a_thread_reads_back_as_linewrights_last_comment_in_it(
    sandbox: Sandbox,
) -> Result<()> {
    let what = "reply-in-thread";
    let Opened { pr, .. } = opened(&sandbox, what).await?;
    let path = added(&sandbox, what);
    let id = sandbox.start_thread(pr, &path, "Why this file?").await?;
    sandbox.tick().await;

    sandbox
        .store()
        .reply_in_thread(pr, &id, "Because the contract adds it.")
        .await?;

    let linewright = sandbox.store().identity().await?.login;
    let thread = thread(&sandbox, pr, &id, |thread| {
        equal("the comments", &thread.comments.len(), &2)
    })
    .await?;
    let last = thread.comments.last().context("the thread has comments")?;
    equal("who replied", &last.author, &linewright)?;
    equal(
        "the reply",
        last.body.as_str(),
        "Because the contract adds it.",
    )?;
    equal("the thread's path", thread.path.as_str(), path.as_str())?;
    equal("whether it is resolved", &thread.resolved, &false)?;
    let reply = vec!["Because the contract adds it.".to_string()];
    let read = sandbox
        .eventually(async || {
            let read = read(&sandbox, pr).await?;
            ensure!(
                read.review_comments.values().any(|bodies| *bodies == reply),
                "no review holds the reply: {:?}",
                read.review_comments
            );
            Ok(read)
        })
        .await?;
    let review = read
        .json
        .reviews
        .iter()
        .find(|review| read.review_comments.get(&review.id) == Some(&reply))
        .context("the reply's review is read")?;
    equal("who posted the reply's review", &review.author, &linewright)?;
    equal(
        "the reply's review's state",
        &review.state,
        &json::ReviewState::Commented,
    )?;
    equal("the reply's review's body", review.body.as_str(), "")
}

async fn a_resolved_thread_reads_back_resolved(sandbox: Sandbox) -> Result<()> {
    let what = "resolve-thread";
    let Opened { pr, .. } = opened(&sandbox, what).await?;
    let path = added(&sandbox, what);
    let id = sandbox.start_thread(pr, &path, "Is this needed?").await?;
    let before = sandbox.store().pull(pr).await?.updated_at;
    sandbox.tick().await;

    sandbox.store().resolve_thread(pr, &id).await?;

    thread(&sandbox, pr, &id, |thread| {
        equal("whether it is resolved", &thread.resolved, &true)
    })
    .await?;
    equal(
        "when it was last updated, once resolved",
        &sandbox.store().pull(pr).await?.updated_at,
        &before,
    )
}

async fn a_thread_read_by_its_id_names_its_pull_request(sandbox: Sandbox) -> Result<()> {
    let what = "thread-by-id";
    let Opened { pr, .. } = opened(&sandbox, what).await?;
    let path = added(&sandbox, what);
    let id = sandbox.start_thread(pr, &path, "Is this read?").await?;

    let read = |resolved: bool| {
        let id = &id;
        let sandbox = &sandbox;
        async move {
            sandbox
                .eventually(async || {
                    equal(
                        "the thread read by its ID",
                        &sandbox.store().review_thread(id).await?,
                        &Some(ThreadShown { pull: pr, resolved }),
                    )
                })
                .await
        }
    };
    read(false).await?;
    sandbox.store().resolve_thread(pr, &id).await?;
    read(true).await?;
    equal(
        "an ID of no thread",
        &sandbox.store().review_thread("PRRT_nosuchthread").await?,
        &None,
    )
}

async fn a_failed_check_reads_among_the_checks_on_the_pull_requests_head(
    sandbox: Sandbox,
) -> Result<()> {
    let opened = opened(&sandbox, "head-checks").await?;
    let failing = sandbox.unique("failing");

    let head = sandbox.fail_check(&opened, &failing, "Failed.").await?;

    let store = sandbox.store();
    sandbox
        .eventually(async || {
            let read = store.head_checks(opened.pr).await?;
            equal("the head", read.head().as_str(), head.as_str())?;
            ensure!(
                read.checks.iter().any(|check| check.name == failing
                    && check.state == CheckState::Failed
                    && check.reporter.job().is_some()),
                "the checks are {:?}, without `{failing}` failed in a job",
                read.checks
            );
            equal(
                "the checks on the head",
                &store.commit_checks(read.head()).await?,
                &read.checks,
            )?;
            ensure!(
                matches!(read.required, Required::Read(_)),
                "the required checks are {:?}",
                read.required
            );
            Ok(())
        })
        .await
}

async fn a_failed_checks_job_log_excerpt_holds_what_the_job_printed(
    sandbox: Sandbox,
) -> Result<()> {
    let opened = opened(&sandbox, "job-log").await?;
    let failing = sandbox.unique("failing");
    let printed = sandbox.unique("printed");

    sandbox.fail_check(&opened, &failing, &printed).await?;

    let store = sandbox.store();
    sandbox
        .eventually(async || {
            let read = store.head_checks(opened.pr).await?;
            let job = read
                .checks
                .iter()
                .find(|check| check.name == failing)
                .and_then(linewright_core::checks::Check::job)
                .with_context(|| format!("no job reported `{failing}`: {:?}", read.checks))?;
            let excerpt = store
                .job_log_excerpt(job)
                .await?
                .context("the job's log reads as none")?;
            ensure!(
                excerpt.contains(&printed),
                "the excerpt lacks {printed:?}: {excerpt}"
            );
            Ok(())
        })
        .await
}

async fn a_job_the_store_lacks_has_no_log_excerpt(sandbox: Sandbox) -> Result<()> {
    let lacked = linewright_core::checks::JobId(std::num::NonZeroU64::MIN);

    let excerpt = sandbox.store().job_log_excerpt(lacked).await?;

    equal("the excerpt of a job the store lacks", &excerpt, &None)
}

async fn every_write_to_a_pull_request_moves_when_it_was_last_updated(
    sandbox: Sandbox,
) -> Result<()> {
    let what = "pull-updated";
    let opened = opened(&sandbox, what).await?;
    let (branch, pr) = (&opened.branch, opened.pr);
    let label = sandbox.new_label(what, "Made by a contract").await?;
    let owner = sandbox.reviewer();
    let store = sandbox.store();

    let mut last = at(&sandbox, pr, &branch.head).await?.updated_at;
    let mut unmoved = vec![];
    let mut written = async |write: &str| {
        let moved = sandbox
            .eventually(async || {
                let now = store.pull(pr).await?.updated_at;
                ensure!(now > last, "{write} left it at {now}, not after {last}");
                Ok(now)
            })
            .await;
        match moved {
            Ok(now) => last = now,
            Err(error) => unmoved.push(format!("{error:#}")),
        }
        sandbox.tick().await;
    };
    sandbox.tick().await;
    store.comment(pr, "A contract's comment.").await?;
    written("a comment").await;
    store.add_label(pr, &label).await?;
    written("a label").await;
    store.remove_label(pr, &label).await?;
    written("a label removed").await;
    store.assign(pr).await?;
    written("an assignment").await;
    store.edit_body(pr, "Edited by a contract.").await?;
    written("an edit").await;
    let clone = sandbox.clone(&branch.name).await?;
    commit(
        &clone,
        &[NewCommit {
            message: "Change it",
            files: &[("pushed.txt", b"pushed\n")],
        }],
    )
    .await?;
    let expected = branch.head.clone();
    sandbox
        .push(&clone, &branch.name, PushMode::Lease { expected })
        .await?;
    written("a push").await;
    store.mark_ready(pr).await?;
    written("marking it ready").await;
    let path = added(&sandbox, what);
    let thread = sandbox.start_thread(pr, &path, "Why this file?").await?;
    written("a thread").await;
    store.reply_in_thread(pr, &thread, "Because.").await?;
    written("a reply").await;
    store
        .request_review(pr, std::slice::from_ref(&owner), &[])
        .await?;
    written("a review request").await;
    sandbox
        .fail_check(&opened, &sandbox.unique("updated"), "Failed.")
        .await?;
    let checked = sandbox
        .eventually(async || {
            let pull = store.pull(pr).await?;
            let push = pull.pushes.last().context("it has no pushes")?;
            ensure!(
                push.at > last,
                "the last push listed is at {}, before the check's workflow was pushed",
                push.at
            );
            ensure!(
                pull.updated_at > push.at,
                "a check left it at {}, when its workflow was pushed",
                pull.updated_at
            );
            Ok(())
        })
        .await;
    if let Err(error) = checked {
        unmoved.push(format!("{error:#}"));
    }
    ensure!(unmoved.is_empty(), "{}", unmoved.join("; "));
    Ok(())
}

/// #`pr` as [`Store::item`] reads it.
///
/// [`Store::item`]: linewright_core::store::Store::item
async fn read(sandbox: &Sandbox, pr: Number) -> Result<StorePull> {
    match sandbox.store().item(pr).await? {
        Some(ItemRead::Pull(pull)) => Ok(*pull),
        other => bail!("{pr} is read as {other:?}"),
    }
}

async fn a_resolved_thread_is_read_among_the_threads_with_its_comments(
    sandbox: Sandbox,
) -> Result<()> {
    let what = "resolved-thread-read";
    let Opened { pr, .. } = opened(&sandbox, what).await?;
    let path = added(&sandbox, what);
    let id = sandbox.start_thread(pr, &path, "Is this needed?").await?;
    let comment = match &read(&sandbox, pr).await?.json.threads[..] {
        [thread] => thread
            .comments
            .iter()
            .next()
            .context("a thread has a comment")?
            .id
            .clone(),
        threads => bail!("the threads are {threads:?}"),
    };

    sandbox.store().resolve_thread(pr, &id).await?;

    sandbox
        .eventually(async || {
            let pull = read(&sandbox, pr).await?;
            equal("the open threads", &pull.json.threads.len(), &0)?;
            equal(
                "the threads",
                &pull.review_threads,
                &vec![ThreadIds {
                    id: id.clone(),
                    resolved: true,
                    comments: vec![comment.clone()],
                }],
            )
        })
        .await
}

async fn linewrights_latest_comment_on_a_pull_request_is_the_one_it_posted_last(
    sandbox: Sandbox,
) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "latest-comment").await?;
    equal(
        "the latest comment before any",
        &sandbox.store().latest_linewright_comment(pr).await?,
        &None,
    )?;
    sandbox.store().comment(pr, "The first.").await?;
    sandbox.tick().await;
    let last = sandbox.store().comment(pr, "The second.").await?;

    sandbox
        .eventually(async || {
            let latest = sandbox.store().latest_linewright_comment(pr).await?;
            equal("the latest comment", &latest, &Some(last.clone()))?;
            let ids: Vec<CommentId> = match sandbox.store().item(pr).await? {
                Some(ItemRead::Pull(pull)) => pull
                    .json
                    .comments
                    .into_iter()
                    .map(|c| CommentId(c.id))
                    .collect(),
                other => bail!("read {other:?}"),
            };
            equal("the last comment read back", &ids.last(), &Some(&last))
        })
        .await
}

async fn a_title_edited_reads_back(sandbox: Sandbox) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "edit-title").await?;
    let title = sandbox.unique("edited");

    sandbox.store().edit_title(pr, &title).await?;

    sandbox
        .eventually(async || equal("the title", &sandbox.store().pull(pr).await?.title, &title))
        .await
}

async fn a_review_with_comments_reads_back_as_linewrights_with_a_thread_for_each(
    sandbox: Sandbox,
) -> Result<()> {
    let what = "submit-review";
    let Opened { pr, .. } = opened(&sandbox, what).await?;
    let path = added(&sandbox, what);
    let body = sandbox.unique("a review");
    let review = NewReview {
        event: ReviewEvent::Comment,
        body: body.clone(),
        comments: vec![ReviewComment {
            path: path.clone(),
            line: 1,
            start_line: None,
            side: Side::Right,
            body: "Line one.".into(),
        }],
    };

    // GitHub refuses a line comment on a line the pull request's diff
    // lacks, as it may until it has worked out the diff of a pull request
    // just opened
    // (<https://docs.github.com/en/rest/pulls/reviews#create-a-review-for-a-pull-request>).
    sandbox
        .eventually(async || sandbox.store().submit_review(pr, &review).await)
        .await?;

    sandbox
        .eventually(async || {
            equal(
                "Linewright's reviews",
                &sandbox
                    .store()
                    .linewright_reviews(pr, before_any_review())
                    .await?,
                &vec![PostedReview {
                    body: body.clone(),
                    comments: vec!["Line one.".into()],
                }],
            )?;
            let pull = read(&sandbox, pr).await?;
            let thread = match &pull.json.threads[..] {
                [thread] => thread,
                threads => bail!("the threads are {threads:?}"),
            };
            equal("the thread's path", thread.path.as_str(), path.as_str())?;
            equal(
                "the comment",
                thread
                    .comments
                    .iter()
                    .next()
                    .context("a thread has a comment")?
                    .body
                    .as_str(),
                "Line one.",
            )?;
            equal(
                "the threads",
                &pull.review_threads,
                &vec![ThreadIds {
                    id: thread.id.clone(),
                    resolved: false,
                    comments: vec![
                        thread
                            .comments
                            .iter()
                            .next()
                            .context("a thread has a comment")?
                            .id
                            .clone(),
                    ],
                }],
            )
        })
        .await
}

async fn a_review_that_approves_linewrights_own_pull_request_is_refused(
    sandbox: Sandbox,
) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "approve-own").await?;

    let approved = sandbox
        .store()
        .submit_review(
            pr,
            &NewReview {
                event: ReviewEvent::Approve,
                body: String::new(),
                comments: vec![],
            },
        )
        .await;

    ensure!(approved.is_err(), "the approval was posted");
    equal(
        "the approvals",
        &read(&sandbox, pr).await?.approvals,
        &vec![],
    )
}

/// A time before any review of a pull request that a contract opened.
fn before_any_review() -> linewright_core::domain::Timestamp {
    chrono::DateTime::UNIX_EPOCH
}
