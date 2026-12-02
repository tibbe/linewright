use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;
use crate::domain::{Item, Login, Number};
use crate::settings_file::{self, Value as Setting};
use crate::store::Categories;
use crate::store::operations::{
    FileIssue, Label, Missing, OpenPull, Reason, RepoFacts, RunFacts, Write,
};

/// The `can` of the mapping `text`, which has no problem.
fn can_of(text: &str) -> Can {
    let mapping = settings_file::parse(text).unwrap();
    let (can, problems) = can("a", Setting::Mapping(mapping));
    assert_eq!(problems, Vec::<String>::new());
    can
}

/// What `check` sends back of `outputs`, from the outputs of `can`, each
/// reason in its words.
fn sent_back(can: &str, outputs: &Value) -> Vec<String> {
    match check(
        &json!({ "outcome": "done", "outputs": outputs }),
        &can_of(can),
    ) {
        Ok(asked) => panic!("not sent back: {asked:?}"),
        Err(reasons) => reasons.iter().map(Reason::to_string).collect(),
    }
}

fn asked(can: &str, outputs: &Value) -> Asked {
    check(
        &json!({ "outcome": "done", "outputs": outputs }),
        &can_of(can),
    )
    .unwrap()
}

#[test_log::test]
fn a_result_without_outputs_asks_for_none() {
    let asked = check(&json!({ "outcome": "done" }), &can_of("add_comment: {}\n")).unwrap();

    assert_eq!(asked.requested(), []);
}

#[test_log::test]
fn more_of_an_output_than_its_max_goes_back_with_its_part() {
    let comment = json!({ "type": "add_comment", "body": "B" });

    assert_eq!(
        sent_back("add_comment: {}\n", &json!([comment, comment])),
        ["it asks for 2 `add_comment` outputs, and the stage may ask for at most 1"]
    );
    assert_eq!(
        sent_back(
            "add_labels: {}\n",
            &json!(
                std::iter::repeat_n(json!({ "type": "add_labels", "labels": ["a"] }), 6)
                    .collect::<Vec<_>>()
            )
        ),
        ["it asks for 6 `add_labels` outputs, and the stage may ask for at most 5"],
        "`add_labels` takes 5 by default"
    );
}

#[test_log::test]
fn an_id_that_two_outputs_share_goes_back_with_its_key() {
    let issue = |id: &str| {
        json!({ "type": "create_issue", "title": "T", "body": "", "temporary_id": id,
            "output_id": "same" })
    };

    assert_eq!(
        sent_back(
            "create_issue: { max: 3 }\n",
            &json!([issue("lw_one"), issue("lw_one"), issue("lw_two")])
        ),
        [
            "two of its outputs have the `output_id` `same`",
            "two of its outputs have the `temporary_id` `lw_one`",
        ]
    );
}

#[test_log::test]
fn a_depends_on_that_names_no_earlier_output_goes_back() {
    assert_eq!(
        sent_back(
            "add_comment: { max: 2 }\n",
            &json!([
                { "type": "add_comment", "body": "A", "depends-on": "b" },
                { "type": "add_comment", "body": "B", "output_id": "b" }
            ])
        ),
        ["no earlier output has the `output_id` `b`"]
    );
}

#[test_log::test]
fn a_temporary_id_that_no_create_issue_has_goes_back() {
    assert_eq!(
        sent_back(
            "link_sub_issue: {}\ncreate_issue: {}\nadd_comment: {}\n",
            &json!([
                { "type": "create_issue", "title": "T", "body": "", "blocked_by": ["lw_gone"] },
                { "type": "link_sub_issue", "parent_issue_number": 1, "sub_issue_number": "lw_lost" },
                { "type": "add_comment", "body": "See #lw_missing." }
            ])
        ),
        [
            "no `create_issue` of the result has the `temporary_id` `lw_gone`",
            "no `create_issue` of the result has the `temporary_id` `lw_lost`",
            "no `create_issue` of the result has the `temporary_id` `lw_missing`",
        ]
    );
}

