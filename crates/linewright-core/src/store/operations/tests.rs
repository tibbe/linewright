use serde_json::json;

use super::*;
use crate::attachments::BadReference;
use crate::domain::label::READY_FOR_HUMAN;
use crate::pipeline::{Action, check_pipeline};
use crate::store::FoundSecret;

fn issue_run() -> RunFacts {
    RunFacts {
        item: Some(Item::Issue(Number(42))),
        branch: Some("linewright/42-fix-login".into()),
        ..RunFacts::default()
    }
}

fn pull_run() -> RunFacts {
    RunFacts {
        item: Some(Item::Pull(Number(50))),
        pull: Some(Number(50)),
        branch: Some("linewright/42-fix-login".into()),
        threads: vec!["PRRT_1".into(), "PRRT_2".into()],
        feedback_from: vec![Login::new("alice"), Login::new("bob")],
        ..RunFacts::default()
    }
}

fn repo() -> RepoFacts {
    RepoFacts {
        categories: Categories::IssueTypes(vec!["Bug".into(), "Feature".into()]),
        merge_method: MergeMethod::Squash,
        required_label: None,
        pipeline_labels: vec!["linewright:designed".into()],
    }
}

/// The action that `text` names in a stage's `do`, as a pipeline reads it.
fn action(text: &str) -> Action {
    let pipeline = check_pipeline(Some(&format!(
        "workers:\n  w: {{}}\non:\n  - event: workitem.labeled\n    then: s\nstages:\n  s:\n    worker: w\n    prompt: p.md\n    result: r.json\n    next:\n      done:\n        do:\n          - {text}\n"
    )))
    .unwrap_or_else(|problems| panic!("{problems:?}"));
    let crate::pipeline::Stage::Agent(stage) = pipeline.stages().iter().next().unwrap().1 else {
        panic!("an agent stage")
    };
    stage.next().get("done").unwrap().actions()[0].clone()
}

fn reasons(planned: Result<Vec<Write>, Unplanned>) -> Vec<String> {
    match planned {
        Err(Unplanned::SendBack(reasons)) => reasons.iter().map(ToString::to_string).collect(),
        other => panic!("not sent back: {other:?}"),
    }
}

fn create_label(name: &str) -> Label {
    Label {
        name: name.into(),
        missing: Missing::Create,
    }
}

#[test_log::test]
fn an_action_that_reads_a_key_the_result_leaves_out_makes_no_write() {
    let result = json!({"outcome": "done"});

    for name in [
        "comment",
        "workitem.create",
        "pr.thread.reply",
        "workitem.assign",
    ] {
        assert_eq!(
            plan(&action(name), &result, &pull_run(), &repo()),
            Ok(vec![]),
            "{name}"
        );
    }
}

#[test_log::test]
fn a_comment_is_posted_on_the_runs_item() {
    let result = json!({"outcome": "done", "comment": "Designed."});

    assert_eq!(
        plan(&action("comment"), &result, &issue_run(), &repo()),
        Ok(vec![Write::Comment {
            on: Number(42),
            body: "Designed.".into()
        }])
    );
}

#[test_log::test]
fn each_issue_of_the_list_is_one_write_in_order_with_its_links_made_by_the_later_issue() {
    let result = json!({"outcome": "cut", "issues": [
        {"id": "a", "title": "A", "body": "Do A.", "parent": "item", "blocked_by": ["b"]},
        {"id": "b", "title": "B", "body": "Do B.", "labels": ["ready-for-agent"], "parent": "a"},
        {"id": "c", "title": "C", "body": "Do C.", "blocked_by": ["a", "b"]},
    ]});
    let repo = RepoFacts {
        required_label: Some("linewright".into()),
        ..repo()
    };

    let planned = plan(&action("workitem.create"), &result, &issue_run(), &repo).unwrap();

    assert_eq!(
        planned,
        [
            Write::FileIssue(FileIssue {
                id: "a".into(),
                title: "A".into(),
                body: "Do A.".into(),
                labels: vec![create_label("linewright")],
                parent: Some(ParentOf::Item(Number(42))),
                blocked_by: vec![],
                blocks: vec![],
            }),
            Write::FileIssue(FileIssue {
                id: "b".into(),
                title: "B".into(),
                body: "Do B.".into(),
                labels: vec![
                    Label {
                        name: "ready-for-agent".into(),
                        missing: Missing::LeaveOut
                    },
                    create_label("linewright")
                ],
                parent: Some(ParentOf::Filed("a".into())),
                blocked_by: vec![],
                blocks: vec!["a".into()],
            }),
            Write::FileIssue(FileIssue {
                id: "c".into(),
                title: "C".into(),
                body: "Do C.".into(),
                labels: vec![create_label("linewright")],
                parent: None,
                blocked_by: vec!["a".into(), "b".into()],
                blocks: vec![],
            }),
        ]
    );
}

