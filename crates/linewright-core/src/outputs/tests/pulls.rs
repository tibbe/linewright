//! The outputs on pull requests.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{can_of, planned_where, repo, run_on_issue, sent_back};
use crate::domain::{CheckState, Login, MergeMethod, Mergeability, Number, Requirement};
use crate::outputs::*;
use crate::runs::End;
use crate::store::ThreadShown;
use crate::store::changes::{Approval, ThreadIds};
use crate::store::json::{PullState, ReviewState};
use crate::store::operations::{Reason, RunFacts, Write};
use crate::store::{NewReview, ReviewComment, ReviewEvent, Side};
use crate::testing::{checks_on, no_app_check, status_check, statuses_on};

/// A run on the issue #7 with the pull request #8.
fn run_with_pull() -> RunFacts {
    RunFacts {
        pull: Some(Number(8)),
        ..run_on_issue()
    }
}

/// The pull request #8 from `linewright/7-fix` into `main`, open and ready
/// to merge.
fn mergeable() -> PullShown {
    PullShown {
        state: PullState::Open,
        draft: false,
        base: "main".into(),
        head: "linewright/7-fix".into(),
        head_commit: "c0ffee".into(),
        conflicting: Some(false),
        reviews: vec![],
        approvals: vec![],
        checks: statuses_on("c0ffee", &[]),
        threads: vec![],
    }
}

/// The store permitting the merge of `c0ffee`, the head of [`mergeable`].
fn permitted() -> MergeShown {
    MergeShown {
        head: "c0ffee".into(),
        mergeability: Mergeability::Clean,
    }
}

fn showing(pull: PullShown) -> Shown {
    Shown {
        pulls: BTreeMap::from([(Number(8), pull)]),
        merges: BTreeMap::from([(Number(8), permitted())]),
        ..Shown::default()
    }
}

/// What a `merge_pull_request` from `can`, giving `merge`, comes to where
/// the store shows #8 as `pull`, its merge permitted.
fn merging(can: &str, merge: &Value, pull: PullShown) -> Result<Planned, OutputError> {
    merging_where(can, merge, &showing(pull))
}

/// What a `merge_pull_request` from `can`, giving `merge`, comes to where
/// the store shows `shown`.
fn merging_where(can: &str, merge: &Value, shown: &Shown) -> Result<Planned, OutputError> {
    let mut output = merge.clone();
    output["type"] = json!("merge_pull_request");
    planned_where(
        can,
        &json!([output]),
        &run_with_pull(),
        &Made::default(),
        shown,
    )
}

const MERGE: &str = "merge_pull_request: { allowed-base-branches: [main] }\n";

#[test_log::test]
fn a_merge_is_of_the_head_that_was_checked_by_the_method_given_or_merge() {
    assert_eq!(
        merging(MERGE, &json!({}), mergeable()),
        Ok(Planned::Writes(vec![Write::Merge {
            pull: Number(8),
            method: MergeMethod::Merge,
            head: "c0ffee".into(),
        }]))
    );
    assert_eq!(
        merging(MERGE, &json!({ "merge_method": "squash" }), mergeable()),
        Ok(Planned::Writes(vec![Write::Merge {
            pull: Number(8),
            method: MergeMethod::Squash,
            head: "c0ffee".into(),
        }]))
    );
}

#[test_log::test]
fn a_merge_by_a_method_that_the_repository_does_not_allow_fails() {
    let planned = merging(MERGE, &json!({ "merge_method": "rebase" }), mergeable());

    assert_eq!(
        planned,
        Err(OutputError::Refused {
            reason: "the repository does not allow the merge method `rebase`".into()
        })
    );
}

#[test_log::test]
fn a_merged_pull_request_is_done_and_a_closed_one_fails() {
    assert_eq!(
        merging(
            MERGE,
            &json!({}),
            PullShown {
                state: PullState::Merged,
                ..mergeable()
            }
        ),
        Ok(Planned::Writes(vec![]))
    );
    assert_eq!(
        merging(
            MERGE,
            &json!({}),
            PullShown {
                state: PullState::Closed,
                ..mergeable()
            }
        ),
        Err(OutputError::Refused {
            reason: "#8 is closed without a merge".into()
        })
    );
}

/// The unmet conditions of a `merge_pull_request` from `can` where the store
/// shows `shown`.
fn unmergeable_where(can: &str, shown: &Shown) -> Unmergeable {
    match merging_where(can, &json!({}), shown) {
        Ok(Planned::Unmergeable(unmergeable)) => unmergeable,
        other => panic!("not unmergeable: {other:?}"),
    }
}

/// The unmet conditions of a `merge_pull_request` from `can` where the store
/// shows #8 as `pull`, its merge permitted.
fn unmergeable(can: &str, pull: PullShown) -> Unmergeable {
    unmergeable_where(can, &showing(pull))
}

/// The unmet conditions of a `merge_pull_request` of [`mergeable`] where
/// the store shows `merge` of it.
fn unmergeable_by(merge: MergeShown) -> Unmergeable {
    unmergeable_where(
        MERGE,
        &Shown {
            merges: BTreeMap::from([(Number(8), merge)]),
            ..showing(mergeable())
        },
    )
}

/// The store showing `mergeability` of `c0ffee`, the head of [`mergeable`].
fn of_head(mergeability: Mergeability) -> MergeShown {
    MergeShown {
        mergeability,
        ..permitted()
    }
}

/// A review thread that is not resolved.
fn unresolved() -> ThreadIds {
    ThreadIds {
        id: "T1".into(),
        resolved: false,
        comments: vec!["C1".into()],
    }
}

/// A kind of condition that an [`Unmergeable`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held {
    Draft,
    Conflicting,
    ChangesRequested,
    UnresolvedThread,
    Setting,
    Permission,
}

