//! What Linewright looks up in the store before it makes again a write that
//! a restart left in doubt, and the store bringing a pull request's branch up
//! to date.

use anyhow::{Context, Result, ensure};
use linewright_core::domain::{Number, Timestamp, UpdateMethod};
use linewright_core::store::changes::ItemRead;
use linewright_core::store::{NewIssue, OpenedIssue, PushMode};

use crate::check::{contracts, equal};
use crate::merges::{file, move_on};
use crate::sandbox::{NewCommit, Opened, Sandbox, commit};

contracts![
    the_open_pull_request_of_a_branch_is_found_until_it_closes,
    no_open_pull_request_is_found_for_a_branch_without_one,
    linewrights_comments_since_a_time_are_its_comments_posted_then_or_later,
    linewrights_issues_are_found_by_their_title_from_when_they_were_opened,
    the_issues_linewright_opened_since_a_time_are_listed_oldest_first_without_pull_requests,
    linewrights_replies_in_a_thread_since_a_time_are_its_replies_posted_then_or_later,
    a_branch_behind_the_default_branch_is_brought_up_to_date_by_rebase,
    a_branch_behind_the_default_branch_is_brought_up_to_date_by_merge,
    a_branch_up_to_date_is_left_as_it_is,
    a_pull_requests_head_is_the_commit_last_pushed_to_its_branch_as_soon_as_the_push_returns,
];