#[test_log::test]
fn a_temporary_id_is_lw_and_3_to_8_letters_or_digits() {
    for id in ["lw_abc", "lw_a1b2c3d4", "#lw_abc"] {
        assert!(TemporaryId::named(id).is_some(), "{id}");
    }
    for id in ["lw_ab", "lw_abcdefghi", "lw_a_bc", "abc"] {
        assert_eq!(TemporaryId::named(id), None, "{id}");
    }
}

#[test_log::test]
fn a_number_that_is_no_whole_number_goes_back() {
    let reasons = sent_back(
        "link_sub_issue: {}\n",
        &json!([{ "type": "link_sub_issue", "parent_issue_number": 1, "sub_issue_number": 12.5 }]),
    );

    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].contains("12.5 is neither an item's whole number nor a `temporary_id`"),
        "{reasons:?}"
    );
}

#[test_log::test]
fn an_output_that_waits_for_a_later_issue_is_made_after_it() {
    let asked = asked(
        "create_issue: { max: 2 }\nlink_sub_issue: {}\nadd_comment: {}\n",
        &json!([
            { "type": "link_sub_issue", "parent_issue_number": 1, "sub_issue_number": "lw_bbb",
              "output_id": "link" },
            { "type": "add_comment", "body": "Filed.", "depends-on": "link" },
            { "type": "create_issue", "title": "A", "body": "", "blocked_by": "lw_bbb" },
            { "type": "create_issue", "title": "B", "body": "See #lw_bbb.", "temporary_id": "lw_bbb" }
        ]),
    );

    assert_eq!(asked.order(), [2, 3, 0, 1]);
    assert_eq!(asked.prerequisites(0), [3]);
    assert_eq!(asked.prerequisites(1), [0]);
    assert_eq!(
        asked.prerequisites(3),
        Vec::<usize>::new(),
        "an issue neither waits for its own `temporary_id` nor for one that blocks it"
    );
    assert_eq!(
        asked.unmet(1, &[false, false, true, true]),
        Some(OutputError::DidNotSucceed { id: "link".into() })
    );
    assert_eq!(
        asked.unmet(0, &[false, false, true, false]),
        Some(OutputError::NotFiled {
            id: temporary("lw_bbb")
        })
    );
    assert_eq!(asked.unmet(0, &[false, false, false, true]), None);
    assert_eq!(
        asked.with_dependents(&[3].into()),
        [0, 1, 3].into(),
        "what fails takes what needs it with it"
    );
}

fn temporary(id: &str) -> TemporaryId {
    TemporaryId::named(id).unwrap()
}

fn run_on_issue() -> RunFacts {
    RunFacts {
        item: Some(Item::Issue(Number(7))),
        branch: Some("linewright/7-fix".into()),
        ..RunFacts::default()
    }
}

fn repo() -> RepoFacts {
    RepoFacts {
        categories: Categories::Labels,
        default_branch: "main".into(),
        required_label: Some("linewright".into()),
    }
}

/// The writes of the last output of `outputs`, from `can`, with what
/// `made` filed.
fn planned(
    can: &str,
    outputs: &Value,
    run: &RunFacts,
    made: &Made,
) -> Result<Vec<Write>, OutputError> {
    let can = can_of(can);
    let asked = check(&json!({ "outcome": "done", "outputs": outputs }), &can).unwrap();
    let requested = asked.requested().last().unwrap();
    let settings = can.get(requested.output.name()).unwrap();
    plan(requested, settings, run, &repo(), made)
}

fn label(name: &str, missing: Missing) -> Label {
    Label {
        name: name.into(),
        missing,
    }
}

