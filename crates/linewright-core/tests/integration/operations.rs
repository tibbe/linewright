//! Each operation of the store, done through `execute` against the local
//! store: what it writes, that it does nothing more where the store is
//! already as it would make it, and that a write in doubt is made once.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use chrono::TimeDelta;
use linewright_core::attachments::Dir;
use linewright_core::clock::Clock;
use linewright_core::domain::{
    IssueCloseReason, Item, Login, MergeMethod, MergeMethods, Number, PullState, ReviewState,
    UpdateMethod,
};
use linewright_core::git::{self, CommitId};
use linewright_core::outputs::{FieldValue, IssueField};
use linewright_core::store::json::IssueState;
use linewright_core::store::local::{LocalStore, Seed};
use linewright_core::store::operations::{
    CloseAs, Doubt, FileIssue, IssueUpdate, Label, Missing, OpenPull, RunFacts, Write, WriteError,
    Written, execute,
};
use linewright_core::store::{
    AnyItem, HideReason, NewReview, Resource, ReviewComment, ReviewEvent, Side, StatusCategory,
    Store,
};
use linewright_core::testing::{FakeClock, LINEWRIGHT, REPO, secrets_of};

const BRANCH: &str = "linewright/7-fix-login";

struct Repository {
    store: Arc<LocalStore>,
    clock: Arc<FakeClock>,
    dir: tempfile::TempDir,
}

impl Repository {
    /// A repository with issue types, a default branch `main`, and an issue
    /// #1 that a maintainer opened.
    async fn new() -> Repository {
        let dir = tempfile::tempdir().unwrap();
        let clock = Arc::new(FakeClock::new());
        let store = LocalStore::create(
            &dir.path().join("store"),
            Seed {
                repo: REPO.parse().unwrap(),
                default_branch: "main".into(),
                linewright: Login::new(LINEWRIGHT),
                issue_types: Some(vec!["Bug".into(), "Feature".into()]),
                linear_history: false,
                requires_up_to_date: false,
                allowed_merge_methods: MergeMethods::all(),
            },
            clock.clone(),
        )
        .await
        .unwrap();
        store
            .commit("maintainer", "main", &[("README.md", "Widgets\n")], "Start")
            .await
            .unwrap();
        store.open_issue("maintainer", "Fix the login", "It fails.", &[]);
        Repository {
            store: Arc::new(store),
            clock,
            dir,
        }
    }

    async fn execute(
        &self,
        write: &Write,
        run: &RunFacts,
        doubt: Doubt,
    ) -> Result<Written, WriteError> {
        execute(&*self.store, write, run, doubt).await
    }

    /// Does `write` fresh, then again in doubt from just before it, and
    /// gives what each wrote.
    async fn twice_in_doubt(&self, write: &Write, run: &RunFacts) -> (Written, Written) {
        let began = self.clock.now();
        self.clock.advance(TimeDelta::seconds(1));
        let first = self.execute(write, run, Doubt::Fresh).await.unwrap();
        self.clock.advance(TimeDelta::seconds(1));
        let again = self
            .execute(write, run, Doubt::Begun { at: began })
            .await
            .unwrap();
        (first, again)
    }

    /// A pull request from `branch`, which a commit of Linewright's starts,
    /// opened by Linewright as a draft.
    async fn draft(&self, branch: &str) -> Number {
        self.store
            .commit(
                LINEWRIGHT,
                branch,
                &[("login.rs", "fixed\n")],
                "Fix the login",
            )
            .await
            .unwrap();
        self.store
            .open_linewrights_pull(branch, "Fix the login", "Closes #1")
    }

    /// The run's clone of `branch`, which it took at its head.
    async fn clone(&self, branch: &str) -> (std::path::PathBuf, CommitId) {
        let path = self.dir.path().join("clone");
        self.store
            .clone_repo(
                &path,
                branch,
                &[
                    ("user.name", LINEWRIGHT),
                    ("user.email", "factory@example.com"),
                ],
            )
            .await
            .unwrap();
        let head = git::head(&path).await.unwrap();
        (path, head)
    }

    fn comments_on(&self, number: Number) -> Vec<String> {
        self.store
            .issue(number)
            .map(|issue| issue.comments)
            .unwrap_or_default()
            .into_iter()
            .map(|comment| comment.body)
            .collect()
    }

    fn issues_titled(&self, title: &str) -> Vec<Number> {
        self.store
            .issues()
            .into_iter()
            .filter(|issue| issue.title == title)
            .map(|issue| issue.number)
            .collect()
    }
}

/// Commits `contents` at `path` in the clone at `clone`.
async fn commit_in(clone: &Path, path: &str, contents: &str, message: &str) -> CommitId {
    tokio::fs::write(clone.join(path), contents).await.unwrap();
    git::git(clone, &["add", "-A"]).await.unwrap();
    git::git(clone, &["commit", "--quiet", "-m", message])
        .await
        .unwrap();
    git::head(clone).await.unwrap()
}

fn on_issue() -> RunFacts {
    RunFacts {
        item: Some(Item::Issue(Number(1))),
        branch: Some(BRANCH.into()),
        ..RunFacts::default()
    }
}

fn label(name: &str, missing: Missing) -> Label {
    Label {
        name: name.into(),
        missing,
    }
}

fn sent_back(result: Result<Written, WriteError>) -> String {
    match result {
        Err(WriteError::SendBack(reason)) => reason.to_string(),
        other => panic!("not sent back: {other:?}"),
    }
}

