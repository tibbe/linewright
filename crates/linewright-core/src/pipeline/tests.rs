use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::time::Duration;

use super::*;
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
    overlap: cancel
    then: implement
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    then: missing-regression-tests
stages:
  design:
    worker: design
    prompt: prompts/design.md
    result: results/design.schema.json
    next:
      designed:
        do:
          - comment
        then: implement
      nothing-to-build:
        do:
          - comment
          - workitem.label.add: [ready-for-human]
  implement:
    worker: implement
    prompt: prompts/implement.md
    result: results/implement.schema.json
    next:
      done:
        do:
          - branch.push
          - pr.create: { draft: true }
          - workitem.create
        then: checks
  checks:
    wait: checks
    deadline: 6h
    next:
      passed:
        do:
          - pr.ready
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
        next:
          done:
            do:
              - branch.push
            then: checks-again
      checks-again:
        wait: checks
        deadline: 6h
        next:
          passed:
            then: end
          failed:
            then: fix-ci
  missing-regression-tests:
    worker: scout
    prompt: prompts/missing-regression-tests.md
    result: results/issues.schema.json
    next:
      done:
        do:
          - workitem.create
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
    assert_eq!(overlaps, [Overlap::Queue, Overlap::Cancel, Overlap::Queue]);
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
    let done = implement.next().get("done").unwrap();
    assert_eq!(
        done.actions(),
        [
            Action::BranchPush,
            Action::PrCreate { draft: true },
            Action::WorkitemCreate
        ]
    );
    assert_eq!(done.then(), &Then::Stage(StageName::new("checks").unwrap()));

    let Some(Stage::Wait(checks)) = pipeline.stages().get(&StageName::new("checks").unwrap())
    else {
        panic!("checks is a wait");
    };
    assert_eq!(checks.wait(), WaitFor::Checks);
    assert_eq!(checks.deadline(), Duration::from_hours(6));
    assert_eq!(checks.next().get("passed").unwrap().then(), &Then::End);

    let Some(Stage::Loop(fix)) = pipeline
        .stages()
        .get(&StageName::new("fix-checks").unwrap())
    else {
        panic!("fix-checks is a loop");
    };
    assert_eq!(fix.rounds(), NonZeroU32::new(2).unwrap());
    assert_eq!(fix.start().as_str(), "fix-ci");
    assert_eq!(fix.then(), &Then::End);
    assert!(matches!(
        fix.stages().get(&StageName::new("checks-again").unwrap()),
        Some(Inner::Wait(_))
    ));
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
    overlap: cancel
    then: rework
  - event: pull_request_conflicted
    then: rework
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
    next:
      ready:
        do:
          - comment
          - workitem.type
          - workitem.label.remove: [needs-triage]
          - workitem.label.add: [ready-for-agent]
      needs-info:
        do: [comment, workitem.assign, workitem.label.add: [needs-info]]
      duplicate:
        do: [comment, workitem.close]
  build:
    worker: build
    prompt: prompts/build.md
    result: results/build.schema.json
    next:
      done:
        do: [branch.push, pr.create, workitem.create]
        then: checks
  checks:
    wait: checks
    deadline: 6h
    next:
      passed:
        do: [pr.ready]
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
        next:
          done:
            do: [branch.push]
            then: checks-again
          gave-up:
            do: [comment]
      checks-again:
        wait: checks
        deadline: 2h
        next:
          passed:
            then: end
          failed:
            then: fix-ci
    then: merge
  merge:
    wait: merge-allowed
    deadline: 7d
    next:
      allowed:
        do: [pr.merge]
      behind:
        do: [pr.update-branch]
  rework:
    worker: build
    prompt: prompts/rework.md
    result: results/rework.schema.json
    next:
      done:
        do: [branch.push, pr.edit-body, pr.thread.reply, pr.request-review]
        then: checks
      rejected:
        do: [pr.close]
  release-notes:
    worker: watch
    prompt: prompts/release-notes.md
    result: results/release-notes.schema.json
    next:
      written:
        do: [comment]
  watch:
    worker: watch
    prompt: prompts/watch.md
    result: results/watch.schema.json
    next:
      filed:
        do: [workitem.create]
"#;

