//! The local store's history: the commits it writes to its repository and
//! the refs it moves there.

use std::borrow::Cow;
use std::path::Path;

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};

use linewright_core::domain::{MergeMethod, Number, Timestamp};
use linewright_core::git::{self, Merged};
use linewright_core::store::properties::noreply_email;

/// A commit to write on `branch`, which starts from the default branch when
/// it doesn't exist yet.
pub struct NewCommit<'a> {
    pub branch: &'a str,
    pub default_branch: &'a str,
    pub author: &'a str,
    pub message: &'a str,
    pub files: &'a [(&'a str, &'a [u8])],
    /// The paths of the files the commit removes.
    pub removed: &'a [&'a str],
}

/// Writes `commit` and moves its branch to it, returning the commit. Like a
/// push without force, it fails rather than move the branch other than
/// forward.
pub async fn write_commit(repo: &Path, commit: NewCommit<'_>) -> Result<String> {
    let branch = branch_ref(commit.branch);
    let default_branch = branch_ref(commit.default_branch);
    // A pattern also matches the refs below it:
    // <https://git-scm.com/docs/git-for-each-ref#Documentation/git-for-each-ref.txt-pattern>
    let tips = git::git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            &branch,
            &default_branch,
        ],
    )
    .await?;
    let tip = |refname: &str| {
        tips.lines()
            .find_map(|line| line.strip_prefix(refname)?.strip_prefix(' '))
    };
    let parent = tip(&branch).or_else(|| tip(&default_branch));
    let id = git::git_input(
        repo,
        &["fast-import", "--quiet", "--date-format=now"],
        &[],
        &fast_import_stream(&commit, parent),
    )
    .await?;
    Ok(id.trim_end().to_string())
}

/// The `git fast-import` stream
/// (<https://git-scm.com/docs/git-fast-import>) that writes `commit` on top
/// of `parent` and prints it.
fn fast_import_stream(commit: &NewCommit<'_>, parent: Option<&str>) -> Vec<u8> {
    let mut stream = Vec::new();
    let author = commit.author;
    let identity = format!("{author} <{}> now", email(author));
    stream.extend(format!("commit {}\nmark :1\n", branch_ref(commit.branch)).bytes());
    stream.extend(format!("author {identity}\ncommitter {identity}\n").bytes());
    add_data(&mut stream, commit.message.as_bytes());
    if let Some(parent) = parent {
        stream.extend(format!("from {parent}\n").bytes());
    }
    for (path, contents) in commit.files {
        stream.extend(format!("M 100644 inline {}\n", quote_path(path)).bytes());
        add_data(&mut stream, contents);
    }
    for path in commit.removed {
        stream.extend(format!("D {}\n", quote_path(path)).bytes());
    }
    stream.extend(b"\nget-mark :1\n");
    stream
}

/// The email the login `login` commits with.
pub fn email(login: &str) -> String {
    noreply_email(user_id(login), login)
}

/// The ID the local store gives the account `login`, the same each time.
pub fn user_id(login: &str) -> u64 {
    let digest = Sha256::digest(login.as_bytes());
    u64::from(u32::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3],
    ]))
}

/// Adds a fast-import `data` command carrying `data` to `stream`.
fn add_data(stream: &mut Vec<u8>, data: &[u8]) {
    stream.extend(format!("data {}\n", data.len()).bytes());
    stream.extend(data);
    stream.push(b'\n');
}

/// `path` quoted where fast-import requires it
/// (<https://git-scm.com/docs/git-fast-import#_modify>), and otherwise as is.
fn quote_path(path: &str) -> String {
    if !path.starts_with('"') && !path.contains('\n') {
        return path.to_string();
    }
    let mut quoted = String::from('"');
    for c in path.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// A merge of pull request `pr`, from branch `head` of the repository owned
/// by `owner` into branch `into` at `before`, by `by`, at `at`.
pub struct MergeOf<'a> {
    pub into: &'a str,
    pub before: &'a str,
    pub owner: &'a str,
    pub head: &'a str,
    pub method: MergeMethod,
    pub by: &'a str,
    pub title: &'a str,
    pub pr: Number,
    pub at: Timestamp,
}

