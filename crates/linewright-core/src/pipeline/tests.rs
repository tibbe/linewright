use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use super::*;
use crate::outputs::{OutputName, SettingName, Settings};
use crate::session_env::PassEnv;
use crate::store::events::ItemState;
use crate::store::filters::{EventName, FilterKey, KeyMatcher, SkipBots};
use crate::work_settings::Effort;

fn check(text: &str) -> Result<Pipeline, Vec<String>> {
    check_pipeline(Some(text)).map_err(|problems| {
        for problem in &problems {
            assert_eq!(problem.file, "pipeline.yaml", "{problem}");
        }
        problems.into_iter().map(|problem| problem.text).collect()
    })
}

fn problems(text: &str) -> Vec<String> {
    match check(text) {
        Ok(_) => Vec::new(),
        Err(problems) => problems,
    }
}

#[track_caller]
fn assert_problems(text: &str, expected: &[&str]) {
    assert_eq!(problems(text), expected, "{text}");
}

/// A pipeline of one agent stage, `a`, of the worker `w`, with `more`
/// under its `stages`.
fn with_stages(more: &str) -> String {
    format!(
        "workers:\n  w: {{}}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
         next:\n      done: {{}}\n{more}"
    )
}

/// The pipeline of `with_stages("")`, with `on` as `on`.
fn with_on(on: &str) -> String {
    format!("{}on:\n{on}", with_stages(""))
}

const SPEC_EXAMPLES: &str = r#"
workers:
  design:
    model: opus
    effort: high
  implement: {}
  fix-ci: {}
  scout: {}
on:
  - event: issue_labeled
    filter:
      labels: { in: [ready-for-agent], not_in: ["linewright:designed"] }
    then: design
  - event: pull_request_review_submitted
    filter:
      authors: [linewright-bot]
      review_states: [changes_requested, commented]
      skip_bots: self
    then: implement
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    overlap: skip
    then: missing-regression-tests
stages:
  design:
    worker: design
    prompt: prompts/design.md
    result: results/design.schema.json
    can:
      add_comment: {}
      add_labels: { allowed: [ready-for-human] }
    next:
      designed:
        then: implement
      nothing-to-build: {}
  implement:
    worker: implement
    prompt: prompts/implement.md
    result: results/implement.schema.json
    can:
      create_pull_request: { draft: true, if-no-changes: error }
      create_issue: { max: 5, labels: [ready-for-human] }
      add_comment: {}
    next:
      done:
        then: checks
  checks:
    wait: checks
    deadline: 6h
    next:
      passed: {}
      failed:
        then: fix-checks
  fix-checks:
    loop: 2
    start: fix-ci
    stages:
      fix-ci:
        worker: fix-ci
        prompt: prompts/fix-ci.md
        result: results/pull-request.schema.json
        can:
          push_to_pull_request_branch: {}
        next:
          done:
            then: checks-again
      checks-again:
        wait: checks
        deadline: 6h
        next:
          passed:
            then: end
          failed:
            then: fix-ci
    next:
      passed: {}
  missing-regression-tests:
    worker: scout
    prompt: prompts/missing-regression-tests.md
    result: results/issues.schema.json
    can:
      create_issue: {}
    next:
      done: {}
"#;

#[test_log::test]
fn the_specs_examples_check_with_no_problem() {
    let pipeline = check(SPEC_EXAMPLES).unwrap();

    let names: Vec<&str> = pipeline.stages().iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "design",
            "implement",
            "checks",
            "fix-checks",
            "missing-regression-tests"
        ]
    );
    let design = WorkerName::new("design").unwrap();
    let settings = &pipeline.workers().get(&design).unwrap().settings;
    assert_eq!(settings.model.as_ref().unwrap().as_str(), "opus");
    assert_eq!(settings.effort, Some(Effort::High));

    let events: Vec<EventName> = pipeline.on().iter().map(Entry::event).collect();
    assert_eq!(
        events,
        [
            EventName::IssueLabeled,
            EventName::PullRequestReviewSubmitted,
            EventName::CronFired
        ]
    );
    let overlaps: Vec<Overlap> = pipeline.on().iter().map(Entry::overlap).collect();
    assert_eq!(overlaps, [Overlap::Queue, Overlap::Queue, Overlap::Skip]);
    let Trigger::Event(review) = pipeline.on()[1].trigger() else {
        panic!("the second entry is of an event");
    };
    assert_eq!(
        review.get(FilterKey::SkipBots),
        Some(&KeyMatcher::SkipBots(SkipBots::OnlySelf))
    );
    let Trigger::Event(labeled) = pipeline.on()[0].trigger() else {
        panic!("the first entry is of an event");
    };
    assert_eq!(
        labeled.get(FilterKey::SkipBots),
        Some(&KeyMatcher::SkipBots(SkipBots::All)),
        "`skip_bots` left out is `all`"
    );
    let Trigger::Cron(schedule) = pipeline.on()[2].trigger() else {
        panic!("the third entry is a schedule");
    };
    assert_eq!(schedule.text(), "0 6 * * 1");
    assert_eq!(pipeline.on()[2].then().as_str(), "missing-regression-tests");

    let Some(Stage::Agent(implement)) =
        pipeline.stages().get(&StageName::new("implement").unwrap())
    else {
        panic!("implement is an agent stage");
    };
    let can: Vec<OutputName> = implement.can().iter().map(Settings::output).collect();
    assert_eq!(
        can,
        [
            OutputName::CreatePullRequest,
            OutputName::CreateIssue,
            OutputName::AddComment
        ]
    );
    let issues = implement.can().get(OutputName::CreateIssue).unwrap();
    assert_eq!(issues.max(), 5);
    assert_eq!(issues.texts(SettingName::Labels), ["ready-for-human"]);
    let pull = implement.can().get(OutputName::CreatePullRequest).unwrap();
    assert_eq!(pull.text(SettingName::IfNoChanges), Some("error"));
    assert!(pull.flag(SettingName::Draft));
    assert_eq!(
        implement.next().get("done").unwrap(),
        &Then::Stage(StageName::new("checks").unwrap())
    );

    let Some(Stage::Wait(checks)) = pipeline.stages().get(&StageName::new("checks").unwrap())
    else {
        panic!("checks is a wait");
    };
    assert_eq!(checks.wait(), WaitFor::Checks);
    assert_eq!(checks.deadline(), Duration::from_hours(6));
    assert_eq!(checks.next().get("passed").unwrap(), &Then::End);

    let Some(Stage::Group(fix)) = pipeline
        .stages()
        .get(&StageName::new("fix-checks").unwrap())
    else {
        panic!("fix-checks is a group");
    };
    assert_eq!(fix.rounds(), NonZeroU32::new(2));
    assert_eq!(fix.start().as_str(), "fix-ci");
    let next: Vec<(&str, &Then)> = fix
        .next()
        .iter()
        .map(|(outcome, then)| (outcome.as_str(), then))
        .collect();
    assert_eq!(
        next,
        [("passed", &Then::End)],
        "the loop's `next` has an entry for each outcome that ends it"
    );
    assert!(matches!(
        fix.stages().get(&StageName::new("checks-again").unwrap()),
        Some(Stage::Wait(_))
    ));
}

fn name(text: &str) -> StageName {
    StageName::new(text).unwrap()
}

fn names(texts: &[&str]) -> Vec<StageName> {
    texts.iter().map(|text| name(text)).collect()
}

#[test_log::test]
fn each_outcome_leads_through_the_groups_that_it_ends_and_enters_to_a_stage_or_the_end() {
    let pipeline = check(SPEC_EXAMPLES).unwrap();
    let follow = |stage: &str, outcome: &str| {
        pipeline
            .follow(&name(stage), &Outcome::new(outcome))
            .map(|transition| {
                (
                    transition.ends().to_vec(),
                    transition.to().map(|to| {
                        (
                            to.new_round_of().cloned(),
                            to.enters().to_vec(),
                            to.stage().clone(),
                        )
                    }),
                )
            })
    };

    assert_eq!(
        follow("design", "designed"),
        Some((vec![], Some((None, vec![], name("implement")))))
    );
    assert_eq!(
        follow("checks", "failed"),
        Some((vec![], Some((None, names(&["fix-checks"]), name("fix-ci"))))),
        "a group is entered at its `start`"
    );
    assert_eq!(
        follow("fix-ci", "done"),
        Some((vec![], Some((None, vec![], name("checks-again")))))
    );
    assert_eq!(
        follow("checks-again", "failed"),
        Some((
            vec![],
            Some((Some(name("fix-checks")), vec![], name("fix-ci")))
        )),
        "back to a loop's `start` is its next round"
    );
    assert_eq!(
        follow("checks-again", "passed"),
        Some((names(&["fix-checks"]), None)),
        "the end of a loop whose `then` is `end` is the run's"
    );
    assert_eq!(follow("checks", "passed"), Some((vec![], None)));
    assert_eq!(follow("design", "built"), None, "no outcome of the stage");
    assert_eq!(
        follow("fix-checks", "passed"),
        None,
        "a group is followed by its stages"
    );
    assert_eq!(follow("nowhere", "done"), None);
}

