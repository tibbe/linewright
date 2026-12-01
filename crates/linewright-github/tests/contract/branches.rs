//! Branches, as Linewright clones, pushes and deletes them.

use anyhow::{Result, bail, ensure};
use linewright_core::git;
use linewright_core::store::PushMode;

use crate::check::{contracts, equal};
use crate::sandbox::{NewCommit, Sandbox, commit};

contracts![
    a_clone_is_of_the_branch_asked_with_the_settings_given,
    a_fetch_brings_the_clones_branches_up_to_date_with_the_repositorys,
    a_replacing_push_moves_the_branch_to_a_commit_not_after_its_head,
    a_push_with_a_lease_moves_the_branch_from_the_commit_expected,
    a_push_with_a_stale_lease_is_refused_and_leaves_the_branch,
    a_deleted_branch_is_gone,
    branches_whose_names_differ_only_in_case_are_kept_apart,
];

async fn a_clone_is_of_the_branch_asked_with_the_settings_given(sandbox: Sandbox) -> Result<()> {
    let pushed = sandbox
        .push_branch(
            "clone",
            &[NewCommit {
                message: "Add a file",
                files: &[("cloned.txt", b"cloned\n")],
            }],
        )
        .await?;
    let clone = sandbox.clone_dir();

    sandbox
        .store()
        .clone_repo(&clone, &pushed.name, &[("user.name", "Cloner")])
        .await?;

    equal(
        "the head",
        &String::from(git::head(&clone).await?),
        &pushed.head,
    )?;
    let branch = git::git(&clone, &["branch", "--show-current"]).await?;
    equal("the branch checked out", branch.trim(), &pushed.name)?;
    let contents = tokio::fs::read_to_string(clone.join("cloned.txt")).await?;
    equal("the file", contents.as_str(), "cloned\n")?;
    let name = git::git(&clone, &["config", "--local", "user.name"]).await?;
    equal("the name set", name.trim(), "Cloner")
}

/// The commit `dir`'s remote-tracking ref for `branch` names, `None`
/// without one.
async fn tracked(dir: &std::path::Path, branch: &str) -> Result<Option<String>> {
    let remote = format!("refs/remotes/origin/{branch}");
    Ok(
        git::git(dir, &["rev-parse", "--verify", "--quiet", &remote])
            .await
            .ok()
            .map(|head| head.trim().to_string()),
    )
}

async fn a_fetch_brings_the_clones_branches_up_to_date_with_the_repositorys(
    sandbox: Sandbox,
) -> Result<()> {
    let deleted = sandbox
        .push_branch(
            "fetch-deleted",
            &[NewCommit {
                message: "Add a file",
                files: &[("deleted.txt", b"deleted\n")],
            }],
        )
        .await?;
    let clone = sandbox.clone_default_branch().await?;
    let pushed = sandbox
        .push_branch(
            "fetch-pushed",
            &[NewCommit {
                message: "Add a file",
                files: &[("pushed.txt", b"pushed\n")],
            }],
        )
        .await?;
    sandbox.store().delete_branch(&deleted.name).await?;

    sandbox
        .eventually(async || {
            sandbox.store().fetch(&clone).await?;
            equal(
                "the branch pushed since the clone",
                &tracked(&clone, &pushed.name).await?,
                &Some(pushed.head.clone()),
            )?;
            equal(
                "the branch deleted since the clone",
                &tracked(&clone, &deleted.name).await?,
                &None,
            )
        })
        .await
}

/// Checks that the file `replaced.txt` at the head of `branch` holds
/// `expected`, or that there is none when `expected` is `None`.
async fn replaced_reads(sandbox: &Sandbox, branch: &str, expected: Option<&str>) -> Result<()> {
    let read = sandbox.store().read_file(branch, "replaced.txt").await?;
    equal("the file", &read.as_deref(), &expected)
}

async fn a_replacing_push_moves_the_branch_to_a_commit_not_after_its_head(
    sandbox: Sandbox,
) -> Result<()> {
    let pushed = sandbox
        .push_branch(
            "replace",
            &[NewCommit {
                message: "Add a file",
                files: &[("replaced.txt", b"before\n")],
            }],
        )
        .await?;
    let elsewhere = sandbox.clone_default_branch().await?;
    commit(
        &elsewhere,
        &[NewCommit {
            message: "Add it again",
            files: &[("other.txt", b"after\n")],
        }],
    )
    .await?;

    sandbox
        .push(&elsewhere, &pushed.name, PushMode::Replace)
        .await?;

    replaced_reads(&sandbox, &pushed.name, None).await?;
    let read = sandbox.store().read_file(&pushed.name, "other.txt").await?;
    equal("the file", &read.as_deref(), &Some("after\n"))
}