#[test_log::test(tokio::test)]
async fn a_comment_is_posted_once_also_in_doubt_after_it_was_posted() {
    let repo = Repository::new().await;
    let write = Write::Comment {
        on: Number(1),
        body: "Designed.".into(),
    };

    let (first, again) = repo.twice_in_doubt(&write, &on_issue()).await;

    assert_eq!((first, again), (Written::Done, Written::Done));
    assert_eq!(repo.comments_on(Number(1)), ["Designed."]);
}

#[test_log::test(tokio::test)]
async fn a_comment_in_doubt_that_was_not_posted_is_posted() {
    let repo = Repository::new().await;
    repo.store
        .comment(Number(1), "Designed.")
        .await
        .expect("an earlier comment, an hour before the write began");
    repo.clock.advance(TimeDelta::hours(1));
    let began = repo.clock.now();

    repo.execute(
        &Write::Comment {
            on: Number(1),
            body: "Designed.".into(),
        },
        &on_issue(),
        Doubt::Begun { at: began },
    )
    .await
    .unwrap();

    assert_eq!(repo.comments_on(Number(1)), ["Designed.", "Designed."]);
}

#[test_log::test(tokio::test)]
async fn a_comments_attachment_is_uploaded_first_and_posted_once_in_doubt() {
    let repo = Repository::new().await;
    let record = tempfile::tempdir().unwrap();
    let attachments = Dir::create(record.path()).unwrap();
    std::fs::write(attachments.path().join("shot.png"), b"\x89PNG").unwrap();
    let run = RunFacts {
        attachments: Some(attachments.clone()),
        ..on_issue()
    };
    let write = Write::Comment {
        on: Number(1),
        body: format!(
            "It works:\n\n![the login](file://{}/shot.png)\n",
            attachments.path().display()
        ),
    };

    repo.twice_in_doubt(&write, &run).await;

    let comments = repo.comments_on(Number(1));
    assert_eq!(comments.len(), 1, "{comments:?}");
    assert!(
        comments[0].starts_with("It works:\n\n![the login](attachments/")
            && comments[0].ends_with(".png)\n"),
        "{}",
        comments[0]
    );
}

#[test_log::test(tokio::test)]
async fn a_comment_referring_to_a_file_outside_the_attachments_is_sent_back() {
    let repo = Repository::new().await;
    let record = tempfile::tempdir().unwrap();
    let run = RunFacts {
        attachments: Some(Dir::create(record.path()).unwrap()),
        ..on_issue()
    };

    let result = repo
        .execute(
            &Write::Comment {
                on: Number(1),
                body: "![x](file:///etc/shot.png)".into(),
            },
            &run,
            Doubt::Fresh,
        )
        .await;

    assert_eq!(
        sent_back(result),
        "`file:///etc/shot.png` is outside the attachments directory: copy the file into the directory and refer to it there"
    );
    assert_eq!(repo.comments_on(Number(1)), Vec::<String>::new());
}

#[test_log::test(tokio::test)]
async fn issues_are_filed_with_their_labels_assignees_fields_and_blockers_once_also_in_doubt() {
    let repo = Repository::new().await;
    repo.store.create_label("bug");
    repo.store.define_issue_field("Priority");
    let first = Write::FileIssue(FileIssue {
        temporary_id: None,
        title: "Stream the export".into(),
        body: "Stream it.".into(),
        labels: vec![
            label("bug", Missing::Fail),
            label("linewright", Missing::Create),
        ],
        assignees: vec![Login::new("alice")],
        fields: vec![IssueField {
            name: "Priority".into(),
            value: FieldValue::Text("High".into()),
        }],
        blocked_by: vec![Number(1)],
        blocks: vec![],
    });

    let mut run = on_issue();
    let (made, again) = repo.twice_in_doubt(&first, &run).await;
    assert_eq!(made, again);
    let Written::Filed { number: a, .. } = made else {
        panic!("not filed: {made:?}")
    };
    run.filed.push(a);
    let second = Write::FileIssue(FileIssue {
        temporary_id: None,
        title: "Document the export".into(),
        body: String::new(),
        labels: vec![],
        assignees: vec![],
        fields: vec![],
        blocked_by: vec![],
        blocks: vec![a],
    });
    let (second_made, second_again) = repo.twice_in_doubt(&second, &run).await;
    assert_eq!(second_made, second_again);
    let Written::Filed { number: b, .. } = second_made else {
        panic!("not filed: {second_made:?}")
    };

    for title in ["Stream the export", "Document the export"] {
        assert_eq!(repo.issues_titled(title).len(), 1, "{title}");
    }
    let issue = |n: Number| repo.store.issue(n).unwrap();
    assert_eq!(issue(a).labels, ["bug", "linewright"]);
    assert_eq!(issue(a).assignees, [Login::new("alice")]);
    assert_eq!(
        repo.store.field_values(a).unwrap(),
        BTreeMap::from([("Priority".to_string(), FieldValue::Text("High".into()))])
    );
    let blockers =
        |n: Number| -> Vec<Number> { issue(n).blocked_by.iter().map(|l| l.number).collect() };
    assert_eq!(blockers(a), [Number(1), b]);
    assert_eq!(blockers(b), Vec::<Number>::new());
}