/// The kinds of condition that `unmergeable` holds, in [`Held`]'s order.
fn held(unmergeable: &Unmergeable) -> Vec<Held> {
    [
        (Held::Draft, unmergeable.draft()),
        (Held::Conflicting, unmergeable.conflicting()),
        (
            Held::ChangesRequested,
            unmergeable.changes_requested_by().is_some(),
        ),
        (Held::UnresolvedThread, unmergeable.unresolved_thread()),
        (Held::Setting, unmergeable.setting().is_some()),
        (Held::Permission, unmergeable.permission().is_some()),
    ]
    .into_iter()
    .filter_map(|(kind, is_held)| is_held.then_some(kind))
    .collect()
}

#[test_log::test]
fn each_condition_of_the_merge_skips_it_and_says_why() {
    let approved = |by: &str, commit: &str| Approval {
        by: Login::new(by),
        commit: commit.into(),
    };

    let draft = unmergeable(
        MERGE,
        PullShown {
            draft: true,
            ..mergeable()
        },
    );
    assert_eq!(held(&draft), [Held::Draft]);
    assert_eq!(draft.head(), "c0ffee");
    assert_eq!(draft.why(), "#8 is a draft");

    let conflicting = unmergeable(
        MERGE,
        PullShown {
            conflicting: Some(true),
            ..mergeable()
        },
    );
    assert_eq!(held(&conflicting), [Held::Conflicting]);
    assert_eq!(conflicting.why(), "#8 conflicts with its base branch");

    let changes = unmergeable(
        MERGE,
        PullShown {
            reviews: vec![
                (Login::new("alice"), ReviewState::Approved),
                (Login::new("bob"), ReviewState::ChangesRequested),
                (Login::new("bob"), ReviewState::Commented),
            ],
            ..mergeable()
        },
    );
    assert_eq!(held(&changes), [Held::ChangesRequested]);
    assert_eq!(changes.changes_requested_by(), Some(&Login::new("bob")));
    assert_eq!(changes.why(), "a review of `bob` asks for changes to #8");

    let threads = unmergeable(
        MERGE,
        PullShown {
            threads: vec![unresolved()],
            ..mergeable()
        },
    );
    assert_eq!(held(&threads), [Held::UnresolvedThread]);
    assert_eq!(threads.why(), "#8 has a review thread that is not resolved");

    let settings = [
        (
            "merge_pull_request: { allowed-base-branches: [\"release/*\"] }\n",
            mergeable(),
            UnmetSetting::AllowedBaseBranches {
                base: "main".into(),
            },
            "`allowed-base-branches` does not allow the base branch `main` of #8",
        ),
        (
            "merge_pull_request: { allowed-base-branches: [main], allowed-branches: [\"dependabot/*\"] }\n",
            mergeable(),
            UnmetSetting::AllowedBranches {
                branch: "linewright/7-fix".into(),
            },
            "`allowed-branches` does not allow the branch `linewright/7-fix` of #8",
        ),
        (
            "merge_pull_request: { allowed-base-branches: [main], required-checks: [build, test] }\n",
            PullShown {
                checks: statuses_on(
                    "c0ffee",
                    &[("build", CheckState::Passed), ("test", CheckState::Failed)],
                ),
                ..mergeable()
            },
            UnmetSetting::RequiredChecks {
                check: "test".into(),
            },
            "the check `test` has not succeeded on the head of #8",
        ),
        (
            "merge_pull_request: { allowed-base-branches: [main], required-approvers: [carol, dan] }\n",
            PullShown {
                approvals: vec![approved("carol", "0ld"), approved("erin", "c0ffee")],
                ..mergeable()
            },
            UnmetSetting::RequiredApprovers {
                approvers: vec![Login::new("carol"), Login::new("dan")],
            },
            "none of `carol`, `dan` has approved the head of #8",
        ),
    ];
    for (can, pull, setting, why) in settings {
        let unmet = unmergeable(can, pull);
        assert_eq!(held(&unmet), [Held::Setting]);
        assert_eq!(unmet.setting(), Some(&setting));
        assert_eq!(unmet.why(), why);
    }
}

#[test_log::test]
fn a_merge_that_the_store_does_not_permit_is_skipped_and_says_why() {
    let conflicting = unmergeable_by(of_head(Mergeability::Conflicting));
    assert_eq!(held(&conflicting), [Held::Conflicting]);
    assert_eq!(conflicting.why(), "#8 conflicts with its base branch");

    let not_permitted = [
        (
            of_head(Mergeability::Behind),
            NotPermitted::Behind,
            "#8 is behind its base branch, which requires it up to date",
        ),
        (
            of_head(Mergeability::Blocked {
                requires: vec![
                    Requirement::Approval,
                    Requirement::Check { name: "ci".into() },
                ],
            }),
            NotPermitted::Blocked {
                requires: vec![
                    Requirement::Approval,
                    Requirement::Check { name: "ci".into() },
                ],
            },
            "GitHub requires an approving review and the required check `ci` passing to merge #8",
        ),
        (
            of_head(Mergeability::Blocked { requires: vec![] }),
            NotPermitted::Blocked { requires: vec![] },
            "GitHub does not permit merging #8 under its base branch's rules",
        ),
        (
            of_head(Mergeability::Unknown),
            NotPermitted::Undetermined,
            "GitHub has not said whether #8 can merge",
        ),
        (
            of_head(Mergeability::Draft),
            NotPermitted::Draft,
            "GitHub has not said whether #8 can merge",
        ),
        (
            MergeShown {
                head: "0ld".into(),
                mergeability: Mergeability::Conflicting,
            },
            NotPermitted::HeadMoved,
            "GitHub has not said whether the head `c0ffee` of #8 can merge",
        ),
    ];
    for (merge, permission, why) in not_permitted {
        let unmet = unmergeable_by(merge);
        assert_eq!(held(&unmet), [Held::Permission]);
        assert_eq!(unmet.permission(), Some(&permission));
        assert_eq!(unmet.why(), why);
    }
}