/// Pushes a branch named for `what`, adding a file of its own, and opens a
/// pull request from it.
async fn opened(sandbox: &Sandbox, what: &str) -> Result<Opened> {
    let path = file(sandbox, what);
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

/// When the comments of #`number` were posted, oldest first.
async fn posted_at(sandbox: &Sandbox, number: Number) -> Result<Vec<Timestamp>> {
    let read = sandbox
        .store()
        .item(number)
        .await?
        .with_context(|| format!("the store has no {number}"))?;
    let comments = match read {
        ItemRead::Issue(issue) => issue.json.comments,
        ItemRead::Pull(pull) => pull.json.comments,
    };
    Ok(comments.into_iter().map(|c| c.created_at).collect())
}

async fn the_open_pull_request_of_a_branch_is_found_until_it_closes(
    sandbox: Sandbox,
) -> Result<()> {
    let Opened { branch, pr } = opened(&sandbox, "open-pull-of").await?;

    sandbox
        .eventually(async || {
            equal(
                "the open pull request",
                &sandbox.store().open_pull_of(&branch.name).await?,
                &Some(pr),
            )
        })
        .await?;
    sandbox.store().close_pull(pr).await?;
    sandbox
        .eventually(async || {
            equal(
                "the open pull request, once closed",
                &sandbox.store().open_pull_of(&branch.name).await?,
                &None,
            )
        })
        .await
}

async fn no_open_pull_request_is_found_for_a_branch_without_one(sandbox: Sandbox) -> Result<()> {
    let branch = sandbox
        .push_branch(
            "no-pull",
            &[NewCommit {
                message: "Add a file",
                files: &[(&file(&sandbox, "no-pull"), b"added\n")],
            }],
        )
        .await?;

    equal(
        "the open pull request",
        &sandbox.store().open_pull_of(&branch.name).await?,
        &None,
    )?;
    equal(
        "the open pull request of a missing branch",
        &sandbox
            .store()
            .open_pull_of(&sandbox.unique("missing"))
            .await?,
        &None,
    )
}

async fn linewrights_comments_since_a_time_are_its_comments_posted_then_or_later(
    sandbox: Sandbox,
) -> Result<()> {
    let issue = sandbox
        .store()
        .create_issue(NewIssue {
            title: sandbox.unique("comments-since"),
            body: "Opened to look up comments.".into(),
            labels: vec![],
        })
        .await?;
    sandbox.made_issue(issue);
    sandbox.store().comment(issue, "Before.").await?;
    sandbox.tick().await;
    sandbox.store().comment(issue, "Since.").await?;
    sandbox.tick().await;
    sandbox.store().comment(issue, "Later.").await?;

    let posted = sandbox
        .eventually(async || {
            let posted = posted_at(&sandbox, issue).await?;
            equal("the comments", &posted.len(), &3)?;
            Ok(posted)
        })
        .await?;
    ensure!(
        posted[0] < posted[1],
        "the comments were stamped {posted:?}"
    );
    equal(
        "Linewright's comments since the second",
        &sandbox
            .store()
            .linewright_comments(issue, posted[1])
            .await?,
        &vec!["Since.".to_string(), "Later.".to_string()],
    )
}

async fn linewrights_issues_are_found_by_their_title_from_when_they_were_opened(
    sandbox: Sandbox,
) -> Result<()> {
    let title = sandbox.unique("issue-titled");
    let issue = sandbox
        .store()
        .create_issue(NewIssue {
            title: title.clone(),
            body: "Opened to be looked up.".into(),
            labels: vec![],
        })
        .await?;
    sandbox.made_issue(issue);
    let ItemRead::Issue(read) = sandbox
        .store()
        .item(issue)
        .await?
        .context("the issue reads back")?
    else {
        anyhow::bail!("{issue} reads as a pull request");
    };

    sandbox
        .eventually(async || {
            equal(
                "the issue so titled",
                &sandbox
                    .store()
                    .linewright_issues(&title, read.created_at)
                    .await?,
                &vec![issue],
            )
        })
        .await?;
    let after = read.created_at + chrono::TimeDelta::minutes(5);
    equal(
        "the issue so titled, opened since later",
        &sandbox.store().linewright_issues(&title, after).await?,
        &vec![],
    )?;
    equal(
        "the issue titled otherwise",
        &sandbox
            .store()
            .linewright_issues(&sandbox.unique("titled-otherwise"), read.created_at)
            .await?,
        &vec![],
    )
}

/// Opens an issue titled for `what`, and gives it as it reads back.
async fn opened_issue(sandbox: &Sandbox, what: &str) -> Result<OpenedIssue> {
    let title = sandbox.unique(what);
    let issue = sandbox
        .store()
        .create_issue(NewIssue {
            title: title.clone(),
            body: "Opened to be listed.".into(),
            labels: vec![],
        })
        .await?;
    sandbox.made_issue(issue);
    let ItemRead::Issue(read) = sandbox
        .store()
        .item(issue)
        .await?
        .context("the issue reads back")?
    else {
        anyhow::bail!("{issue} reads as a pull request");
    };
    Ok(OpenedIssue {
        number: issue,
        title,
        created_at: read.created_at,
    })
}

async fn the_issues_linewright_opened_since_a_time_are_listed_oldest_first_without_pull_requests(
    sandbox: Sandbox,
) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "opened-pull").await?;
    let ItemRead::Pull(pull) = sandbox
        .store()
        .item(pr)
        .await?
        .context("the pull request reads back")?
    else {
        anyhow::bail!("{pr} reads as an issue");
    };
    let first = opened_issue(&sandbox, "opened-first").await?;
    let second = opened_issue(&sandbox, "opened-second").await?;
    let ours = [pr, first.number, second.number];
    let listed = async |since: Timestamp| -> Result<Vec<OpenedIssue>> {
        Ok(sandbox
            .store()
            .issues_opened(since)
            .await?
            .into_iter()
            .filter(|issue| ours.contains(&issue.number))
            .collect())
    };

    sandbox
        .eventually(async || {
            equal(
                "the issues opened since the pull request",
                &listed(pull.created_at).await?,
                &vec![first.clone(), second.clone()],
            )
        })
        .await?;
    let after = second.created_at + chrono::TimeDelta::minutes(5);
    equal(
        "the issues opened since later",
        &listed(after).await?,
        &vec![],
    )
}

async fn linewrights_replies_in_a_thread_since_a_time_are_its_replies_posted_then_or_later(
    sandbox: Sandbox,
) -> Result<()> {
    let what = "replies-since";
    let Opened { pr, .. } = opened(&sandbox, what).await?;
    let thread = sandbox
        .start_thread(pr, &file(&sandbox, what), "Why this file?")
        .await?;
    sandbox.tick().await;
    sandbox
        .store()
        .reply_in_thread(pr, &thread, "Because.")
        .await?;
    sandbox.tick().await;
    sandbox
        .store()
        .reply_in_thread(pr, &thread, "And because.")
        .await?;

    let stamps = sandbox
        .eventually(async || {
            let pull = sandbox.store().pull(pr).await?;
            let read = pull
                .threads
                .iter()
                .find(|t| t.id == thread)
                .context("the thread reads back")?;
            equal("the thread's comments", &read.comments.len(), &3)?;
            Ok(read
                .comments
                .iter()
                .map(|c| c.created_at)
                .collect::<Vec<_>>())
        })
        .await?;
    equal(
        "Linewright's replies since the first",
        &sandbox
            .store()
            .linewright_replies(pr, &thread, stamps[1])
            .await?,
        &vec!["Because.".to_string(), "And because.".to_string()],
    )?;
    equal(
        "Linewright's replies since the last",
        &sandbox
            .store()
            .linewright_replies(pr, &thread, stamps[2])
            .await?,
        &vec!["And because.".to_string()],
    )
}

