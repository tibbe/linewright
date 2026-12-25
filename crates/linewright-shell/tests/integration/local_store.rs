use std::num::NonZeroU64;

use linewright_core::checks::{AppId, Check, CheckAnswers, JobId, NonBlank, Reporter, WorkflowId};
use linewright_core::domain::{
    CheckState, CloseAs, Mergeability, Number, Pull, Requirement, ReviewState, Timestamp,
};
use linewright_core::git::CommitId;
use linewright_core::store::{NewPull, Store};
use linewright_core::testing::*;
use linewright_shell::store::local::CheckRecord;
use linewright_shell::testing::*;
use serde_json::{Value, json};

async fn pull_read(world: &World, pr: Number) -> Pull {
    Store::pull(&*world.store, pr).await.unwrap()
}

/// The contracts reopen an issue through the trait, as Linewright: this is
/// a person reopening it, which the trait can't do.
#[test_log::test(tokio::test)]
async fn an_issue_a_person_reopens_has_the_status_backlog() {
    let world = World::new(crate::WRAPPER).await;
    let store = &world.store;
    let issue = store.open_issue("maintainer", "Do the thing", "Please.", &[]);
    store.set_issue_status(issue, "Todo", None).await.unwrap();
    store.close_issue(issue, CloseAs::NotPlanned).await.unwrap();

    store.reopen_issue_as(issue).unwrap();

    let details = store.issue_details(issue).await.unwrap();
    assert_eq!(details.status.as_deref(), Some("Backlog"));
}

/// Seeding goes through git fast-import, which no contract reaches: they
/// push through the trait.
#[test_log::test(tokio::test)]
async fn branches_seeded_with_names_that_differ_only_in_case_are_kept_apart() {
    let world = World::new(crate::WRAPPER).await;
    let branches = ["1-Gadgets", "1-gadgets"];

    for branch in branches {
        let contents = format!("{branch}\n");
        world
            .store
            .commit(
                LINEWRIGHT,
                branch,
                &[("src/gadgets.txt", &contents)],
                "Gadgets",
            )
            .await
            .unwrap();
    }

    for branch in branches {
        let contents = world.store.file(branch, "src/gadgets.txt").await.unwrap();
        assert_eq!(contents, format!("{branch}\n"));
    }
}

/// Seeding goes through git fast-import, which no contract reaches: they
/// push through the trait.
#[test_log::test(tokio::test)]
async fn a_seeded_commit_keeps_files_whose_paths_git_fast_import_quotes() {
    let world = World::new(crate::WRAPPER).await;
    let paths = [
        "\"quoted\".txt",
        "new\nline.txt",
        "back\\slash.txt",
        "with space.txt",
        "naïve.txt",
    ];
    let files: Vec<(&str, &str)> = paths.iter().map(|path| (*path, "kept\n")).collect();

    world
        .store
        .commit(LINEWRIGHT, "1-paths", &files, "Paths")
        .await
        .unwrap();

    for path in paths {
        assert_eq!(world.store.file("1-paths", path).await.unwrap(), "kept\n");
    }
}

/// When the store says GitHub last updated the issue #`number`, open or
/// closed.
async fn updated_at(world: &World, number: Number) -> Timestamp {
    world
        .store
        .item(number)
        .await
        .unwrap()
        .expect("the store holds it")
        .updated_at()
}

/// The sandbox can't hold this: the trait comments only as Linewright and
/// can't reopen, and the sandbox, a personal repository, has no issue types
/// (<https://docs.github.com/en/issues/tracking-your-work-with-issues/configuring-issues/managing-issue-types-in-an-organization>).
#[test_log::test(tokio::test)]
async fn a_persons_comment_an_issue_type_and_a_reopening_move_when_an_issue_was_last_updated() {
    let world = World::new(crate::WRAPPER).await;
    let issue = world
        .store
        .open_issue("maintainer", "Do the thing", "Please.", &["needs-triage"]);
    let store = &world.store;

    let mut last = updated_at(&world, issue).await;
    let mut written = async |what: &str| {
        let now = updated_at(&world, issue).await;
        assert!(now > last, "{what} left it at {last}");
        last = now;
    };
    store.comment_as("alice", issue, "Another.").unwrap();
    written("a person's comment").await;
    store.set_issue_type(issue, None).await.unwrap();
    written("an issue type cleared").await;
    store.close_issue(issue, CloseAs::NotPlanned).await.unwrap();
    written("a close").await;
    store.reopen_issue_as(issue).unwrap();
    written("a reopening").await;
}