#[test_log::test]
fn a_stage_is_entered_from_outside_through_each_group_around_it_and_a_group_at_its_start() {
    let pipeline = check(SPEC_EXAMPLES).unwrap();
    let entering = |stage: &str| {
        pipeline.entering(&name(stage)).map(|to| {
            (
                to.new_round_of().cloned(),
                to.enters().to_vec(),
                to.stage().clone(),
            )
        })
    };

    assert_eq!(entering("design"), Some((None, vec![], name("design"))));
    assert_eq!(
        entering("fix-checks"),
        Some((None, names(&["fix-checks"]), name("fix-ci")))
    );
    assert_eq!(
        entering("checks-again"),
        Some((None, names(&["fix-checks"]), name("checks-again")))
    );
    assert_eq!(entering("nowhere"), None);
}

#[test_log::test]
fn the_stages_of_a_pipeline_are_found_at_any_depth_with_the_groups_around_them() {
    let pipeline = check(SPEC_EXAMPLES).unwrap();

    assert_eq!(
        pipeline.groups_around(&name("checks-again")),
        names(&["fix-checks"])
    );
    assert_eq!(pipeline.groups_around(&name("design")), []);
    assert_eq!(pipeline.groups_around(&name("fix-checks")), []);
    assert!(matches!(
        pipeline.stage(&name("fix-ci")),
        Some(Stage::Agent(_))
    ));
    assert!(matches!(
        pipeline.stage(&name("fix-checks")),
        Some(Stage::Group(_))
    ));
    assert!(pipeline.stage(&name("nowhere")).is_none());

    let agents: Vec<&str> = pipeline
        .agent_stages()
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        agents,
        ["design", "implement", "fix-ci", "missing-regression-tests"]
    );
    let targets: Vec<(&str, TargetKind)> = pipeline
        .targets()
        .into_iter()
        .map(|(name, kind)| (name.as_str(), kind))
        .collect();
    assert_eq!(
        targets,
        [
            ("design", TargetKind::Agent),
            ("implement", TargetKind::Agent),
            ("fix-checks", TargetKind::Group),
            ("fix-ci", TargetKind::Agent),
            ("missing-regression-tests", TargetKind::Agent),
        ]
    );
}

#[test_log::test]
fn the_workers_in_a_stage_are_those_of_its_agent_stages_each_once() {
    let pipeline = check(
        r"
workers:
  w: {}
  v: {}
stages:
  l:
    loop: 2
    start: a
    stages:
      a:
        worker: w
        prompt: p.md
        result: r.json
        next:
          done:
            then: b
      b:
        worker: v
        prompt: p.md
        result: r.json
        next:
          done:
            then: c
      c:
        worker: w
        prompt: p.md
        result: r.json
        next:
          done: {}
    next:
      done: {}
  d:
    wait: checks
    deadline: 1h
    next:
      passed: {}
      failed: {}
",
    )
    .unwrap();
    let workers = |stage: &str| -> Vec<String> {
        pipeline
            .workers_in(&name(stage))
            .into_iter()
            .map(ToString::to_string)
            .collect()
    };

    assert_eq!(workers("l"), ["w", "v"]);
    assert_eq!(workers("b"), ["v"]);
    assert!(workers("d").is_empty(), "a wait has no worker");
    assert_eq!(workers("nowhere"), Vec::<String>::new());
}

const EVERY_KIND: &str = r#"
workers:
  triage:
    model: sonnet
    effort: low
    session-timeout: 30m
    session-env:
      RUST_LOG: info
    session-pass-env: [NPM_TOKEN]
  build: {}
  watch: {}
on:
  - event: issue_created
    filter:
      labels: [needs-triage]
      assignees: [alice]
      authors: { not_in: [spammer] }
      keywords: [crash]
      states: [open]
      skip_bots: none
    then: triage
  - event: issue_labeled
    filter:
      labels: { in: [needs-triage] }
    then: triage
  - event: issue_assigned
    filter:
      assignees: [linewright]
    overlap: skip
    then: build
  - event: issue_commented
    filter:
      labels: [needs-info]
    then: triage
  - event: issue_closed
    filter:
      states: [closed]
    then: watch
  - event: pull_request_opened
    filter:
      base_branches: [main]
      pr_numbers: [7, 8]
      keywords: [WIP]
    then: rework
  - event: pull_request_closed
    then: watch
  - event: pull_request_merged
    filter:
      paths: ["docs/specs/**", "*.md"]
    then: release-notes
  - event: pull_request_commented
    then: rework
  - event: pull_request_review_submitted
    filter:
      mentioned: [linewright, acme/reviewers]
      review_states: { not_in: [approved] }
    overlap: queue
    then: rework
  - event: pull_request_conflicted
    then: rework
  - event: issue_mentioned
    filter:
      mentioned: [linewright]
    then: triage
  - event: pull_request_mentioned
    then: rework
  - event: pull_request_ready
    then: rework
  - event: pull_request_reopened
    then: rework
  - event: pull_request_synchronized
    filter:
      paths: { not_in: ["docs/**"] }
    then: rework
  - event: pull_request_labeled
    filter:
      labels: [needs-rework]
    then: rework
  - event: pull_request_assigned
    then: rework
  - event: pull_request_review_requested
    filter:
      reviewers: [linewright]
      reviewer_teams: [reviewers]
    then: rework
  - event: pull_request_enqueued
    then: rework
  - event: pull_request_dequeued
    then: rework
  - event: push
    filter:
      branches: [main]
      paths: ["src/**"]
    then: watch
  - event: check_suite_completed
    filter:
      conclusions: [failure]
      labels: [agent]
    then: watch
  - event: commit_status
    filter:
      states: [failure, error]
      contexts: [ci/build]
    then: watch
  - event: workflow_run_completed
    filter:
      workflows: [CI]
      branches: [main]
      conclusions: [failure, timed_out]
    then: watch
  - event: cron_fired
    schedule:
      cron: "30 2 1 * *"
    then: watch
stages:
  triage:
    worker: triage
    prompt: prompts/triage.md
    result: results/triage.schema.json
    can:
      add_comment: {}
      add_labels:
        allowed: [ready-for-agent, "needs-*"]
        blocked: [needs-triage]
        max-labels: 2
        create-if-missing: true
        required-labels: [needs-triage]
      remove_labels: { max: 2, target: triggering }
    next:
      ready: {}
      needs-info: {}
      duplicate: {}
  build:
    worker: build
    prompt: prompts/build.md
    result: results/build.schema.json
    can:
      create_pull_request:
        title-prefix: "[lw] "
        labels: [agent]
        draft: false
        reviewers: [alice]
        auto-close-issue: false
        if-no-changes: ignore
      create_issue:
        max: 5
        title-prefix: "Follow-up: "
        labels: [follow-up]
        assignees: [alice]
        allowed-labels: [bug, feature]
      link_sub_issue:
        parent-required-labels: [epic]
        parent-title-prefix: "Epic:"
        sub-required-labels: [follow-up]
        sub-title-prefix: "Follow-up:"
    next:
      done:
        then: checks
  checks:
    wait: checks
    deadline: 6h
    next:
      passed:
        then: merge
      failed:
        then: fix
  fix:
    loop: 3
    start: fix-ci
    stages:
      fix-ci:
        worker: build
        prompt: prompts/fix-ci.md
        result: results/fix-ci.schema.json
        can:
          push_to_pull_request_branch: { required-author: linewright, if-no-changes: error }
        next:
          done:
            then: checks-again
          gave-up: {}
      checks-again:
        wait: checks
        deadline: 2h
        next:
          passed:
            then: end
          failed:
            then: fix-ci
    next:
      passed:
        then: merge
      gave-up: {}
  merge:
    wait: merge-allowed
    deadline: 7d
    next:
      allowed: {}
      behind: {}
  rework:
    worker: build
    prompt: prompts/rework.md
    result: results/rework.schema.json
    can:
      push_to_pull_request_branch: { required-title-prefix: "[lw]" }
      mark_pull_request_as_ready_for_review: { target: 7 }
      add_comment: { target: "*", allows-comment-ids: [IC_1] }
    next:
      done:
        then: checks
      rejected: {}
  release-notes:
    worker: watch
    prompt: prompts/release-notes.md
    result: results/release-notes.schema.json
    next:
      written: {}
  watch:
    worker: watch
    prompt: prompts/watch.md
    result: results/watch.schema.json
    can:
      create_issue: {}
    next:
      filed: {}
"#;

#[test_log::test]
fn a_pipeline_of_every_kind_of_stage_event_filter_and_output_checks_with_no_problem() {
    let pipeline = check(EVERY_KIND).unwrap();

    let outputs: Vec<OutputName> = pipeline
        .agent_stages()
        .iter()
        .flat_map(|(_, stage)| stage.can().iter().map(Settings::output))
        .collect();
    for output in [
        OutputName::CreateIssue,
        OutputName::LinkSubIssue,
        OutputName::AddComment,
        OutputName::AddLabels,
        OutputName::RemoveLabels,
        OutputName::CreatePullRequest,
        OutputName::PushToPullRequestBranch,
        OutputName::MarkPullRequestAsReadyForReview,
    ] {
        assert!(outputs.contains(&output), "{output}");
    }
    let events: Vec<EventName> = pipeline.on().iter().map(Entry::event).collect();
    for event in EventName::ALL {
        assert!(events.contains(&event), "{event}");
    }
    let triage = pipeline
        .workers()
        .get(&WorkerName::new("triage").unwrap())
        .unwrap();
    assert_eq!(
        triage.session_env,
        Some(BTreeMap::from([(
            "RUST_LOG".to_string(),
            "info".to_string()
        )]))
    );
    assert_eq!(
        triage.session_pass_env,
        Some("NPM_TOKEN".parse::<PassEnv>().unwrap())
    );
    assert_eq!(
        triage.settings.session_timeout,
        Some(Duration::from_mins(30))
    );
}