#[test_log::test(tokio::test)]
async fn an_issue_with_a_label_or_a_field_that_the_repository_lacks_fails() {
    let repo = Repository::new().await;
    let issue = |labels: Vec<Label>, fields: Vec<IssueField>| {
        Write::FileIssue(FileIssue {
            temporary_id: None,
            title: "Stream the export".into(),
            body: String::new(),
            labels,
            assignees: vec![],
            fields,
            blocked_by: vec![],
            blocks: vec![],
        })
    };

    let lacks_label = repo
        .execute(
            &issue(vec![label("wontfix", Missing::Fail)], vec![]),
            &on_issue(),
            Doubt::Fresh,
        )
        .await;
    let lacks_field = repo
        .execute(
            &issue(
                vec![],
                vec![IssueField {
                    name: "Size".into(),
                    value: FieldValue::Text("L".into()),
                }],
            ),
            &on_issue(),
            Doubt::Fresh,
        )
        .await;

    let Err(WriteError::Fail(error)) = lacks_label else {
        panic!("{lacks_label:?}")
    };
    assert_eq!(error.to_string(), "the repository has no label `wontfix`");
    assert_eq!(repo.issues_titled("Stream the export").len(), 1);
    assert!(!repo.store.has_label("wontfix"));
    let Err(WriteError::Retry(field_error)) = lacks_field else {
        panic!("{lacks_field:?}")
    };
    assert_eq!(
        field_error.to_string(),
        "the repository has no issue field `Size`"
    );
}

#[test_log::test(tokio::test)]
async fn a_link_of_a_new_issue_that_fails_leaves_the_issue_with_a_warning() {
    let repo = Repository::new().await;
    let write = Write::FileIssue(FileIssue {
        temporary_id: Some(serde_json::from_value(serde_json::json!("lw_abc")).unwrap()),
        title: "Stream the export".into(),
        body: String::new(),
        labels: vec![],
        assignees: vec![],
        fields: vec![],
        blocked_by: vec![Number(99)],
        blocks: vec![],
    });

    let written = repo
        .execute(&write, &on_issue(), Doubt::Fresh)
        .await
        .unwrap();

    let Written::Filed {
        temporary_id,
        number,
        warnings,
    } = written
    else {
        panic!("{written:?}")
    };
    assert_eq!(temporary_id.unwrap().as_str(), "lw_abc");
    assert_eq!(repo.issues_titled("Stream the export"), [number]);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].starts_with(&format!("{number} could not be marked as blocked by #99")),
        "{warnings:?}"
    );
}

#[test_log::test(tokio::test)]
async fn an_issue_is_made_a_sub_issue_of_another() {
    let repo = Repository::new().await;
    let sub = repo
        .store
        .open_issue("maintainer", "Fix the logout", "", &[]);

    repo.execute(
        &Write::LinkSubIssue {
            parent: Number(1),
            sub,
        },
        &on_issue(),
        Doubt::Fresh,
    )
    .await
    .unwrap();

    let subs: Vec<Number> = repo
        .store
        .issue(Number(1))
        .unwrap()
        .sub_issues
        .iter()
        .map(|s| s.number)
        .collect();
    assert_eq!(subs, [sub]);
}

#[test_log::test(tokio::test)]
async fn a_comment_is_edited_by_its_id() {
    let repo = Repository::new().await;
    repo.store
        .comment(Number(1), "Working on it.")
        .await
        .unwrap();

    repo.execute(
        &Write::EditComment {
            comment: "IC_1-1".into(),
            body: "Done.".into(),
        },
        &on_issue(),
        Doubt::Fresh,
    )
    .await
    .unwrap();
    let missing = repo
        .execute(
            &Write::EditComment {
                comment: "IC_1-2".into(),
                body: "Done.".into(),
            },
            &on_issue(),
            Doubt::Fresh,
        )
        .await;

    assert_eq!(repo.comments_on(Number(1)), ["Done."]);
    assert!(missing.is_err(), "{missing:?}");
}

#[test_log::test(tokio::test)]
async fn closing_the_runs_issue_closes_it_and_a_closed_one_is_already_so() {
    let repo = Repository::new().await;
    let write = Write::CloseIssue {
        issue: Number(1),
        close_as: CloseAs::Completed,
    };

    repo.execute(&write, &on_issue(), Doubt::Fresh)
        .await
        .unwrap();
    let closed_at = repo
        .store
        .item(Number(1))
        .await
        .unwrap()
        .unwrap()
        .updated_at();
    repo.clock.advance(TimeDelta::minutes(1));
    repo.execute(&write, &on_issue(), Doubt::Fresh)
        .await
        .unwrap();

    assert!(!repo.store.issue(Number(1)).unwrap().open);
    assert_eq!(
        repo.store
            .item(Number(1))
            .await
            .unwrap()
            .unwrap()
            .updated_at(),
        closed_at
    );
}

#[test_log::test(tokio::test)]
async fn a_label_is_added_once_created_where_missing_or_failing_where_missing() {
    let repo = Repository::new().await;
    let add = |name: &str, missing| Write::AddLabel {
        on: Number(1),
        label: label(name, missing),
    };

    for write in [
        add("ready-for-human", Missing::Create),
        add("ready-for-human", Missing::Create),
    ] {
        repo.execute(&write, &on_issue(), Doubt::Fresh)
            .await
            .unwrap();
    }
    let missing = repo
        .execute(&add("wontfix", Missing::Fail), &on_issue(), Doubt::Fresh)
        .await;

    assert_eq!(
        repo.store.issue(Number(1)).unwrap().labels,
        ["ready-for-human"]
    );
    assert!(!repo.store.has_label("wontfix"));
    let Err(WriteError::Fail(error)) = missing else {
        panic!("{missing:?}")
    };
    assert_eq!(error.to_string(), "the repository has no label `wontfix`");
}

#[test_log::test(tokio::test)]
async fn a_label_is_removed_and_one_the_item_lacks_is_already_so() {
    let repo = Repository::new().await;
    repo.store
        .label_as("maintainer", Number(1), "needs-triage")
        .unwrap();
    let write = Write::RemoveLabel {
        on: Number(1),
        label: "needs-triage".into(),
    };

    for _ in 0..2 {
        repo.execute(&write, &on_issue(), Doubt::Fresh)
            .await
            .unwrap();
    }

    assert_eq!(
        repo.store.issue(Number(1)).unwrap().labels,
        Vec::<String>::new()
    );
}

