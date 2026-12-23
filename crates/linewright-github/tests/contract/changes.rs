//! What changed in the store, as Linewright reads it each poll, and one item
//! read fresh.

use anyhow::{Context, Result, bail, ensure};
use chrono::TimeDelta;
use linewright_core::domain::CloseAs;
use linewright_core::domain::{Login, Number, Openness, Timestamp};
use linewright_core::store::NewIssue;
use linewright_core::store::PushMode;
use linewright_core::store::changes::{
    Changes, Compared, Cursor, Happened, ItemRead, Mergeable, PushReads, Reviewer, StoreIssue,
    StorePull, StoreReads, Watched,
};
use linewright_core::store::json::{IssueState, PullState};

use crate::check::{contracts, equal};
use crate::merges::{file, merge, move_on, ready};
use crate::sandbox::{NewCommit, Opened, Sandbox, commit};

contracts![
    an_issue_changed_since_the_cursor_is_read_with_its_labels_assignment_and_comments,
    an_issue_unchanged_since_the_cursor_is_not_read,
    without_a_cursor_only_linewrights_open_pull_requests_are_read,
    a_watched_pull_request_is_read_though_it_did_not_change,
    an_issue_closed_is_read_with_who_closed_it,
    a_pull_request_is_read_with_its_labels_commits_paths_and_who_closed_it,
    a_merged_pull_request_is_read_with_who_merged_it_and_the_paths_it_changed,
    a_pull_request_that_comes_to_conflict_is_read_conflicting,
    an_item_is_read_by_its_number_and_none_for_a_number_the_store_lacks,
    a_push_is_read_with_its_pusher_and_the_paths_and_commits_it_pushes,
    a_pull_request_marked_ready_asked_for_a_review_and_pushed_to_is_read_with_who_did_each,
    the_heads_of_the_open_pull_requests_are_read_and_no_closed_ones,
    the_open_pull_requests_are_read_and_no_closed_ones,
    a_push_is_compared_from_where_its_heads_fork_and_a_new_branch_from_the_default_branch,
    a_commits_ci_is_read_and_none_of_a_commit_the_repository_lacks,
];

async fn linewright(sandbox: &Sandbox) -> Result<Login> {
    Ok(sandbox.store().identity().await?.login)
}

/// A cursor before what the contract does next, as far back as the store's
/// clock may be from the runner's.
#[expect(
    clippy::disallowed_methods,
    reason = "GitHub's own lag, which only the real time waits out"
)]
fn cursor_now() -> Cursor {
    Cursor(chrono::Utc::now() - chrono::TimeDelta::minutes(1))
}

fn issue_in(changes: &Changes, number: Number) -> Option<&StoreIssue> {
    changes.items.iter().find_map(|item| match item {
        ItemRead::Issue(issue) if issue.json.number == number => Some(&**issue),
        ItemRead::Issue(_) | ItemRead::Pull(_) => None,
    })
}

fn pull_in(changes: &Changes, number: Number) -> Option<&StorePull> {
    changes.items.iter().find_map(|item| match item {
        ItemRead::Pull(pull) if pull.json.number == number => Some(&**pull),
        ItemRead::Issue(_) | ItemRead::Pull(_) => None,
    })
}

/// A pull request that Linewright opened, named for `what`, adding a file.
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

/// Fails unless `openness` is closed about `at`, the time of the closing
/// that the timeline shows: GitHub gives its close a second before that
/// closing at times.
fn closed_about(openness: &Openness, at: Timestamp) -> Result<()> {
    let Openness::Closed { at: closed_at } = *openness else {
        bail!("it stands {openness:?}, not closed");
    };
    ensure!(
        (closed_at - at).abs() <= TimeDelta::seconds(2),
        "it closed at {closed_at}, its closing is at {at}"
    );
    Ok(())
}

fn holds(changes: &Changes, number: Number) -> bool {
    changes.items.iter().any(|item| item.number() == number)
}