#[test_log::test]
fn a_skipped_merge_holds_every_unmet_condition_and_says_the_first_as_why() {
    let every = unmergeable_where(
        "merge_pull_request: { allowed-base-branches: [\"release/*\"], required-checks: [test] }\n",
        &Shown {
            merges: BTreeMap::from([(Number(8), of_head(Mergeability::Behind))]),
            ..showing(PullShown {
                draft: true,
                conflicting: Some(true),
                reviews: vec![
                    (Login::new("carol"), ReviewState::ChangesRequested),
                    (Login::new("bob"), ReviewState::ChangesRequested),
                ],
                threads: vec![unresolved()],
                ..mergeable()
            })
        },
    );

    assert_eq!(
        held(&every),
        [
            Held::Draft,
            Held::Conflicting,
            Held::ChangesRequested,
            Held::UnresolvedThread,
            Held::Setting,
            Held::Permission
        ]
    );
    assert_eq!(every.changes_requested_by(), Some(&Login::new("carol")));
    assert_eq!(
        every.setting(),
        Some(&UnmetSetting::AllowedBaseBranches {
            base: "main".into()
        })
    );
    assert_eq!(every.permission(), Some(&NotPermitted::Behind));
    assert_eq!(every.why(), "#8 is a draft");
}

#[test_log::test]
fn a_skipped_merge_says_why_by_the_first_unmet_condition_in_order() {
    let thread_and_conflict = unmergeable_where(
        MERGE,
        &Shown {
            merges: BTreeMap::from([(Number(8), of_head(Mergeability::Conflicting))]),
            ..showing(PullShown {
                threads: vec![unresolved()],
                ..mergeable()
            })
        },
    );
    assert_eq!(
        held(&thread_and_conflict),
        [Held::Conflicting, Held::UnresolvedThread]
    );
    assert_eq!(
        thread_and_conflict.why(),
        "#8 has a review thread that is not resolved",
        "a conflict the store's merge shows comes after the review threads"
    );

    let setting_and_conflict = unmergeable_where(
        "merge_pull_request: { allowed-base-branches: [\"release/*\"] }\n",
        &Shown {
            merges: BTreeMap::from([(Number(8), of_head(Mergeability::Conflicting))]),
            ..showing(mergeable())
        },
    );
    assert_eq!(
        held(&setting_and_conflict),
        [Held::Conflicting, Held::Setting]
    );
    assert_eq!(
        setting_and_conflict.why(),
        "`allowed-base-branches` does not allow the base branch `main` of #8",
        "a conflict the store's merge shows comes after the settings"
    );

    let conflict_and_changes = unmergeable(
        MERGE,
        PullShown {
            conflicting: Some(true),
            reviews: vec![(Login::new("bob"), ReviewState::ChangesRequested)],
            ..mergeable()
        },
    );
    assert_eq!(
        conflict_and_changes.why(),
        "#8 conflicts with its base branch",
        "a conflict the pull request shows comes before the reviews"
    );

    let approvers_and_blocked = unmergeable_where(
        "merge_pull_request: { allowed-base-branches: [main], required-approvers: [carol] }\n",
        &Shown {
            merges: BTreeMap::from([(
                Number(8),
                of_head(Mergeability::Blocked {
                    requires: vec![Requirement::Approval],
                }),
            )]),
            ..showing(mergeable())
        },
    );
    assert_eq!(
        held(&approvers_and_blocked),
        [Held::Setting, Held::Permission]
    );
    assert_eq!(
        approvers_and_blocked.why(),
        "none of `carol` has approved the head of #8"
    );
}

#[test_log::test]
fn a_required_check_with_a_failed_check_of_its_name_skips_the_merge_though_another_passed() {
    let unmet = unmergeable(
        "merge_pull_request: { allowed-base-branches: [main], required-checks: [test] }\n",
        PullShown {
            checks: checks_on(
                "c0ffee",
                [
                    status_check("test", CheckState::Passed),
                    no_app_check("test", CheckState::Failed),
                ],
            ),
            ..mergeable()
        },
    );

    assert_eq!(
        unmet.setting(),
        Some(&UnmetSetting::RequiredChecks {
            check: "test".into()
        })
    );
    assert_eq!(
        unmet.why(),
        "the check `test` has not succeeded on the head of #8"
    );
}

#[test_log::test]
fn a_glob_of_branches_is_a_glob_of_paths_where_a_leading_or_trailing_slash_or_bang_is_itself() {
    let allows = |glob: &str, base: &str| {
        let can = format!(
            "merge_pull_request: {{ allowed-base-branches: [{}] }}\n",
            json!(glob)
        );
        let pull = PullShown {
            base: base.into(),
            ..mergeable()
        };
        match merging(&can, &json!({}), pull) {
            Ok(Planned::Unmergeable(unmet)) => !matches!(
                unmet.setting(),
                Some(UnmetSetting::AllowedBaseBranches { .. })
            ),
            _ => true,
        }
    };

    for (glob, allowed, not_allowed) in [
        (
            "release/*",
            &["release/1.x"][..],
            &["release/1.x/fixes", "release"][..],
        ),
        (
            "release/**",
            &["release/1.x", "release/1.x/fixes"],
            &["main"],
        ),
        ("main", &["main"], &["Main", "main2", "x/main"]),
        ("{main,dev}", &["main", "dev"], &["{main,dev}", "test"]),
        ("[!x]*", &["main"], &["xmain", "a/b"]),
        ("\\*", &["*"], &["main"]),
        ("v?", &["v1"], &["v", "v12"]),
        ("/main", &["/main"], &["main"]),
        ("main/", &["main/"], &["main"]),
        ("!main", &["!main"], &["main", "dev"]),
    ] {
        for base in allowed {
            assert!(allows(glob, base), "`{glob}` should allow `{base}`");
        }
        for base in not_allowed {
            assert!(!allows(glob, base), "`{glob}` should not allow `{base}`");
        }
    }
}