async fn a_push_with_a_lease_moves_the_branch_from_the_commit_expected(
    sandbox: Sandbox,
) -> Result<()> {
    let pushed = sandbox
        .push_branch(
            "lease",
            &[NewCommit {
                message: "Add a file",
                files: &[("replaced.txt", b"before\n")],
            }],
        )
        .await?;
    let clone = sandbox.clone(&pushed.name).await?;
    commit(
        &clone,
        &[NewCommit {
            message: "Change it",
            files: &[("replaced.txt", b"after\n")],
        }],
    )
    .await?;

    let expected = pushed.head.clone();
    sandbox
        .push(&clone, &pushed.name, PushMode::Lease { expected })
        .await?;

    replaced_reads(&sandbox, &pushed.name, Some("after\n")).await
}

async fn a_push_with_a_stale_lease_is_refused_and_leaves_the_branch(
    sandbox: Sandbox,
) -> Result<()> {
    let pushed = sandbox
        .push_branch(
            "stale",
            &[NewCommit {
                message: "Add a file",
                files: &[("replaced.txt", b"before\n")],
            }],
        )
        .await?;
    let stale = sandbox.clone(&pushed.name).await?;
    commit(
        &stale,
        &[NewCommit {
            message: "Change it here",
            files: &[("replaced.txt", b"stale\n")],
        }],
    )
    .await?;
    let moved = sandbox.clone(&pushed.name).await?;
    let head = commit(
        &moved,
        &[NewCommit {
            message: "Change it there",
            files: &[("replaced.txt", b"moved\n")],
        }],
    )
    .await?;
    sandbox
        .push(&moved, &pushed.name, PushMode::Replace)
        .await?;

    let expected = pushed.head.clone();
    let refused = sandbox
        .store()
        .push(
            &stale,
            &git::head(&stale).await?,
            &pushed.name,
            PushMode::Lease { expected },
        )
        .await;

    if let Ok(()) = refused {
        bail!("the push was not refused");
    }
    replaced_reads(&sandbox, &pushed.name, Some("moved\n")).await?;
    let clone = sandbox.clone(&pushed.name).await?;
    equal("the head", &String::from(git::head(&clone).await?), &head)
}

async fn a_deleted_branch_is_gone(sandbox: Sandbox) -> Result<()> {
    let pushed = sandbox
        .push_branch(
            "delete",
            &[NewCommit {
                message: "Add a file",
                files: &[("deleted/file.txt", b"gone\n")],
            }],
        )
        .await?;

    sandbox.store().delete_branch(&pushed.name).await?;

    sandbox
        .eventually(async || {
            let read = sandbox
                .store()
                .read_file(&pushed.name, "deleted/file.txt")
                .await?;
            equal("the file", &read, &None)?;
            let listed = sandbox.store().list_files(&pushed.name, "deleted").await?;
            equal("the files listed", &listed, &vec![])
        })
        .await?;
    let clone = sandbox.clone_dir();
    let cloned = sandbox.store().clone_repo(&clone, &pushed.name, &[]).await;
    ensure!(cloned.is_err(), "the deleted branch clones");
    sandbox
        .store()
        .delete_branch(&pushed.name)
        .await
        .map_err(|error| error.context("deleting it again"))
}

async fn branches_whose_names_differ_only_in_case_are_kept_apart(sandbox: Sandbox) -> Result<()> {
    let branches = [sandbox.unique("Gadgets"), sandbox.unique("gadgets")];

    for branch in &branches {
        let contents = format!("{branch}\n");
        let commits = [NewCommit {
            message: "Gadgets",
            files: &[("gadgets.txt", contents.as_bytes())],
        }];
        sandbox.push_named(branch.clone(), &commits).await?;
    }

    for branch in &branches {
        let read = sandbox.store().read_file(branch, "gadgets.txt").await?;
        equal(
            &format!("the file on {branch}"),
            &read,
            &Some(format!("{branch}\n")),
        )?;
    }
    Ok(())
}