async fn an_issue_changed_since_the_cursor_is_read_with_its_labels_assignment_and_comments(
    sandbox: Sandbox,
) -> Result<()> {
    let cursor = cursor_now();
    let label = sandbox.new_label("changed", "Made by a contract").await?;
    let number = sandbox
        .store()
        .create_issue(NewIssue {
            title: sandbox.unique("changed"),
            body: "Changed by a contract.".into(),
            labels: vec![],
        })
        .await?;
    sandbox.store().add_label(number, &label).await?;
    sandbox.store().assign(number).await?;
    sandbox.store().comment(number, "A comment.").await?;
    let linewright = linewright(&sandbox).await?;

    let issue = sandbox
        .eventually(async || {
            let changes = sandbox
                .store()
                .changes(Some(cursor), &Watched::default())
                .await?;
            let issue = issue_in(&changes, number)
                .with_context(|| format!("{number} is not read"))?
                .clone();
            equal("the comments", &issue.json.comments.len(), &1)?;
            ensure!(
                issue.timeline.len() >= 2,
                "the timeline is {:?}",
                issue.timeline
            );
            Ok(issue)
        })
        .await?;

    equal("the state", &issue.json.state, &IssueState::Open)?;
    equal("the title", &issue.json.title, &sandbox.unique("changed"))?;
    equal("the author", &issue.json.author, &linewright)?;
    equal("the labels", &issue.json.labels, &vec![label.clone()])?;
    equal("the assignees", &issue.assignees, &vec![linewright.clone()])?;
    ensure!(
        issue.json.url.ends_with(&format!("/issues/{}", number.0)),
        "the URL is {}",
        issue.json.url
    );
    let comment = &issue.json.comments[0];
    equal("the comment's text", comment.body.as_str(), "A comment.")?;
    equal("the comment's author", &comment.author, &linewright)?;
    ensure!(!comment.id.is_empty(), "the comment has no ID");
    ensure!(
        comment.url.starts_with(&issue.json.url),
        "the comment's URL {} is not on its issue's {}",
        comment.url,
        issue.json.url
    );
    let labeled = issue.timeline.iter().any(|happened| {
        matches!(happened, Happened::Labeled { label: l, by, .. }
            if *l == label && by.as_ref() == Some(&linewright))
    });
    ensure!(labeled, "no labeling by Linewright in {:?}", issue.timeline);
    let assigned = issue.timeline.iter().any(|happened| {
        matches!(happened, Happened::Assigned { assignee, by, .. }
            if *assignee == linewright && by.as_ref() == Some(&linewright))
    });
    ensure!(assigned, "no assignment in {:?}", issue.timeline);
    let times: Vec<Timestamp> = issue.timeline.iter().map(Happened::at).collect();
    ensure!(
        times.is_sorted(),
        "the timeline is not oldest first: {times:?}"
    );
    ensure!(
        issue.created_at <= issue.updated_at,
        "updated before it was created"
    );
    Ok(())
}

async fn an_issue_unchanged_since_the_cursor_is_not_read(sandbox: Sandbox) -> Result<()> {
    let number = sandbox
        .store()
        .create_issue(NewIssue {
            title: sandbox.unique("unchanged"),
            body: "Left as it is by a contract.".into(),
            labels: vec![],
        })
        .await?;
    let updated_at = sandbox
        .eventually(async || {
            sandbox
                .store()
                .item(number)
                .await?
                .map(|item| item.updated_at())
                .with_context(|| format!("{number} is not read"))
        })
        .await?;
    let after = Cursor(updated_at + chrono::TimeDelta::seconds(1));

    sandbox
        .throughout(async || {
            let changes = sandbox
                .store()
                .changes(Some(after), &Watched::default())
                .await?;
            ensure!(!holds(&changes, number), "{number} is read");
            Ok(())
        })
        .await
}

async fn without_a_cursor_only_linewrights_open_pull_requests_are_read(
    sandbox: Sandbox,
) -> Result<()> {
    let issue = sandbox
        .store()
        .create_issue(NewIssue {
            title: sandbox.unique("no-cursor"),
            body: "Opened by a contract.".into(),
            labels: vec![],
        })
        .await?;
    let Opened { pr, .. } = opened(&sandbox, "no-cursor").await?;

    let changes = sandbox
        .eventually(async || {
            let changes = sandbox.store().changes(None, &Watched::default()).await?;
            ensure!(holds(&changes, pr), "{pr} is not read");
            Ok(changes)
        })
        .await?;

    ensure!(!holds(&changes, issue), "{issue} is read");
    let pull = pull_in(&changes, pr).context("the pull request is read as an issue")?;
    equal("the state", &pull.json.state, &PullState::Open)?;
    equal(
        "the author",
        &pull.json.author,
        &linewright(&sandbox).await?,
    )?;
    equal("the head", &pull.json.head, &sandbox.unique("no-cursor"))?;
    equal(
        "the base",
        &pull.json.base,
        &sandbox.default_branch().await?,
    )?;
    equal("whether it is a draft", &pull.json.is_draft, &true)?;
    equal("whether it merged", &pull.merged, &None)?;
    equal("its attempts", &changes.attempts, &vec![])
}