#[test_log::test]
fn a_merge_that_fits_every_condition_is_made() {
    let pull = PullShown {
        reviews: vec![
            (Login::new("bob"), ReviewState::ChangesRequested),
            (Login::new("bob"), ReviewState::Approved),
        ],
        threads: vec![ThreadIds {
            id: "T1".into(),
            resolved: true,
            comments: vec!["C1".into()],
        }],
        checks: statuses_on("c0ffee", &[("build", CheckState::Passed)]),
        approvals: vec![Approval {
            by: Login::new("Dan"),
            commit: "c0ffee".into(),
        }],
        ..mergeable()
    };

    let planned = merging(
        "merge_pull_request: { allowed-base-branches: [\"ma*\"], allowed-branches: [\"linewright/*\"], \
         required-checks: [build], required-approvers: [carol, dan] }\n",
        &json!({}),
        pull,
    );

    assert_eq!(
        planned,
        Ok(Planned::Writes(vec![Write::Merge {
            pull: Number(8),
            method: MergeMethod::Merge,
            head: "c0ffee".into(),
        }]))
    );
}

/// The writes of the last output of `outputs`, from `can`, on the run's
/// pull request #8, whose body is `Old.`.
fn writes(can: &str, outputs: &Value) -> Vec<Write> {
    match planned_where(
        can,
        outputs,
        &run_with_pull(),
        &Made::default(),
        &Shown {
            items: BTreeMap::from([(
                Number(8),
                ItemShown {
                    labels: vec![],
                    title: "Fix".into(),
                    body: "Old.".into(),
                    author: Login::new("linewright-bot"),
                    open: true,
                    comments: vec![],
                },
            )]),
            ..showing(mergeable())
        },
    ) {
        Ok(Planned::Writes(writes)) => writes,
        other => panic!("{other:?}"),
    }
}

#[test_log::test]
fn an_update_brings_the_branch_up_to_date_first_then_changes_the_title_and_the_body() {
    let update = |can: &str, update: Value| {
        let mut output = update;
        output["type"] = json!("update_pull_request");
        writes(can, &json!([output]))
    };
    let edited = |body: &str| Write::EditBody {
        pull: Number(8),
        body: body.into(),
    };
    let up_to_date = Write::UpdateBranch {
        pull: Number(8),
        method: crate::domain::UpdateMethod::Merge,
    };

    assert_eq!(
        update(
            "update_pull_request: {}\n",
            json!({ "title": "New", "body": "Now." })
        ),
        [
            Write::EditTitle {
                pull: Number(8),
                title: "New".into(),
            },
            edited("Now."),
        ],
        "the body replaces the old one by default"
    );
    assert_eq!(
        update(
            "update_pull_request: { operation: append }\n",
            json!({ "body": "Now.", "update_branch": true })
        ),
        [up_to_date.clone(), edited("Old.\n\nNow.")]
    );
    assert_eq!(
        update(
            "update_pull_request: { update-branch: true, title: false }\n",
            json!({ "title": "New", "body": "Now.", "operation": "prepend" })
        ),
        [up_to_date, edited("Now.\n\nOld.")]
    );
}

#[test_log::test]
fn closing_a_pull_request_comments_its_body_or_the_settings_comment_then_closes_it() {
    let close = json!([{ "type": "close_pull_request", "body": "Superseded." }]);
    let comment = |body: &str| Write::Comment {
        on: Number(8),
        body: body.into(),
    };
    let closed = Write::ClosePull { pull: Number(8) };

    assert_eq!(
        writes("close_pull_request: {}\n", &close),
        [comment("Superseded."), closed.clone()]
    );
    assert_eq!(
        writes(
            "close_pull_request: { allow-body: false, comment: \"Closed by the pipeline.\" }\n",
            &close
        ),
        [comment("Closed by the pipeline."), closed.clone()]
    );
    assert_eq!(
        writes("close_pull_request: { allow-body: false }\n", &close),
        [closed]
    );
}

#[test_log::test]
fn reviewers_are_asked_by_login_and_team_and_max_counts_each() {
    let add = json!([{ "type": "add_reviewer", "reviewers": ["@alice", "bob"],
        "team_reviewers": ["core"] }]);

    assert_eq!(
        writes("add_reviewer: {}\n", &add),
        [Write::RequestReview {
            pull: Number(8),
            reviewers: vec![Login::new("alice"), Login::new("bob")],
            teams: vec!["core".into()],
        }]
    );
    assert_eq!(
        sent_back("add_reviewer: { max: 2 }\n", &add),
        ["its `add_reviewer` outputs list 3 accounts and teams, and the stage may list at most 2"]
    );
}

#[test_log::test]
fn a_review_that_asks_for_changes_without_a_body_goes_back() {
    let reasons = sent_back(
        "submit_pull_request_review: {}\n",
        &json!([{ "type": "submit_pull_request_review", "event": "REQUEST_CHANGES" }]),
    );

    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].contains("a review that asks for changes needs a `body`"),
        "{reasons:?}"
    );
}

/// The comment on line 3 of `src/a.rs`, on `side`, saying `body`.
fn on_line_3(body: &str, side: Side) -> ReviewComment {
    ReviewComment {
        path: "src/a.rs".into(),
        line: 3,
        start_line: None,
        side,
        body: body.into(),
    }
}