#[test_log::test]
fn on_is_read_as_a_key_not_as_a_boolean_as_yaml_1_2_reads_it() {
    let pipeline = check(&with_on("  - event: issue_labeled\n    then: a\n")).unwrap();

    assert_eq!(pipeline.on().len(), 1);
}

#[test_log::test]
fn the_outcomes_of_next_keep_the_files_order() {
    let pipeline = check(&with_stages(
        "  b:\n    worker: w\n    prompt: p.md\n    result: r.json\n    next:\n      zebra: {}\n      \
         apple: {}\n      mango: {}\n",
    ))
    .unwrap();
    let Some(Stage::Agent(b)) = pipeline.stages().get(&StageName::new("b").unwrap()) else {
        panic!("b is an agent stage");
    };

    let outcomes: Vec<&str> = b.next().iter().map(|(o, _)| o.as_str()).collect();
    assert_eq!(outcomes, ["zebra", "apple", "mango"]);
}

#[test_log::test]
fn a_file_that_is_not_there_is_a_problem() {
    assert_eq!(
        check_pipeline(None).unwrap_err(),
        [Problem {
            file: "pipeline.yaml".into(),
            text: "the file is not there".into()
        }]
    );
}

#[test_log::test]
fn a_file_that_does_not_parse_has_the_parsers_error() {
    let problems = problems("stages: [a\n");

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("line 1"), "{problems:?}");
}

#[test_log::test]
fn a_problem_shows_as_its_file_and_its_text() {
    let problem = Problem {
        file: "pipeline.yaml".into(),
        text: "the file is not there".into(),
    };
    assert_eq!(problem.to_string(), "pipeline.yaml: the file is not there");
}

#[test_log::test]
fn a_name_that_is_not_lowercase_letters_and_digits_in_groups_is_a_problem() {
    let groups = "is not lowercase letters and digits in groups joined by a single `-`";
    for name in ["Fix-ci", "fix_ci", "fix--ci", "-fix", "fix-", "fix ci"] {
        assert_problems(
            &with_stages(&format!(
                "  {name:?}:\n    wait: checks\n    deadline: 6h\n    next:\n      \
                 passed: {{}}\n      failed: {{}}\n"
            )),
            &[&format!("the stage's name `{name}` {groups}")],
        );
    }
    assert_problems(
        "workers:\n  W: {}\n",
        &[
            &format!("the worker's name `W` {groups}"),
            "the worker `W` is named by no stage",
        ],
    );
    assert_problems(
        "workers:\n  w: {}\nstages:\n  a:\n    worker: W\n    prompt: p.md\n    result: r.json\n    \
         next: {}\n",
        &[
            &format!("the stage `a`'s worker `W` {groups}"),
            "the worker `w` is named by no stage",
        ],
    );
    assert_problems(
        &with_stages(
            "  l:\n    loop: 2\n    start: Fix\n    stages:\n      fix:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed: {}\n          failed: {}\n    next:\n      \
             passed: {}\n      failed: {}\n",
        ),
        &[&format!("the group `l`'s `start` `Fix` {groups}")],
    );
    assert_problems(
        &with_stages(
            "  b:\n    worker: w\n    prompt: p.md\n    result: r.json\n    next:\n      done:\n        then: A\n",
        ),
        &[&format!(
            "the stage `b`'s outcome `done`'s `then` `A` {groups}"
        )],
    );
}

#[test_log::test]
fn a_name_longer_than_32_characters_is_a_problem() {
    let name = "a-very-long-name-of-a-stage-12345";
    assert_eq!(name.len(), 33);
    assert_problems(
        &with_stages(&format!(
            "  {name}:\n    wait: checks\n    deadline: 6h\n    next:\n      passed: {{}}\n      failed: {{}}\n"
        )),
        &[&format!(
            "the stage's name `{name}` is longer than 32 characters"
        )],
    );
    let fits = &name[..32];
    assert!(check(&with_stages(&format!(
        "  {fits}:\n    wait: checks\n    deadline: 6h\n    next:\n      passed: {{}}\n      failed: {{}}\n"
    )))
    .is_ok());
}

#[test_log::test]
fn end_names_no_stage_and_no_worker() {
    assert_problems(
        &with_stages(
            "  end:\n    wait: checks\n    deadline: 6h\n    next:\n      passed: {}\n      failed: {}\n",
        ),
        &["`end` is not a stage's name"],
    );
    assert_problems(
        "workers:\n  end: {}\nstages:\n  a:\n    worker: end\n    prompt: p.md\n    result: r.json\n    \
         next: {}\n",
        &["`end` is not a worker's name"],
    );
}

#[test_log::test]
fn a_key_that_is_not_one_of_a_pipeline_is_a_problem() {
    assert_problems(
        &format!("{}steps: {{}}\n", with_stages("")),
        &["`steps` is not a key of a pipeline: its keys are `workers`, `on` and `stages`"],
    );
}

#[test_log::test]
fn a_value_of_the_wrong_shape_is_a_problem() {
    assert_problems("stages: [a]\n", &["`stages` is not a mapping"]);
    assert_problems("workers: w\n", &["`workers` is not a mapping"]);
    assert_problems(
        "workers:\n  w: {}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
         next: [done]\n",
        &["the stage `a`'s `next` is not a mapping"],
    );
    assert_problems(
        "workers:\n  w: {}\nstages:\n  a:\n    worker: [w]\n    prompt: p.md\n    result: r.json\n    \
         next: {}\n",
        &[
            "the stage `a`'s `worker` is not one value",
            "the worker `w` is named by no stage",
        ],
    );
    assert_problems(
        &with_on("  - event: [issue_labeled]\n    then: a\n"),
        &["entry 1 of `on`'s `event` is not one value"],
    );
    assert_problems(
        &with_on("  - event: issue_labeled\n    filter: [labels]\n    then: a\n"),
        &["entry 1 of `on`'s `filter` is not a mapping"],
    );
    assert_problems(
        &with_on("  - event: issue_labeled\n    filter:\n      labels: [[a]]\n    then: a\n"),
        &["an entry of entry 1 of `on`'s `labels` is not one value"],
    );
    assert_problems(
        &with_on("  - event: cron_fired\n    schedule: \"0 6 * * 1\"\n    then: a\n"),
        &["entry 1 of `on`'s `schedule` is not a mapping"],
    );
    assert_problems(
        &format!("{}on: {{}}\n", with_stages("")),
        &["`on` is not a list of entries"],
    );
    assert_problems(&with_on("  - a\n"), &["entry 1 of `on` is not a mapping"]);
    assert_problems(
        "workers:\n  w: opus\n",
        &[
            "the worker `w` is not a mapping",
            "the worker `w` is named by no stage",
        ],
    );
}

#[test_log::test]
fn a_place_without_a_key_that_it_needs_is_a_problem() {
    assert_problems(
        "workers:\n  w: {}\nstages:\n  a:\n    worker: w\n    next: {}\n",
        &[
            "the stage `a` has no `prompt`",
            "the stage `a` has no `result`",
        ],
    );
    assert_problems(
        &with_stages("  c:\n    wait: checks\n    next:\n      passed: {}\n      failed: {}\n"),
        &["the stage `c` has no `deadline`"],
    );
    assert_problems(
        &with_stages("  l:\n    loop: 2\n    stages: {}\n"),
        &[
            "the stage `l` has no `start`",
            "the stage `l` has no `next`",
            "the group `l` has no outcome that ends it",
        ],
    );
}

#[test_log::test]
fn a_place_with_a_key_that_it_does_not_take_is_a_problem() {
    assert_problems(
        "workers:\n  w:\n    modle: opus\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    \
         result: r.json\n    next: {}\n",
        &[
            "the worker `w` has the key `modle`: a worker's keys are the session settings, \
           `model`, `effort`, `session-timeout`, `session-env` and `session-pass-env`",
        ],
    );
    assert_problems(
        "workers:\n  w: {}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
         next: {}\n    deadline: 1h\n",
        &[
            "the stage `a` has the key `deadline`: an agent stage's keys are `worker`, `prompt`, \
           `result`, `can` and `next`",
        ],
    );
    assert_problems(
        &with_stages(
            "  c:\n    wait: checks\n    deadline: 6h\n    then: a\n    next:\n      passed: {}\n      failed: {}\n",
        ),
        &["the stage `c` has the key `then`: a wait's keys are `wait`, `deadline` and `next`"],
    );
    assert_problems(
        &with_stages(
            "  l:\n    loop: 1\n    start: x\n    then: a\n    stages:\n      x:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed: {}\n          failed: {}\n    next:\n      \
             passed: {}\n      failed: {}\n",
        ),
        &[
            "the stage `l` has the key `then`: a group's keys are `start`, `stages`, `loop` and `next`",
        ],
    );
    assert_problems(
        "workers:\n  w: {}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
         next:\n      done:\n        than: a\n",
        &["the stage `a`'s outcome `done` has the key `than`: what follows an outcome is `then`"],
    );
    assert_problems(
        &with_on("  - event: issue_labeled\n    labels: [x]\n    then: a\n"),
        &[
            "entry 1 of `on` has the key `labels`: an entry's keys are `event`, `filter`, \
           `schedule`, `overlap` and `then`",
        ],
    );
    assert_problems(
        &with_on("  - event: issue_labeled\n    do: [comment]\n    then: a\n"),
        &[
            "entry 1 of `on` has the key `do`: an entry's keys are `event`, `filter`, \
           `schedule`, `overlap` and `then`",
        ],
    );
}

