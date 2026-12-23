use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::*;
use crate::checks::CheckState;
use crate::domain::{Item, Login, MergeMethod, Mergeability, Number, Required, Requirement};
use crate::outputs::{Made, MergeShown, Planned, PullShown, Shown, can, check, plan};
use crate::settings_file::{self, Value as Setting};
use crate::store::Categories;
use crate::store::changes::ThreadIds;
use crate::store::json::{PullState, ReviewState};
use crate::store::operations::{RepoFacts, RunFacts};
use crate::testing::statuses_on;

const MERGE: &str = "merge_pull_request: { allowed-base-branches: [main] }\n";

/// The pull request #8 from `linewright/7-fix` into `main`, open and ready
/// to merge, its head `c0ffee`.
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

/// The store showing `mergeability` of `c0ffee`.
fn of_head(mergeability: Mergeability) -> MergeShown {
    MergeShown {
        head: "c0ffee".into(),
        mergeability,
    }
}

/// The unmet conditions of a `merge_pull_request` of #8 from `can`, where
/// the store shows #8 as `pull` and `merge` of it.
fn unmergeable(can_text: &str, pull: PullShown, merge: MergeShown) -> Unmergeable {
    let mapping = settings_file::parse(can_text).unwrap();
    let (can, problems) = can("a", Setting::Mapping(mapping));
    assert_eq!(problems, Vec::<String>::new());
    let repo = RepoFacts {
        categories: Categories::Labels,
        default_branch: "main".into(),
        required_label: None,
        linewright: Login::new("linewright-bot"),
        merge_methods: [MergeMethod::Merge].into_iter().collect(),
    };
    let run = RunFacts {
        item: Some(Item::Issue(Number(7))),
        branch: Some("linewright/7-fix".into()),
        pull: Some(Number(8)),
        ..RunFacts::default()
    };
    let asked = check(
        &json!({ "outcome": "done", "outputs": [{ "type": "merge_pull_request" }] }),
        &can,
        &repo,
        &run,
    )
    .unwrap();
    let requested = asked.requested().last().unwrap();
    let settings = can.get(requested.output.name()).unwrap();
    let shown = Shown {
        pulls: BTreeMap::from([(Number(8), pull)]),
        merges: BTreeMap::from([(Number(8), merge)]),
        ..Shown::default()
    };
    match plan(requested, settings, &run, &repo, &Made::default(), &shown) {
        Ok(Planned::Unmergeable(unmergeable)) => unmergeable,
        other => panic!("not unmergeable: {other:?}"),
    }
}

fn draft() -> PullShown {
    PullShown {
        draft: true,
        ..mergeable()
    }
}

fn changes_requested() -> PullShown {
    PullShown {
        reviews: vec![(Login::new("bob"), ReviewState::ChangesRequested)],
        ..mergeable()
    }
}

fn unresolved() -> PullShown {
    PullShown {
        threads: vec![ThreadIds {
            id: "T1".into(),
            resolved: false,
            comments: vec!["C1".into()],
        }],
        ..mergeable()
    }
}

/// The text of the notice that `candidate` gives, whatever the checks.
fn notice_text(unmergeable: &Unmergeable) -> Option<String> {
    match candidate(unmergeable)? {
        Candidate::Now(notice) => Some(notice.reasons.text()),
        Candidate::OnceSettled(notice) => panic!("waits for settled checks: {notice:?}"),
    }
}

#[test_log::test]
fn each_unmet_condition_is_the_notice_of_its_reason() {
    let cases = [
        (
            unmergeable(MERGE, draft(), of_head(Mergeability::Draft)),
            "it is a draft",
        ),
        (
            unmergeable(MERGE, mergeable(), of_head(Mergeability::Draft)),
            "it is a draft",
        ),
        (
            unmergeable(
                MERGE,
                PullShown {
                    conflicting: Some(true),
                    ..mergeable()
                },
                of_head(Mergeability::Clean),
            ),
            "it conflicts with its base branch",
        ),
        (
            unmergeable(MERGE, mergeable(), of_head(Mergeability::Conflicting)),
            "it conflicts with its base branch",
        ),
        (
            unmergeable(MERGE, changes_requested(), of_head(Mergeability::Clean)),
            "a review requests changes",
        ),
        (
            unmergeable(MERGE, unresolved(), of_head(Mergeability::Clean)),
            "it has unresolved review threads",
        ),
    ];
    for (unmergeable, reason) in cases {
        assert_eq!(
            notice_text(&unmergeable),
            Some(format!(
                "Linewright did not merge this pull request: {reason}."
            )),
            "{unmergeable:?}"
        );
    }
}

#[test_log::test]
fn the_reasons_of_a_notice_are_in_order_from_a_draft_to_the_permission() {
    let every = unmergeable(
        MERGE,
        PullShown {
            draft: true,
            conflicting: Some(true),
            ..PullShown {
                reviews: changes_requested().reviews,
                ..unresolved()
            }
        },
        of_head(Mergeability::Behind),
    );

    assert_eq!(
        notice_text(&every).as_deref(),
        Some(
            "Linewright did not merge this pull request: it is a draft; it conflicts with its \
             base branch; a review requests changes; it has unresolved review threads; GitHub \
             does not permit merging it."
        )
    );
}