async fn a_watched_pull_request_is_read_though_it_did_not_change(sandbox: Sandbox) -> Result<()> {
    let Opened { pr, .. } = opened(&sandbox, "watched").await?;
    sandbox.store().close_pull(pr).await?;
    let updated_at = sandbox
        .eventually(async || {
            let item = sandbox.store().item(pr).await?.context("not read")?;
            match &item {
                ItemRead::Pull(pull) if pull.json.state == PullState::Closed => {
                    Ok(item.updated_at())
                }
                other @ (ItemRead::Issue(_) | ItemRead::Pull(_)) => {
                    bail!("{pr} is read as {other:?}")
                }
            }
        })
        .await?;
    let after = Cursor(updated_at + chrono::TimeDelta::seconds(1));
    let watched = Watched {
        pulls: [pr].into(),
        ..Watched::default()
    };

    let read = sandbox.store().changes(Some(after), &watched).await?;
    let unwatched = sandbox
        .store()
        .changes(Some(after), &Watched::default())
        .await?;

    ensure!(holds(&read, pr), "the watched {pr} is not read");
    ensure!(
        !holds(&unwatched, pr),
        "{pr}, closed and unwatched, is read"
    );
    Ok(())
}

async fn an_issue_closed_is_read_with_who_closed_it(sandbox: Sandbox) -> Result<()> {
    let cursor = cursor_now();
    let number = sandbox
        .store()
        .create_issue(NewIssue {
            title: sandbox.unique("closed"),
            body: "Closed by a contract.".into(),
            labels: vec![],
        })
        .await?;
    sandbox
        .store()
        .close_issue(number, CloseAs::Completed)
        .await?;
    let linewright = linewright(&sandbox).await?;

    let issue = sandbox
        .eventually(async || {
            let changes = sandbox
                .store()
                .changes(Some(cursor), &Watched::default())
                .await?;
            let issue = issue_in(&changes, number)
                .filter(|issue| issue.json.state == IssueState::Closed)
                .with_context(|| format!("{number} is not read closed"))?
                .clone();
            ensure!(
                issue
                    .timeline
                    .iter()
                    .any(|h| matches!(h, Happened::Closed { .. })),
                "no closing in {:?}",
                issue.timeline
            );
            Ok(issue)
        })
        .await?;

    let closing = issue
        .timeline
        .iter()
        .find(|h| matches!(h, Happened::Closed { .. }))
        .context("no closing")?;
    equal("who closed it", &closing.by(), &Some(&linewright))?;
    ensure!(
        issue.created_at <= closing.at(),
        "closed before it was created"
    );
    closed_about(&issue.openness, closing.at())
}

async fn a_pull_request_is_read_with_its_labels_commits_paths_and_who_closed_it(
    sandbox: Sandbox,
) -> Result<()> {
    let cursor = cursor_now();
    let path = file(&sandbox, "read-whole");
    let Opened { branch, pr } = opened(&sandbox, "read-whole").await?;
    let label = sandbox.new_label("pulled", "Made by a contract").await?;
    sandbox.store().add_label(pr, &label).await?;
    sandbox.store().close_pull(pr).await?;
    let linewright = linewright(&sandbox).await?;

    let pull = sandbox
        .eventually(async || {
            let changes = sandbox
                .store()
                .changes(Some(cursor), &Watched::default())
                .await?;
            let pull = pull_in(&changes, pr)
                .filter(|pull| pull.json.state == PullState::Closed && !pull.labels.is_empty())
                .with_context(|| format!("{pr} is not read closed and labeled"))?
                .clone();
            ensure!(!pull.timeline.is_empty(), "no closing of {pr}");
            Ok(pull)
        })
        .await?;

    equal("the labels", &pull.labels, &vec![label])?;
    equal("the head commit", &pull.head_commit, &branch.head)?;
    ensure!(pull.base_commit.is_some(), "no commit of the base");
    equal("the paths", &pull.paths, &vec![path])?;
    let closing = pull.timeline.last().context("no closing")?;
    ensure!(
        matches!(closing, Happened::Closed { .. }),
        "the timeline is {:?}",
        pull.timeline
    );
    equal("who closed it", &closing.by(), &Some(&linewright))?;
    closed_about(&pull.openness, closing.at())
}