#[test_log::test]
fn the_issues_ids_parents_and_blockers_are_each_refused_in_their_parts_words() {
    let result = json!({"outcome": "cut", "issues": [
        {"id": "a", "title": "A", "body": "", "parent": "later"},
        {"id": "a", "title": "A again", "body": ""},
        {"id": "later", "title": "Later", "body": "", "blocked_by": ["nowhere", "later"]},
    ]});

    assert_eq!(
        reasons(plan(
            &action("workitem.create"),
            &result,
            &issue_run(),
            &repo()
        )),
        [
            "two of the issues have the id `a`",
            "no earlier issue of the list has the id `later`",
            "no issue of the list has the id `nowhere`",
            "no issue of the list has the id `later`",
        ]
    );
}

#[test_log::test]
fn a_parent_item_where_the_runs_item_is_a_pull_request_is_refused() {
    let result = json!({"outcome": "cut", "issues": [
        {"id": "fix-it", "title": "Fix it", "body": "", "parent": "item"},
    ]});

    assert_eq!(
        reasons(plan(
            &action("workitem.create"),
            &result,
            &pull_run(),
            &repo()
        )),
        ["the issue `fix-it` has the parent `item`, and the run's item is not an issue"]
    );
}

#[test_log::test]
fn issues_that_block_each_other_in_a_cycle_are_refused_naming_it_in_its_order() {
    let result = json!({"outcome": "cut", "issues": [
        {"id": "free", "title": "Free", "body": ""},
        {"id": "x", "title": "X", "body": "", "blocked_by": ["y"]},
        {"id": "y", "title": "Y", "body": "", "blocked_by": ["z"]},
        {"id": "z", "title": "Z", "body": "", "blocked_by": ["x", "free"]},
    ]});

    assert_eq!(
        reasons(plan(
            &action("workitem.create"),
            &result,
            &issue_run(),
            &repo()
        )),
        ["the issues block each other in a cycle: `x`, `y`, `z`"]
    );
}

#[test_log::test]
fn a_type_the_repository_lacks_is_refused_with_its_types_or_that_it_has_none() {
    let result = json!({"outcome": "triaged", "type": "Chore"});

    assert_eq!(
        reasons(plan(
            &action("workitem.type"),
            &result,
            &issue_run(),
            &repo()
        )),
        ["its `type` is `Chore`, and the repository's issue types are `Bug`, `Feature`"]
    );
    let without_types = RepoFacts {
        categories: Categories::Labels,
        ..repo()
    };
    assert_eq!(
        reasons(plan(
            &action("workitem.type"),
            &result,
            &issue_run(),
            &without_types
        )),
        ["its `type` is `Chore`, and the repository has no issue types"]
    );
    assert_eq!(
        plan(
            &action("workitem.type"),
            &json!({"outcome": "triaged", "type": "Bug"}),
            &issue_run(),
            &repo()
        ),
        Ok(vec![Write::SetType {
            issue: Number(42),
            issue_type: "Bug".into()
        }])
    );
}

#[test_log::test]
fn a_reply_in_a_thread_the_pull_request_lacks_is_refused() {
    let result = json!({"outcome": "done", "replies": [
        {"thread": "PRRT_1", "body": "Done.", "resolve": true},
        {"thread": "PRRT_9", "body": "Done."},
    ]});

    assert_eq!(
        reasons(plan(
            &action("pr.thread.reply"),
            &result,
            &pull_run(),
            &repo()
        )),
        ["no thread of the pull request has the ID `PRRT_9`"]
    );
}

#[test_log::test]
fn each_reply_is_a_write_in_order() {
    let result = json!({"outcome": "done", "replies": [
        {"thread": "PRRT_2", "body": "Renamed.", "resolve": true},
        {"thread": "PRRT_1", "body": "Kept, because it is read twice."},
    ]});

    assert_eq!(
        plan(&action("pr.thread.reply"), &result, &pull_run(), &repo()),
        Ok(vec![
            Write::Reply {
                pull: Number(50),
                thread: "PRRT_2".into(),
                body: "Renamed.".into(),
                resolve: true
            },
            Write::Reply {
                pull: Number(50),
                thread: "PRRT_1".into(),
                body: "Kept, because it is read twice.".into(),
                resolve: false
            },
        ])
    );
}