#[test_log::test]
fn a_review_comment_is_held_on_the_side_given_or_its_settings() {
    let held = |can: &str, comment: Value| {
        let mut output = json!({ "type": "create_pull_request_review_comment",
            "path": "src/a.rs", "line": 3, "body": "Why?" });
        for (key, value) in comment.as_object().unwrap() {
            output[key] = value.clone();
        }
        planned_where(
            can,
            &json!([output]),
            &run_with_pull(),
            &Made::default(),
            &Shown::default(),
        )
    };

    assert_eq!(
        held("create_pull_request_review_comment: {}\n", json!({})),
        Ok(Planned::Held {
            pull: Number(8),
            comment: on_line_3("Why?", Side::Right),
        })
    );
    assert_eq!(
        held(
            "create_pull_request_review_comment: { side: LEFT }\n",
            json!({})
        ),
        Ok(Planned::Held {
            pull: Number(8),
            comment: on_line_3("Why?", Side::Left),
        })
    );
    assert_eq!(
        held(
            "create_pull_request_review_comment: { side: LEFT }\n",
            json!({ "side": "RIGHT", "start_line": 1 })
        ),
        Ok(Planned::Held {
            pull: Number(8),
            comment: ReviewComment {
                start_line: Some(1),
                ..on_line_3("Why?", Side::Right)
            },
        })
    );
}

const REVIEWS: &str =
    "create_pull_request_review_comment: {}\nsubmit_pull_request_review: {}\nadd_comment: {}\n";

fn comment(body: &str) -> Value {
    json!({ "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
        "body": body })
}

/// The outputs of each of `asked`'s steps, in order, each with whether it
/// has a review.
fn steps(asked: &Asked) -> Vec<(Vec<usize>, bool)> {
    asked
        .steps()
        .iter()
        .map(|step| {
            let review = match step {
                Step::One(_) => false,
                Step::Review(review) => review.review().is_some(),
            };
            (step.outputs(), review)
        })
        .collect()
}

#[test_log::test]
fn a_review_and_its_comments_are_one_step_at_the_reviews_place() {
    let asked = super::asked(
        REVIEWS,
        &json!([
            { "type": "submit_pull_request_review", "event": "APPROVE" },
            { "type": "add_comment", "body": "Reviewed." },
            comment("One."),
            comment("Two."),
        ]),
    );

    assert_eq!(steps(&asked), [(vec![0, 2, 3], true), (vec![1], false)]);
}

#[test_log::test]
fn a_review_whose_comment_needs_a_later_output_waits_for_it() {
    let asked = super::asked(
        "create_pull_request_review_comment: {}\nsubmit_pull_request_review: {}\n\
         add_comment: { max: 2 }\n",
        &json!([
            { "type": "submit_pull_request_review", "event": "APPROVE" },
            { "type": "add_comment", "body": "First.", "output_id": "first" },
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
              "body": "One.", "depends-on": "first" },
            { "type": "add_comment", "body": "Reviewed." },
        ]),
    );

    assert_eq!(
        steps(&asked),
        [(vec![1], false), (vec![0, 2], true), (vec![3], false)]
    );
}

#[test_log::test]
fn comments_without_a_review_on_two_pull_requests_go_last_in_the_order_of_their_first_comments() {
    let on = |pull: u64, body: &str| {
        json!({ "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
            "body": body, "pull_request_number": pull })
    };
    let asked = super::asked(
        "create_pull_request_review_comment: { target: \"*\", max: 3 }\nadd_comment: { max: 2 }\n",
        &json!([
            on(9, "One."),
            { "type": "add_comment", "body": "Reviewed." },
            on(8, "Two."),
            on(9, "Three."),
            { "type": "add_comment", "body": "Done." },
        ]),
    );

    assert_eq!(
        steps(&asked),
        [
            (vec![1], false),
            (vec![4], false),
            (vec![0, 3], false),
            (vec![2], false)
        ]
    );
}

#[test_log::test]
fn held_comments_are_posted_with_the_review_or_else_as_a_comment_review() {
    let mut made = Made::default();
    made.hold(Number(8), on_line_3("One.", Side::Right));
    let review = planned_where(
        REVIEWS,
        &json!([{ "type": "submit_pull_request_review", "event": "APPROVE", "body": "Good." }]),
        &run_with_pull(),
        &made,
        &Shown::default(),
    );
    assert_eq!(
        review,
        Ok(Planned::Writes(vec![Write::Review {
            pull: Number(8),
            review: NewReview {
                event: ReviewEvent::Approve,
                body: "Good.".into(),
                comments: vec![on_line_3("One.", Side::Right)],
            },
        }]))
    );

    let mut posting = Made::default();
    posting.hold(Number(8), on_line_3("One.", Side::Right));
    posting.hold(Number(8), on_line_3("Two.", Side::Right));
    let posted = posting.post_held(Number(8));

    assert_eq!(
        posted,
        Some(Write::Review {
            pull: Number(8),
            review: NewReview {
                event: ReviewEvent::Comment,
                body: String::new(),
                comments: vec![
                    on_line_3("One.", Side::Right),
                    on_line_3("Two.", Side::Right)
                ],
            },
        })
    );
    assert_eq!(posting.held, BTreeMap::new());
    assert_eq!(posting.post_held(Number(8)), None, "nothing is held");
}

#[test_log::test]
fn a_review_is_a_comment_by_default() {
    let review = planned_where(
        "submit_pull_request_review: {}\n",
        &json!([{ "type": "submit_pull_request_review", "body": "Looks fine." }]),
        &run_with_pull(),
        &Made::default(),
        &Shown::default(),
    );

    assert_eq!(
        review,
        Ok(Planned::Writes(vec![Write::Review {
            pull: Number(8),
            review: NewReview {
                event: ReviewEvent::Comment,
                body: "Looks fine.".into(),
                comments: vec![],
            },
        }]))
    );
}