async fn a_merged_pull_request_is_read_with_who_merged_it_and_the_paths_it_changed(
    sandbox: Sandbox,
) -> Result<()> {
    let cursor = cursor_now();
    let path = file(&sandbox, "changes-merged");
    let Opened { branch, pr } = ready(
        &sandbox,
        "changes-merged",
        &[NewCommit {
            message: "Add a file",
            files: &[(&path, b"merged\n")],
        }],
    )
    .await?;
    let method = sandbox.merge_method().await?;

    merge(&sandbox, pr, &branch.head, method).await?;

    let linewright = linewright(&sandbox).await?;
    let pull = sandbox
        .eventually(async || {
            let changes = sandbox
                .store()
                .changes(Some(cursor), &Watched::default())
                .await?;
            pull_in(&changes, pr)
                .filter(|pull| pull.merged.is_some())
                .cloned()
                .with_context(|| format!("{pr} is not read merged"))
        })
        .await?;
    let merged = pull.merged.clone().context("not merged")?;
    equal("the state", &pull.json.state, &PullState::Merged)?;
    equal("who merged it", &merged.by, &Some(linewright))?;
    equal("the paths", &pull.paths, &vec![path])?;
    ensure!(merged.at <= pull.updated_at, "updated before it merged");
    equal(
        "how it stands",
        &pull.openness,
        &Openness::Closed { at: merged.at },
    )
}

async fn a_pull_request_that_comes_to_conflict_is_read_conflicting(sandbox: Sandbox) -> Result<()> {
    let path = file(&sandbox, "comes-to-conflict");
    let Opened { pr, .. } = ready(
        &sandbox,
        "comes-to-conflict",
        &[NewCommit {
            message: "Add a file",
            files: &[(&path, b"ours\n")],
        }],
    )
    .await?;

    move_on(
        &sandbox,
        "comes-to-conflict-theirs",
        &[(&path, b"theirs\n")],
    )
    .await?;

    let pull = sandbox
        .eventually(async || {
            let changes = sandbox.store().changes(None, &Watched::default()).await?;
            let pull = pull_in(&changes, pr)
                .with_context(|| format!("{pr} is not read"))?
                .clone();
            equal("whether it conflicts", &pull.conflicting(), &Some(true))?;
            Ok(pull)
        })
        .await?;
    equal(
        "whether it merges",
        &pull.mergeable,
        &Mergeable::Conflicting,
    )
}

async fn an_item_is_read_by_its_number_and_none_for_a_number_the_store_lacks(
    sandbox: Sandbox,
) -> Result<()> {
    let issue = sandbox
        .store()
        .create_issue(NewIssue {
            title: sandbox.unique("item"),
            body: "Read by a contract.".into(),
            labels: vec![],
        })
        .await?;
    let Opened { pr, .. } = opened(&sandbox, "item").await?;

    let (read_issue, read_pull) = sandbox
        .eventually(async || {
            Ok((
                sandbox.store().item(issue).await?.context("no issue")?,
                sandbox.store().item(pr).await?.context("no pull request")?,
            ))
        })
        .await?;
    let lacked = sandbox.store().item(Number(999_999_999)).await?;

    match read_issue {
        ItemRead::Issue(read) => {
            equal(
                "the issue's title",
                &read.json.title,
                &sandbox.unique("item"),
            )?;
            equal(
                "the issue's body",
                read.json.body.as_str(),
                "Read by a contract.",
            )?;
        }
        ItemRead::Pull(_) => bail!("{issue} is read as a pull request"),
    }
    match read_pull {
        ItemRead::Pull(read) => equal("the pull request's number", &read.json.number, &pr)?,
        ItemRead::Issue(_) => bail!("{pr} is read as an issue"),
    }
    ensure!(
        lacked.is_none(),
        "a number the store lacks reads as {lacked:?}"
    );
    Ok(())
}