/// Opens a pull request named for `what`, moves the default branch past it,
/// has the store bring its branch up to date by `method`, and gives its head
/// and the default branch's after.
async fn updated(sandbox: &Sandbox, what: &str, method: UpdateMethod) -> Result<(String, String)> {
    let Opened { branch, pr } = opened(sandbox, what).await?;
    let elsewhere = file(sandbox, &format!("{what}-elsewhere"));
    move_on(
        sandbox,
        &format!("{what}-elsewhere"),
        &[(&elsewhere, b"moved\n")],
    )
    .await?;
    let _merging = sandbox.merging().await;
    let default_branch = sandbox.default_branch().await?;
    let base = sandbox
        .store()
        .heads(std::slice::from_ref(&default_branch))
        .await?[&default_branch]
        .clone();

    let updated = sandbox
        .eventually(async || sandbox.store().update_branch(pr, method).await)
        .await?;

    let head = sandbox
        .eventually(async || {
            let head = sandbox.store().pull(pr).await?.head_sha;
            ensure!(head != branch.head, "the branch is still at {head}");
            Ok(head)
        })
        .await?;
    equal("the head it gave", updated.as_str(), head.as_str())?;
    let read = sandbox.store().read_file(&branch.name, &elsewhere).await?;
    equal(
        "the default branch's file on the branch",
        &read,
        &Some("moved\n".into()),
    )?;
    Ok((head, base.to_string()))
}

/// The parents of `commit`, in the clone of the branch it is on.
async fn parents(sandbox: &Sandbox, branch: &str, commit: &str) -> Result<Vec<String>> {
    let clone = sandbox.clone(branch).await?;
    let listed =
        linewright_core::git::git(&clone, &["rev-list", "--parents", "-n", "1", commit]).await?;
    Ok(listed
        .split_whitespace()
        .skip(1)
        .map(String::from)
        .collect())
}

async fn a_branch_behind_the_default_branch_is_brought_up_to_date_by_rebase(
    sandbox: Sandbox,
) -> Result<()> {
    let what = "update-rebase";
    let (head, base) = updated(&sandbox, what, UpdateMethod::Rebase).await?;

    let parents = parents(&sandbox, &sandbox.unique(what), &head).await?;
    equal("the rebased head's parents", &parents, &vec![base])
}

async fn a_branch_behind_the_default_branch_is_brought_up_to_date_by_merge(
    sandbox: Sandbox,
) -> Result<()> {
    let what = "update-merge";
    let (head, base) = updated(&sandbox, what, UpdateMethod::Merge).await?;

    let parents = parents(&sandbox, &sandbox.unique(what), &head).await?;
    ensure!(
        parents.len() == 2 && parents.contains(&base),
        "the merge's parents are {parents:?}, not two with {base}"
    );
    Ok(())
}

async fn a_branch_up_to_date_is_left_as_it_is(sandbox: Sandbox) -> Result<()> {
    let _merging = sandbox.merging().await;
    let Opened { branch, pr } = opened(&sandbox, "update-none").await?;

    let head = sandbox
        .store()
        .update_branch(pr, UpdateMethod::Rebase)
        .await?;
    equal("the head it gave", head.as_str(), branch.head.as_str())?;

    sandbox
        .throughout(async || {
            equal(
                "the head",
                &sandbox.store().pull(pr).await?.head_sha,
                &branch.head,
            )
        })
        .await
}

async fn a_pull_requests_head_is_the_commit_last_pushed_to_its_branch_as_soon_as_the_push_returns(
    sandbox: Sandbox,
) -> Result<()> {
    let Opened { branch, pr } = opened(&sandbox, "pull-head").await?;
    equal(
        "the head as opened",
        sandbox.store().pull_head(pr).await?.as_str(),
        branch.head.as_str(),
    )?;
    let clone = sandbox.clone(&branch.name).await?;
    let pushed = commit(
        &clone,
        &[NewCommit {
            message: "Change it",
            files: &[(&file(&sandbox, "pull-head-pushed"), b"pushed\n")],
        }],
    )
    .await?;

    let expected = branch.head.clone();
    sandbox
        .push(&clone, &branch.name, PushMode::Lease { expected })
        .await?;

    equal(
        "the head straight after the push",
        sandbox.store().pull_head(pr).await?.as_str(),
        pushed.as_str(),
    )
}