#[test_log::test(tokio::test)]
async fn the_issue_type_is_set_and_set_again_is_already_so() {
    let repo = Repository::new().await;
    let write = Write::SetType {
        issue: Number(1),
        issue_type: Some("Bug".into()),
    };

    for _ in 0..2 {
        repo.execute(&write, &on_issue(), Doubt::Fresh)
            .await
            .unwrap();
    }

    let recorded = repo
        .store
        .record_items(&BTreeSet::from([Number(1)]))
        .await
        .unwrap();
    assert_eq!(
        recorded[0].resource(Resource::Issue).unwrap()["type"]["name"],
        "Bug"
    );
}

#[test_log::test(tokio::test)]
async fn a_person_is_assigned_and_assigned_again_is_already_so() {
    let repo = Repository::new().await;
    let write = Write::Assign {
        on: Number(1),
        people: vec![Login::new("alice")],
    };

    for _ in 0..2 {
        repo.execute(&write, &on_issue(), Doubt::Fresh)
            .await
            .unwrap();
    }

    assert_eq!(
        repo.store.issue(Number(1)).unwrap().assignees,
        [Login::new("alice")]
    );
}

#[test_log::test(tokio::test)]
async fn a_push_makes_the_stores_branch_the_runs_rewritten_commits_included() {
    let repo = Repository::new().await;
    repo.store
        .commit(LINEWRIGHT, BRANCH, &[("login.rs", "first try\n")], "Try")
        .await
        .unwrap();
    let (clone, taken) = repo.clone(BRANCH).await;
    git::git(&clone, &["reset", "--quiet", "--hard", "HEAD~1"])
        .await
        .unwrap();
    let head = commit_in(&clone, "login.rs", "fixed\n", "Fix the login").await;
    let run = RunFacts {
        clone: Some(clone),
        taken: Some(taken),
        ..on_issue()
    };
    let write = Write::Push {
        branch: BRANCH.into(),
        base: None,
    };

    let (first, again) = repo.twice_in_doubt(&write, &run).await;

    assert_eq!(first, Written::Pushed { head: head.clone() });
    assert_eq!(again, Written::Pushed { head: head.clone() });
    assert_eq!(repo.store.pushed_to(BRANCH), [head.to_string()]);
    assert_eq!(
        repo.store.file(BRANCH, "login.rs").await.unwrap(),
        "fixed\n"
    );
}

#[test_log::test(tokio::test)]
async fn a_push_that_would_remove_a_commit_someone_else_pushed_is_refused() {
    let repo = Repository::new().await;
    repo.store
        .commit(LINEWRIGHT, BRANCH, &[("login.rs", "fixed\n")], "Fix")
        .await
        .unwrap();
    let (clone, taken) = repo.clone(BRANCH).await;
    let theirs = repo
        .store
        .commit("alice", BRANCH, &[("notes.md", "mine\n")], "Note")
        .await
        .unwrap();
    commit_in(&clone, "login.rs", "fixed better\n", "Fix better").await;
    let run = RunFacts {
        clone: Some(clone),
        taken: Some(taken),
        ..on_issue()
    };

    let result = repo
        .execute(
            &Write::Push {
                branch: BRANCH.into(),
                base: None,
            },
            &run,
            Doubt::Fresh,
        )
        .await;

    assert_eq!(
        sent_back(result),
        format!(
            "someone else pushed to the branch after you started, and the push would remove what they pushed: `{theirs}`. Fetch the branch and build your work on their commits, so that the push keeps them."
        )
    );
    assert_eq!(repo.store.pushed_to(BRANCH), Vec::<String>::new());
}

#[test_log::test(tokio::test)]
async fn a_push_that_holds_a_secret_is_refused_before_it_is_made() {
    let repo = Repository::new().await;
    let (clone, taken) = repo.clone("main").await;
    let commit = commit_in(
        &clone,
        "config.rs",
        "let key = \"s3cr3t-value\";\n",
        "Config",
    )
    .await;
    let run = RunFacts {
        clone: Some(clone),
        taken: Some(taken),
        secrets: secrets_of(&[("API_KEY", "s3cr3t-value")]),
        ..on_issue()
    };

    let result = repo
        .execute(
            &Write::Push {
                branch: BRANCH.into(),
                base: None,
            },
            &run,
            Doubt::Fresh,
        )
        .await;

    let short = &commit.as_str()[..7];
    let reason = sent_back(result);
    assert!(
        reason.starts_with(&format!("the commit `{short}")),
        "{reason}"
    );
    assert!(
        reason.contains("adds the value of `API_KEY`, a secret, to `config.rs`."),
        "{reason}"
    );
    assert_eq!(repo.store.pushed_to(BRANCH), Vec::<String>::new());
}

#[test_log::test(tokio::test)]
async fn a_push_githubs_push_protection_refuses_is_sent_back() {
    let repo = Repository::new().await;
    let (clone, taken) = repo.clone("main").await;
    commit_in(&clone, "token.rs", "fake\n", "Token").await;
    repo.store
        .refuse_pushes(include_str!("../../src/store/fixtures/push-protection.txt"));
    let run = RunFacts {
        clone: Some(clone),
        taken: Some(taken),
        ..on_issue()
    };

    let result = repo
        .execute(
            &Write::Push {
                branch: BRANCH.into(),
                base: None,
            },
            &run,
            Doubt::Fresh,
        )
        .await;

    assert_eq!(
        sent_back(result),
        "GitHub's push protection refused the push over a secret: `GitHub Personal Access Token` in the commit `8479b4565e1a22d92de1bb6edb317cdc4dc64212` at `tests/integration/push_protection.rs:22`. Linewright pushes no commit that holds a secret, so take it out of every commit on the branch, for example by rewriting the commit that adds it: a later commit that removes it leaves it in the history. If it is not a real secret, such as a test's fake token, put it together at runtime so that no committed text looks like one."
    );
}