#[test_log::test]
fn a_review_must_give_its_event_where_allowed_events_lacks_comment() {
    let shape = |can: &str| schema(&can_of(can))["items"]["oneOf"][0].clone();
    let requires_event = |of: &Value| of["required"].as_array().unwrap().contains(&json!("event"));

    let approving = shape("submit_pull_request_review: { allowed-events: [APPROVE] }\n");
    let commenting = shape("submit_pull_request_review: { allowed-events: [COMMENT] }\n");

    assert_eq!(approving["properties"]["event"]["enum"], json!(["APPROVE"]));
    assert!(requires_event(&approving));
    assert!(!requires_event(&commenting));
}

#[test_log::test]
fn a_review_comment_whose_start_line_is_not_before_its_line_goes_back() {
    let reasons = sent_back(
        "create_pull_request_review_comment: {}\n",
        &json!([{ "type": "create_pull_request_review_comment", "path": "src/a.rs",
            "line": 3, "start_line": 3, "body": "Why?" }]),
    );

    assert_eq!(
        reasons,
        ["`outputs[0]`: its `start_line` 3 does not come before its `line` 3"]
    );
}

#[test_log::test]
fn a_review_step_waits_on_what_its_outputs_need_and_a_resume_makes_it_whole_again() {
    let with_review = super::asked(
        "create_pull_request_review_comment: { max: 2 }\nsubmit_pull_request_review: {}\nadd_comment: {}\n",
        &json!([
            { "type": "add_comment", "body": "A.", "output_id": "first" },
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
              "body": "One.", "depends-on": "first" },
            { "type": "submit_pull_request_review", "body": "B." }
        ]),
    );
    let without = super::asked(
        "create_pull_request_review_comment: { max: 2 }\nadd_comment: {}\n",
        &json!([comment("One."), comment("Two.")]),
    );
    let review = &with_review.steps()[1];

    assert_eq!(
        with_review.unmet(review, &[false, false, false]),
        Some((1, OutputError::DidNotSucceed { id: "first".into() })),
        "what its own outputs did does not count"
    );
    assert_eq!(with_review.unmet(review, &[true, false, false]), None);
    assert_eq!(with_review.with_dependents(&[1].into()), [1, 2].into());
    assert_eq!(with_review.with_dependents(&[2].into()), [1, 2].into());
    assert_eq!(with_review.with_dependents(&[0].into()), [0, 1, 2].into());
    assert_eq!(without.with_dependents(&[0].into()), [0, 1].into());
}

#[test_log::test]
fn a_cycle_through_a_review_step_shows_the_outputs_that_carry_it_through_the_step() {
    let reasons = sent_back(
        REVIEWS,
        &json!([
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
              "body": "One.", "output_id": "one" },
            { "type": "add_comment", "body": "Commented.", "depends-on": "one",
              "output_id": "said" },
            { "type": "submit_pull_request_review", "body": "B.", "depends-on": "said" }
        ]),
    );

    assert_eq!(
        reasons,
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[2]` → `outputs[1]` → `outputs[0]`"
        ]
    );
}

#[test_log::test]
fn a_review_and_its_comments_on_several_cycles_go_back_once() {
    let reasons = sent_back(
        "create_pull_request_review_comment: { max: 2 }\nsubmit_pull_request_review: {}\n\
         add_comment: { max: 2 }\n",
        &json!([
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
              "body": "One.", "output_id": "one", "depends-on": "said" },
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 4,
              "body": "Two.", "output_id": "two", "depends-on": "also" },
            { "type": "submit_pull_request_review", "body": "B." },
            { "type": "add_comment", "body": "Said.", "output_id": "said", "depends-on": "two" },
            { "type": "add_comment", "body": "Also.", "output_id": "also", "depends-on": "one" }
        ]),
    );

    assert_eq!(
        reasons,
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[1]` → `outputs[4]` → `outputs[0]`"
        ]
    );
}

#[test_log::test]
fn a_review_comment_that_depends_on_its_review_later_in_the_list_starts_the_cycle() {
    let reasons = sent_back(
        REVIEWS,
        &json!([
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
              "body": "One.", "depends-on": "review" },
            { "type": "submit_pull_request_review", "body": "B.", "output_id": "review" }
        ]),
    );

    assert_eq!(
        reasons,
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[1]` → `outputs[0]`"
        ]
    );
}

#[test_log::test]
fn a_review_comment_that_depends_only_on_another_of_its_review_is_no_cycle() {
    let asked = super::asked(
        "create_pull_request_review_comment: { max: 2 }\nsubmit_pull_request_review: {}\n",
        &json!([
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
              "body": "One.", "output_id": "one" },
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 4,
              "body": "Two.", "depends-on": "one" },
            { "type": "submit_pull_request_review", "body": "B." }
        ]),
    );

    assert_eq!(
        asked.steps().iter().map(Step::outputs).collect::<Vec<_>>(),
        [[0, 1, 2]]
    );
}

#[test_log::test]
fn a_cycle_from_a_review_to_its_comment_on_a_cycle_goes_through_the_comment_twice() {
    let reasons = sent_back(
        REVIEWS,
        &json!([
            { "type": "submit_pull_request_review", "body": "B." },
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
              "body": "One.", "output_id": "one", "depends-on": "said" },
            { "type": "add_comment", "body": "Said.", "output_id": "said", "depends-on": "one" }
        ]),
    );

    assert_eq!(
        reasons,
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[1]` → `outputs[2]` → `outputs[1]` → `outputs[0]`"
        ]
    );
}

#[test_log::test]
fn a_review_comment_that_depends_on_itself_is_a_cycle_from_the_first_of_its_step() {
    let reasons = sent_back(
        REVIEWS,
        &json!([
            { "type": "submit_pull_request_review", "body": "B." },
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
              "body": "One.", "output_id": "one", "depends-on": "one" }
        ]),
    );

    assert_eq!(
        reasons,
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[1]` → `outputs[1]` → `outputs[0]`"
        ]
    );
}

#[test_log::test]
fn a_cycle_through_comments_with_no_review_shows_only_the_comments() {
    let reasons = sent_back(
        REVIEWS,
        &json!([
            { "type": "add_comment", "body": "Commented.", "depends-on": "one",
              "output_id": "said" },
            { "type": "create_pull_request_review_comment", "path": "src/a.rs", "line": 3,
              "body": "One.", "output_id": "one", "depends-on": "said" }
        ]),
    );

    assert_eq!(
        reasons,
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[1]` → `outputs[0]`"
        ]
    );
}