#[test_log::test]
fn two_stages_of_one_name_are_a_problem() {
    assert_problems(
        &with_stages(
            "  l:\n    loop: 1\n    start: a\n    stages:\n      a:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed: {}\n          failed: {}\n    next:\n      \
             passed: {}\n      failed: {}\n",
        ),
        &["two stages are named `a`"],
    );
}

#[test_log::test]
fn a_worker_that_no_stage_names_or_a_stage_that_names_no_worker_is_a_problem() {
    assert_problems(
        &with_stages("").replace("  w: {}\n", "  w: {}\n  spare: {}\n"),
        &["the worker `spare` is named by no stage"],
    );
    assert_problems(
        &with_stages("  b:\n    worker: x\n    prompt: p.md\n    result: r.json\n    next: {}\n"),
        &["the stage `b` names the worker `x`, which is not in `workers`"],
    );
}

#[test_log::test]
fn a_worker_whose_settings_do_not_hold_is_a_problem() {
    let worker = |settings: &str| {
        format!(
            "workers:\n  w:\n{settings}stages:\n  a:\n    worker: w\n    prompt: p.md\n    \
             result: r.json\n    next: {{}}\n"
        )
    };
    assert_problems(
        &worker("    effort: hard\n"),
        &[
            "the worker `w`: the setting `effort` is \"hard\": it is `low`, `medium`, `high`, \
           `xhigh` or `max`",
        ],
    );
    assert_problems(
        &worker("    model: \"\"\n"),
        &["the worker `w`: the setting `model` is empty: it names a model"],
    );
    let timeout = problems(&worker("    session-timeout: soon\n"));
    assert_eq!(timeout.len(), 1, "{timeout:?}");
    assert!(
        timeout[0].starts_with("the worker `w`: the setting `session-timeout` is \"soon\": "),
        "{timeout:?}"
    );
    assert_problems(
        &worker("    session-env: [A]\n"),
        &[
            "the worker `w`: the setting `session-env` is [\"A\"], not a mapping of variables' \
           values such as `RUST_LOG: info`; `session-pass-env` names variables to pass",
        ],
    );
    assert_problems(
        &worker("    session-env:\n      A: [b]\n"),
        &["the worker `w`: the setting `session-env` sets `A` to [\"b\"], not a string"],
    );
    assert_problems(
        &worker("    session-pass-env: [[A]]\n"),
        &["the worker `w`: the setting `session-pass-env` holds [\"A\"], not a variable's name"],
    );
}

#[test_log::test]
fn do_after_an_outcome_is_a_problem_as_next_only_routes() {
    assert_problems(
        "workers:\n  w: {}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
         next:\n      done:\n        do: [comment]\n",
        &["the stage `a`'s outcome `done` has the key `do`: what follows an outcome is `then`"],
    );
}

/// A pipeline whose stage `a`'s agent can ask for `can`, given as a
/// mapping's lines under `can:`.
fn asking(can: &str) -> String {
    format!(
        "workers:\n  w: {{}}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
         can:\n{can}    next:\n      done: {{}}\n"
    )
}

#[test_log::test]
fn a_name_in_can_that_is_no_output_is_a_problem() {
    assert_problems(
        &asking("      comment: {}\n"),
        &["the stage `a` can ask for `comment`, which is not an output"],
    );
}

#[test_log::test]
fn a_setting_that_the_output_does_not_take_is_a_problem_naming_its_settings() {
    assert_problems(
        &asking("      add_comment: { draft: true }\n"),
        &[
            "the stage `a` gives `add_comment` the setting `draft`, which it does not take: its \
           settings are `max`, `target`, `required-labels`, `required-title-prefix` and \
           `allows-comment-ids`",
        ],
    );
    assert_problems(
        &asking("      create_pull_request: { target: \"*\" }\n"),
        &[
            "the stage `a` gives `create_pull_request` the setting `target`, which it does not \
           take: its settings are `max`, `title-prefix`, `labels`, `draft`, `reviewers`, \
           `auto-close-issue` and `if-no-changes`",
        ],
    );
}

#[test_log::test]
fn a_value_that_a_setting_does_not_take_is_a_problem_saying_what_it_takes() {
    let rows = [
        (
            "add_comment",
            "max",
            "0",
            "0",
            "it is a whole number, 1 or more",
        ),
        (
            "add_labels",
            "max-labels",
            "many",
            "many",
            "it is a whole number, 1 or more",
        ),
        (
            "add_comment",
            "target",
            "mine",
            "mine",
            "it is `triggering`, `\"*\"` or an item's number",
        ),
        (
            "create_pull_request",
            "draft",
            "maybe",
            "maybe",
            "it is `true` or `false`",
        ),
        (
            "update_pull_request",
            "update-branch",
            "yes",
            "yes",
            "it is `true` or `false`",
        ),
        (
            "create_pull_request",
            "auto-close-issue",
            "1",
            "1",
            "it is `true` or `false`",
        ),
        (
            "add_labels",
            "create-if-missing",
            "no",
            "no",
            "it is `true` or `false`",
        ),
        (
            "close_issue",
            "allow-body",
            "[]",
            "[]",
            "it is `true` or `false`",
        ),
        (
            "set_issue_status",
            "allow-close",
            "x",
            "x",
            "it is `true` or `false`",
        ),
        (
            "set_issue_status",
            "allow-reopen",
            "x",
            "x",
            "it is `true` or `false`",
        ),
        ("update_issue", "title", "x", "x", "it is `true` or `false`"),
        ("update_issue", "body", "x", "x", "it is `true` or `false`"),
        (
            "update_issue",
            "status",
            "x",
            "x",
            "it is `true` or `false`",
        ),
        (
            "update_issue",
            "operation",
            "insert",
            "insert",
            "it is `replace`, `append`, `prepend` or `replace-island`",
        ),
        (
            "create_pull_request",
            "if-no-changes",
            "fail",
            "fail",
            "it is `warn`, `error` or `ignore`",
        ),
        (
            "close_issue",
            "state-reason",
            "wontfix",
            "wontfix",
            "it is `completed`, `not_planned` or `duplicate`",
        ),
        (
            "create_pull_request_review_comment",
            "side",
            "BOTH",
            "BOTH",
            "it is `LEFT` or `RIGHT`",
        ),
        (
            "submit_pull_request_review",
            "allowed-events",
            "[APPROVE, MERGE]",
            "MERGE",
            "it is a list of `COMMENT`, `APPROVE` and `REQUEST_CHANGES`",
        ),
        (
            "hide_comment",
            "allowed-reasons",
            "[RUDE]",
            "RUDE",
            "it is a list of `SPAM`, `ABUSE`, `OFF_TOPIC`, `OUTDATED`, `RESOLVED` and \
             `LOW_QUALITY`",
        ),
        ("create_issue", "title-prefix", "[a]", "[a]", "it is a text"),
        (
            "add_comment",
            "required-title-prefix",
            "{a: b}",
            "{a: b}",
            "it is a text",
        ),
        (
            "push_to_pull_request_branch",
            "required-author",
            "[a]",
            "[a]",
            "it is a text",
        ),
        (
            "close_pull_request",
            "comment",
            "[a]",
            "[a]",
            "it is a text",
        ),
        (
            "create_issue",
            "labels",
            "bug",
            "bug",
            "it is a list of texts",
        ),
        (
            "add_labels",
            "allowed",
            "[[a]]",
            "[a]",
            "it is a list of texts",
        ),
    ];
    for (output, setting, given, shown, values) in rows {
        let found = problems(&asking(&format!(
            "      {output}: {{ {setting}: {given} }}\n"
        )));
        let expected =
            format!("the stage `a` gives `{output}`'s `{setting}` the value `{shown}`: {values}");
        assert!(found.contains(&expected), "{found:#?} lacks {expected}");
    }
}

#[test_log::test]
fn merge_pull_request_without_allowed_base_branches_is_a_problem() {
    assert_problems(
        &asking("      merge_pull_request: {}\n"),
        &["the stage `a` can ask for `merge_pull_request` without `allowed-base-branches`"],
    );
}