fn open_pull(draft: bool) -> Write {
    Write::OpenPull(OpenPull {
        branch: BRANCH.into(),
        title: "Fix the login".into(),
        body: "Closes #1".into(),
        draft,
        labels: vec![label("linewright", Missing::Create)],
        reviewers: vec![],
    })
}

#[test_log::test(tokio::test)]
async fn a_pull_request_is_opened_once_ready_and_labeled_also_in_doubt() {
    let repo = Repository::new().await;
    repo.store
        .commit(LINEWRIGHT, BRANCH, &[("login.rs", "fixed\n")], "Fix")
        .await
        .unwrap();

    let (first, again) = repo.twice_in_doubt(&open_pull(false), &on_issue()).await;

    assert_eq!(first, again);
    let Written::Opened { pull } = first else {
        panic!("not opened: {first:?}")
    };
    assert_eq!(repo.store.pulls(), [pull]);
    let read = repo.store.pull_read(pull).await;
    assert_eq!(read.state, PullState::Open { draft: false });
    assert_eq!(read.head_ref, BRANCH);
    assert_eq!(read.body, "Closes #1");
    assert_eq!(repo.store.pull_labels(pull), ["linewright"]);
}

#[test_log::test(tokio::test)]
async fn a_pull_request_open_from_the_branch_is_taken_as_the_runs() {
    let repo = Repository::new().await;
    let pull = repo
        .store
        .open_pull_as(
            "alice",
            BRANCH,
            "Alice's fix",
            "",
            &[("login.rs", "hers\n")],
        )
        .await
        .unwrap();

    let written = repo
        .execute(&open_pull(true), &on_issue(), Doubt::Fresh)
        .await
        .unwrap();

    assert_eq!(written, Written::Opened { pull });
    assert_eq!(repo.store.pulls(), [pull]);
    assert_eq!(repo.store.pull_read(pull).await.title, "Alice's fix");
}

fn on_pull(pull: Number) -> RunFacts {
    RunFacts {
        item: Some(Item::Issue(Number(1))),
        pull: Some(pull),
        branch: Some(BRANCH.into()),
        ..RunFacts::default()
    }
}

#[test_log::test(tokio::test)]
async fn the_pull_requests_body_is_put_in_place_of_its_description() {
    let repo = Repository::new().await;
    let pull = repo.draft(BRANCH).await;
    let write = Write::EditBody {
        pull,
        body: "Closes #1\n\nStreams the export.".into(),
    };

    for _ in 0..2 {
        repo.execute(&write, &on_pull(pull), Doubt::Fresh)
            .await
            .unwrap();
    }

    assert_eq!(
        repo.store.pull_read(pull).await.body,
        "Closes #1\n\nStreams the export."
    );
}

#[test_log::test(tokio::test)]
async fn the_runs_clone_goes_on_from_its_branch_brought_up_to_date_unless_it_holds_commits_of_its_own()
 {
    for own_commit in [false, true] {
        let repo = Repository::new().await;
        let pull = repo.draft(BRANCH).await;
        let (clone, taken) = repo.clone(BRANCH).await;
        if own_commit {
            git::git(&clone, &["commit", "--allow-empty", "-q", "-m", "Work"])
                .await
                .unwrap();
        }
        let before = git::head(&clone).await.unwrap();
        repo.store
            .commit(
                "maintainer",
                "main",
                &[("CHANGELOG.md", "1.0\n")],
                "Release",
            )
            .await
            .unwrap();
        let run = RunFacts {
            clone: Some(clone.clone()),
            taken: Some(taken),
            ..on_pull(pull)
        };

        let written = repo
            .execute(
                &Write::UpdateBranch {
                    pull,
                    method: UpdateMethod::Merge,
                },
                &run,
                Doubt::Fresh,
            )
            .await
            .unwrap();

        let updated = repo.store.heads(&[BRANCH.into()]).await.unwrap()[BRANCH].clone();
        let head = git::head(&clone).await.unwrap();
        if own_commit {
            assert_eq!(written, Written::Done);
            assert_eq!(head, before, "the clone keeps its own commit");
        } else {
            assert_eq!(
                written,
                Written::Pushed {
                    head: updated.clone()
                }
            );
            assert_eq!(head, updated);
        }
    }
}

#[test_log::test(tokio::test)]
async fn the_store_brings_the_branch_up_to_date_and_one_up_to_date_is_already_so() {
    for method in [UpdateMethod::Rebase, UpdateMethod::Merge] {
        let repo = Repository::new().await;
        let pull = repo.draft(BRANCH).await;
        let main = repo
            .store
            .commit(
                "maintainer",
                "main",
                &[("CHANGELOG.md", "1.0\n")],
                "Release",
            )
            .await
            .unwrap();
        let write = Write::UpdateBranch { pull, method };

        let written = repo
            .execute(&write, &on_pull(pull), Doubt::Fresh)
            .await
            .unwrap();
        let updated = repo.store.heads(&[BRANCH.into()]).await.unwrap()[BRANCH].clone();
        let again = repo
            .execute(&write, &on_pull(pull), Doubt::Fresh)
            .await
            .unwrap();

        assert_eq!(
            written,
            Written::Pushed {
                head: updated.clone()
            }
        );
        assert_eq!(again, written);

        assert_eq!(
            repo.store.heads(&[BRANCH.into()]).await.unwrap()[BRANCH],
            updated,
            "{method:?}"
        );
        assert_eq!(
            repo.store.file(BRANCH, "CHANGELOG.md").await.unwrap(),
            "1.0\n"
        );
        assert_eq!(
            repo.store.file(BRANCH, "login.rs").await.unwrap(),
            "fixed\n"
        );
        let parents = git::git(
            &repo.store.repository(),
            &["rev-list", "--parents", "-n", "1", updated.as_str()],
        )
        .await
        .unwrap();
        let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
        match method {
            UpdateMethod::Rebase => assert_eq!(parents.len(), 1, "{parents:?}"),
            UpdateMethod::Merge => assert!(parents.contains(&main.as_str()), "{parents:?}"),
        }
    }
}