/// The step of a review with two comments, `outputs[0]` and `outputs[1]`,
/// and the review, `outputs[2]`.
fn review_of_two() -> (Step, ReviewStep) {
    let asked = super::asked(
        "create_pull_request_review_comment: { max: 2 }\nsubmit_pull_request_review: {}\n",
        &json!([comment("One."), comment("Two."),
            { "type": "submit_pull_request_review", "body": "B." }]),
    );
    let step = asked.steps()[0].clone();
    let Step::Review(review) = step.clone() else {
        panic!("{step:?} is no review's step");
    };
    (step, review)
}

fn failed(error: OutputError) -> End {
    End::Failed { error }
}

#[test_log::test]
fn where_a_comment_of_a_review_fails_each_other_output_of_its_step_fails_with_it() {
    let (_, review) = review_of_two();
    let refused = OutputError::Refused {
        reason: "no line 9".into(),
    };

    assert_eq!(
        review.ended_early(1, &failed(refused.clone())),
        [
            (0, failed(OutputError::CommentFailed)),
            (1, failed(refused)),
            (2, failed(OutputError::CommentFailed)),
        ]
    );
    assert_eq!(
        review.ended_early(
            0,
            &End::Skipped {
                why: "it lacks `go`".into()
            }
        ),
        [
            (
                0,
                failed(OutputError::Refused {
                    reason: "it lacks `go`".into()
                })
            ),
            (1, failed(OutputError::CommentFailed)),
            (2, failed(OutputError::CommentFailed)),
        ],
        "a skipped comment fails its step"
    );
}

#[test_log::test]
fn each_output_of_a_review_ends_as_its_write_and_only_the_review_has_its_warnings() {
    let (_, review) = review_of_two();
    let store = failed(OutputError::Store {
        error: "#8 does not change `src/a.rs`".into(),
    });
    let done = |warnings: &[&str]| End::Done {
        warnings: warnings.iter().map(ToString::to_string).collect(),
    };

    assert_eq!(
        review.ended(&store),
        [(0, store.clone()), (1, store.clone()), (2, store.clone())]
    );
    assert_eq!(
        review.ended(&done(&["late"])),
        [(0, done(&[])), (1, done(&[])), (2, done(&["late"]))]
    );
}

#[test_log::test]
fn a_review_whose_record_keeps_an_output_failed_is_not_made_again() {
    let (step, _) = review_of_two();
    let kept = |ends: Vec<(usize, End)>| ends.into_iter().collect::<BTreeMap<_, _>>();
    let done = End::Done { warnings: vec![] };

    assert_eq!(step.settled(&kept(vec![])), None);
    assert_eq!(step.settled(&kept(vec![(0, done.clone())])), None);
    assert_eq!(
        step.settled(&kept(vec![
            (0, done.clone()),
            (1, failed(OutputError::NothingToPush))
        ])),
        Some(vec![
            (0, done),
            (1, failed(OutputError::NothingToPush)),
            (2, failed(OutputError::CommentFailed)),
        ])
    );
}

fn with_threads() -> PullShown {
    PullShown {
        threads: vec![
            ThreadIds {
                id: "T1".into(),
                resolved: false,
                comments: vec!["C1".into(), "C2".into()],
            },
            ThreadIds {
                id: "T2".into(),
                resolved: true,
                comments: vec!["C3".into()],
            },
        ],
        ..mergeable()
    }
}

#[test_log::test]
fn a_reply_is_posted_in_the_thread_of_its_comment() {
    assert_eq!(
        planned_where(
            "reply_to_pull_request_review_comment: {}\n",
            &json!([{ "type": "reply_to_pull_request_review_comment", "comment_id": "C2",
                "body": "Done." }]),
            &run_with_pull(),
            &Made::default(),
            &showing(with_threads()),
        ),
        Ok(Planned::Writes(vec![Write::Reply {
            pull: Number(8),
            thread: "T1".into(),
            body: "Done.".into(),
        }]))
    );
}

/// What the store shows of the threads `T1`, open on #8, `T2`, resolved
/// on #8, and `T3`, open on #9; and of `T9`, no thread of the repository.
fn showing_threads() -> Shown {
    let thread = |pull: u64, resolved: bool| {
        Some(ThreadShown {
            pull: Number(pull),
            resolved,
        })
    };
    Shown {
        threads: BTreeMap::from([
            ("T1".to_string(), thread(8, false)),
            ("T2".to_string(), thread(8, true)),
            ("T3".to_string(), thread(9, false)),
            ("T9".to_string(), None),
        ]),
        ..Shown::default()
    }
}

/// What a `resolve_pull_request_review_thread` from `can` of the thread
/// `thread` comes to, where the store shows [`showing_threads`].
fn resolving(can: &str, thread: &str) -> Result<Planned, OutputError> {
    planned_where(
        can,
        &json!([{ "type": "resolve_pull_request_review_thread", "thread_id": thread }]),
        &run_with_pull(),
        &Made::default(),
        &showing_threads(),
    )
}