#[test_log::test]
fn each_assignee_is_a_write_with_any_leading_at_taken_off() {
    let result = json!({"outcome": "needs-info", "assignees": ["@alice", "bob"]});

    assert_eq!(
        plan(&action("workitem.assign"), &result, &issue_run(), &repo()),
        Ok(vec![
            Write::Assign {
                on: Number(42),
                person: Login::new("alice")
            },
            Write::Assign {
                on: Number(42),
                person: Login::new("bob")
            },
        ])
    );
}

#[test_log::test]
fn a_label_is_created_where_missing_only_if_ready_for_human_required_or_the_pipelines() {
    let repo = RepoFacts {
        required_label: Some("linewright".into()),
        ..repo()
    };

    assert_eq!(
        plan(
            &action("workitem.label.add: [ready-for-human, linewright:designed]"),
            &json!({"outcome": "done"}),
            &issue_run(),
            &repo
        ),
        Ok(vec![
            Write::AddLabel {
                on: Number(42),
                label: create_label(READY_FOR_HUMAN)
            },
            Write::AddLabel {
                on: Number(42),
                label: create_label("linewright:designed")
            },
        ])
    );
}

#[test_log::test]
fn a_pull_request_opens_from_the_runs_branch_with_the_required_label() {
    let result =
        json!({"outcome": "done", "pull_request": {"title": "Fix login", "body": "It works."}});
    let repo = RepoFacts {
        required_label: Some("linewright".into()),
        ..repo()
    };

    assert_eq!(
        plan(
            &action("pr.create: { draft: true }"),
            &result,
            &issue_run(),
            &repo
        ),
        Ok(vec![Write::OpenPull(OpenPull {
            branch: "linewright/42-fix-login".into(),
            title: "Fix login".into(),
            body: "It works.".into(),
            draft: true,
            labels: vec![create_label("linewright")],
        })])
    );
}

#[test_log::test]
fn the_pull_requests_operations_need_one() {
    let result = json!({"outcome": "done"});

    for name in [
        "pr.ready",
        "pr.merge",
        "pr.close",
        "pr.update-branch",
        "pr.request-review",
    ] {
        assert_eq!(
            plan(&action(name), &result, &issue_run(), &repo()),
            Err(Unplanned::Lacks(WorksOn::Pull)),
            "{name}"
        );
    }
}

#[test_log::test]
fn the_pull_requests_operations_take_the_merge_method_and_those_whose_feedback_came() {
    let result = json!({"outcome": "done"});
    let planned = |name| plan(&action(name), &result, &pull_run(), &repo()).unwrap();

    assert_eq!(
        planned("pr.update-branch"),
        [Write::UpdateBranch {
            pull: Number(50),
            method: UpdateMethod::Merge
        }]
    );
    assert_eq!(
        planned("pr.merge"),
        [Write::Merge {
            pull: Number(50),
            method: MergeMethod::Squash
        }]
    );
    assert_eq!(
        planned("pr.request-review"),
        [Write::RequestReview {
            pull: Number(50),
            reviewers: vec![Login::new("alice"), Login::new("bob")]
        }]
    );
    assert_eq!(
        planned("workitem.close"),
        [Write::ClosePull { pull: Number(50) }]
    );
    let without_feedback = RunFacts {
        feedback_from: vec![],
        ..pull_run()
    };
    assert_eq!(
        plan(
            &action("pr.request-review"),
            &result,
            &without_feedback,
            &repo()
        ),
        Ok(vec![])
    );
}