#[test_log::test]
fn a_pull_request_that_does_not_fit_the_outputs_settings_is_no_notice() {
    let unmet = unmergeable(
        "merge_pull_request: { allowed-base-branches: [release] }\n",
        unresolved(),
        of_head(Mergeability::Behind),
    );

    assert_eq!(candidate(&unmet), None);
}

#[test_log::test]
fn the_permission_alone_is_a_notice_only_once_the_heads_checks_settle() {
    let refusals = [
        of_head(Mergeability::Behind),
        of_head(Mergeability::Blocked {
            requires: vec![Requirement::Approval],
        }),
        of_head(Mergeability::Unknown),
        MergeShown {
            head: "decaf".into(),
            mergeability: Mergeability::Clean,
        },
    ];
    for merge in refusals {
        let unmet = unmergeable(MERGE, mergeable(), merge);
        let Some(Candidate::OnceSettled(notice)) = candidate(&unmet) else {
            panic!("not a notice once settled: {unmet:?}");
        };
        assert_eq!(notice.head, CommitId::from("c0ffee"));
        assert_eq!(
            notice.reasons.text(),
            "Linewright did not merge this pull request: GitHub does not permit merging it."
        );
    }
}

/// The checks on `commit`, one check `ci` in `state`, with nothing
/// required and every workflow run finished.
fn checks_of(commit: &str, state: CheckState) -> ChecksRead {
    ChecksRead {
        checks: statuses_on(commit, &[("ci", state)]),
        required: Required::Read(BTreeSet::new()),
        unfinished: vec![],
    }
}

#[test_log::test]
fn a_notice_once_settled_is_given_only_where_the_checks_on_its_head_settled() {
    let notice = Notice {
        head: CommitId::from("c0ffee"),
        reasons: NoticeReasons::new([NoticeReason::NotPermitted]).unwrap(),
    };
    let once_settled = || Candidate::OnceSettled(notice.clone());

    assert!(once_settled().waits_for_checks());
    assert_eq!(
        once_settled().given(Some(&checks_of("c0ffee", CheckState::Failed))),
        Some(notice.clone()),
        "settled, if failed"
    );
    assert_eq!(
        once_settled().given(Some(&checks_of("c0ffee", CheckState::Running))),
        None,
        "still running"
    );
    assert_eq!(
        once_settled().given(Some(&checks_of("decaf", CheckState::Passed))),
        None,
        "of another head"
    );
    assert_eq!(once_settled().given(None), None, "not read");
    let now = Candidate::Now(notice.clone());
    assert!(!now.waits_for_checks());
    assert_eq!(now.given(None), Some(notice));
}

#[test_log::test]
fn the_permission_with_another_condition_is_a_notice_whatever_the_checks() {
    let unmet = unmergeable(MERGE, unresolved(), of_head(Mergeability::Unknown));

    assert_eq!(
        notice_text(&unmet).as_deref(),
        Some(
            "Linewright did not merge this pull request: it has unresolved review threads; \
             GitHub does not permit merging it."
        )
    );
}

fn noticed(head: &str, reasons: &[NoticeReason], comment: &str) -> MergeNotice {
    MergeNotice {
        notice: Notice {
            head: CommitId::from(head),
            reasons: NoticeReasons::new(reasons.iter().copied()).unwrap(),
        },
        comment: CommentId(comment.into()),
    }
}

#[test_log::test]
fn a_notice_is_posted_unless_linewrights_latest_comment_is_the_same_notice() {
    let threads = [NoticeReason::UnresolvedThreads];
    let last = noticed("c0ffee", &threads, "IC_1");
    let notice = &last.notice;
    let latest = CommentId("IC_1".into());

    assert!(
        !to_post(notice, Some(&last), Some(&latest)),
        "the same notice"
    );
    assert!(to_post(notice, None, Some(&latest)), "no notice recorded");
    assert!(to_post(notice, Some(&last), None), "the notice was deleted");
    assert!(
        to_post(notice, Some(&last), Some(&CommentId("IC_2".into()))),
        "Linewright commented later"
    );
    assert!(
        to_post(
            notice,
            Some(&noticed("decaf", &threads, "IC_1")),
            Some(&latest)
        ),
        "a new head"
    );
    assert!(
        to_post(
            notice,
            Some(&noticed(
                "c0ffee",
                &[NoticeReason::UnresolvedThreads, NoticeReason::NotPermitted],
                "IC_1"
            )),
            Some(&latest)
        ),
        "new reasons"
    );
}

#[test_log::test]
fn reasons_are_each_given_once_in_order() {
    let reasons = NoticeReasons::new([
        NoticeReason::NotPermitted,
        NoticeReason::Draft,
        NoticeReason::NotPermitted,
    ])
    .unwrap();

    assert_eq!(
        reasons.text(),
        "Linewright did not merge this pull request: it is a draft; GitHub does not permit \
         merging it."
    );
    assert_eq!(NoticeReasons::new([]), None);
}