/// Merges as GitHub merges
/// (<https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/about-merge-methods-on-github>),
/// in the object store as GitHub does, committing every commit it writes at
/// the merge's time, and returns the new tip of the branch merged into.
pub async fn merge(repo: &Path, merge: MergeOf<'_>) -> Result<String> {
    let MergeOf {
        into,
        before,
        owner,
        head,
        method,
        by,
        title,
        pr,
        at,
    } = merge;
    let date = format!("@{} +0000", at.timestamp());
    let by = Signature::of(by);
    let github = Signature {
        name: "GitHub",
        email: Cow::Borrowed("noreply@github.com"),
        date: Some(&date),
    };
    let after = match method {
        MergeMethod::Merge => {
            let tree = merged_tree(repo, before, head).await?;
            let message = format!("Merge pull request {pr} from {owner}/{head}\n\n{title}");
            commit_tree(repo, &tree, &[before, head], &message, &by, &github).await?
        }
        MergeMethod::Squash => {
            let tree = merged_tree(repo, before, head).await?;
            let message = format!("{} ({pr})", squash_title(repo, before, head, title).await?);
            commit_tree(repo, &tree, &[before], &message, &by, &github).await?
        }
        MergeMethod::Rebase => {
            let committer = Signature {
                date: Some(&date),
                ..Signature::of(by.name)
            };
            let Replayed::Onto(after) = replay(repo, before, head, committer).await? else {
                bail!("the commits of {head} don't rebase onto {into} without conflicts");
            };
            after
        }
    };
    move_ref(repo, into, &after, before).await?;
    Ok(after)
}

/// Merges `base` into `head` as `by`, as GitHub updates a pull request's
/// branch by merge, and returns the merge commit, moving no ref. Fails
/// where the two conflict.
pub async fn merge_into(repo: &Path, head: &str, base: &str, by: &str) -> Result<String> {
    let tree = merged_tree(repo, head, base).await?;
    let message = format!("Merge {base} into {head}");
    let by = Signature::of(by);
    commit_tree(repo, &tree, &[head, base], &message, &by, &by).await
}

/// The title GitHub gives the squash of `head` into `before` by default: the
/// subject of the pull request's commit when it has one, and otherwise its
/// `title`
/// (<https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/configuring-commit-squashing-for-pull-requests>).
async fn squash_title(repo: &Path, before: &str, head: &str, title: &str) -> Result<String> {
    let range = format!("{before}..{head}");
    let count = git::git(repo, &["rev-list", "--count", &range]).await?;
    if count.trim() != "1" {
        return Ok(title.to_string());
    }
    Ok(git::git(repo, &["log", "-1", "--format=%s", head])
        .await?
        .trim_end()
        .to_string())
}

/// The tree that merges `head` into the commit `tip`, which must merge
/// cleanly.
async fn merged_tree(repo: &Path, tip: &str, head: &str) -> Result<String> {
    match git::merge_tree(repo, None, tip, head).await? {
        Merged::Clean(tree) => Ok(tree),
        Merged::Conflicted(_) => bail!("{head} doesn't merge into {tip} without conflicts"),
    }
}

/// Who authored or committed a commit, and when, if not now
/// (<https://git-scm.com/docs/git-commit-tree#_commit_information>).
pub struct Signature<'a> {
    name: &'a str,
    email: Cow<'a, str>,
    date: Option<&'a str>,
}

impl<'a> Signature<'a> {
    /// The local store's signature for the login `name`, now.
    pub fn of(name: &'a str) -> Self {
        Signature {
            name,
            email: Cow::Owned(email(name)),
            date: None,
        }
    }

    /// The environment that makes this `role`'s signature, `AUTHOR` or
    /// `COMMITTER`.
    fn env(&self, role: Role) -> Vec<(String, String)> {
        let role = match role {
            Role::Author => "AUTHOR",
            Role::Committer => "COMMITTER",
        };
        let mut env = vec![
            (format!("GIT_{role}_NAME"), self.name.to_string()),
            (format!("GIT_{role}_EMAIL"), self.email.to_string()),
        ];
        env.extend(
            self.date
                .map(|date| (format!("GIT_{role}_DATE"), date.to_string())),
        );
        env
    }
}

/// Which of a commit's two signatures a [`Signature`] is.
#[derive(Clone, Copy)]
enum Role {
    Author,
    Committer,
}

/// Writes a commit of `tree` with `parents`, returning it.
async fn commit_tree(
    repo: &Path,
    tree: &str,
    parents: &[&str],
    message: &str,
    author: &Signature<'_>,
    committer: &Signature<'_>,
) -> Result<String> {
    let mut args = vec!["commit-tree", tree];
    for parent in parents {
        args.extend(["-p", parent]);
    }
    args.extend(["-F", "-"]);
    let env = [author.env(Role::Author), committer.env(Role::Committer)].concat();
    Ok(git::git_input(repo, &args, &env, message.as_bytes())
        .await?
        .trim()
        .to_string())
}

/// Where replaying a branch's commits ended.
pub enum Replayed {
    /// On this commit, the last one replayed.
    Onto(String),
    Conflict,
}

