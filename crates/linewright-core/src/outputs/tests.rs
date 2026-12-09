use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use super::*;
use crate::domain::{Item, Login, MergeMethod, Number};
use crate::settings_file::{self, Value as Setting};
use crate::store::json::IssueState;
use crate::store::operations::{
    CloseAs, FileIssue, IssueUpdate, Label, Missing, OpenPull, Reason, RepoFacts, RunFacts, Write,
};
use crate::store::{
    Categories, HideReason, IssueFieldDefinition, IssueStatus, Milestone, MilestoneChange,
    StatusCategory,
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
        &repo(),
        &RunFacts::default(),
    ) {
        Ok(asked) => panic!("not sent back: {asked:?}"),
        Err(reasons) => reasons.iter().map(Reason::to_string).collect(),
    }
}

fn asked(can: &str, outputs: &Value) -> Asked {
    check(
        &json!({ "outcome": "done", "outputs": outputs }),
        &can_of(can),
        &repo(),
        &RunFacts::default(),
    )
    .unwrap()
}

#[test_log::test]
fn a_result_without_outputs_asks_for_none() {
    let asked = check(
        &json!({ "outcome": "done" }),
        &can_of("add_comment: {}\n"),
        &repo(),
        &RunFacts::default(),
    )
    .unwrap();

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
fn a_depends_on_that_names_no_output_of_the_result_goes_back() {
    assert_eq!(
        sent_back(
            "add_comment: { max: 2 }\n",
            &json!([
                { "type": "add_comment", "body": "A", "depends-on": "b" },
                { "type": "add_comment", "body": "B", "output_id": "c" }
            ])
        ),
        ["no output of the result has the `output_id` `b`"]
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
    for id in ["lw_abc", "lw_a1b2c3d4"] {
        assert!(TemporaryId::named(id).is_some(), "{id}");
    }
    for id in ["lw_ab", "lw_abcdefghi", "lw_a_bc", "abc", "#lw_abc"] {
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
fn an_output_that_names_the_temporary_id_of_a_later_issue_waits_for_it() {
    let asked = asked(
        "create_issue: {}\nadd_comment: {}\n",
        &json!([
            { "type": "add_comment", "body": "Filed #lw_abc." },
            { "type": "create_issue", "title": "T", "body": "", "temporary_id": "lw_abc" }
        ]),
    );
    let made = Made {
        filed: BTreeMap::from([(temporary("lw_abc"), Number(20))]),
        ..Made::default()
    };

    assert_eq!(asked.steps(), [Step::One(1), Step::One(0)]);
    assert_eq!(
        asked.unmet(&Step::One(0), &[false, false]),
        Some((
            0,
            OutputError::NotFiled {
                id: temporary("lw_abc")
            }
        ))
    );
    assert_eq!(
        planned(
            "create_issue: {}\nadd_comment: {}\n",
            &json!([
                { "type": "create_issue", "title": "T", "body": "", "temporary_id": "lw_abc" },
                { "type": "add_comment", "body": "Filed #lw_abc." }
            ]),
            &run_on_issue(),
            &made
        ),
        Ok(vec![Write::Comment {
            on: Number(7),
            body: "Filed #20.".into(),
        }])
    );
}

#[test_log::test]
fn a_depends_on_a_later_output_makes_that_one_first_and_the_others_keep_their_order() {
    let asked = asked(
        "add_comment: { max: 4 }\n",
        &json!([
            { "type": "add_comment", "body": "A", "depends-on": "c" },
            { "type": "add_comment", "body": "B" },
            { "type": "add_comment", "body": "C", "output_id": "c", "depends-on": "d" },
            { "type": "add_comment", "body": "D", "output_id": "d" }
        ]),
    );

    assert_eq!(
        asked.steps(),
        [Step::One(1), Step::One(3), Step::One(2), Step::One(0)]
    );
}

/// The `can` of `count` comments.
fn comments_can(count: usize) -> String {
    format!("add_comment: {{ max: {count} }}\n")
}

/// `count` comments, where each depends on those that `edges`, each from
/// a place to a place, names.
fn comments_depending(count: usize, edges: &[(usize, usize)]) -> Value {
    let outputs: Vec<Value> = (0..count)
        .map(|at| {
            let needs: Vec<String> = edges
                .iter()
                .filter(|(from, _)| *from == at)
                .map(|(_, to)| format!("o{to}"))
                .collect();
            json!({ "type": "add_comment", "body": "B", "output_id": format!("o{at}"),
                "depends-on": needs })
        })
        .collect();
    json!(outputs)
}

/// The reasons of a result of `count` comments, where each depends on those
/// that `edges` names by their places.
fn sent_back_with(count: usize, edges: &[(usize, usize)]) -> Vec<String> {
    sent_back(&comments_can(count), &comments_depending(count, edges))
}

#[test_log::test]
fn outputs_that_depend_on_each_other_in_a_cycle_go_back_with_its_path() {
    assert_eq!(
        sent_back_with(4, &[(0, 2), (2, 0)]),
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[2]` → `outputs[0]`"
        ]
    );
    assert_eq!(
        sent_back_with(4, &[(3, 3)]),
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[3]` → `outputs[3]`"
        ],
        "an output that depends on itself is a cycle"
    );
    assert_eq!(
        sent_back(
            "create_issue: {}\n",
            &json!([{ "type": "create_issue", "title": "T", "body": "See #lw_abc.",
                "temporary_id": "lw_abc" }])
        ),
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[0]`"
        ],
        "so is an issue that names its own `temporary_id`"
    );
}

#[test_log::test]
fn each_group_goes_back_once_in_the_order_of_their_first_outputs() {
    assert_eq!(
        sent_back_with(6, &[(5, 3), (3, 5), (0, 1), (1, 2), (2, 0)]),
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[1]` → `outputs[2]` → `outputs[0]`",
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[3]` → `outputs[5]` → `outputs[3]`",
        ]
    );
    assert_eq!(
        sent_back_with(5, &[(4, 3), (3, 1), (1, 4)]),
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[1]` → `outputs[4]` → `outputs[3]` → `outputs[1]`"
        ],
        "the first output of the group in the list starts its cycle"
    );
}

#[test_log::test]
fn a_group_goes_back_with_its_shortest_cycle_through_its_first_output() {
    assert_eq!(
        sent_back_with(3, &[(0, 1), (0, 2), (1, 0), (2, 1), (1, 2), (2, 2)]),
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[1]` → `outputs[0]`"
        ]
    );
}

#[test_log::test]
fn of_two_cycles_as_short_the_one_earlier_in_the_list_where_they_first_differ_goes_back() {
    assert_eq!(
        sent_back_with(5, &[(0, 2), (0, 1), (2, 3), (1, 4), (3, 0), (4, 0)]),
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[1]` → `outputs[4]` → `outputs[0]`"
        ]
    );
}

/// By trying each path in turn, the shortest closed path from the first of
/// each group of the `count` outputs that `edges` joins back to it, the
/// earliest in the list where two are as short, as a reason shows it.
fn tried_cycles(count: usize, edges: &[(usize, usize)]) -> Vec<String> {
    let mut reaches = vec![vec![false; count]; count];
    for &(from, to) in edges {
        reaches[from][to] = true;
    }
    for via in 0..count {
        for from in 0..count {
            for to in 0..count {
                reaches[from][to] |= reaches[from][via] && reaches[via][to];
            }
        }
    }
    let mut needs = vec![BTreeSet::new(); count];
    for &(from, to) in edges {
        needs[from].insert(to);
    }
    (0..count)
        .filter(|&first| {
            reaches[first][first] && (0..first).all(|before| !(reaches[first][before] && reaches[before][first]))
        })
        .map(|first| {
            let mut path = vec![first];
            assert!(
                (1..=count).any(|length| {
                    path.truncate(1);
                    closes_in(&mut path, length, &needs)
                }),
                "an output that reaches itself is on a cycle"
            );
            let places: Vec<String> = path
                .iter()
                .chain([&first])
                .map(|at| format!("`outputs[{at}]`"))
                .collect();
            format!(
                "its outputs depend on each other in a cycle, so none of them can be made first: {}",
                places.join(" → ")
            )
        })
        .collect()
}

/// Whether `path` goes on, through outputs that it does not hold, to
/// `length` outputs whose last needs its first, taking the earliest
/// such outputs into `path`.
fn closes_in(path: &mut Vec<usize>, length: usize, needs: &[BTreeSet<usize>]) -> bool {
    let last = path[path.len() - 1];
    if path.len() == length {
        return needs[last].contains(&path[0]);
    }
    for &next in &needs[last] {
        if !path.contains(&next) {
            path.push(next);
            if closes_in(path, length, needs) {
                return true;
            }
            path.pop();
        }
    }
    false
}

proptest::proptest! {
    #[test_log::test]
    fn each_group_goes_back_with_the_cycle_that_trying_each_path_finds(
        edges in proptest::collection::vec((0..7usize, 0..7usize), 0..16),
    ) {
        let reasons = match check(
            &json!({ "outcome": "done", "outputs": comments_depending(7, &edges) }),
            &can_of(&comments_can(7)),
            &repo(),
            &RunFacts::default(),
        ) {
            Ok(_) => vec![],
            Err(reasons) => reasons.iter().map(Reason::to_string).collect(),
        };
        proptest::prop_assert_eq!(reasons, tried_cycles(7, &edges));
    }
}

#[test_log::test]
fn outputs_that_all_depend_on_each_other_go_back_with_one_shortest_cycle_within_bounds() {
    let count = 300;
    let edges: Vec<(usize, usize)> = (0..count)
        .flat_map(|from| {
            (0..count)
                .filter(move |&to| to != from)
                .map(move |to| (from, to))
        })
        .collect();

    let bound = u64::try_from(count * (count + edges.len())).expect("the bound fits");
    let reasons = super::cycles::within_steps(bound, || sent_back_with(count, &edges));

    assert_eq!(
        reasons,
        [
            "its outputs depend on each other in a cycle, so none of them can be made first: \
             `outputs[0]` → `outputs[1]` → `outputs[0]`"
        ]
    );
}

proptest::proptest! {
    #[test_log::test]
    fn each_output_is_made_after_what_it_depends_on_and_the_first_ready_one_each_time(
        edges in proptest::collection::vec((0..12usize, 0..12usize), 0..30),
        rank in proptest::strategy::Strategy::prop_shuffle(proptest::strategy::Just(
            (0..12usize).collect::<Vec<_>>()
        )),
    ) {
        let count = 12;
        let acyclic: Vec<(usize, usize)> = edges
            .into_iter()
            .filter(|&(from, to)| rank[from] > rank[to])
            .collect();
        let asked = asked(&comments_can(count), &comments_depending(count, &acyclic));

        let mut done = vec![false; count];
        for step in asked.steps() {
            let Step::One(made) = *step else {
                panic!("{step:?} is not one output");
            };
            let ready = |at: usize| {
                !done[at] && acyclic.iter().all(|&(from, to)| from != at || done[to])
            };
            proptest::prop_assert!(ready(made), "{made} made before what it depends on");
            proptest::prop_assert_eq!((0..count).find(|&at| ready(at)), Some(made));
            done[made] = true;
        }
        proptest::prop_assert!(done.iter().all(|&made| made));
    }
}

#[test_log::test]
fn an_output_that_names_an_earlier_issue_needs_it_filed() {
    let asked = asked(
        "create_issue: { max: 3 }\nlink_sub_issue: {}\nadd_comment: {}\n",
        &json!([
            { "type": "create_issue", "title": "B", "body": "", "temporary_id": "lw_bbb" },
            { "type": "create_issue", "title": "A", "body": "", "blocked_by": "lw_bbb",
              "temporary_id": "lw_aaa" },
            { "type": "create_issue", "title": "C", "body": "After #lw_aaa." },
            { "type": "link_sub_issue", "parent_issue_number": 1, "sub_issue_number": "lw_bbb",
              "output_id": "link" },
            { "type": "add_comment", "body": "Filed.", "depends-on": "link" }
        ]),
    );

    let none = [false; 5];
    assert_eq!(
        asked.steps(),
        (0..5).map(Step::One).collect::<Vec<_>>(),
        "the order of the result"
    );
    assert_eq!(
        asked.unmet(&Step::One(1), &none),
        Some((
            1,
            OutputError::NotFiled {
                id: temporary("lw_bbb")
            }
        )),
        "an issue blocked by an issue that was not filed fails without a try"
    );
    assert_eq!(
        asked.unmet(&Step::One(2), &[true, false, false, false, false]),
        Some((
            2,
            OutputError::NotFiled {
                id: temporary("lw_aaa")
            }
        )),
        "an issue whose body names an issue that was not filed fails without a try"
    );
    assert_eq!(
        asked.unmet(&Step::One(3), &none),
        Some((
            3,
            OutputError::NotFiled {
                id: temporary("lw_bbb")
            }
        ))
    );
    assert_eq!(
        asked.unmet(&Step::One(4), &none),
        Some((4, OutputError::DidNotSucceed { id: "link".into() }))
    );
    assert_eq!(
        asked.unmet(&Step::One(3), &[true, false, false, false, false]),
        None
    );
    assert_eq!(
        asked.with_dependents(&[0].into()),
        [0, 1, 2, 3, 4].into(),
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
        linewright: Login::new("linewright-bot"),
        merge_methods: [MergeMethod::Merge, MergeMethod::Squash]
            .into_iter()
            .collect(),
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
    match planned_where(can, outputs, run, made, &Shown::default())? {
        Planned::Writes(writes) => Ok(writes),
        Planned::Skip(why) => panic!("skipped: {why}"),
        Planned::Held { .. } => panic!("held"),
    }
}

/// What the last output of `outputs`, from `can`, comes to, with what
/// `made` filed, where the store shows `shown`.
fn planned_where(
    can: &str,
    outputs: &Value,
    run: &RunFacts,
    made: &Made,
    shown: &Shown,
) -> Result<Planned, OutputError> {
    let can = can_of(can);
    let asked = check(
        &json!({ "outcome": "done", "outputs": outputs }),
        &can,
        &repo(),
        run,
    )
    .unwrap();
    let requested = asked.requested().last().unwrap();
    let settings = can.get(requested.output.name()).unwrap();
    plan(requested, settings, run, &repo(), made, shown)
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
        ..Made::default()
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
        | Write::UpdateIssue(_)
        | Write::HideComment { .. }
        | Write::ClosePull { .. }
        | Write::RemoveLabel { .. }
        | Write::SetType { .. }
        | Write::SetStatus { .. }
        | Write::SetField { .. }
        | Write::Assign { .. }
        | Write::Unassign { .. }
        | Write::Push { .. }
        | Write::PushToPull { .. }
        | Write::OpenPull(_)
        | Write::EditBody { .. }
        | Write::EditTitle { .. }
        | Write::UpdateBranch { .. }
        | Write::Ready { .. }
        | Write::Merge { .. }
        | Write::Reply { .. }
        | Write::Resolve { .. }
        | Write::RequestReview { .. }
        | Write::Review { .. }) => panic!("{other:?}"),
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
        ..Made::default()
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
        &repo(),
        &RunFacts::default(),
    )
    .unwrap();
    let requested = &asked.requested()[0];
    let required = requirements(
        requested,
        can.get(OutputName::AddComment).unwrap(),
        &run_on_issue(),
        &Made::default(),
        &Shown::default(),
    )
    .unwrap();
    let shown = |labels: &[&str], title: &str| ItemShown {
        labels: labels.iter().map(ToString::to_string).collect(),
        title: title.into(),
        body: String::new(),
        author: Login::new("alice"),
        open: true,
        comments: vec![],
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

/// The store showing the issue #7, open where `open` says, with `body`.
fn showing_issue(body: &str, open: bool) -> Shown {
    Shown {
        items: BTreeMap::from([(
            Number(7),
            ItemShown {
                labels: vec![],
                title: "Crash".into(),
                body: body.into(),
                author: Login::new("alice"),
                open,
                comments: vec!["IC_1".into()],
            },
        )]),
        ..Shown::default()
    }
}

/// The body that an `update_issue` from `can` gives #7, whose body is
/// `old`.
fn updated_body(can: &str, update: &Value, old: &str) -> Option<String> {
    let mut output = update.clone();
    output["type"] = json!("update_issue");
    match planned_where(
        can,
        &json!([output]),
        &run_on_issue(),
        &Made::default(),
        &showing_issue(old, true),
    ) {
        Ok(Planned::Writes(writes)) => match &writes[..] {
            [Write::UpdateIssue(updated)] => updated.body.clone(),
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}

#[test_log::test]
fn an_issue_update_changes_only_what_its_settings_allow() {
    let update = json!([{ "type": "update_issue", "title": "New", "body": "More.",
        "status": "closed", "labels": ["bug"], "assignees": ["@alice"], "milestone": 3 }]);
    let only = |can: &str| planned(can, &update, &run_on_issue(), &Made::default()).unwrap();

    assert_eq!(
        only("update_issue: {}\n"),
        [Write::UpdateIssue(IssueUpdate {
            issue: Number(7),
            title: None,
            body: None,
            state: None,
            labels: Some(vec![label("bug", Missing::Fail)]),
            assignees: Some(vec![Login::new("alice"), Login::new("linewright-bot")]),
            milestone: Some(MilestoneChange::Set(Number(3))),
        })],
        "`title`, `body` and `status` are `false` by default"
    );
    assert_eq!(
        only("update_issue: { title: true, body: true, status: true, operation: replace }\n"),
        [Write::UpdateIssue(IssueUpdate {
            issue: Number(7),
            title: Some("New".into()),
            body: Some("More.".into()),
            state: Some(IssueState::Closed),
            labels: Some(vec![label("bug", Missing::Fail)]),
            assignees: Some(vec![Login::new("alice"), Login::new("linewright-bot")]),
            milestone: Some(MilestoneChange::Set(Number(3))),
        })]
    );
}

#[test_log::test]
fn an_issue_update_puts_its_body_where_its_operation_says() {
    let can = "update_issue: { body: true }\n";
    let island = "<!-- linewright:island -->\nNow.\n<!-- /linewright:island -->";

    assert_eq!(
        updated_body(can, &json!({ "body": "Now." }), "Before."),
        Some("Before.\n\nNow.".into()),
        "`append` by default"
    );
    assert_eq!(
        updated_body(
            "update_issue: { body: true, operation: prepend }\n",
            &json!({ "body": "Now." }),
            "Before."
        ),
        Some("Now.\n\nBefore.".into()),
        "the setting where the agent gives none"
    );
    assert_eq!(
        updated_body(
            can,
            &json!({ "body": "Now.", "operation": "replace-island" }),
            "Before."
        ),
        Some(format!("Before.\n\n{island}"))
    );
    assert_eq!(
        updated_body(
            can,
            &json!({ "body": "Now.", "operation": "replace-island" }),
            "Before.\n\n<!-- linewright:island -->\nThen.\n<!-- /linewright:island -->\n\nAfter."
        ),
        Some(format!("Before.\n\n{island}\n\nAfter."))
    );
}

#[test_log::test]
fn a_milestone_is_named_by_its_number_or_its_title() {
    let shown = Shown {
        milestones: vec![Milestone {
            number: Number(2),
            title: "v1.0".into(),
        }],
        ..Shown::default()
    };
    let milestone = |given: Value, showing: &Shown| {
        let mut output = json!({ "type": "assign_milestone", "issue_number": 9 });
        output
            .as_object_mut()
            .unwrap()
            .extend(given.as_object().unwrap().clone());
        planned_where(
            "assign_milestone: {}\n",
            &json!([output]),
            &run_on_issue(),
            &Made::default(),
            showing,
        )
        .map(|planned| match planned {
            Planned::Writes(writes) => match &writes[..] {
                [Write::UpdateIssue(update)] => (update.issue, update.milestone),
                other => panic!("{other:?}"),
            },
            Planned::Skip(why) => panic!("skipped: {why}"),
            Planned::Held { .. } => panic!("held"),
        })
    };

    assert_eq!(
        milestone(json!({ "milestone_number": 5 }), &Shown::default()),
        Ok((Number(7), Some(MilestoneChange::Set(Number(5))))),
        "the triggering issue, not the number the agent gives"
    );
    assert_eq!(
        milestone(json!({ "milestone_title": "v1.0" }), &shown),
        Ok((Number(7), Some(MilestoneChange::Set(Number(2)))))
    );
    assert_eq!(
        milestone(json!({ "milestone_title": "v2.0" }), &shown),
        Err(OutputError::Refused {
            reason: "the repository has no milestone `v2.0`: its milestones are `v1.0`".into()
        })
    );
    let unnamed = sent_back(
        "assign_milestone: {}\n",
        &json!([{ "type": "assign_milestone", "issue_number": 9 }]),
    );
    assert!(
        unnamed[0].ends_with("it gives neither `milestone_number` nor `milestone_title`"),
        "{unnamed:?}"
    );
}

#[test_log::test]
fn closing_an_issue_comments_then_closes_with_its_reason() {
    let close = |can: &str, output: Value| {
        planned(can, &json!([output]), &run_on_issue(), &Made::default()).unwrap()
    };
    let closed = |close_as| Write::CloseIssue {
        issue: Number(7),
        close_as,
    };
    let comment = Write::Comment {
        on: Number(7),
        body: "Fixed in #8.".into(),
    };

    assert_eq!(
        close(
            "close_issue: {}\n",
            json!({ "type": "close_issue", "body": "Fixed in #8." })
        ),
        [comment.clone(), closed(CloseAs::Completed)]
    );
    assert_eq!(
        close(
            "close_issue: { state-reason: not_planned }\n",
            json!({ "type": "close_issue", "body": "Fixed in #8.", "duplicate_of": 3 })
        ),
        [comment, closed(CloseAs::NotPlanned)],
        "`state-reason` where the agent gives none"
    );
    assert_eq!(
        close(
            "close_issue: { allow-body: false }\n",
            json!({ "type": "close_issue", "body": "Fixed in #8.", "duplicate_of": 3,
                "state_reason": "duplicate" })
        ),
        [closed(CloseAs::Duplicate {
            of: Some(Number(3))
        })]
    );
}

#[test_log::test]
fn a_hidden_comment_is_spam_unless_said_and_skipped_where_its_reason_is_not_allowed() {
    let hide = |can: &str, output: Value| {
        planned_where(
            can,
            &json!([output]),
            &run_on_issue(),
            &Made::default(),
            &showing_issue("", true),
        )
    };

    assert_eq!(
        hide(
            "hide_comment: {}\n",
            json!({ "type": "hide_comment", "comment_id": "IC_1" })
        ),
        Ok(Planned::Writes(vec![Write::HideComment {
            comment: "IC_1".into(),
            reason: HideReason::Spam,
        }]))
    );
    assert_eq!(
        hide(
            "hide_comment: { allowed-reasons: [OUTDATED] }\n",
            json!({ "type": "hide_comment", "comment_id": "IC_1" })
        ),
        Ok(Planned::Skip(
            "`allowed-reasons` lacks the reason `SPAM`".into()
        ))
    );
    assert_eq!(
        hide(
            "hide_comment: { allowed-reasons: [OUTDATED] }\n",
            json!({ "type": "hide_comment", "comment_id": "IC_1", "reason": "ABUSE" })
        ),
        Ok(Planned::Skip(
            "`allowed-reasons` lacks the reason `ABUSE`".into()
        )),
        "a reason that the agent gives is skipped too, not sent back"
    );
    assert_eq!(
        hide(
            "hide_comment: {}\n",
            json!({ "type": "hide_comment", "comment_id": "IC_9" })
        ),
        Err(OutputError::Refused {
            reason: "the comment `IC_9` is not on #7".into()
        }),
        "the comment is on the item of its `target`"
    );
}

#[test_log::test]
fn assigning_counts_each_account_named_against_its_max() {
    let assign = json!({ "type": "assign_to_user", "issue_number": 7,
        "assignees": ["@alice", "bob"], "assignee": "carol" });

    assert_eq!(
        sent_back("assign_to_user: { max: 2 }\n", &json!([assign])),
        [
            "its `assign_to_user` outputs name 3 accounts and teams, and the stage may name at most 2"
        ]
    );
    assert_eq!(
        planned(
            "assign_to_user: { max: 3 }\n",
            &json!([assign]),
            &run_on_issue(),
            &Made::default()
        ),
        Ok(vec![Write::Assign {
            on: Number(7),
            people: vec![Login::new("alice"), Login::new("bob"), Login::new("carol")],
        }])
    );
}

#[test_log::test]
fn linewright_stays_assigned_to_the_items_that_its_run_holds() {
    let unassigned = planned(
        "unassign_from_user: { target: \"*\" }\n",
        &json!([{ "type": "unassign_from_user", "issue_number": 9,
            "assignees": ["linewright-bot", "@bob"] }]),
        &run_on_issue(),
        &Made::default(),
    );
    let held = planned(
        "unassign_from_user: {}\n",
        &json!([{ "type": "unassign_from_user", "assignee": "linewright-bot" }]),
        &run_on_issue(),
        &Made::default(),
    );
    let replaced = planned(
        "update_issue: {}\n",
        &json!([{ "type": "update_issue", "assignees": ["alice"] }]),
        &run_on_issue(),
        &Made::default(),
    );

    assert_eq!(
        unassigned,
        Ok(vec![Write::Unassign {
            on: Number(9),
            people: vec![Login::new("linewright-bot"), Login::new("bob")],
        }]),
        "an item that the run does not hold"
    );
    assert_eq!(held, Ok(vec![]));
    assert_eq!(
        replaced,
        Ok(vec![Write::UpdateIssue(IssueUpdate {
            assignees: Some(vec![Login::new("alice"), Login::new("linewright-bot")]),
            ..IssueUpdate::of(Number(7))
        })])
    );
}

fn with_types(types: &[&str]) -> RepoFacts {
    RepoFacts {
        categories: Categories::IssueTypes(types.iter().map(ToString::to_string).collect()),
        ..repo()
    }
}

#[test_log::test]
fn an_issue_type_that_the_repository_lacks_goes_back_with_its_part() {
    let typed = |issue_type: &str, repo: &RepoFacts| {
        check(
            &json!({ "outcome": "done", "outputs": [
                { "type": "set_issue_type", "issue_type": issue_type }
            ] }),
            &can_of("set_issue_type: {}\n"),
            repo,
            &RunFacts::default(),
        )
        .map(|_| ())
        .map_err(|reasons| reasons.iter().map(Reason::to_string).collect::<Vec<_>>())
    };

    assert_eq!(
        typed("Epic", &with_types(&["Bug", "Feature"])),
        Err(vec![
            "its `issue_type` is `Epic`, and the repository's issue types are `Bug`, `Feature`"
                .to_string()
        ])
    );
    assert_eq!(
        typed("Epic", &repo()),
        Err(vec![
            "its `issue_type` is `Epic`, and the repository has no issue types".to_string()
        ])
    );
    assert_eq!(typed("bug", &with_types(&["Bug"])), Ok(()));
    assert_eq!(typed("ärger", &with_types(&["Ärger"])), Ok(()));
    assert_eq!(typed("", &repo()), Ok(()), "an empty type clears it");
}

#[test_log::test]
fn an_issue_type_is_written_as_the_repository_spells_it_and_empty_clears_it() {
    let typed = |issue_type: &str| {
        let can = can_of("set_issue_type: {}\n");
        let repo = with_types(&["Bug"]);
        let asked = check(
            &json!({ "outcome": "done", "outputs": [
                { "type": "set_issue_type", "issue_type": issue_type }
            ] }),
            &can,
            &repo,
            &RunFacts::default(),
        )
        .unwrap();
        let requested = &asked.requested()[0];
        plan(
            requested,
            can.get(OutputName::SetIssueType).unwrap(),
            &run_on_issue(),
            &repo,
            &Made::default(),
            &Shown::default(),
        )
    };

    assert_eq!(
        typed("bug"),
        Ok(Planned::Writes(vec![Write::SetType {
            issue: Number(7),
            issue_type: Some("Bug".into()),
        }]))
    );
    assert_eq!(
        typed(""),
        Ok(Planned::Writes(vec![Write::SetType {
            issue: Number(7),
            issue_type: None,
        }]))
    );
}

#[test_log::test]
fn a_status_whose_effect_the_setting_no_longer_allows_at_the_write_is_skipped() {
    let statuses = vec![
        IssueStatus {
            id: 1,
            name: "In progress".into(),
            category: StatusCategory::Started,
        },
        IssueStatus {
            id: 2,
            name: "Done".into(),
            category: StatusCategory::Completed,
        },
        IssueStatus {
            id: 3,
            name: "Überprüfung".into(),
            category: StatusCategory::Started,
        },
    ];
    let status = |can: &str, given: Value, open: bool| {
        planned_where(
            can,
            &json!([{ "type": "set_issue_status", "status": given }]),
            &run_on_issue(),
            &Made::default(),
            &Shown {
                statuses: statuses.clone(),
                ..showing_issue("", open)
            },
        )
    };
    let set = |index: usize| {
        Ok(Planned::Writes(vec![Write::SetStatus {
            issue: Number(7),
            status: statuses[index].clone(),
            duplicate_of: None,
        }]))
    };

    assert_eq!(
        status("set_issue_status: {}\n", json!("in progress"), true),
        set(0)
    );
    assert_eq!(
        status("set_issue_status: {}\n", json!("überprüfung"), true),
        set(2)
    );
    assert_eq!(
        status("set_issue_status: {}\n", json!("Done"), true),
        Ok(Planned::Skip(
            "the status `Done` would close #7, which is open now, and `allow-close` is false"
                .into()
        ))
    );
    assert_eq!(
        status(
            "set_issue_status: { allow-close: true }\n",
            json!("Done"),
            true
        ),
        set(1)
    );
    assert_eq!(
        status("set_issue_status: {}\n", json!("In progress"), false),
        Ok(Planned::Skip(
            "the status `In progress` would open #7, which is closed now, and `allow-reopen` is false"
                .into()
        ))
    );
    assert_eq!(
        status(
            "set_issue_status: { allow-reopen: true }\n",
            json!("In progress"),
            false
        ),
        set(0)
    );
    assert_eq!(
        status("set_issue_status: {}\n", json!("Blocked"), true),
        Err(OutputError::Refused {
            reason: "the repository has no issue status `Blocked`".into()
        })
    );
}

fn statuses() -> Vec<IssueStatus> {
    vec![
        IssueStatus {
            id: 1,
            name: "In progress".into(),
            category: StatusCategory::Started,
        },
        IssueStatus {
            id: 2,
            name: "Done".into(),
            category: StatusCategory::Completed,
        },
    ]
}

/// What the check against the store sends back of `outputs`, from `can`,
/// where it shows #7 `open` and [`statuses`], with what it reads.
fn status_checked(can: &str, outputs: &Value, open: bool) -> (Reads, Vec<String>) {
    let can = can_of(can);
    let asked = check(
        &json!({ "outcome": "done", "outputs": outputs }),
        &can,
        &repo(),
        &run_on_issue(),
    )
    .unwrap();
    let shown = Shown {
        statuses: statuses(),
        ..showing_issue("", open)
    };
    let reasons = store_reasons(&asked, &can, &run_on_issue(), &shown)
        .iter()
        .map(Reason::to_string)
        .collect();
    (store_reads(&asked, &can, &run_on_issue()), reasons)
}

#[test_log::test]
fn a_status_that_would_close_an_open_issue_without_allow_close_goes_back() {
    let done = json!([{ "type": "set_issue_status", "status": "done" }]);

    assert_eq!(
        status_checked("set_issue_status: {}\n", &done, true),
        (
            Reads {
                items: vec![Number(7)],
                statuses: true,
                ..Reads::default()
            },
            vec![
                "the status `done` would close the issue #7, and the stage may not close an issue"
                    .to_string()
            ]
        )
    );
    assert_eq!(
        status_checked("set_issue_status: { allow-close: true }\n", &done, true).1,
        Vec::<String>::new()
    );
    assert_eq!(
        status_checked("set_issue_status: {}\n", &done, false).1,
        Vec::<String>::new(),
        "a closed issue stays closed"
    );
}

#[test_log::test]
fn a_status_that_would_open_a_closed_issue_without_allow_reopen_goes_back() {
    let started = json!([{ "type": "set_issue_status", "status": "In progress" }]);

    assert_eq!(
        status_checked("set_issue_status: {}\n", &started, false).1,
        [
            "the status `In progress` would open the closed issue #7, and the stage may not open a \
          closed issue"
        ]
    );
    assert_eq!(
        status_checked(
            "set_issue_status: { allow-reopen: true }\n",
            &started,
            false
        )
        .1,
        Vec::<String>::new()
    );
    assert_eq!(
        status_checked("set_issue_status: {}\n", &started, true).1,
        Vec::<String>::new()
    );
}

#[test_log::test]
fn a_status_on_an_issue_that_the_result_files_counts_it_open_and_names_it_by_its_temporary_id() {
    let (reads, reasons) = status_checked(
        "create_issue: {}\nset_issue_status: { target: \"*\" }\n",
        &json!([
            { "type": "create_issue", "title": "T", "body": "", "temporary_id": "lw_new" },
            { "type": "set_issue_status", "status": "Done", "issue_number": "lw_new" },
            { "type": "set_issue_status", "status": "In progress", "issue_number": "lw_new" }
        ]),
        false,
    );

    assert_eq!(
        reads,
        Reads {
            statuses: true,
            ..Reads::default()
        },
        "nothing to read of the issue"
    );
    assert_eq!(
        reasons,
        ["the status `Done` would close the issue #lw_new, and the stage may not close an issue"]
    );
}

#[test_log::test]
fn a_status_that_the_repository_lacks_or_an_issue_that_cannot_be_read_gives_no_reason() {
    let can = can_of("set_issue_status: {}\n");
    let asked = check(
        &json!({ "outcome": "done", "outputs": [
            { "type": "set_issue_status", "status": "Done" }
        ] }),
        &can,
        &repo(),
        &run_on_issue(),
    )
    .unwrap();

    assert_eq!(
        store_reasons(&asked, &can, &run_on_issue(), &showing_issue("", true)),
        [],
        "no statuses shown"
    );
    assert_eq!(
        store_reasons(
            &asked,
            &can,
            &run_on_issue(),
            &Shown {
                statuses: statuses(),
                ..Shown::default()
            }
        ),
        [],
        "no issue shown"
    );
}

#[test_log::test]
fn a_field_is_named_by_its_name_or_its_id_and_held_to_the_allowed_fields() {
    let shown = Shown {
        fields: vec![IssueFieldDefinition {
            name: "Priority".into(),
            node_id: "IFT_1".into(),
        }],
        ..Shown::default()
    };
    let field = |can: &str, output: Value| {
        planned_where(
            can,
            &json!([output]),
            &run_on_issue(),
            &Made::default(),
            &shown,
        )
    };
    let set = Ok(Planned::Writes(vec![Write::SetField {
        issue: Number(7),
        field: IssueField {
            name: "Priority".into(),
            value: FieldValue::Text("High".into()),
        },
    }]));

    assert_eq!(
        field(
            "set_issue_field: {}\n",
            json!({ "type": "set_issue_field", "field_node_id": "IFT_1", "value": "High" })
        ),
        set
    );
    assert_eq!(
        field(
            "set_issue_field: { allowed-fields: [Priority] }\n",
            json!({ "type": "set_issue_field", "field_name": "Priority", "value": "High" })
        ),
        set
    );
    assert_eq!(
        field(
            "set_issue_field: {}\n",
            json!({ "type": "set_issue_field", "field_node_id": "IFT_2", "value": "High" })
        ),
        Err(OutputError::Refused {
            reason: "the repository has no issue field with the ID `IFT_2`".into()
        })
    );
}

#[test_log::test]
fn the_schema_limits_types_statuses_and_fields_to_those_allowed() {
    let shape = |can: &str| schema(&can_of(can))["items"]["oneOf"][0].clone();

    let fields = shape("set_issue_field: { allowed-fields: [Priority] }\n");
    let type_fits = |issue_type: &str| {
        refused_at(
            "set_issue_type: { allowed: [Bug] }\n",
            &json!([{ "type": "set_issue_type", "issue_type": issue_type }]),
        )
        .is_empty()
    };

    assert!(type_fits("Bug"));
    assert!(type_fits("bug"));
    assert!(type_fits(""));
    assert!(!type_fits("Task"));
    assert_eq!(
        fields["properties"]["field_name"]["enum"],
        json!(["Priority"])
    );
    assert_eq!(fields["properties"].get("field_node_id"), None);
    assert!(
        fields["required"]
            .as_array()
            .unwrap()
            .contains(&json!("field_name"))
    );
}

#[test_log::test]
fn a_login_that_an_assignment_gives_with_an_at_is_held_to_allowed_and_blocked() {
    let fits = |can: &str, login: &str| {
        refused_at(
            can,
            &json!([{ "type": "assign_to_user", "issue_number": 7, "assignees": [login] }]),
        )
        .is_empty()
    };
    let blocked = "assign_to_user: { blocked: [\"ali*\"] }\n";
    let allowed = "assign_to_user: { allowed: [bob] }\n";

    assert!(!fits(blocked, "alice"));
    assert!(!fits(blocked, "@Alice"));
    assert!(fits(blocked, "bob"));
    assert!(fits(allowed, "bob"));
    assert!(fits(allowed, "@BOB"));
    assert!(!fits(allowed, "bobby"));
    assert!(!fits(allowed, "@@bob"));
}

#[test_log::test]
fn a_glob_of_names_matches_the_whole_name_whatever_its_case_and_only_star_is_special() {
    let fits = |glob: &str, label: &str| {
        refused_at(
            &format!("add_labels: {{ allowed: [{}] }}\n", json!(glob)),
            &json!([{ "type": "add_labels", "labels": [label] }]),
        )
        .is_empty()
    };

    for (glob, label) in [
        ("area/*", "area/ui"),
        ("area/*", "Area/UI/forms"),
        ("area/*", "area/"),
        ("*[bot]", "dependabot[bot]"),
        ("a?c", "a?c"),
        ("ÄRGER*", "ärger-x"),
        ("ΣΊΣΥΦΟΣ", "σίσυφος"),
        ("a.b+(c)", "A.B+(C)"),
        ("$^\\|{}", "$^\\|{}"),
        ("\u{10400}", "\u{10428}"),
    ] {
        assert!(fits(glob, label), "`{glob}` should match `{label}`");
    }
    for (glob, label) in [
        ("area/*", "area"),
        ("area/*", "x/area/ui"),
        ("*[bot]", "dependabotb"),
        ("a?c", "abc"),
        ("a[b]c", "abc"),
        ("a.b", "axb"),
        ("bug", "bugs"),
    ] {
        assert!(!fits(glob, label), "`{glob}` should not match `{label}`");
    }
}

#[test_log::test]
fn a_letter_with_case_variants_beyond_the_basic_plane_is_an_alternative_not_a_class() {
    let labels = schema(&can_of("add_labels: { allowed: [\"\u{10400}\"] }\n"))["items"]["oneOf"][0]
        ["properties"]["labels"]["items"]
        .clone();

    assert_eq!(labels["pattern"], "^(?:(?:\u{10400}|\u{10428}))$");
}

#[test_log::test]
fn an_output_on_an_issue_that_the_run_lacks_is_refused_and_one_that_does_not_fit_skipped() {
    let refused = planned(
        "close_issue: {}\n",
        &json!([{ "type": "close_issue", "body": "Done." }]),
        &RunFacts {
            item: Some(Item::Pull(Number(8))),
            ..RunFacts::default()
        },
        &Made::default(),
    );
    let can = can_of("set_issue_type: { required-labels: [bug] }\n");
    let asked = check(
        &json!({ "outcome": "done", "outputs": [
            { "type": "set_issue_type", "issue_type": "" }
        ] }),
        &can,
        &repo(),
        &RunFacts::default(),
    )
    .unwrap();
    let required = requirements(
        &asked.requested()[0],
        can.get(OutputName::SetIssueType).unwrap(),
        &run_on_issue(),
        &Made::default(),
        &Shown::default(),
    )
    .unwrap();

    assert_eq!(
        refused,
        Err(OutputError::Lacks {
            needs: Needs::Issue
        })
    );
    assert_eq!(
        required[0].fits(&showing_issue("", true).items[&Number(7)]),
        Some("#7 does not have the label `bug`".into())
    );
}

mod pulls;

#[test_log::test]
fn a_number_field_reads_a_whole_number_however_json_writes_it() {
    let labels = |number: Value| {
        planned(
            "add_labels: { target: \"*\" }\n",
            &json!([{ "type": "add_labels", "labels": ["a"], "item_number": number }]),
            &run_on_issue(),
            &Made::default(),
        )
        .map(|writes| added(&writes[0]).0)
    };
    let update = planned(
        "update_issue: { target: \"*\", title: true }\n",
        &json!([{ "type": "update_issue", "issue_number": 12.0, "title": "T" }]),
        &run_on_issue(),
        &Made::default(),
    );

    assert_eq!(labels(json!(12.0)), Ok(Number(12)));
    assert_eq!(labels(serde_json::from_str("1e1").unwrap()), Ok(Number(10)));
    assert_eq!(
        update,
        Ok(vec![Write::UpdateIssue(IssueUpdate {
            title: Some("T".into()),
            ..IssueUpdate::of(Number(12))
        })])
    );
    let line = planned_where(
        "create_pull_request_review_comment: {}\n",
        &json!([{ "type": "create_pull_request_review_comment", "path": "a.rs",
            "line": 3.0, "body": "B" }]),
        &RunFacts {
            pull: Some(Number(4)),
            ..RunFacts::default()
        },
        &Made::default(),
        &Shown::default(),
    );
    match line {
        Ok(Planned::Held { comment, .. }) => assert_eq!(comment.line, 3),
        other => panic!("{other:?}"),
    }
}

#[test_log::test]
fn a_number_field_reads_no_text_and_no_fraction() {
    for (output, can) in [
        (
            json!({ "type": "add_labels", "labels": ["a"], "item_number": "12" }),
            "add_labels: {}\n",
        ),
        (
            json!({ "type": "add_labels", "labels": ["a"], "item_number": "#lw_abc" }),
            "add_labels: {}\n",
        ),
        (
            json!({ "type": "close_issue", "body": "B", "duplicate_of": "12" }),
            "close_issue: {}\n",
        ),
        (
            json!({ "type": "close_pull_request", "body": "B", "pull_request_number": "12" }),
            "close_pull_request: {}\n",
        ),
        (
            json!({ "type": "assign_milestone", "issue_number": 1, "milestone_number": "3" }),
            "assign_milestone: {}\n",
        ),
        (
            json!({ "type": "create_pull_request_review_comment", "path": "a.rs",
                "line": "3", "body": "B" }),
            "create_pull_request_review_comment: {}\n",
        ),
        (
            json!({ "type": "update_issue", "milestone": "3" }),
            "update_issue: {}\n",
        ),
        (
            json!({ "type": "update_issue", "milestone": 2.5 }),
            "update_issue: {}\n",
        ),
    ] {
        let reasons = sent_back(can, &json!([output]));
        assert_eq!(reasons.len(), 1, "{output}: {reasons:?}");
        assert!(reasons[0].starts_with("`outputs[0]`: "), "{reasons:?}");
    }
}

/// The ways the stage's schema of `can` refuses `outputs`, each by its
/// pointer.
fn refused_at(can: &str, outputs: &Value) -> Vec<String> {
    let schema = schema(&can_of(can));
    let validator = crate::store::schemas::validator(&schema).unwrap();
    validator
        .iter_errors(outputs)
        .map(|error| error.instance_path().to_string())
        .collect()
}

#[test_log::test]
fn the_schema_refuses_a_fraction_a_zero_and_a_number_as_text() {
    let labels =
        |number: Value| json!([{ "type": "add_labels", "labels": ["a"], "item_number": number }]);

    assert_eq!(
        refused_at("add_labels: {}\n", &labels(json!(12.0))),
        Vec::<String>::new()
    );
    assert_eq!(
        refused_at("add_labels: {}\n", &labels(json!("lw_abc"))),
        Vec::<String>::new()
    );
    for number in [json!(12.5), json!(0), json!("12"), json!("#lw_abc")] {
        let at = refused_at("add_labels: {}\n", &labels(number.clone()));
        assert!(!at.is_empty(), "{number}");
        assert!(at.iter().all(|at| at.starts_with("/0")), "{number}: {at:?}");
    }
    let close =
        |number: Value| json!([{ "type": "close_issue", "body": "B", "duplicate_of": number }]);
    assert_eq!(
        refused_at("close_issue: {}\n", &close(json!(12))),
        Vec::<String>::new()
    );
    for number in [json!("12"), json!(0), json!(12.5)] {
        assert!(
            !refused_at("close_issue: {}\n", &close(number.clone())).is_empty(),
            "a duplicate is a whole number: {number}"
        );
    }
    assert!(
        !refused_at(
            "set_issue_status: {}\n",
            &json!([{ "type": "set_issue_status", "status": 2 }])
        )
        .is_empty(),
        "a status is a name"
    );
    assert_eq!(
        refused_at(
            "update_issue: {}\n",
            &json!([{ "type": "update_issue", "milestone": null }])
        ),
        Vec::<String>::new()
    );
}

#[test_log::test]
fn a_comment_on_an_issue_that_another_output_files_waits_for_it() {
    let outputs = json!([
        { "type": "create_issue", "title": "T", "body": "", "temporary_id": "lw_new" },
        { "type": "add_comment", "body": "Hello.", "item_number": "lw_new" }
    ]);
    let can = "create_issue: {}\nadd_comment: { target: \"*\" }\n";
    let made = Made {
        filed: BTreeMap::from([(temporary("lw_new"), Number(20))]),
        ..Made::default()
    };

    assert_eq!(
        asked(can, &outputs).unmet(&Step::One(1), &[false, false]),
        Some((
            1,
            OutputError::NotFiled {
                id: temporary("lw_new")
            }
        ))
    );
    assert_eq!(
        planned(can, &outputs, &run_on_issue(), &made),
        Ok(vec![Write::Comment {
            on: Number(20),
            body: "Hello.".into(),
        }])
    );
    assert_eq!(
        sent_back(
            can,
            &json!([{ "type": "add_comment", "body": "B", "item_number": "lw_gone" }])
        ),
        ["no `create_issue` of the result has the `temporary_id` `lw_gone`"]
    );
}

#[test_log::test]
fn an_issue_update_removes_its_milestone_with_null_and_leaves_it_when_absent() {
    let milestone = |given: Option<Value>| {
        let mut output = json!({ "type": "update_issue", "title": "T" });
        if let Some(given) = given {
            output["milestone"] = given;
        }
        match planned(
            "update_issue: { title: true }\n",
            &json!([output]),
            &run_on_issue(),
            &Made::default(),
        )
        .unwrap()
        .as_slice()
        {
            [Write::UpdateIssue(update)] => update.milestone,
            other => panic!("{other:?}"),
        }
    };

    assert_eq!(milestone(None), None);
    assert_eq!(milestone(Some(Value::Null)), Some(MilestoneChange::Remove));
    assert_eq!(
        milestone(Some(json!(3))),
        Some(MilestoneChange::Set(Number(3)))
    );
}

#[test_log::test]
fn the_accounts_of_an_item_count_once_against_max() {
    let assign = |issue: u64, people: &[&str]| json!({ "type": "assign_to_user", "issue_number": issue, "assignees": people });
    let reviewer = |pull: u64, people: &[&str], teams: &[&str]| {
        json!({ "type": "add_reviewer", "pull_request_number": pull, "reviewers": people,
            "team_reviewers": teams })
    };

    asked(
        "assign_to_user: { max: 2 }\n",
        &json!([assign(7, &["alice", "bob"]), assign(7, &["bob", "@alice"])]),
    );
    assert_eq!(
        sent_back(
            "assign_to_user: { max: 2 }\n",
            &json!([assign(7, &["alice", "bob"]), assign(7, &["carol"])])
        ),
        [
            "its `assign_to_user` outputs name 3 accounts and teams, and the stage may name \
             at most 2"
        ]
    );
    assert_eq!(
        sent_back(
            "assign_to_user: { max: 3, target: \"*\" }\n",
            &json!([assign(7, &["alice", "bob"]), assign(8, &["alice", "bob"])])
        ),
        [
            "its `assign_to_user` outputs name 4 accounts and teams, and the stage may name \
             at most 3"
        ],
        "summed over the items"
    );
    asked(
        "assign_to_user: { max: 2 }\n",
        &json!([assign(7, &["alice", "bob"]), assign(8, &["alice", "bob"])]),
    );
    assert_eq!(
        sent_back(
            "add_reviewer: { target: \"*\" }\n",
            &json!([
                reviewer(4, &["alice", "bob"], &["core"]),
                reviewer(4, &["alice"], &["web"])
            ])
        ),
        [
            "its `add_reviewer` outputs name 4 accounts and teams, and the stage may name \
             at most 3"
        ]
    );
    asked(
        "add_reviewer: { max: 1 }\n",
        &json!([reviewer(4, &[], &["core"]), reviewer(4, &[], &["Core"])]),
    );
}