#[test_log::test]
fn a_branch_glob_that_is_no_glob_is_a_problem_saying_why() {
    for (settings, setting, pattern, why) in [
        (
            "allowed-base-branches: [main, \"release/**x\"]",
            "allowed-base-branches",
            "release/**x",
            "`**` is a whole segment, as in `release/**`",
        ),
        (
            "allowed-base-branches: [main], allowed-branches: [\"fix/[a\"]",
            "allowed-branches",
            "fix/[a",
            "a `[` is never closed by a `]`",
        ),
    ] {
        let found = problems(&asking(&format!(
            "      merge_pull_request: {{ {settings} }}\n"
        )));
        assert_eq!(
            found,
            [format!(
                "the stage `a` gives `merge_pull_request`'s `{setting}` the value `{pattern}`, \
                 which is not a glob: {why}"
            )],
            "{pattern}"
        );
    }
}

#[test_log::test]
fn the_settings_of_can_are_read_with_each_left_out_at_its_default() {
    let pipeline = check(&asking(
        "      add_comment: {}\n      add_labels: { max: 3, target: \"*\", create-if-missing: true }\n      \
         push_to_pull_request_branch: { target: 12 }\n",
    ))
    .unwrap();
    let Some(Stage::Agent(a)) = pipeline.stages().get(&StageName::new("a").unwrap()) else {
        panic!("a is an agent stage");
    };

    let comment = a.can().get(OutputName::AddComment).unwrap();
    assert_eq!(comment.max(), 1);
    assert_eq!(comment.target(), crate::outputs::Target::Triggering);
    let labels = a.can().get(OutputName::AddLabels).unwrap();
    assert_eq!(labels.max(), 3);
    assert_eq!(labels.target(), crate::outputs::Target::Any);
    assert!(labels.flag(SettingName::CreateIfMissing));
    assert_eq!(
        a.can()
            .get(OutputName::PushToPullRequestBranch)
            .unwrap()
            .target(),
        crate::outputs::Target::Number(crate::domain::Number(12))
    );
    assert_eq!(a.can().get(OutputName::CreateIssue), None);
}

/// The stage `c`, a wait for `wait` with `next`.
fn wait_stage(wait: &str, next: &str) -> String {
    with_stages(&format!(
        "  c:\n    wait: {wait}\n    deadline: 6h\n    next:\n{next}"
    ))
}

#[test_log::test]
fn a_wait_for_what_a_run_cannot_wait_for_is_a_problem() {
    assert_problems(
        &wait_stage("review", "      passed: {}\n"),
        &["the stage `c` waits for `review`: a run can wait for `checks` or `merge-allowed`"],
    );
}

#[test_log::test]
fn a_waits_next_has_an_entry_for_each_of_its_outcomes_and_no_other() {
    assert_problems(
        &wait_stage("checks", "      passed: {}\n      flaky: {}\n"),
        &[
            "the stage `c`'s `next` has no entry for the outcome `failed`, which a wait for \
             `checks` has",
            "the stage `c`'s `next` has an entry for `flaky`, which is not an outcome that a \
             wait for `checks` has",
        ],
    );
    assert!(
        check(&wait_stage(
            "merge-allowed",
            "      allowed: {}\n      behind: {}\n"
        ))
        .is_ok()
    );
}

#[test_log::test]
fn a_deadline_that_is_no_duration_is_a_problem() {
    assert_problems(
        &with_stages(
            "  c:\n    wait: checks\n    deadline: soon\n    next:\n      passed: {}\n      failed: {}\n",
        ),
        &["the stage `c`'s `deadline` is `soon`, not a duration such as `6h`"],
    );
    assert_problems(
        &with_stages(
            "  g:\n    start: c\n    stages:\n      c:\n        wait: checks\n        deadline: soon\n        \
             next:\n          passed: {}\n          failed: {}\n    next:\n      passed: {}\n      failed: {}\n",
        ),
        &["the stage `c`'s `deadline` is `soon`, not a duration such as `6h`"],
    );
}

/// The loop `l`, of `rounds` rounds, its own stage `x` a wait.
fn a_loop(rounds: &str) -> String {
    with_stages(&format!(
        "  l:\n    loop: {rounds}\n    start: x\n    stages:\n      x:\n        wait: checks\n        \
         deadline: 1h\n        next:\n          passed: {{}}\n          failed: {{}}\n    next:\n      \
         passed: {{}}\n      failed: {{}}\n"
    ))
}

#[test_log::test]
fn a_loop_that_is_no_whole_number_of_rounds_is_a_problem() {
    for rounds in ["0", "-1", "two", "\"\""] {
        let given = rounds.trim_matches('"');
        assert_problems(
            &a_loop(rounds),
            &[&format!(
                "the stage `l`'s `loop` is `{given}`, not a whole number of rounds, 1 or more"
            )],
        );
    }
    assert!(check(&a_loop("1")).is_ok());
}

/// A group in a group in a loop. Each round of `outer` builds, then
/// verifies: a review that approves ends `verify` and `outer`, and one
/// that asks for changes has `fix-up` fix them and wait for the checks.
/// Checks that pass end `fix-up` and `verify` with `passed`, which starts
/// the next round of `outer`; checks that fail end all three groups and
/// the run.
const NESTED: &str = r"
workers:
  w: {}
on:
  - event: issue_labeled
    then: outer
  - event: issue_commented
    then: fix
stages:
  outer:
    loop: 2
    start: build
    stages:
      build:
        worker: w
        prompt: p.md
        result: r.json
        next:
          done:
            then: verify
      verify:
        start: review
        stages:
          review:
            worker: w
            prompt: p.md
            result: r.json
            next:
              approved: {}
              changes:
                then: fix-up
          fix-up:
            start: fix
            stages:
              fix:
                worker: w
                prompt: p.md
                result: r.json
                next:
                  done:
                    then: ci
              ci:
                wait: checks
                deadline: 6h
                next:
                  passed: {}
                  failed: {}
            next:
              passed: {}
              failed: {}
        next:
          approved: {}
          passed:
            then: build
          failed: {}
    next:
      approved:
        then: after
      failed: {}
  after:
    worker: w
    prompt: p.md
    result: r.json
    next:
      done: {}
";

#[test_log::test]
fn a_group_in_a_group_in_a_loop_ends_each_group_with_the_outcome_that_its_next_maps() {
    let pipeline = check(NESTED).unwrap();
    let follow = |stage: &str, outcome: &str| {
        let transition = pipeline
            .follow(&name(stage), &Outcome::new(outcome))
            .unwrap();
        (
            transition.ends().to_vec(),
            transition.to().map(|to| {
                (
                    to.new_round_of().cloned(),
                    to.enters().to_vec(),
                    to.stage().clone(),
                )
            }),
        )
    };

    assert_eq!(
        follow("review", "changes"),
        (vec![], Some((None, names(&["fix-up"]), name("fix"))))
    );
    assert_eq!(
        follow("ci", "passed"),
        (
            names(&["fix-up", "verify"]),
            Some((Some(name("outer")), vec![], name("build")))
        ),
        "`passed` ends `fix-up`, then `verify`, whose `next` starts `outer` again"
    );
    assert_eq!(
        follow("ci", "failed"),
        (names(&["fix-up", "verify", "outer"]), None)
    );
    assert_eq!(
        follow("review", "approved"),
        (
            names(&["verify", "outer"]),
            Some((None, vec![], name("after")))
        )
    );
    let entering = pipeline.entering(&name("fix")).unwrap();
    assert_eq!(entering.enters(), names(&["outer", "verify", "fix-up"]));
    assert_eq!(entering.stage(), &name("fix"));
    assert_eq!(
        pipeline.groups_around(&name("ci")),
        names(&["outer", "verify", "fix-up"])
    );
    let Some(Stage::Group(verify)) = pipeline.stage(&name("verify")) else {
        panic!("`verify` is a group");
    };
    assert_eq!(verify.rounds(), None);
    let outcomes: Vec<&str> = verify.next().iter().map(|(o, _)| o.as_str()).collect();
    assert_eq!(outcomes, ["approved", "passed", "failed"]);
}

#[test_log::test]
fn a_loops_then_is_a_problem_as_a_group_has_next() {
    assert_problems(
        &with_stages(
            "  l:\n    loop: 2\n    start: x\n    stages:\n      x:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed: {}\n          failed: {}\n    then: a\n",
        ),
        &[
            "the stage `l` has no `next`",
            "the stage `l` has the key `then`: a group's keys are `start`, `stages`, `loop` and \
             `next`",
        ],
    );
}

#[test_log::test]
fn a_start_that_is_no_stage_of_the_group_is_a_problem() {
    assert_problems(
        &with_stages(
            "  l:\n    loop: 2\n    start: a\n    stages:\n      x:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed: {}\n          failed: {}\n    next:\n      \
             passed: {}\n      failed: {}\n",
        ),
        &["the group `l` starts with `a`, which is not a stage of the group"],
    );
}

#[test_log::test]
fn a_group_that_no_outcome_ends_is_a_problem() {
    assert_problems(
        &with_stages(
            "  g:\n    start: x\n    stages:\n      x:\n        worker: w\n        prompt: p.md\n        \
             result: r.json\n        next:\n          again:\n            then: y\n      y:\n        \
             worker: w\n        prompt: p.md\n        result: r.json\n        next:\n          \
             again:\n            then: x\n    next: {}\n",
        ),
        &[
            "the group `g` has no outcome that ends it",
            "a path leads from the stage `x` back to it, by `y` and `x`: only a loop repeats \
             stages",
        ],
    );
}