#[test_log::test]
fn an_issue_is_filed_with_its_settings_and_the_numbers_of_the_issues_filed() {
    let made = Made {
        filed: BTreeMap::from([(temporary("lw_first"), Number(20))]),
        blocked: vec![(Number(18), temporary("lw_second"))],
    };

    let writes = planned(
        "create_issue: { max: 2, title-prefix: \"[x] \", labels: [triage], assignees: [\"@alice\"] }\n",
        &json!([{ "type": "create_issue", "title": "Do A", "body": "", "temporary_id": "lw_first" },
            { "type": "create_issue", "title": "Do B", "body": "After #lw_first.",
            "labels": "bug", "blocked_by": ["lw_first", 3], "temporary_id": "lw_second" }]),
        &run_on_issue(),
        &made,
    )
    .unwrap();

    assert_eq!(
        writes,
        [Write::FileIssue(FileIssue {
            temporary_id: Some(temporary("lw_second")),
            title: "[x] Do B".into(),
            body: "After #20.".into(),
            labels: vec![
                label("bug", Missing::Fail),
                label("triage", Missing::Fail),
                label("linewright", Missing::Create),
            ],
            assignees: vec![Login::new("alice")],
            fields: vec![],
            blocked_by: vec![Number(20), Number(3)],
            blocks: vec![Number(18)],
        })]
    );
}

#[test_log::test]
fn a_pull_request_pushes_then_opens_with_its_settings_and_fixes_the_runs_issue() {
    let writes = planned(
        "create_pull_request: { labels: [agent], reviewers: [bob], title-prefix: \"lw: \" }\n",
        &json!([{ "type": "create_pull_request", "title": "Fix", "body": "It works.\n" }]),
        &run_on_issue(),
        &Made::default(),
    )
    .unwrap();

    assert_eq!(
        writes,
        [
            Write::Push {
                branch: "linewright/7-fix".into(),
                base: Some("main".into()),
            },
            Write::OpenPull(OpenPull {
                branch: "linewright/7-fix".into(),
                title: "lw: Fix".into(),
                body: "It works.\n\nFixes #7".into(),
                draft: true,
                labels: vec![
                    label("agent", Missing::Fail),
                    label("linewright", Missing::Create)
                ],
                reviewers: vec![Login::new("bob")],
            }),
        ]
    );
}

/// The item and the label of `write`, which adds a label.
fn added(write: &Write) -> (Number, &Label) {
    match write {
        Write::AddLabel { on, label } => (*on, label),
        other @ (Write::Comment { .. }
        | Write::EditComment { .. }
        | Write::FileIssue(_)
        | Write::LinkSubIssue { .. }
        | Write::CloseIssue { .. }
        | Write::ClosePull { .. }
        | Write::RemoveLabel { .. }
        | Write::SetType { .. }
        | Write::Assign { .. }
        | Write::Push { .. }
        | Write::PushToPull { .. }
        | Write::OpenPull(_)
        | Write::EditBody { .. }
        | Write::UpdateBranch { .. }
        | Write::Ready { .. }
        | Write::Merge { .. }
        | Write::Reply { .. }
        | Write::RequestReview { .. }) => panic!("{other:?}"),
    }
}

#[test_log::test]
fn the_target_says_which_item_an_output_writes_to() {
    let labels = json!([{ "type": "add_labels", "labels": ["a"], "item_number": 9 }]);
    let on = |can: &str, run: &RunFacts| {
        planned(can, &labels, run, &Made::default()).map(|writes| added(&writes[0]).0)
    };

    assert_eq!(on("add_labels: {}\n", &run_on_issue()), Ok(Number(7)));
    assert_eq!(
        on("add_labels: { target: 3 }\n", &run_on_issue()),
        Ok(Number(3))
    );
    assert_eq!(
        on("add_labels: { target: \"*\" }\n", &run_on_issue()),
        Ok(Number(9))
    );
    assert_eq!(
        on("add_labels: {}\n", &RunFacts::default()),
        Err(OutputError::Lacks { needs: Needs::Item })
    );
}