#[test_log::test(tokio::test)]
async fn a_draft_is_marked_ready_and_a_ready_one_is_already_so() {
    let repo = Repository::new().await;
    let pull = repo.draft(BRANCH).await;

    for _ in 0..2 {
        repo.execute(&Write::Ready { pull }, &on_pull(pull), Doubt::Fresh)
            .await
            .unwrap();
    }

    assert_eq!(
        repo.store.pull_read(pull).await.state,
        PullState::Open { draft: false }
    );
}

#[test_log::test(tokio::test)]
async fn the_pull_request_merges_by_the_merge_method_and_a_merged_one_is_already_so() {
    let repo = Repository::new().await;
    let pull = repo.draft(BRANCH).await;
    repo.store.mark_ready(pull).await.unwrap();
    let head = repo.store.pull_read(pull).await.head_sha;
    let write = Write::Merge {
        pull,
        method: MergeMethod::Squash,
        head,
    };

    for _ in 0..2 {
        repo.execute(&write, &on_pull(pull), Doubt::Fresh)
            .await
            .unwrap();
    }

    assert!(matches!(
        repo.store.pull_read(pull).await.state,
        PullState::Merged { .. }
    ));
    let main = repo.store.heads(&["main".into()]).await.unwrap()["main"].clone();
    let parents = git::git(
        &repo.store.repository(),
        &["rev-list", "--parents", "-n", "1", main.as_str()],
    )
    .await
    .unwrap();
    assert_eq!(parents.split_whitespace().count(), 2, "a squash: {parents}");
    assert_eq!(
        repo.store.file("main", "login.rs").await.unwrap(),
        "fixed\n"
    );
}

#[test_log::test(tokio::test)]
async fn the_pull_requests_title_is_put_in_place_of_its_title() {
    let repo = Repository::new().await;
    let pull = repo.draft(BRANCH).await;

    repo.execute(
        &Write::EditTitle {
            pull,
            title: "Fix the login form".into(),
        },
        &on_pull(pull),
        Doubt::Fresh,
    )
    .await
    .unwrap();

    assert_eq!(repo.store.pull_read(pull).await.title, "Fix the login form");
}

#[test_log::test(tokio::test)]
async fn a_review_is_posted_once_with_its_comments_also_in_doubt() {
    let repo = Repository::new().await;
    let pull = repo.draft(BRANCH).await;
    let write = Write::Review {
        pull,
        review: NewReview {
            event: ReviewEvent::Comment,
            body: "Two points.".into(),
            comments: vec![ReviewComment {
                path: "login.rs".into(),
                line: 1,
                start_line: None,
                side: Side::Right,
                body: "Why fixed?".into(),
            }],
        },
    };

    repo.twice_in_doubt(&write, &on_pull(pull)).await;

    let read = repo.store.pull_read(pull).await;
    let reviews: Vec<(&str, ReviewState)> = read
        .reviews
        .iter()
        .map(|review| (review.body.as_str(), review.state))
        .collect();
    assert_eq!(reviews, [("Two points.", ReviewState::Commented)]);
    let threads: Vec<(&str, &str)> = read
        .threads
        .iter()
        .map(|thread| (thread.path.as_str(), thread.comments[0].body.as_str()))
        .collect();
    assert_eq!(threads, [("login.rs", "Why fixed?")]);
}

#[test_log::test(tokio::test)]
async fn the_pull_request_closes_and_a_closed_one_is_already_so() {
    let repo = Repository::new().await;
    let pull = repo.draft(BRANCH).await;

    for _ in 0..2 {
        repo.execute(&Write::ClosePull { pull }, &on_pull(pull), Doubt::Fresh)
            .await
            .unwrap();
    }

    assert!(matches!(
        repo.store.pull_read(pull).await.state,
        PullState::Closed { .. }
    ));
}

#[test_log::test(tokio::test)]
async fn a_reply_is_posted_once_also_in_doubt_and_its_thread_resolved() {
    let repo = Repository::new().await;
    let pull = repo.draft(BRANCH).await;
    repo.store
        .review_as(
            "alice",
            pull,
            ReviewState::ChangesRequested,
            "",
            &[("login.rs", "Rename this.")],
        )
        .await
        .unwrap();
    let thread = repo.store.pull_read(pull).await.threads[0].id.clone();
    let write = Write::Reply {
        pull,
        thread: thread.clone(),
        body: "Renamed.".into(),
    };

    repo.twice_in_doubt(&write, &on_pull(pull)).await;
    for _ in 0..2 {
        repo.execute(
            &Write::Resolve {
                pull,
                thread: thread.clone(),
            },
            &on_pull(pull),
            Doubt::Fresh,
        )
        .await
        .unwrap();
    }

    let read = repo.store.pull_read(pull).await;
    let bodies: Vec<&str> = read.threads[0]
        .comments
        .iter()
        .map(|c| c.body.as_str())
        .collect();
    assert_eq!(bodies, ["Rename this.", "Renamed."]);
    assert!(read.threads[0].resolved);
}