#[test_log::test]
fn a_groups_next_has_an_entry_for_each_outcome_that_ends_it_and_no_other() {
    assert_problems(
        &with_stages(
            "  g:\n    start: x\n    stages:\n      x:\n        wait: checks\n        deadline: 1h\n        \
             next:\n          passed: {}\n          failed:\n            then: y\n      y:\n        \
             worker: w\n        prompt: p.md\n        result: r.json\n        next:\n          \
             gave-up: {}\n    next:\n      passed: {}\n      failed: {}\n",
        ),
        &[
            "the stage `g`'s `next` has no entry for the outcome `gave-up`, which ends the group",
            "the stage `g`'s `next` has an entry for `failed`, which is not an outcome that ends \
             the group",
        ],
    );
}

#[test_log::test]
fn a_then_to_what_is_no_stage_of_its_scope_is_a_problem() {
    assert_problems(
        &with_stages(
            "  b:\n    worker: w\n    prompt: p.md\n    result: r.json\n    next:\n      done:\n        then: nowhere\n",
        ),
        &["the stage `b`'s outcome `done` leads to `nowhere`, which is not a stage"],
    );
    assert_problems(
        &with_on("  - event: pull_request_conflicted\n    then: nowhere\n"),
        &["entry 1 of `on` leads to `nowhere`, which is not a stage"],
    );
    assert_problems(
        &with_on("  - event: pull_request_conflicted\n    then: end\n"),
        &["entry 1 of `on` leads to `end`, which is not a stage"],
    );
    let in_loop = |then: &str| {
        with_stages(&format!(
            "  l:\n    loop: 2\n    start: x\n    stages:\n      x:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed:\n            then: {then}\n          \
             failed: {{}}\n    next:\n      failed:\n        then: a\n"
        ))
    };
    assert_problems(
        &in_loop("a"),
        &[
            "the stage `x`'s outcome `passed` leads to `a`, which is not a stage of the group \
             `l`: a stage of a group names a stage of the same group, or `end`",
        ],
    );
    assert_problems(
        &in_loop("xx"),
        &["the stage `x`'s outcome `passed` leads to `xx`, which is not a stage"],
    );
    let in_group = |then: &str| {
        with_stages(&format!(
            "  l:\n    loop: 2\n    start: x\n    stages:\n      x:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed: {{}}\n          failed: {{}}\n    next:\n      \
             passed: {{}}\n      failed: {{}}\n  b:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
             next:\n      done:\n        then: {then}\n"
        ))
    };
    assert_problems(
        &in_group("x"),
        &[
            "the stage `b`'s outcome `done` leads to `x`, which is a stage of the group `l`: a \
             stage outside a group names the group",
        ],
    );
    assert!(check(&in_group("l")).is_ok());
    let to_inner = NESTED.replace(
        "                then: fix-up\n",
        "                then: fix\n",
    );
    assert_problems(
        &to_inner,
        &[
            "the stage `review`'s outcome `changes` leads to `fix`, which is not a stage of the \
             group `verify`: a stage of a group names a stage of the same group, or `end`",
        ],
    );
    let from_outside = NESTED.replace(
        "    next:\n      approved:\n        then: after\n",
        "    next:\n      approved:\n        then: ci\n",
    );
    assert_problems(
        &from_outside,
        &[
            "the stage `outer`'s outcome `approved` leads to `ci`, which is a stage of the group \
             `fix-up`: a stage outside a group names the group",
        ],
    );
    assert_eq!(
        problems(&NESTED.replace("    then: fix\n", "    then: ci\n")),
        Vec::<String>::new(),
        "an entry of `on` names a stage at any depth"
    );
}

#[test_log::test]
fn a_path_back_to_a_stage_outside_a_loop_is_a_problem() {
    let stage = |name: &str, then: &str| {
        format!(
            "  {name}:\n    worker: w\n    prompt: p.md\n    result: r.json\n    next:\n      done:\n        then: {then}\n"
        )
    };
    assert_problems(
        &with_stages(&format!(
            "{}{}{}",
            stage("b", "c"),
            stage("c", "d"),
            stage("d", "b")
        )),
        &[
            "a path leads from the stage `b` back to it, by `c`, `d` and `b`: only a loop repeats \
           stages",
        ],
    );
    assert_problems(
        &with_stages(&stage("b", "b")),
        &["a path leads from the stage `b` back to it, by `b`: only a loop repeats stages"],
    );
    assert_problems(
        &with_stages(&format!(
            "{}  l:\n    loop: 1\n    start: x\n    stages:\n      x:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed: {{}}\n          failed: {{}}\n    next:\n      \
             passed:\n        then: b\n      failed: {{}}\n",
            stage("b", "l")
        )),
        &["a path leads from the stage `b` back to it, by `l` and `b`: only a loop repeats stages"],
    );
    let through_fix = NESTED.replace(
        "                  failed: {}\n            next:\n",
        "                  failed:\n                    then: fix\n            next:\n",
    );
    assert_problems(
        &through_fix,
        &[
            "the stage `fix-up`'s `next` has an entry for `failed`, which is not an outcome that \
             ends the group",
            "a path leads from the stage `fix` back to it, by `ci` and `fix`: only a loop repeats \
             stages",
        ],
    );
    let through_review = NESTED.replace(
        "              approved: {}\n              changes:\n",
        "              approved:\n                then: review\n              changes:\n",
    );
    assert_problems(
        &through_review,
        &[
            "the stage `verify`'s `next` has an entry for `approved`, which is not an outcome \
             that ends the group",
            "a path leads from the stage `review` back to it, by `review`: only a loop repeats \
             stages",
        ],
    );
}

#[test_log::test]
fn an_entry_without_an_event_or_with_one_that_does_not_exist_is_a_problem() {
    assert_problems(
        &with_on("  - then: a\n"),
        &["entry 1 of `on` has no `event`"],
    );
    assert_problems(
        &with_on("  - event: issue.labeled\n    then: a\n"),
        &["entry 1 of `on` names the event `issue.labeled`, which is not an event"],
    );
}

#[test_log::test]
fn a_filter_key_that_the_event_does_not_take_is_a_problem_naming_its_keys() {
    assert_problems(
        &with_on(
            "  - event: pull_request_merged\n    filter:\n      keywords: [x]\n      colour: [red]\n    then: a\n",
        ),
        &[
            "entry 1 of `on` has the filter key `keywords`, which `pull_request_merged` does not \
           take: its keys are `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, \
           `labels`, `states` and `skip_bots`",
            "entry 1 of `on` has the filter key `colour`, which `pull_request_merged` does not \
           take: its keys are `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, \
           `labels`, `states` and `skip_bots`",
        ],
    );
    assert_problems(
        &with_on(
            "  - event: pull_request_conflicted\n    filter:\n      skip_bots: none\n    then: a\n",
        ),
        &[
            "entry 1 of `on` has the filter key `skip_bots`, which `pull_request_conflicted` does \
           not take: its keys are `base_branches`, `pr_numbers`, `paths`, `assignees`, \
           `authors`, `labels` and `states`",
        ],
    );
}

#[test_log::test]
fn a_filter_on_cron_fired_is_a_problem() {
    assert_problems(
        &with_on(
            "  - event: cron_fired\n    filter: {}\n    schedule:\n      cron: \"0 6 * * 1\"\n    then: a\n",
        ),
        &["entry 1 of `on` has a `filter`, which `cron_fired` does not take"],
    );
}

#[test_log::test]
fn a_schedule_with_a_key_other_than_cron_is_a_problem() {
    assert_problems(
        &with_on(
            "  - event: cron_fired\n    schedule:\n      cron: \"0 6 * * 1\"\n      timezone: UTC\n    then: a\n",
        ),
        &["entry 1 of `on`'s `schedule` has the key `timezone`: its key is `cron`"],
    );
}

#[test_log::test]
fn a_matcher_that_is_no_list_and_no_mapping_of_in_and_not_in_is_a_problem() {
    for matcher in ["ready", "{ is: [ready] }", "{ in: ready }"] {
        assert_problems(
            &with_on(&format!(
                "  - event: issue_labeled\n    filter:\n      labels: {matcher}\n    then: a\n"
            )),
            &[
                "entry 1 of `on`'s `labels` is not a list, or a mapping with `in`, `not_in` or \
               both",
            ],
        );
    }
}

#[test_log::test]
fn a_value_in_both_in_and_not_in_is_a_problem() {
    assert_problems(
        &with_on(
            "  - event: issue_labeled\n    filter:\n      labels: { in: [a, b], not_in: [c, b] }\n    then: a\n",
        ),
        &["entry 1 of `on`'s `labels` has `b` in both `in` and `not_in`"],
    );
    assert_problems(
        &with_on(
            "  - event: issue_labeled\n    filter:\n      authors: { in: [Bob], not_in: [bob] }\n    then: a\n",
        ),
        &["entry 1 of `on`'s `authors` has `Bob` in both `in` and `not_in`"],
    );
    assert_problems(
        &with_on(
            "  - event: issue_labeled\n    filter:\n      labels: { in: [Bug], not_in: [bug] }\n    then: a\n",
        ),
        &["entry 1 of `on`'s `labels` has `Bug` in both `in` and `not_in`"],
    );
    assert_problems(
        &with_on(
            "  - event: commit_status\n    filter:\n      contexts: { in: [CI/Build], not_in: [ci/build] }\n    then: a\n",
        ),
        &["entry 1 of `on`'s `contexts` has `CI/Build` in both `in` and `not_in`"],
    );
}