#[test_log::test]
fn a_thread_is_resolved_on_its_pull_request_and_a_resolved_thread_is_already_so() {
    let resolve = |pull: u64, thread: &str| {
        Ok(Planned::Writes(vec![Write::Resolve {
            pull: Number(pull),
            thread: thread.into(),
        }]))
    };

    assert_eq!(
        resolving("resolve_pull_request_review_thread: {}\n", "T1"),
        resolve(8, "T1")
    );
    assert_eq!(
        resolving("resolve_pull_request_review_thread: {}\n", "T2"),
        Ok(Planned::Writes(vec![]))
    );
    assert_eq!(
        resolving("resolve_pull_request_review_thread: { target: 9 }\n", "T3"),
        resolve(9, "T3")
    );
    assert_eq!(
        resolving(
            "resolve_pull_request_review_thread: { target: \"*\" }\n",
            "T3"
        ),
        resolve(9, "T3"),
        "with `*`, a thread of any pull request, on its own"
    );
}

#[test_log::test]
fn a_thread_of_another_pull_request_than_the_target_is_not_resolved() {
    assert_eq!(
        resolving("resolve_pull_request_review_thread: {}\n", "T3"),
        Err(OutputError::Refused {
            reason: "no thread of #8 has the ID `T3`".into()
        })
    );
    assert_eq!(
        resolving("resolve_pull_request_review_thread: {}\n", "T9"),
        Err(OutputError::Refused {
            reason: "no thread of #8 has the ID `T9`".into()
        })
    );
    assert_eq!(
        resolving(
            "resolve_pull_request_review_thread: { target: \"*\" }\n",
            "T9"
        ),
        Err(OutputError::Refused {
            reason: "no thread of the repository has the ID `T9`".into()
        })
    );
}

#[test_log::test]
fn a_thread_with_target_any_needs_no_pull_request_of_the_run() {
    assert_eq!(
        planned_where(
            "resolve_pull_request_review_thread: { target: \"*\" }\n",
            &json!([{ "type": "resolve_pull_request_review_thread", "thread_id": "T3" }]),
            &run_on_issue(),
            &Made::default(),
            &showing_threads(),
        ),
        Ok(Planned::Writes(vec![Write::Resolve {
            pull: Number(9),
            thread: "T3".into(),
        }]))
    );
}

#[test_log::test]
fn with_target_any_a_thread_must_fit_the_settings_on_its_own_pull_request() {
    let required = |can: &str, run: &RunFacts| {
        let can = can_of(can);
        let asked = check(
            &json!({ "outcome": "done", "outputs": [
                { "type": "resolve_pull_request_review_thread", "thread_id": "T3" }
            ] }),
            &can,
            &repo(),
            run,
        )
        .unwrap();
        let requested = &asked.requested()[0];
        requirements(
            requested,
            can.get(requested.output.name()).unwrap(),
            run,
            &Made::default(),
            &showing_threads(),
        )
    };

    assert_eq!(
        required(
            "resolve_pull_request_review_thread: { target: \"*\", required-labels: [ok] }\n",
            &run_with_pull()
        ),
        Ok(vec![Required {
            item: Number(9),
            labels: vec!["ok".into()],
            title_prefix: None,
            author: None,
        }])
    );
    assert_eq!(
        required(
            "resolve_pull_request_review_thread: { target: \"*\" }\n",
            &run_on_issue()
        ),
        Ok(vec![]),
        "a run without a pull request"
    );
}

/// What the check against the store reads, and sends back, of `outputs`
/// from `can`, where it shows #8 [`with_threads`] and [`showing_threads`].
fn store_checked(can: &str, outputs: &Value) -> (Reads, Vec<String>) {
    let can = can_of(can);
    let asked = check(
        &json!({ "outcome": "done", "outputs": outputs }),
        &can,
        &repo(),
        &run_with_pull(),
    )
    .unwrap();
    let shown = Shown {
        pulls: showing(with_threads()).pulls,
        ..showing_threads()
    };
    let reasons = store_reasons(&asked, &can, &run_with_pull(), &shown)
        .iter()
        .map(Reason::to_string)
        .collect();
    (store_reads(&asked, &can, &run_with_pull()), reasons)
}

#[test_log::test]
fn a_comment_or_a_thread_that_the_pull_request_lacks_goes_back_with_its_part() {
    let (reads, reasons) = store_checked(
        "reply_to_pull_request_review_comment: { max: 2 }\nresolve_pull_request_review_thread: { max: 3 }\n",
        &json!([
            { "type": "reply_to_pull_request_review_comment", "comment_id": "C3", "body": "A." },
            { "type": "reply_to_pull_request_review_comment", "comment_id": 99, "body": "B." },
            { "type": "resolve_pull_request_review_thread", "thread_id": "T2" },
            { "type": "resolve_pull_request_review_thread", "thread_id": "T3" },
            { "type": "resolve_pull_request_review_thread", "thread_id": "T9" }
        ]),
    );

    assert_eq!(
        reads,
        Reads {
            pulls: vec![Number(8)],
            threads: vec!["T2".into(), "T3".into(), "T9".into()],
            ..Reads::default()
        },
        "one read of the pull request that the replies name, and one of each thread"
    );
    assert_eq!(
        reasons,
        [
            "no review comment of the pull request has the ID `99`",
            "no thread of the pull request has the ID `T3`",
            "no thread of the pull request has the ID `T9`",
        ]
    );
}

#[test_log::test]
fn with_target_any_a_thread_of_any_pull_request_passes_and_one_of_none_goes_back() {
    let (_, reasons) = store_checked(
        "resolve_pull_request_review_thread: { target: \"*\", max: 2 }\n",
        &json!([
            { "type": "resolve_pull_request_review_thread", "thread_id": "T3" },
            { "type": "resolve_pull_request_review_thread", "thread_id": "T9" }
        ]),
    );

    assert_eq!(reasons, ["no thread of the repository has the ID `T9`"]);
}

#[test_log::test]
fn a_thread_that_the_store_did_not_show_gives_no_reason() {
    let (_, reasons) = store_checked(
        "resolve_pull_request_review_thread: {}\n",
        &json!([{ "type": "resolve_pull_request_review_thread", "thread_id": "T7" }]),
    );

    assert_eq!(reasons, Vec::<String>::new());
}