#[test_log::test]
fn a_label_is_created_where_missing_only_with_create_if_missing() {
    let labels = json!([{ "type": "add_labels", "labels": ["a"] }]);
    let missing = |can: &str| {
        added(&planned(can, &labels, &run_on_issue(), &Made::default()).unwrap()[0])
            .1
            .missing
    };

    assert_eq!(missing("add_labels: {}\n"), Missing::Fail);
    assert_eq!(
        missing("add_labels: { create-if-missing: true }\n"),
        Missing::Create
    );
}

#[test_log::test]
fn a_sub_issue_of_the_triggering_item_names_the_filed_issue() {
    let made = Made {
        filed: BTreeMap::from([(temporary("lw_sub"), Number(21))]),
        blocked: vec![],
    };

    let outputs = json!([
        { "type": "create_issue", "title": "A", "body": "", "temporary_id": "lw_sub" },
        { "type": "link_sub_issue", "parent_issue_number": 99, "sub_issue_number": "lw_sub" }
    ]);
    let can = "create_issue: {}\nlink_sub_issue: {}\n";

    let writes = planned(can, &outputs, &run_on_issue(), &made);
    let unfiled = planned(can, &outputs, &run_on_issue(), &Made::default());

    assert_eq!(
        writes,
        Ok(vec![Write::LinkSubIssue {
            parent: Number(7),
            sub: Number(21),
        }])
    );
    assert_eq!(
        unfiled,
        Err(OutputError::NotFiled {
            id: temporary("lw_sub")
        })
    );
}

#[test_log::test]
fn a_comment_with_an_allowed_id_edits_that_comment() {
    let writes = planned(
        "add_comment: { target: \"*\", allows-comment-ids: [IC_5] }\n",
        &json!([{ "type": "add_comment", "body": "Now.", "item_number": 7, "comment_id": "IC_5" }]),
        &run_on_issue(),
        &Made::default(),
    );

    assert_eq!(
        writes,
        Ok(vec![Write::EditComment {
            comment: "IC_5".into(),
            body: "Now.".into(),
        }])
    );
}

#[test_log::test]
fn marking_ready_marks_the_runs_pull_request_then_comments_the_reason() {
    let run = RunFacts {
        pull: Some(Number(8)),
        ..run_on_issue()
    };

    let writes = planned(
        "mark_pull_request_as_ready_for_review: {}\n",
        &json!([{ "type": "mark_pull_request_as_ready_for_review", "reason": "Checks pass." }]),
        &run,
        &Made::default(),
    );

    assert_eq!(
        writes,
        Ok(vec![
            Write::Ready { pull: Number(8) },
            Write::Comment {
                on: Number(8),
                body: "Checks pass.".into(),
            },
        ])
    );
}

#[test_log::test]
fn an_item_that_does_not_fit_the_required_settings_says_why() {
    let can = can_of("add_comment: { required-labels: [bug], required-title-prefix: \"[x]\" }\n");
    let asked = check(
        &json!({ "outcome": "done", "outputs": [{ "type": "add_comment", "body": "B" }] }),
        &can,
    )
    .unwrap();
    let requested = &asked.requested()[0];
    let required = requirements(
        requested,
        can.get(OutputName::AddComment).unwrap(),
        &run_on_issue(),
        &Made::default(),
    )
    .unwrap();
    let shown = |labels: &[&str], title: &str| ItemShown {
        labels: labels.iter().map(ToString::to_string).collect(),
        title: title.into(),
        author: Login::new("alice"),
    };

    assert_eq!(required.len(), 1);
    assert_eq!(required[0].fits(&shown(&["bug"], "[x] Crash")), None);
    assert_eq!(
        required[0].fits(&shown(&[], "[x] Crash")).as_deref(),
        Some("#7 does not have the label `bug`")
    );
    assert_eq!(
        required[0].fits(&shown(&["bug"], "Crash")).as_deref(),
        Some("the title of #7 does not start with `[x]`")
    );
}