/// A commit to replay, as `git log` gives it.
struct Pick<'a> {
    commit: &'a str,
    tree: &'a str,
    parent: &'a str,
    author: Signature<'a>,
    message: &'a str,
}

/// The fields of a [`Pick`], in `git log`'s format
/// (<https://git-scm.com/docs/git-log#_pretty_formats>).
const PICK_FORMAT: &str = "--format=%H%x00%T%x00%P%x00%an%x00%ae%x00%ad%x00%B";
const PICK_FIELDS: usize = 7;

/// The commits in `log`, as `git log -z` gives them in [`PICK_FORMAT`],
/// to replay onto `onto`.
fn picks<'a>(log: &'a str, onto: &str) -> Result<Vec<Pick<'a>>> {
    let fields: Vec<&str> = log.split_terminator('\0').collect();
    fields
        .chunks(PICK_FIELDS)
        .map(|pick| {
            let &[commit, tree, parent, name, email, date, message] = pick else {
                bail!("git log gave an incomplete commit: {pick:?}");
            };
            if parent.is_empty() {
                bail!("{commit} is a root commit, which a rebase onto {onto} can't replay");
            }
            Ok(Pick {
                commit,
                tree,
                parent,
                author: Signature {
                    name,
                    email: Cow::Borrowed(email),
                    date: Some(date),
                },
                message,
            })
        })
        .collect()
}

/// Whether `pick`, which turned its parent's tree into its own, became
/// empty when replayed onto a tip with `tip_tree` as `tree`: a commit that
/// was empty to begin with is kept, as `git rebase` keeps it
/// (<https://git-scm.com/docs/git-rebase#Documentation/git-rebase.txt---emptydropkeepstop>).
fn becomes_empty(pick: &Pick, parent_tree: &str, tip_tree: &str, tree: &str) -> bool {
    tree == tip_tree && pick.tree != parent_tree
}

/// Replays the commits of `head` onto `onto`, as `git rebase`'s merge
/// backend replays them (<https://git-scm.com/docs/git-rebase#_behavioral_differences>),
/// with `committer` as their committer: merge commits are dropped, and so are
/// commits already upstream and commits that become empty. The commits it
/// writes are in `repo`, and it moves no ref there.
pub async fn replay(
    repo: &Path,
    onto: &str,
    head: &str,
    committer: Signature<'_>,
) -> Result<Replayed> {
    let log = git::git(
        repo,
        &[
            "log",
            "-z",
            "--reverse",
            "--no-merges",
            "--cherry-pick",
            "--right-only",
            "--date=raw",
            PICK_FORMAT,
            &format!("{onto}...{head}"),
        ],
    )
    .await?;
    let picks = picks(&log, onto)?;
    let mut revs = vec![
        "rev-parse".to_string(),
        format!("{onto}^{{commit}}"),
        format!("{onto}^{{tree}}"),
    ];
    revs.extend(picks.iter().map(|pick| format!("{}^{{tree}}", pick.parent)));
    let revs: Vec<&str> = revs.iter().map(String::as_str).collect();
    let resolved = git::git(repo, &revs).await?;
    let mut resolved = resolved.lines();
    let (Some(tip), Some(tip_tree)) = (resolved.next(), resolved.next()) else {
        bail!("git rev-parse didn't resolve {onto}");
    };
    let (mut tip, mut tip_tree) = (tip.to_string(), tip_tree.to_string());
    for (pick, parent_tree) in picks.iter().zip(resolved) {
        let tree = match git::merge_tree(repo, Some(pick.parent), &tip, pick.commit).await? {
            Merged::Clean(tree) => tree,
            Merged::Conflicted(_) => return Ok(Replayed::Conflict),
        };
        if becomes_empty(pick, parent_tree, &tip_tree, &tree) {
            continue;
        }
        tip = commit_tree(repo, &tree, &[&tip], pick.message, &pick.author, &committer).await?;
        tip_tree = tree;
    }
    Ok(Replayed::Onto(tip))
}

/// Moves `branch` to `new`, provided it is at `old`.
pub async fn move_ref(repo: &Path, branch: &str, new: &str, old: &str) -> Result<()> {
    git::git(repo, &["update-ref", &branch_ref(branch), new, old]).await?;
    Ok(())
}

/// Deletes `branch`, which succeeds when there is no such branch.
pub async fn delete_branch(repo: &Path, branch: &str) -> Result<()> {
    git::git(repo, &["update-ref", "-d", &branch_ref(branch)]).await?;
    Ok(())
}

/// The ref of `branch`.
fn branch_ref(branch: &str) -> String {
    format!("refs/heads/{branch}")
}