async fn a_push_is_read_with_its_pusher_and_the_paths_and_commits_it_pushes(
    sandbox: Sandbox,
) -> Result<()> {
    let cursor = cursor_now();
    let path = file(&sandbox, "pushed");
    let branch = sandbox
        .push_branch(
            "pushed",
            &[
                NewCommit {
                    message: "Add a file",
                    files: &[(&path, b"pushed\n")],
                },
                NewCommit {
                    message: "Change the file",
                    files: &[(&path, b"pushed again\n")],
                },
            ],
        )
        .await?;
    let linewright = linewright(&sandbox).await?;

    let push = sandbox
        .eventually(async || {
            let changes = sandbox
                .store()
                .changes(Some(cursor), &Watched::default())
                .await?;
            changes
                .pushes
                .iter()
                .find(|push| push.id.branch == branch.name)
                .cloned()
                .with_context(|| format!("no push to {}", branch.name))
        })
        .await?;

    equal("the head before", &push.id.before, &None)?;
    equal("the commit", &push.id.after, &branch.head)?;
    equal("who pushed", &push.by, &Some(linewright))?;
    let Compared::New { paths, commits } = push.compared else {
        bail!("a new push is read as one read before");
    };
    equal("the paths", &paths, &vec![path])?;
    equal("how many commits", &commits.len(), &2)?;
    equal("the last commit", &commits[1], &branch.head)?;
    for pushes in [PushReads::Listed, PushReads::Skipped] {
        let narrowed = sandbox
            .store()
            .changes(
                Some(cursor),
                &Watched {
                    reads: StoreReads {
                        pushes,
                        attempts: false,
                    },
                    ..Watched::default()
                },
            )
            .await?;
        equal(
            &format!("the pushes read as {pushes:?}"),
            &narrowed.pushes,
            &vec![],
        )?;
        equal(
            &format!("the workflow runs read as {pushes:?}"),
            &narrowed.attempts,
            &vec![],
        )?;
    }
    Ok(())
}

async fn a_pull_request_marked_ready_asked_for_a_review_and_pushed_to_is_read_with_who_did_each(
    sandbox: Sandbox,
) -> Result<()> {
    let Opened { branch, pr } = opened(&sandbox, "transitions").await?;
    sandbox.tick().await;
    let cursor = cursor_now();
    sandbox.store().mark_ready(pr).await?;
    let reviewer = sandbox.reviewer();
    sandbox
        .store()
        .request_review(pr, std::slice::from_ref(&reviewer), &[])
        .await?;
    let clone = sandbox.clone(&branch.name).await?;
    commit(
        &clone,
        &[NewCommit {
            message: "Change the file",
            files: &[(&file(&sandbox, "transitions"), b"changed\n")],
        }],
    )
    .await?;
    sandbox
        .push(&clone, &branch.name, PushMode::Replace)
        .await?;
    let linewright = linewright(&sandbox).await?;

    let pull = sandbox
        .eventually(async || {
            let changes = sandbox
                .store()
                .changes(Some(cursor), &Watched::default())
                .await?;
            let pull = pull_in(&changes, pr)
                .with_context(|| format!("{pr} is not read"))?
                .clone();
            ensure!(
                pull.timeline
                    .iter()
                    .any(|h| matches!(h, Happened::HeadPushed { .. })),
                "no push to {pr} in {:?}",
                pull.timeline
            );
            Ok(pull)
        })
        .await?;

    let by = Some(linewright);
    let ready = pull
        .timeline
        .iter()
        .find(|h| matches!(h, Happened::ReadyForReview { .. }))
        .context("no marking ready")?;
    equal("who marked it ready", &ready.by(), &by.as_ref())?;
    let asked = pull
        .timeline
        .iter()
        .find(|h| matches!(h, Happened::ReviewRequested { .. }))
        .context("no review requested")?;
    equal(
        "the review asked",
        asked,
        &Happened::ReviewRequested {
            reviewer: Reviewer::Account(reviewer.clone()),
            by: by.clone(),
            at: asked.at(),
        },
    )?;
    equal(
        "the reviews it asks",
        &pull.requested,
        &vec![Reviewer::Account(reviewer)],
    )?;
    let pushed = pull
        .timeline
        .iter()
        .find(|h| matches!(h, Happened::HeadPushed { .. }))
        .context("no push")?;
    equal("who pushed", &pushed.by(), &by.as_ref())
}