#[test_log::test(tokio::test)]
async fn a_review_is_requested_of_people_and_teams_once() {
    let repo = Repository::new().await;
    let pull = repo.draft(BRANCH).await;
    let write = Write::RequestReview {
        pull,
        reviewers: vec![Login::new("alice"), Login::new("bob")],
        teams: vec!["core".into()],
    };

    for _ in 0..2 {
        repo.execute(&write, &on_pull(pull), Doubt::Fresh)
            .await
            .unwrap();
    }

    assert_eq!(
        repo.store.requested_reviewers(pull),
        [Login::new("alice"), Login::new("bob")]
    );
    assert_eq!(repo.store.requested_teams(pull), ["core"]);
}

#[test_log::test(tokio::test)]
async fn an_issue_in_doubt_that_was_not_filed_is_filed() {
    let repo = Repository::new().await;
    let began = repo.clock.now();
    let write = Write::FileIssue(FileIssue {
        temporary_id: None,
        title: "Stream the export".into(),
        body: String::new(),
        labels: vec![],
        assignees: vec![],
        fields: vec![],
        blocked_by: vec![],
        blocks: vec![],
    });

    let written = repo
        .execute(&write, &on_issue(), Doubt::Begun { at: began })
        .await
        .unwrap();

    let filed = repo.issues_titled("Stream the export");
    assert_eq!(
        written,
        Written::Filed {
            temporary_id: None,
            number: filed[0],
            warnings: vec![],
        }
    );
}

#[test_log::test(tokio::test)]
async fn a_comment_in_doubt_found_with_other_urls_for_its_attachments_is_not_posted_again() {
    let repo = Repository::new().await;
    let record = tempfile::tempdir().unwrap();
    let attachments = Dir::create(record.path()).unwrap();
    std::fs::write(attachments.path().join("shot.png"), b"\x89PNG").unwrap();
    std::fs::write(attachments.path().join("café.png"), b"\x89PNG2").unwrap();
    let dir = attachments.path().display();
    let run = RunFacts {
        attachments: Some(attachments.clone()),
        ..on_issue()
    };
    let began = repo.clock.now();
    repo.store
        .comment(
            Number(1),
            "Before ![a](https://github.com/user-attachments/assets/1) and ![b](é2) after.",
        )
        .await
        .unwrap();

    repo.execute(
        &Write::Comment {
            on: Number(1),
            body: format!(
                "Before ![a](file://{dir}/shot.png) and ![b](file://{dir}/caf%C3%A9.png) after."
            ),
        },
        &run,
        Doubt::Begun { at: began },
    )
    .await
    .unwrap();

    assert_eq!(repo.comments_on(Number(1)).len(), 1);
}

#[test_log::test(tokio::test)]
async fn an_issue_in_doubt_titled_as_one_the_result_filed_already_is_filed() {
    let repo = Repository::new().await;
    let issue = Write::FileIssue(FileIssue {
        temporary_id: None,
        title: "Add a test".into(),
        body: String::new(),
        labels: vec![],
        assignees: vec![],
        fields: vec![],
        blocked_by: vec![],
        blocks: vec![],
    });
    let began = repo.clock.now();
    let mut run = on_issue();
    let Written::Filed { number, .. } = repo.execute(&issue, &run, Doubt::Fresh).await.unwrap()
    else {
        panic!("not filed")
    };
    run.filed.push(number);

    let second = repo
        .execute(&issue, &run, Doubt::Begun { at: began })
        .await
        .unwrap();

    let filed = repo.issues_titled("Add a test");
    assert_eq!(filed.len(), 2, "{filed:?}");
    assert_eq!(
        second,
        Written::Filed {
            temporary_id: None,
            number: filed[1],
            warnings: vec![],
        }
    );
}

#[test_log::test(tokio::test)]
async fn an_issue_update_sets_what_it_gives_and_leaves_the_rest() {
    let repo = Repository::new().await;
    repo.store.label_as("maintainer", Number(1), "old").unwrap();
    repo.store.create_label("bug");
    let milestone = repo.store.create_milestone("v1.0");
    let write = Write::UpdateIssue(IssueUpdate {
        issue: Number(1),
        title: Some("Fix the login page".into()),
        body: None,
        state: Some(IssueState::Closed),
        labels: Some(vec![Label {
            name: "bug".into(),
            missing: Missing::Fail,
        }]),
        assignees: Some(vec![Login::new("alice")]),
        milestone: Some(milestone),
    });

    repo.execute(&write, &on_issue(), Doubt::Fresh)
        .await
        .unwrap();

    let issue = repo.store.issue(Number(1)).unwrap();
    assert_eq!(issue.title, "Fix the login page");
    assert_eq!(issue.body, "It fails.");
    assert!(!issue.open);
    assert_eq!(issue.labels, ["bug"]);
    assert_eq!(issue.assignees, [Login::new("alice")]);
    assert_eq!(
        repo.store.issue_details(Number(1)).await.unwrap().milestone,
        Some(milestone)
    );
}

#[test_log::test(tokio::test)]
async fn an_issue_update_with_a_label_that_the_repository_lacks_fails_unmade() {
    let repo = Repository::new().await;
    let write = Write::UpdateIssue(IssueUpdate {
        issue: Number(1),
        title: Some("Changed".into()),
        body: None,
        state: None,
        labels: Some(vec![Label {
            name: "nope".into(),
            missing: Missing::Fail,
        }]),
        assignees: None,
        milestone: None,
    });

    let updated = repo.execute(&write, &on_issue(), Doubt::Fresh).await;

    assert!(matches!(updated, Err(WriteError::Fail(_))), "{updated:?}");
    assert_eq!(repo.store.issue(Number(1)).unwrap().title, "Fix the login");
}