#[test_log::test]
fn the_reasons_of_a_push_and_of_attachments_render_with_their_parts() {
    let rendered = |reason: Reason| reason.to_string();

    assert_eq!(
        rendered(Reason::HeldCredential(Held {
            variable: "API_KEY".into(),
            file: "src/config.rs".into(),
            commit: "1a2b3c4".into(),
        })),
        "the commit `1a2b3c4` adds the value of `API_KEY`, a secret, to `src/config.rs`. Linewright pushes no commit that holds a secret, so take it out of every commit on the branch, for example by rewriting the commit that adds it: a later commit that removes it leaves it in the history."
    );
    assert_eq!(
        rendered(Reason::PushedOver {
            commits: vec!["1a2b3c4".into(), "5d6e7f8".into()]
        }),
        "someone else pushed to the branch after you started, and the push would remove what they pushed: `1a2b3c4`, `5d6e7f8`. Fetch the branch and build your work on their commits, so that the push keeps them."
    );
    let secrets = FoundSecrets::new(vec![
        FoundSecret {
            kind: "GitHub Personal Access Token".into(),
            commit: "8479b45".into(),
            path: "tests/token.rs:22".into(),
        },
        FoundSecret {
            kind: "Slack API Token".into(),
            commit: "9a0b1c2".into(),
            path: "notes.md:3".into(),
        },
    ])
    .unwrap();
    assert_eq!(
        rendered(Reason::PushedSecret(secrets)),
        "GitHub's push protection refused the push over a secret: `GitHub Personal Access Token` in the commit `8479b45` at `tests/token.rs:22`; `Slack API Token` in the commit `9a0b1c2` at `notes.md:3`. Linewright pushes no commit that holds a secret, so take it out of every commit on the branch, for example by rewriting the commit that adds it: a later commit that removes it leaves it in the history. If it is not a real secret, such as a test's fake token, put it together at runtime so that no committed text looks like one."
    );
    assert_eq!(
        rendered(Reason::AttachmentRefused {
            file: "/a/shot.png".into(),
            reason: "file is too large".into()
        }),
        "GitHub refused the attachment `/a/shot.png`: file is too large. Make the file one GitHub takes, such as a smaller one, or take the reference out"
    );
    assert_eq!(
        rendered(Reason::Attachment(Refusal::Secret {
            variable: "API_KEY".into(),
            reference: "/a/env.png".into()
        })),
        "the attachment `/a/env.png` holds the value of `API_KEY`, a secret. Linewright uploads no attachment that holds a secret, so take the secret out of the file, or take the reference to it out of your result."
    );
    assert_eq!(
        rendered(Reason::Attachment(Refusal::Reference(
            BadReference::Outside {
                reference: "/etc/passwd".into()
            }
        ))),
        "`/etc/passwd` is outside the attachments directory: copy the file into the directory and refer to it there"
    );
    assert_eq!(
        rendered(Reason::Attachment(Refusal::Reference(
            BadReference::NotAFile {
                reference: "/a/link.png".into()
            }
        ))),
        "`/a/link.png` is in the attachments directory but is not a regular file there: put the file itself at that path, not a symlink to it, or take the reference out"
    );
    assert_eq!(
        rendered(Reason::Attachment(Refusal::Reference(
            BadReference::InvalidUrl {
                reference: "file://host/a.png".into()
            }
        ))),
        "`file://host/a.png` is not a file URL that Linewright can attach: write `file://` followed by the absolute path, with no host, query or fragment, and percent-encode each character a URL cannot hold, such as a space as `%20`"
    );
    assert_eq!(
        rendered(Reason::Attachment(Refusal::Reference(BadReference::Kind {
            reference: "/a/log.txt".into()
        }))),
        "`/a/log.txt` is not an image or a video: only `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`, `.svg`, `.mp4`, `.mov`, `.webm` files can be attached. Put anything else, such as text output or a log, in the Markdown itself, in a fenced code block or a `<details>` block when it is long, or take the reference out"
    );
}

#[test_log::test]
fn what_a_runs_writes_closed_is_what_they_closed_and_all_that_its_merge_closes() {
    let close_issue = Write::CloseIssue { issue: Number(42) };
    let close_pull = Write::ClosePull { pull: Number(50) };
    let merge = Write::Merge {
        pull: Number(50),
        method: MergeMethod::Squash,
    };
    let comment = Write::Comment {
        on: Number(42),
        body: "Done.".into(),
    };

    assert!(closed_by(
        &[comment.clone(), close_issue.clone()],
        Number(42)
    ));
    assert!(!closed_by(&[close_issue], Number(50)));
    assert!(closed_by(std::slice::from_ref(&close_pull), Number(50)));
    assert!(!closed_by(&[close_pull], Number(42)));
    assert!(
        closed_by(&[merge], Number(42)),
        "the merge closes the issue that the pull request closes"
    );
    assert!(!closed_by(&[comment], Number(42)));
}