#[test_log::test]
fn a_pipeline_of_every_kind_of_stage_event_filter_and_action_checks_with_no_problem() {
    let pipeline = check(EVERY_KIND).unwrap();

    let mut operations = Vec::new();
    let mut collect = |next: &Next| {
        for (_, follow) in next.iter() {
            operations.extend(follow.actions().iter().map(Action::operation));
        }
    };
    for (_, stage) in pipeline.stages().iter() {
        match stage {
            Stage::Agent(stage) => collect(stage.next()),
            Stage::Wait(stage) => collect(stage.next()),
            Stage::Loop(stage) => {
                for (_, inner) in stage.stages().iter() {
                    match inner {
                        Inner::Agent(own) => collect(own.next()),
                        Inner::Wait(own) => collect(own.next()),
                    }
                }
            }
        }
    }
    for operation in Operation::ALL {
        assert!(operations.contains(&operation), "{operation}");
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
             deadline: 1h\n        next:\n          passed: {}\n          failed: {}\n",
        ),
        &[&format!("the loop `l`'s `start` `Fix` {groups}")],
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
        &["the stage `l` has no `start`"],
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
           `result` and `next`",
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
            "  l:\n    loop: 1\n    start: x\n    next: {}\n    stages:\n      x:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed: {}\n          failed: {}\n",
        ),
        &[
            "the stage `l` has the key `next`: a loop's keys are `loop`, `start`, `stages` and `then`",
        ],
    );
    assert_problems(
        "workers:\n  w: {}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
         next:\n      done:\n        than: a\n",
        &[
            "the stage `a`'s outcome `done` has the key `than`: what follows an outcome is `do`, \
           `then` or both",
        ],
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
             deadline: 1h\n        next:\n          passed: {}\n          failed: {}\n",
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
fn do_that_is_not_a_list_of_actions_is_a_problem() {
    assert_problems(
        &doing_value("comment"),
        &["the stage `a`'s outcome `done`'s `do` is not a list of actions"],
    );
}

/// A pipeline whose stage `a`'s outcome `done` does `value`.
fn doing_value(value: &str) -> String {
    format!(
        "workers:\n  w: {{}}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
         next:\n      done:\n        do: {value}\n"
    )
}

/// A pipeline whose stage `a`'s outcome `done` does `actions`.
fn doing(actions: &str) -> String {
    format!(
        "workers:\n  w: {{}}\nstages:\n  a:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
         next:\n      done:\n        do:\n{actions}"
    )
}

#[test_log::test]
fn an_action_that_is_not_an_operation_or_its_settings_is_a_problem() {
    let place = "the stage `a`'s outcome `done`";
    assert_problems(
        &doing("          - [comment]\n"),
        &[&format!(
            "{place} has an action that is not an operation's name, or the name with its settings"
        )],
    );
    assert_problems(
        &doing("          - {comment: x, branch.push: y}\n"),
        &[&format!(
            "{place} has an action that is not an operation's name, or the name with its settings"
        )],
    );
    assert_problems(
        &doing("          - pr.creat\n"),
        &[&format!(
            "{place} does `pr.creat`, which is not an operation"
        )],
    );
    assert_problems(
        &doing("          - comment: {body: hi}\n"),
        &[&format!(
            "{place} gives `comment` settings, and it takes none"
        )],
    );
    assert_problems(
        &doing("          - workitem.label.add\n"),
        &[&format!(
            "{place} does `workitem.label.add` without its labels, such as \
             `- workitem.label.add: [ready-for-human]`"
        )],
    );
    assert_problems(
        &doing("          - workitem.label.remove: []\n"),
        &[&format!(
            "{place} does `workitem.label.remove` without its labels, such as \
             `- workitem.label.remove: [ready-for-human]`"
        )],
    );
    let pr_create = format!(
        "{place} does `pr.create` with settings other than `draft`, which is `true` or `false`"
    );
    for settings in ["{draft: maybe}", "{title: x}", "[draft]", "yes"] {
        assert_problems(
            &doing(&format!("          - pr.create: {settings}\n")),
            &[&pr_create],
        );
    }
    let pipeline = check(&doing(
        "          - branch.push\n          - pr.create: {draft: false}\n          - pr.create\n          - workitem.label.add: [a, b]\n",
    ))
    .unwrap();
    let Some(Stage::Agent(a)) = pipeline.stages().get(&StageName::new("a").unwrap()) else {
        panic!("a is an agent stage");
    };
    let actions = a.next().get("done").unwrap().actions();
    assert_eq!(actions[1], Action::PrCreate { draft: false });
    assert_eq!(actions[2], Action::PrCreate { draft: false });
    let Action::LabelAdd(labels) = &actions[3] else {
        panic!("{actions:?}");
    };
    assert_eq!(labels.iter().collect::<Vec<_>>(), ["a", "b"]);
}

#[test_log::test]
fn an_operation_that_reads_a_key_where_there_is_no_result_is_a_problem() {
    assert_problems(
        &with_stages(
            "  c:\n    wait: checks\n    deadline: 6h\n    next:\n      passed:\n        do: [pr.edit-body]\n      \
             failed: {}\n",
        ),
        &[
            "the stage `c`'s outcome `passed` does `pr.edit-body`, which reads \
           `pull_request_body` from a result, and a wait has no result",
        ],
    );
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
}

/// The loop `l`, of `rounds` rounds, its own stage `x` a wait.
fn a_loop(rounds: &str) -> String {
    with_stages(&format!(
        "  l:\n    loop: {rounds}\n    start: x\n    stages:\n      x:\n        wait: checks\n        \
         deadline: 1h\n        next:\n          passed: {{}}\n          failed: {{}}\n"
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

#[test_log::test]
fn a_loop_in_a_loop_is_a_problem() {
    assert_problems(
        &with_stages(
            "  l:\n    loop: 2\n    start: m\n    stages:\n      m:\n        loop: 2\n        start: x\n        \
             stages:\n          x:\n            wait: checks\n            deadline: 1h\n            next:\n              \
             passed: {}\n              failed: {}\n",
        ),
        &["the stage `m` is a loop in the loop `l`: a loop holds no loop"],
    );
}

#[test_log::test]
fn a_start_that_is_no_stage_of_the_loop_is_a_problem() {
    assert_problems(
        &with_stages(
            "  l:\n    loop: 2\n    start: a\n    stages:\n      x:\n        wait: checks\n        \
             deadline: 1h\n        next:\n          passed: {}\n          failed: {}\n",
        ),
        &["the loop `l` starts with `a`, which is not a stage of the loop"],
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
             failed: {{}}\n    then: a\n"
        ))
    };
    assert_problems(
        &in_loop("a"),
        &[
            "the stage `x`'s outcome `passed` leads to `a`, which is not a stage of the loop `l`: \
           a stage of a loop names a stage of the same loop, or `end`",
        ],
    );
    assert_problems(
        &format!(
            "{}  b:\n    worker: w\n    prompt: p.md\n    result: r.json\n    next:\n      done:\n        then: x\n",
            in_loop("end")
        ),
        &[
            "the stage `b`'s outcome `done` leads to `x`, which is a stage of the loop `l`: a \
           stage outside a loop names the loop",
        ],
    );
    assert_problems(
        &format!(
            "{}  l2:\n    loop: 1\n    start: y\n    stages:\n      y:\n        wait: checks\n        deadline: 1h\n        next:\n          passed: {{}}\n          failed: {{}}\n    then: x\n",
            in_loop("end")
        ),
        &[
            "the loop `l2` leads to `x`, which is a stage of the loop `l`: a stage outside a loop \
           names the loop",
        ],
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
             deadline: 1h\n        next:\n          passed: {{}}\n          failed: {{}}\n    then: b\n",
            stage("b", "l")
        )),
        &["a path leads from the stage `b` back to it, by `l` and `b`: only a loop repeats stages"],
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
fn the_events_that_start_no_run_are_no_event() {
    for event in [
        "issue_mentioned",
        "pull_request_ready",
        "push",
        "commit_status",
    ] {
        assert_problems(
            &with_on(&format!("  - event: {event}\n    then: a\n")),
            &[&format!(
                "entry 1 of `on` names the event `{event}`, which is not an event"
            )],
        );
    }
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
            "pr_numbers",
            "seven",
            "a pull request's number is a whole number",
        ),
    ] {
        let event = match key {
            "review_states" => "pull_request_review_submitted",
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
        &["entry 1 of `on`'s `overlap` is `wait`: it is `queue`, `skip` or `cancel`"],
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
fn a_paths_value_that_is_no_glob_is_a_problem() {
    let problems = problems(&with_on(
        "  - event: pull_request_merged\n    filter:\n      paths: { not_in: [\"docs/**\", \"src/[a-\"] }\n    then: a\n",
    ));
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(
        problems[0].starts_with(
            "entry 1 of `on`'s `paths` holds `src/[a-`, which is not a glob: unclosed character class"
        ),
        "{problems:?}"
    );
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

/// A pipeline whose stage `a`'s outcome `done` does `actions`, and whose
/// `on` starts at `a` from `starter`.
fn started(starter: &str, actions: &str) -> String {
    format!("{}on:\n  - {starter}\n    then: a\n", doing(actions))
}

#[test_log::test]
fn comment_in_a_stage_that_cron_fired_leads_to_has_no_item() {
    assert_problems(
        &started(
            "event: cron_fired\n    schedule:\n      cron: \"0 6 * * 1\"",
            "          - comment\n",
        ),
        &[
            "the stage `a`'s outcome `done` does `comment`, and entry 1 of `on` leads there: a \
           run that `cron_fired` starts has no item",
        ],
    );
}

#[test_log::test]
fn branch_push_in_a_stage_that_a_merge_or_a_closing_leads_to_has_no_branch() {
    for event in ["pull_request_merged", "pull_request_closed"] {
        assert_problems(
            &started(&format!("event: {event}"), "          - branch.push\n"),
            &[&format!(
                "the stage `a`'s outcome `done` does `branch.push`, and entry 1 of `on` leads \
                 there: a run that `{event}` starts has no branch"
            )],
        );
    }
}

#[test_log::test]
fn an_operation_on_a_pull_request_where_the_run_has_none_is_a_problem() {
    assert_problems(
        &started("event: workflow_run_completed", "          - pr.ready\n"),
        &[
            "the stage `a`'s outcome `done` does `pr.ready`, and entry 1 of `on` leads there: a \
           run that `workflow_run_completed` starts has no pull request",
        ],
    );
    assert!(check(&started("event: issue_labeled", "          - pr.ready\n")).is_ok());
}

#[test_log::test]
fn an_operation_on_an_issue_where_the_item_is_a_pull_request_is_a_problem() {
    assert_problems(
        &started(
            "event: pull_request_commented",
            "          - workitem.type\n",
        ),
        &[
            "the stage `a`'s outcome `done` does `workitem.type`, and entry 1 of `on` leads \
           there: the item of a run that `pull_request_commented` starts is a pull request, not \
           an issue",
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
         worker: w\n        prompt: p.md\n        result: r.json\n        next:\n          done:\n            \
         do: [branch.push]\n    then: after\n  after:\n    worker: w\n    prompt: p.md\n    result: r.json\n    \
         next:\n      done:\n        do: [comment]\non:\n  - event: workflow_run_completed\n    then: l\n";
    assert_problems(
        text,
        &[
            "the stage `x`'s outcome `done` does `branch.push`, and entry 1 of `on` leads there: \
             a run that `workflow_run_completed` starts has no branch",
            "the stage `after`'s outcome `done` does `comment`, and entry 1 of `on` leads there: \
             a run that `workflow_run_completed` starts has no item",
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
    next:
      done:
        do: [comment]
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
             `result` and `next`",
            "the stage `b`'s `deadline` is `soon`, not a duration such as `6h`",
            "a path leads from the stage `a` back to it, by `b` and `a`: only a loop repeats stages",
            "the stage `a`'s outcome `done` does `comment`, and entry 2 of `on` leads there: a \
             run that `cron_fired` starts has no item",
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
fn a_loop_with_problems_of_its_own_still_leads_an_entry_on_to_its_then() {
    assert_problems(
        "workers:\n  w: {}\nstages:\n  l:\n    loop: 2\n    stages: {}\n    then: after\n  after:\n    \
         worker: w\n    prompt: p.md\n    result: r.json\n    next:\n      done:\n        do: [comment]\n\
         on:\n  - event: cron_fired\n    schedule:\n      cron: \"0 6 * * 1\"\n    then: l\n",
        &[
            "the stage `l` has no `start`",
            "the stage `after`'s outcome `done` does `comment`, and entry 1 of `on` leads there: \
             a run that `cron_fired` starts has no item",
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
             deadline: 1h\n        next:\n          passed:\n            then: a\n          failed: {}\n",
        ),
        &["two stages are named `a`"],
    );
}