#[test_log::test(tokio::test)]
async fn closing_an_issue_as_a_duplicate_marks_the_issue_it_duplicates() {
    let repo = Repository::new().await;
    let original = repo.store.open_issue("maintainer", "Login fails", "", &[]);
    let write = Write::CloseIssue {
        issue: Number(1),
        close_as: CloseAs::Duplicate { of: Some(original) },
    };

    repo.twice_in_doubt(&write, &on_issue()).await;

    assert!(!repo.store.issue(Number(1)).unwrap().open);
    assert_eq!(
        repo.store
            .issue_details(Number(1))
            .await
            .unwrap()
            .duplicate_of,
        Some(original)
    );
}

#[test_log::test(tokio::test)]
async fn closing_an_issue_that_someone_closed_as_a_duplicate_marks_the_issue_it_duplicates() {
    let repo = Repository::new().await;
    let original = repo.store.open_issue("maintainer", "Login fails", "", &[]);
    repo.store
        .close_issue_by(Some("maintainer"), Number(1), IssueCloseReason::Completed)
        .unwrap();
    let write = Write::CloseIssue {
        issue: Number(1),
        close_as: CloseAs::Duplicate { of: Some(original) },
    };

    repo.twice_in_doubt(&write, &on_issue()).await;

    assert!(!repo.store.issue(Number(1)).unwrap().open);
    assert_eq!(
        repo.store
            .issue_details(Number(1))
            .await
            .unwrap()
            .duplicate_of,
        Some(original)
    );
    assert!(matches!(
        repo.store.any_item(Number(1)).await.unwrap(),
        Some(AnyItem::ClosedIssue { closing, .. })
            if closing.reason == Some(IssueCloseReason::Duplicate)
    ));
}

#[test_log::test(tokio::test)]
async fn closing_an_issue_as_a_duplicate_of_no_issue_fails_unmade() {
    let repo = Repository::new().await;
    let write = Write::CloseIssue {
        issue: Number(1),
        close_as: CloseAs::Duplicate {
            of: Some(Number(999)),
        },
    };

    let closed = repo.execute(&write, &on_issue(), Doubt::Fresh).await;

    assert!(matches!(closed, Err(WriteError::Fail(_))), "{closed:?}");
    assert!(repo.store.issue(Number(1)).unwrap().open);
}

#[test_log::test(tokio::test)]
async fn a_hidden_comment_is_hidden_for_its_reason() {
    let repo = Repository::new().await;
    repo.store
        .comment_as("spammer", Number(1), "Buy now")
        .unwrap();
    repo.store
        .comment_as("alice", Number(1), "Same here")
        .unwrap();
    let write = Write::HideComment {
        comment: "IC_1-1".into(),
        reason: HideReason::Spam,
    };

    repo.execute(&write, &on_issue(), Doubt::Fresh)
        .await
        .unwrap();

    assert_eq!(
        repo.store.issue_details(Number(1)).await.unwrap().hidden,
        [("IC_1-1".to_string(), HideReason::Spam)]
    );
}

#[test_log::test(tokio::test)]
async fn a_status_sets_the_issues_status_and_closes_it_where_its_category_says() {
    let repo = Repository::new().await;
    repo.store
        .define_issue_status("Done", StatusCategory::Completed);
    let done = repo
        .store
        .issue_statuses()
        .await
        .unwrap()
        .into_iter()
        .find(|status| status.name == "Done")
        .unwrap();
    let write = Write::SetStatus {
        issue: Number(1),
        status: done,
        duplicate_of: None,
    };

    repo.twice_in_doubt(&write, &on_issue()).await;

    assert!(!repo.store.issue(Number(1)).unwrap().open);
    assert_eq!(
        repo.store.issue_details(Number(1)).await.unwrap().status,
        Some("Done".to_string())
    );
}

#[test_log::test(tokio::test)]
async fn a_field_is_set_by_its_name() {
    let repo = Repository::new().await;
    repo.store.define_issue_field("Priority");
    let write = Write::SetField {
        issue: Number(1),
        field: IssueField {
            name: "Priority".into(),
            value: FieldValue::Text("High".into()),
        },
    };

    repo.execute(&write, &on_issue(), Doubt::Fresh)
        .await
        .unwrap();

    assert_eq!(
        repo.store.field_values(Number(1)).unwrap(),
        BTreeMap::from([("Priority".to_string(), FieldValue::Text("High".into()))])
    );
}

#[test_log::test(tokio::test)]
async fn an_assignment_that_the_store_refuses_fails_naming_whom() {
    let repo = Repository::new().await;
    repo.store.refuse_to_assign("mallory");
    let write = Write::Assign {
        on: Number(1),
        people: vec![Login::new("alice"), Login::new("mallory")],
    };

    let assigned = repo.execute(&write, &on_issue(), Doubt::Fresh).await;

    assert!(
        matches!(&assigned, Err(WriteError::Fail(error))
            if error.to_string() == "the store refused to assign `mallory` to #1"),
        "{assigned:?}"
    );
}

#[test_log::test(tokio::test)]
async fn an_unassignment_removes_those_it_names_and_leaves_the_others() {
    let repo = Repository::new().await;
    for person in ["alice", "bob"] {
        repo.store
            .assign_as("maintainer", Number(1), person)
            .unwrap();
    }
    let write = Write::Unassign {
        on: Number(1),
        people: vec![Login::new("alice")],
    };

    repo.execute(&write, &on_issue(), Doubt::Fresh)
        .await
        .unwrap();

    assert_eq!(
        repo.store.issue(Number(1)).unwrap().assignees,
        [Login::new("bob")]
    );
}