#[test_log::test]
fn a_value_that_the_key_does_not_take_is_a_problem_saying_what_it_takes() {
    for (key, value, takes) in [
        (
            "review_states",
            "dismissed",
            "a review's state is `approved`, `changes_requested` or `commented`",
        ),
        ("states", "merged", "an item's state is `open` or `closed`"),
        (
            "states",
            "pending",
            "a status is `success`, `failure` or `error`",
        ),
        (
            "pr_numbers",
            "seven",
            "a pull request's number is a whole number",
        ),
    ] {
        let event = match (key, value) {
            ("review_states", _) => "pull_request_review_submitted",
            ("states", "pending") => "commit_status",
            _ => "pull_request_opened",
        };
        assert_problems(
            &with_on(&format!(
                "  - event: {event}\n    filter:\n      {key}: [{value}]\n    then: a\n"
            )),
            &[&format!(
                "entry 1 of `on`'s `{key}` holds `{value}`: {takes}"
            )],
        );
    }
}

#[test_log::test]
fn a_skip_bots_or_overlap_that_is_none_of_its_values_is_a_problem() {
    assert_problems(
        &with_on("  - event: issue_labeled\n    filter:\n      skip_bots: humans\n    then: a\n"),
        &["entry 1 of `on`'s `skip_bots` is `humans`: it is `all`, `self` or `none`"],
    );
    assert_problems(
        &with_on("  - event: issue_labeled\n    overlap: wait\n    then: a\n"),
        &["entry 1 of `on`'s `overlap` is `wait`: it is `queue` or `skip`"],
    );
    assert_problems(
        &with_on("  - event: issue_labeled\n    overlap: cancel\n    then: a\n"),
        &["entry 1 of `on`'s `overlap` is `cancel`: it is `queue` or `skip`"],
    );
}

#[test_log::test]
fn cron_fired_without_a_schedule_and_a_schedule_on_another_event_are_problems() {
    assert_problems(
        &with_on("  - event: cron_fired\n    then: a\n"),
        &["entry 1 of `on` is for `cron_fired`, and has no `schedule`"],
    );
    assert_problems(
        &with_on(
            "  - event: issue_labeled\n    schedule:\n      cron: \"0 6 * * 1\"\n    then: a\n",
        ),
        &["entry 1 of `on` has a `schedule`, which only `cron_fired` takes"],
    );
}

#[test_log::test]
fn the_filter_of_an_entry_is_read_into_its_keys() {
    let pipeline = check(&with_on(
        "  - event: pull_request_opened\n    filter:\n      states: { not_in: [closed] }\n      \
         pr_numbers: [7]\n      skip_bots: none\n    then: a\n",
    ))
    .unwrap();
    let Trigger::Event(filter) = pipeline.on()[0].trigger() else {
        panic!("an event's entry");
    };

    assert_eq!(filter.event(), EventName::PullRequestOpened);
    let Some(KeyMatcher::States(states)) = filter.get(FilterKey::States) else {
        panic!("{filter:?}");
    };
    assert_eq!(
        states,
        &crate::store::filters::Matcher::new(vec![], vec![ItemState::Closed]).unwrap()
    );
    assert_eq!(
        filter.get(FilterKey::SkipBots),
        Some(&KeyMatcher::SkipBots(SkipBots::None))
    );
}

#[test_log::test]
fn the_states_of_a_commit_status_entry_are_statuses_whatever_their_case() {
    let pipeline = check(&with_on(
        "  - event: commit_status\n    filter:\n      states: [FAILURE, error]\n      \
         contexts: [ci/build]\n    then: a\n",
    ))
    .unwrap();
    let Trigger::Event(filter) = pipeline.on()[0].trigger() else {
        panic!("an event's entry");
    };

    let Some(KeyMatcher::StatusStates(states)) = filter.get(FilterKey::States) else {
        panic!("{filter:?}");
    };
    assert_eq!(
        states.r#in(),
        [
            crate::store::json::StatusState::Failure,
            crate::store::json::StatusState::Error
        ]
    );
    assert_eq!(
        filter.get(FilterKey::Contexts),
        Some(&KeyMatcher::Contexts(
            crate::store::filters::Matcher::new(vec!["ci/build".to_string()], vec![]).unwrap()
        ))
    );
}

#[test_log::test]
fn a_paths_value_that_is_no_glob_is_a_problem() {
    let problems = problems(&with_on(
        "  - event: pull_request_merged\n    filter:\n      paths: { not_in: [\"docs/**\", \"src/[a-\"] }\n    then: a\n",
    ));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].starts_with(
            "entry 1 of `on`'s `paths` holds `src/[a-`, which is not a glob: a `[` is never closed by a `]`"
        ),
        "{problems:?}"
    );
}

#[test_log::test]
fn a_paths_value_of_a_form_that_no_glob_takes_is_a_problem_saying_why() {
    for (pattern, why) in [
        (
            "/docs/**",
            "a glob starts at the root of the repository, without a leading `/`",
        ),
        ("!docs/**", "a glob has no negation; use `not_in`"),
        (
            "docs/",
            "a glob matches files; end it with `/**` for every file below a directory",
        ),
        (
            "docs/**.md",
            "`**` is a whole segment, as in `docs/**/*.md`",
        ),
    ] {
        let problems = problems(&with_on(&format!(
            "  - event: push\n    filter:\n      paths: [\"{pattern}\"]\n    then: a\n"
        )));
        assert_eq!(
            problems,
            [format!(
                "entry 1 of `on`'s `paths` holds `{pattern}`, which is not a glob: {why}"
            )],
            "{pattern}"
        );
    }
}

#[test_log::test]
fn a_schedule_that_is_no_cron_expression_of_five_fields_is_a_problem() {
    for schedule in [
        "0 6 * *",
        "0 0 6 * * 1",
        "61 6 * * 1",
        "every monday",
        "@weekly",
    ] {
        let problems = problems(&with_on(&format!(
            "  - event: cron_fired\n    schedule:\n      cron: \"{schedule}\"\n    then: a\n"
        )));
        assert_eq!(problems.len(), 1, "{schedule}: {problems:?}");
        assert!(
            problems[0].starts_with(&format!(
                "entry 1 of `on`'s `cron` is `{schedule}`, not a cron expression of five fields: "
            )),
            "{problems:?}"
        );
    }
}

#[test_log::test]
fn an_entry_without_then_is_a_problem() {
    assert_problems(
        &with_on("  - event: pull_request_conflicted\n"),
        &["entry 1 of `on` has no `then`"],
    );
}

/// A pipeline whose stage `a`'s agent can ask for `can`, and whose `on`
/// starts at `a` from `starter`.
fn started(starter: &str, can: &str) -> String {
    format!("{}on:\n  - {starter}\n    then: a\n", asking(can))
}

#[test_log::test]
fn add_comment_in_a_stage_that_cron_fired_leads_to_has_no_item() {
    assert_problems(
        &started(
            "event: cron_fired\n    schedule:\n      cron: \"0 6 * * 1\"",
            "      add_comment: {}\n",
        ),
        &[
            "the stage `a` can ask for `add_comment`, and entry 1 of `on` leads there: a run \
             that `cron_fired` starts has no item",
        ],
    );
    assert!(
        check(&started(
            "event: cron_fired\n    schedule:\n      cron: \"0 6 * * 1\"",
            "      add_comment: { target: \"*\" }\n      create_issue: {}\n",
        ))
        .is_ok(),
        "an output whose agent gives the item, or that files one, needs none"
    );
}

#[test_log::test]
fn create_pull_request_in_a_stage_that_a_merge_or_a_closing_leads_to_has_no_branch() {
    for event in ["pull_request_merged", "pull_request_closed"] {
        assert_problems(
            &started(
                &format!("event: {event}"),
                "      create_pull_request: {}\n",
            ),
            &[&format!(
                "the stage `a` can ask for `create_pull_request`, and entry 1 of `on` leads \
                 there: a run that `{event}` starts has no branch"
            )],
        );
    }
}

#[test_log::test]
fn an_output_on_a_pull_request_where_the_run_has_none_is_a_problem() {
    assert_problems(
        &started(
            "event: workflow_run_completed",
            "      mark_pull_request_as_ready_for_review: {}\n",
        ),
        &[
            "the stage `a` can ask for `mark_pull_request_as_ready_for_review`, and entry 1 of \
             `on` leads there: a run that `workflow_run_completed` starts has no pull request",
        ],
    );
    assert!(
        check(&started(
            "event: issue_labeled",
            "      mark_pull_request_as_ready_for_review: {}\n",
        ))
        .is_ok()
    );
    assert!(
        check(&started(
            "event: workflow_run_completed",
            "      push_to_pull_request_branch: { target: 7 }\n",
        ))
        .is_ok()
    );
}