/// The sandbox can't hold this: the trait pushes and reviews only as
/// Linewright, and a second account to act as another person is a secret
/// the daily automation doesn't have.
#[test_log::test(tokio::test)]
async fn a_persons_push_and_review_move_when_a_pull_request_was_last_updated() {
    let world = World::new(crate::WRAPPER).await;
    let issue = world.store.open_issue(
        "maintainer",
        "Do the thing",
        "Please.",
        &["ready-for-agent"],
    );
    let pr = world.persons_pull_closing(issue).await;
    let store = &world.store;

    let mut last = store.pull_read(pr).await.updated_at;
    let mut written = async |what: &str| {
        let now = store.pull_read(pr).await.updated_at;
        assert!(now > last, "{what} left it at {last}");
        last = now;
    };
    store
        .commit(
            "alice",
            &format!("alice-closes-{}", issue.0),
            &[("src/more.txt", "more\n")],
            "More",
        )
        .await
        .unwrap();
    written("a person's push").await;
    store
        .review_as(
            "bob",
            pr,
            ReviewState::ChangesRequested,
            "Fix it.",
            &[("src/thing.txt", "Here.")],
        )
        .await
        .unwrap();
    written("a person's review").await;
}

#[test_log::test(tokio::test)]
async fn uploads_of_the_same_bytes_keep_one_file() {
    let world = World::new(crate::WRAPPER).await;
    let session = tempfile::tempdir().unwrap();
    let shot = session.path().join("shot.png");
    let again = session.path().join("again.png");
    std::fs::write(&shot, "the bytes").unwrap();
    std::fs::write(&again, "the bytes").unwrap();

    let first = world
        .store
        .attach(&shot, "shot.png", "image/png")
        .await
        .unwrap();
    let second = world
        .store
        .attach(&again, "again.png", "image/png")
        .await
        .unwrap();

    let named_by_the_sha256_of_the_bytes =
        "attachments/ed589341c9fd5da96aaff4c5efa008226282a716186608d5a032ac75895a9c2f.png";
    assert_eq!(first, named_by_the_sha256_of_the_bytes);
    assert_eq!(second, named_by_the_sha256_of_the_bytes);
    let root = world.dir.path().join("store");
    let kept: Vec<_> = std::fs::read_dir(root.join("attachments"))
        .unwrap()
        .collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(
        std::fs::read_to_string(root.join(&first)).unwrap(),
        "the bytes"
    );
}

/// A world, requiring branches up to date, whose pull request by
/// Linewright, ready for review, the default branch has moved past without a
/// conflict.
async fn moved_past() -> (World, Number) {
    let world =
        World::with_repository(crate::WRAPPER, Repository::requiring_up_to_date(), |_| {}).await;
    let ticket = world
        .store
        .open_issue("maintainer", "Gadgets", "Add gadgets.", &[]);
    let branch = world.issue(ticket).branch();
    world
        .store
        .commit(
            LINEWRIGHT,
            &branch,
            &[("src/gadgets.txt", "gadget\n")],
            "Add gadgets",
        )
        .await
        .unwrap();
    let pr = world
        .store
        .open_pull(NewPull {
            head: branch,
            title: "Add gadgets".into(),
            body: format!("Closes #{}", ticket.0),
        })
        .await
        .unwrap();
    world.store.assign(pr).await.unwrap();
    world.store.mark_ready(pr).await.unwrap();
    world
        .store
        .merge_change(
            "maintainer",
            "Other work",
            "",
            &[("src/other.txt", "other\n")],
        )
        .await
        .unwrap();
    (world, pr)
}

/// The sandbox can't hold this: requiring branches up to date takes a
/// required status check, which applies to the whole repository and would
/// keep every other contract from merging.
#[test_log::test(tokio::test)]
async fn a_pull_request_behind_is_reported_behind_where_the_repository_requires_it_up_to_date() {
    let (world, pr) = moved_past().await;

    assert_eq!(
        pull_read(&world, pr).await.mergeability,
        Mergeability::Behind
    );
}

/// The sandbox can't hold this: requiring an approval applies to the whole
/// repository, and would keep every other contract from merging, as
/// Linewright can't approve its own pull requests.
#[test_log::test(tokio::test)]
async fn a_merge_blocked_by_a_missing_requirement_is_reported_blocked_rather_than_behind() {
    let (world, pr) = moved_past().await;

    world.store.block_merge(pr, vec![Requirement::Approval]);

    assert_eq!(
        pull_read(&world, pr).await.mergeability,
        Mergeability::Blocked {
            requires: vec![Requirement::Approval]
        }
    );
}