async fn the_heads_of_the_open_pull_requests_are_read_and_no_closed_ones(
    sandbox: Sandbox,
) -> Result<()> {
    let open = opened(&sandbox, "open-head").await?;
    let closed = opened(&sandbox, "closed-head").await?;
    sandbox.store().close_pull(closed.pr).await?;

    sandbox
        .eventually(async || {
            let heads = sandbox.store().open_heads().await?;
            equal(
                "the open pull request's head",
                &heads.get(&open.pr),
                &Some(&open.branch.head),
            )?;
            ensure!(
                !heads.contains_key(&closed.pr),
                "the closed {}'s head is read",
                closed.pr
            );
            Ok(())
        })
        .await
}

async fn the_open_pull_requests_are_read_and_no_closed_ones(sandbox: Sandbox) -> Result<()> {
    let open = opened(&sandbox, "open-pull").await?;
    let closed = opened(&sandbox, "closed-pull").await?;
    sandbox.store().close_pull(closed.pr).await?;

    sandbox
        .eventually(async || {
            let read = sandbox.store().open_pulls().await?;
            let numbers: Vec<Number> = read.iter().map(ItemRead::number).collect();
            ensure!(numbers.contains(&open.pr), "{} is not read", open.pr);
            ensure!(
                !numbers.contains(&closed.pr),
                "the closed {} is read",
                closed.pr
            );
            let pull = read
                .iter()
                .find_map(|item| match item {
                    ItemRead::Pull(pull) if pull.json.number == open.pr => Some(pull),
                    ItemRead::Issue(_) | ItemRead::Pull(_) => None,
                })
                .context("the open pull request is read as an issue")?;
            equal("its head", &pull.json.head, &open.branch.name)
        })
        .await
}

async fn a_push_is_compared_from_where_its_heads_fork_and_a_new_branch_from_the_default_branch(
    sandbox: Sandbox,
) -> Result<()> {
    let replaced_path = file(&sandbox, "compared-replaced");
    let replaced = sandbox
        .push_branch(
            "compared-replaced",
            &[NewCommit {
                message: "Add a file",
                files: &[(&replaced_path, b"replaced\n")],
            }],
        )
        .await?;
    let path = file(&sandbox, "compared");
    let pushed = sandbox
        .push_branch(
            "compared",
            &[
                NewCommit {
                    message: "Add a file",
                    files: &[(&path, b"pushed\n")],
                },
                NewCommit {
                    message: "Change the file",
                    files: &[(&path, b"pushed again\n")],
                },
            ],
        )
        .await?;

    let new_branch = sandbox.store().compare_push(None, &pushed.head).await?;
    let forced = sandbox
        .store()
        .compare_push(Some(&replaced.head), &pushed.head)
        .await?;

    for (what, compared) in [("a new branch", new_branch), ("a force push", forced)] {
        let Compared::New { paths, commits } = compared else {
            bail!("{what} is compared as one read before");
        };
        equal(&format!("the paths of {what}"), &paths, &vec![path.clone()])?;
        equal(
            &format!("how many commits {what} pushes"),
            &commits.len(),
            &2,
        )?;
        equal(
            &format!("the last commit {what} pushes"),
            &commits[1],
            &pushed.head,
        )?;
    }
    Ok(())
}

async fn a_commits_ci_is_read_and_none_of_a_commit_the_repository_lacks(
    sandbox: Sandbox,
) -> Result<()> {
    let pushed = sandbox
        .push_branch(
            "ci-read",
            &[NewCommit {
                message: "Add a file",
                files: &[(&file(&sandbox, "ci-read"), b"added\n")],
            }],
        )
        .await?;
    let lacking = "1".repeat(40);

    let ci = sandbox
        .store()
        .commits_ci(&[pushed.head.clone(), lacking].into())
        .await?;

    let read: Vec<&str> = ci.iter().map(|commit| commit.commit.as_str()).collect();
    equal("the commits read", &read, &vec![pushed.head.as_str()])
}