#[test_log::test]
fn an_output_on_an_issue_where_the_item_is_a_pull_request_is_a_problem() {
    assert_problems(
        &started(
            "event: pull_request_commented",
            "      link_sub_issue: {}\n",
        ),
        &[
            "the stage `a` can ask for `link_sub_issue`, and entry 1 of `on` leads there: the \
             item of a run that `pull_request_commented` starts is a pull request, not an issue",
        ],
    );
}

#[test_log::test]
fn a_wait_for_a_pull_request_that_the_event_rules_out_is_a_problem() {
    assert_problems(
        &format!(
            "{}  c:\n    wait: merge-allowed\n    deadline: 1d\n    next:\n      allowed: {{}}\n      behind: {{}}\non:\n  - event: cron_fired\n    schedule:\n      cron: \"0 * * * *\"\n    then: c\n",
            with_stages("")
        ),
        &[
            "the stage `c` waits for `merge-allowed`, and entry 1 of `on` leads there: a run that \
           `cron_fired` starts has no pull request",
        ],
    );
}

#[test_log::test]
fn the_paths_of_an_entry_go_through_loops_and_out_of_them() {
    let text = "workers:\n  w: {}\nstages:\n  l:\n    loop: 2\n    start: x\n    stages:\n      x:\n        \
         worker: w\n        prompt: p.md\n        result: r.json\n        can:\n          \
         create_pull_request: {}\n        next:\n          done: {}\n    next:\n      done:\n        \
         then: after\n  after:\n    worker: w\n    prompt: p.md\n    result: r.json\n    can:\n      \
         add_comment: {}\n    next:\n      done: {}\non:\n  - event: workflow_run_completed\n    then: l\n";
    assert_problems(
        text,
        &[
            "the stage `x` can ask for `create_pull_request`, and entry 1 of `on` leads there: a \
             run that `workflow_run_completed` starts has no branch",
            "the stage `after` can ask for `add_comment`, and entry 1 of `on` leads there: a run \
             that `workflow_run_completed` starts has no item",
        ],
    );
}

#[test_log::test]
fn the_paths_of_an_entry_at_a_stage_in_a_group_leave_it_by_its_next_for_the_same_outcome() {
    let text = r"
workers:
  w: {}
stages:
  l:
    start: y
    stages:
      y:
        worker: w
        prompt: p.md
        result: r.json
        next:
          failed: {}
          done:
            then: x
      x:
        worker: w
        prompt: p.md
        result: r.json
        next:
          done: {}
    next:
      failed:
        then: elsewhere
      done:
        then: after
  after:
    wait: checks
    deadline: 1h
    next:
      passed: {}
      failed: {}
  elsewhere:
    wait: merge-allowed
    deadline: 1h
    next:
      allowed: {}
      behind: {}
on:
  - event: workflow_run_completed
    then: x
";
    assert_problems(
        text,
        &[
            "the stage `after` waits for `checks`, and entry 1 of `on` leads there: a run that \
           `workflow_run_completed` starts has no pull request",
        ],
    );
}

#[test_log::test]
fn an_entry_that_names_a_stage_of_a_group_starts_its_run_in_the_group() {
    let text = r"
workers: {}
stages:
  l:
    loop: 2
    start: x
    stages:
      x:
        wait: checks
        deadline: 1h
        next:
          passed: {}
          failed: {}
    next:
      passed: {}
      failed: {}
on:
  - event: workflow_run_completed
    then: x
";
    assert_problems(
        text,
        &[
            "the stage `x` waits for `checks`, and entry 1 of `on` leads there: a run that \
           `workflow_run_completed` starts has no pull request",
        ],
    );
}

#[test_log::test]
fn every_problem_of_a_file_is_found_in_one_check() {
    let text = r#"
workers:
  w:
    effort: hard
on:
  - event: issue_labled
    then: b
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    then: a
stages:
  a:
    worker: w
    prompt: p.md
    result: r.json
    colour: red
    can:
      add_comment: {}
    next:
      done:
        then: b
  b:
    wait: checks
    deadline: soon
    next:
      passed:
        then: a
      failed: {}
"#;
    assert_problems(
        text,
        &[
            "the worker `w`: the setting `effort` is \"hard\": it is `low`, `medium`, `high`, \
             `xhigh` or `max`",
            "entry 1 of `on` names the event `issue_labled`, which is not an event",
            "the stage `a` has the key `colour`: an agent stage's keys are `worker`, `prompt`, \
             `result`, `can` and `next`",
            "the stage `b`'s `deadline` is `soon`, not a duration such as `6h`",
            "a path leads from the stage `a` back to it, by `b` and `a`: only a loop repeats stages",
            "the stage `a` can ask for `add_comment`, and entry 2 of `on` leads there: a run \
             that `cron_fired` starts has no item",
            "the stage `b` waits for `checks`, and entry 2 of `on` leads there: a run that \
             `cron_fired` starts has no pull request",
        ],
    );
}

#[test_log::test]
fn a_worker_whose_variables_an_environment_cannot_hold_or_that_are_never_passed_is_a_problem() {
    let worker = |settings: &str| {
        format!(
            "workers:\n  w:\n{settings}stages:\n  a:\n    worker: w\n    prompt: p.md\n    \
             result: r.json\n    next: {{}}\n"
        )
    };
    assert_problems(
        &worker("    session-env:\n      A=B: x\n"),
        &[
            "the worker `w`: the setting `session-env` sets `A=B`, a name with `=`, which an \
           environment can't hold",
        ],
    );
    assert_problems(
        &worker("    session-pass-env: [GH_TOKEN]\n"),
        &[
            "the worker `w`: the setting `session-pass-env` names `GH_TOKEN`: sessions are never \
           given Linewright's own credentials",
        ],
    );
    assert_problems(
        &worker("    session-pass-env: [A*B]\n"),
        &["the worker `w`: the setting `session-pass-env` names `A*B`: a `*` can only end a name"],
    );
}

#[test_log::test]
fn a_worker_named_in_a_misshapen_reference_is_not_said_to_be_named_by_no_stage() {
    assert_problems(
        "workers:\n  W: {}\nstages:\n  a:\n    worker: W\n    prompt: p.md\n    result: r.json\n    \
         next: {}\n",
        &[
            "the worker's name `W` is not lowercase letters and digits in groups joined by a \
             single `-`",
            "the stage `a`'s worker `W` is not lowercase letters and digits in groups joined by \
             a single `-`",
        ],
    );
}

#[test_log::test]
fn a_group_without_a_start_still_leads_an_entry_on_to_its_next() {
    assert_problems(
        "workers:\n  w: {}\nstages:\n  l:\n    loop: 2\n    stages: {}\n    next:\n      done:\n        \
         then: after\n  after:\n    worker: w\n    prompt: p.md\n    result: r.json\n    can:\n      \
         add_comment: {}\n    next:\n      done: {}\non:\n  - event: cron_fired\n    schedule:\n      \
         cron: \"0 6 * * 1\"\n    then: l\n",
        &[
            "the stage `l` has no `start`",
            "the group `l` has no outcome that ends it",
            "the stage `l`'s `next` has an entry for `done`, which is not an outcome that ends \
             the group",
            "the stage `after` can ask for `add_comment`, and entry 1 of `on` leads there: a run \
             that `cron_fired` starts has no item",
        ],
    );
}

#[test_log::test]
fn each_path_back_through_other_stages_is_a_problem_of_its_own() {
    let stage = |name: &str, thens: &str| {
        format!(
            "  {name}:\n    worker: w\n    prompt: p.md\n    result: r.json\n    next:\n{thens}"
        )
    };
    assert_problems(
        &with_stages(&format!(
            "{}{}",
            stage("b", "      done:\n        then: c\n"),
            stage(
                "c",
                "      done:\n        then: b\n      again:\n        then: c\n"
            )
        )),
        &[
            "a path leads from the stage `b` back to it, by `c` and `b`: only a loop repeats \
             stages",
            "a path leads from the stage `c` back to it, by `c`: only a loop repeats stages",
        ],
    );
}

#[test_log::test]
fn a_stage_of_a_loop_that_shares_its_name_with_one_outside_leads_to_the_one_of_its_loop() {
    assert_problems(
        &with_stages(
            "  l:\n    loop: 2\n    start: a\n    stages:\n      a:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed:\n            then: a\n          failed: {}\n    \
             next:\n      failed: {}\n",
        ),
        &["two stages are named `a`"],
    );
}

#[test_log::test]
fn a_group_whose_outcomes_its_stages_problems_hide_has_no_problem_of_its_outcomes() {
    assert_problems(
        &with_stages(
            "  g:\n    start: x\n    stages:\n      x:\n        wait: checks\n        deadline: 1h\n        \
             next:\n          passed:\n            then: Bad\n          failed: {}\n    next:\n      \
             failed: {}\n",
        ),
        &[
            "the stage `x`'s outcome `passed`'s `then` `Bad` is not lowercase letters and digits \
             in groups joined by a single `-`",
        ],
    );
    assert_problems(
        &with_stages("  g:\n    start: x\n    next:\n      done: {}\n"),
        &["the stage `g` has no `stages`"],
    );
}