/// Job `id` of a run of workflow `workflow` that `event` triggered.
fn job(id: u64, workflow: u64, event: &str) -> Reporter {
    Reporter::Job {
        job: JobId(NonZeroU64::new(id).unwrap()),
        workflow: WorkflowId(NonZeroU64::new(workflow).unwrap()),
        event: text(event),
    }
}

fn text(text: &str) -> NonBlank {
    NonBlank::new(text).unwrap()
}

fn record(reporter: Reporter, state: CheckState, description: Option<&str>) -> CheckRecord {
    CheckRecord {
        check: Check {
            name: text("build"),
            reporter,
            state,
            description: description.map(text),
            url: Some("https://ci.example/build".parse().unwrap()),
        },
        log: String::new(),
    }
}

/// The checks set on a pull request's head read as GitHub would answer
/// them, the later of two runs of a check winning: one check of each
/// source.
#[test_log::test(tokio::test)]
async fn the_checks_set_on_a_head_read_with_their_reporter_description_and_link() {
    let world = World::new(crate::WRAPPER).await;
    let issue = world
        .store
        .open_issue("maintainer", "Do the thing", "Please.", &[]);
    let pull = world.persons_pull_closing(issue).await;
    let store: &dyn Store = &*world.store;
    let head =
        linewright_core::git::CommitId::from(store.pull(pull).await.unwrap().head_sha.as_str());
    world
        .store
        .set_checks(
            pull,
            vec![
                record(
                    job(7, 1, "pull_request"),
                    CheckState::Failed,
                    Some("2 tests failed"),
                ),
                record(Reporter::App(AppId(3)), CheckState::Running, None),
                record(Reporter::Status, CheckState::Passed, Some("Built")),
                record(job(9, 1, "pull_request"), CheckState::Passed, None),
                record(job(5, 2, "pull_request"), CheckState::Failed, None),
                record(job(6, 1, "push"), CheckState::Failed, None),
                record(Reporter::NoApp, CheckState::Passed, None),
            ],
        )
        .await
        .unwrap();

    let checks = store.commit_checks(&head).await.unwrap();

    let url = Some("https://ci.example/build".parse().unwrap());
    let check = |reporter: Reporter, state: CheckState| Check {
        name: text("build"),
        reporter,
        state,
        description: None,
        url: url.clone(),
    };
    let expected = vec![
        check(job(9, 1, "pull_request"), CheckState::Passed),
        check(job(6, 1, "push"), CheckState::Failed),
        check(job(5, 2, "pull_request"), CheckState::Failed),
        check(Reporter::App(AppId(3)), CheckState::Running),
        check(Reporter::NoApp, CheckState::Passed),
        Check {
            name: text("build"),
            reporter: Reporter::Status,
            state: CheckState::Passed,
            description: Some(text("Built")),
            url,
        },
    ];
    assert_eq!(checks.clone().into_checks(), expected);
    assert_eq!(pull_read(&world, pull).await.checks, expected);
    let answers = store.commit_check_answers(&head).await.unwrap();
    assert_eq!(answers.check_runs.len(), 6);
    assert_eq!(answers.check_runs[0]["id"], json!(7));
    assert_eq!(
        answers.check_runs[0]["app"]["slug"],
        json!("github-actions")
    );
    assert_eq!(answers.check_runs[0]["status"], json!("completed"));
    assert_eq!(answers.check_runs[0]["conclusion"], json!("failure"));
    assert_eq!(
        answers.check_runs[0]["output"]["title"],
        json!("2 tests failed")
    );
    assert_eq!(answers.workflow_runs.len(), 4);
    let suite = &answers.check_runs[0]["check_suite"]["id"];
    let workflow_run = answers
        .workflow_runs
        .iter()
        .find(|run| &run["check_suite_id"] == suite)
        .unwrap();
    assert_eq!(
        (&workflow_run["workflow_id"], &workflow_run["event"]),
        (&json!(1), &json!("pull_request"))
    );
    assert_eq!(answers.check_runs[5]["app"], Value::Null);
    assert_eq!(answers.statuses.len(), 1);
    assert_eq!(answers.statuses[0]["context"], json!("build"));
    assert_eq!(answers.statuses[0]["state"], json!("success"));
    assert_eq!(
        answers.statuses[0]["target_url"],
        json!("https://ci.example/build")
    );
}

#[test_log::test(tokio::test)]
async fn a_commit_without_checks_set_has_none() {
    let world = World::new(crate::WRAPPER).await;
    let store: &dyn Store = &*world.store;
    let commit = CommitId::from("0000000000000000000000000000000000000001");

    assert!(store.commit_checks(&commit).await.unwrap().is_empty());
    assert_eq!(
        store.commit_check_answers(&commit).await.unwrap(),
        CheckAnswers::default()
    );
}
