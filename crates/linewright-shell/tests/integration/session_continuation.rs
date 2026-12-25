//! A worker's session in a run continues the worker's earlier session on
//! the run's item, even one of a run that failed in its turn, and starts
//! fresh where the harness cannot continue it; a restarted stage starts its
//! new session as the interrupted one started. A task of a run keeps the
//! earlier session that a session of the run continued, and a trial of it
//! continues that session, whatever its age.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::TimeDelta;
use linewright_core::domain::{Number, ReviewState};
use linewright_core::harness::{HarnessKind, NotInstalled, Purpose, SessionError, SessionRef};
use linewright_core::name::Name;
use linewright_core::runs::{Ending, Outcome, RunId};
use linewright_core::session::{FreshReason, SessionOrigin};
use linewright_core::task::{BenchmarkChoice, Criteria, Target};
use linewright_core::testing::*;
use linewright_core::transcript::{self, SessionRecord, StartedFrom, Written};
use linewright_db::benchmarks::Benchmarks;
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;
use linewright_shell::runs::files::RunFiles;
use linewright_shell::task::{self, Task};
use linewright_shell::testing::*;
use linewright_shell::trial::Configuration;
use serde_json::{Value, json};

use crate::trial::{ran_trial_with, repository_files};

/// A pipeline of one worker, `builder`, whose `implement` stage opens a
/// pull request for an issue labeled `ready-for-agent`, and answers each
/// review of a pull request.
const PIPELINE: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: implement
  - event: pull_request_review_submitted
    then: implement
stages:
  implement:
    worker: builder
    prompt: prompts/implement.md
    result: results/implement.schema.json
    can:
      create_pull_request: {}
    next:
      done: {}
";

const SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "done" }
  },
  "required": ["outcome"]
}
"#;

/// A world whose repository holds the pipeline, seen once.
async fn with_the_pipeline() -> World {
    let mut world = World::new(crate::WRAPPER).await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", PIPELINE),
                (".linewright/prompts/implement.md", "Build {{item}}.\n"),
                (".linewright/results/implement.schema.json", SCHEMA),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
}

/// The answer of an `implement` that opens a pull request where the run
/// has none.
fn opening_a_pull_request(call: &Call) -> Answer {
    let dir = &call.spec.dir;
    std::fs::write(dir.join("src/report.txt"), "streamed\n").unwrap();
    for args in [
        &["add", "-A"][..],
        &["commit", "--quiet", "-m", "Stream it"],
    ] {
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }
    json!({
        "outcome": "done",
        "outputs": [
            { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
        ]
    })
    .into()
}

/// A world in which run 1, on an issue, opened a pull request, which is
/// given.
async fn with_a_pull_request_opened() -> (World, Number) {
    let mut world = with_the_pipeline().await;
    world
        .harness
        .on_stage("implement", |call| Ok(opening_a_pull_request(call)));
    world
        .store
        .open_issue("alice", "Stream the report", "", &["ready-for-agent"]);
    world.poll().await;
    let [pull] = world.store.pulls()[..] else {
        panic!("one pull request: {:?}", world.store.pulls());
    };
    world
        .harness
        .on_stage("implement", |_| Ok(json!({ "outcome": "done" }).into()));
    (world, pull)
}

/// Bob reviews `pull`, and Linewright sees it.
async fn reviewed(world: &mut World, pull: Number) {
    world
        .store
        .review_as("bob", pull, ReviewState::Commented, "Why stream it?", &[])
        .await
        .unwrap();
    world.poll().await;
}

async fn runs_of(world: &World) -> Runs {
    Runs::new(
        Database::upgrade(&world.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    )
}

fn run(n: u64) -> RunId {
    RunId::new(n).unwrap()
}

/// The record of the first session of run `n`'s, as a later session
/// continues it.
async fn first_record(world: &World, n: u64) -> PathBuf {
    let recorded = runs_of(world).await.get(run(n)).await.unwrap().unwrap();
    recorded.sessions[0].dir.join("transcript.jsonl")
}

/// Where the session of `builder` in run `n` started from.
async fn origin(world: &World, n: u64) -> Option<SessionOrigin> {
    runs_of(world)
        .await
        .interrupted_origin(run(n), "builder")
        .await
        .unwrap()
}

/// The reason the session of `builder` in run `n` started fresh.
async fn fresh_reason(world: &World, n: u64) -> FreshReason {
    match origin(world, n).await {
        Some(SessionOrigin::Fresh(Some(reason))) => reason,
        other => panic!("expected a fresh session with a reason, got {other:?}"),
    }
}

/// Where the transcript of run `n`'s first session says it started from,
/// `None` where it says nothing.
async fn transcript_start(world: &World, n: u64) -> Option<StartedFrom> {
    let recorded = runs_of(world).await.get(run(n)).await.unwrap().unwrap();
    let record = SessionRecord::read(&recorded.sessions[0].dir).unwrap();
    transcript::parse(&record, Written::Whole)
        .start
        .map(|start| start.from)
}

#[test_log::test(tokio::test)]
async fn a_continuing_sessions_transcript_begins_with_the_run_it_continues() {
    let (mut world, pull) = with_a_pull_request_opened().await;

    reviewed(&mut world, pull).await;

    assert_eq!(transcript_start(&world, 1).await, None);
    assert_eq!(
        transcript_start(&world, 2).await,
        Some(StartedFrom::Continued {
            continued_from_run: run(1)
        })
    );
}

#[test_log::test(tokio::test)]
async fn a_session_that_starts_fresh_for_a_reason_begins_its_transcript_with_the_reason() {
    let (mut world, pull) = with_a_pull_request_opened().await;
    world.clock.advance(TimeDelta::days(15));

    reviewed(&mut world, pull).await;

    assert_eq!(
        transcript_start(&world, 2).await,
        Some(StartedFrom::Fresh {
            fresh_reason: "the session of run 1 last worked more than 14 days ago".into()
        })
    );
}

#[test_log::test(tokio::test)]
async fn a_session_whose_earlier_session_the_harness_cannot_continue_starts_fresh_in_the_same_session()
 {
    let (mut world, pull) = with_a_pull_request_opened().await;
    let calls = Arc::new(AtomicUsize::new(0));
    world.harness.on_stage("implement", move |_| {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(SessionError::CannotContinue(
                "No conversation found with session ID: 0e136eb8".into(),
            ));
        }
        Ok(json!({ "outcome": "done" }).into())
    });
    let earlier = first_record(&world, 1).await;

    reviewed(&mut world, pull).await;

    let from: Vec<_> = world.harness.turns().into_iter().map(|t| t.from).collect();
    assert_eq!(from, [None, Some(SessionRef::Record(earlier)), None]);
    let recorded = runs_of(&world).await.get(run(2)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Done);
    assert_eq!(recorded.sessions.len(), 1, "{:?}", recorded.sessions);
    let reason = fresh_reason(&world, 2).await;
    assert_eq!(
        reason.to_string(),
        "the session of run 1 could not be continued: No conversation found with session ID: 0e136eb8"
    );
    assert_eq!(
        transcript_start(&world, 2).await,
        Some(StartedFrom::Fresh {
            fresh_reason: reason.to_string()
        })
    );
}

#[test_log::test(tokio::test)]
async fn a_session_continues_the_earlier_session_of_a_run_that_failed_in_its_turn() {
    let mut world = with_the_pipeline().await;
    world
        .harness
        .on_stage("implement", |_| failed_session("the harness crashed"));
    let issue = world
        .store
        .open_issue("alice", "Stream the report", "", &["ready-for-agent"]);
    world.poll().await;
    let failed = runs_of(&world).await.get(run(1)).await.unwrap().unwrap();
    assert_eq!(failed.outcome(), Outcome::Failed);
    let earlier = first_record(&world, 1).await;
    world
        .harness
        .on_stage("implement", |call| Ok(opening_a_pull_request(call)));
    world.clock.advance(TimeDelta::minutes(1));

    world.store.unlabel_as(issue, "ready-for-agent").unwrap();
    world.poll().await;
    world
        .store
        .label_as("alice", issue, "ready-for-agent")
        .unwrap();
    world.poll().await;

    let turns = world.harness.turns();
    assert_eq!(turns.len(), 2, "{turns:?}");
    assert_eq!(turns[1].from, Some(SessionRef::Record(earlier)));
    let continued = runs_of(&world).await.get(run(2)).await.unwrap().unwrap();
    assert_eq!(continued.outcome(), Outcome::Done);
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn a_restarted_stage_starts_its_new_session_as_the_interrupted_one_started() {
    let (mut world, pull) = with_a_pull_request_opened().await;
    let earlier = first_record(&world, 1).await;
    let held = world.harness.hold();
    held.writes("answering\n");
    world
        .store
        .review_as("bob", pull, ReviewState::Commented, "Why stream it?", &[])
        .await
        .unwrap();
    world.factory.cycle().await.unwrap();
    held.written("answering").await;
    world
        .clock
        .advance(TimeDelta::days(14) + TimeDelta::minutes(1));

    world.stop_and_restart().await;
    world.poll().await;

    let from: Vec<_> = world.harness.turns().into_iter().map(|t| t.from).collect();
    assert_eq!(
        from,
        [None, Some(SessionRef::Record(earlier))],
        "the earlier session is older than 14 days by the restart, but the new session continues it as the interrupted one did"
    );
    let recorded = runs_of(&world).await.get(run(2)).await.unwrap().unwrap();
    assert_eq!(recorded.outcome(), Outcome::Done);
    assert_eq!(recorded.sessions.len(), 2, "{:?}", recorded.sessions);
    drop(held);
}

/// What run 1's session of `builder` holds, as a test writes it in place
/// of the harness's transcript so that a copy of it can be told apart.
const RUN_1_TRANSCRIPT: &str = "{\"type\":\"run 1\"}\n";

/// A world in which run 1, on an issue, opened a pull request, and run 2,
/// on bob's review of it, went on in a copy of run 1's session of
/// `builder`, which holds [`RUN_1_TRANSCRIPT`].
async fn with_a_review_answered() -> World {
    let (mut world, pull) = with_a_pull_request_opened().await;
    std::fs::write(first_record(&world, 1).await, RUN_1_TRANSCRIPT).unwrap();
    reviewed(&mut world, pull).await;
    let continued = origin(&world, 2).await;
    assert!(
        matches!(continued, Some(SessionOrigin::Continues(_))),
        "{continued:?}"
    );
    world
}

/// Captures run `n` of `world` as the task `answer` of a new benchmark of
/// `target`, named for both, and gives the task's directory.
async fn captured(world: &World, n: u64, target: Target) -> PathBuf {
    let runs = runs_of(world).await;
    let benchmarks = Benchmarks::new(runs.database().clone());
    let name: Name = "answer".parse().unwrap();
    let of = match &target {
        Target::Pipeline => "pipeline".to_owned(),
        Target::Stage(stage) => stage.to_string(),
    };
    let choice = BenchmarkChoice::New {
        name: format!("answers-{n}-{of}").parse().unwrap(),
        target,
    };
    let capturable = task::capturable(&runs, &benchmarks, &run(n), &name, &choice)
        .await
        .unwrap_or_else(|e| panic!("capturing run {n}: {e}"));
    let criteria = Criteria::parse("It answers the review.\n").unwrap();
    task::capture(&*world.store, capturable, &criteria, &benchmarks)
        .await
        .unwrap_or_else(|e| panic!("capturing run {n}: {e}"))
        .dir
}

fn implement() -> Target {
    Target::Stage("implement".parse().unwrap())
}

/// The workers whose sessions the task in `dir` holds.
async fn task_sessions(dir: &Path) -> Vec<String> {
    Task::open(dir)
        .await
        .unwrap_or_else(|e| panic!("opening the task: {e}"))
        .sessions()
        .iter()
        .map(|(worker, _, _)| worker.to_string())
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_task_of_the_whole_pipeline_keeps_the_earlier_session_that_a_session_of_the_run_continued()
 {
    let world = with_a_review_answered().await;

    let task = captured(&world, 2, Target::Pipeline).await;

    assert_eq!(
        std::fs::read_to_string(task.join("sessions/builder/transcript.jsonl")).unwrap(),
        RUN_1_TRANSCRIPT,
        "run 1's whole record, not run 2's"
    );
    assert_eq!(task_sessions(&task).await, ["builder"]);
}

#[test_log::test(tokio::test)]
async fn a_task_of_a_stage_whose_session_continued_one_of_an_earlier_run_keeps_that_session() {
    let world = with_a_review_answered().await;

    let task = captured(&world, 2, implement()).await;

    assert_eq!(
        std::fs::read_to_string(task.join("sessions/builder/transcript.jsonl")).unwrap(),
        RUN_1_TRANSCRIPT,
        "the builder had no session in run 2 as it came to implement"
    );
}

#[test_log::test(tokio::test)]
async fn a_task_of_a_run_whose_sessions_started_fresh_keeps_no_session() {
    let (world, _) = with_a_pull_request_opened().await;

    for target in [Target::Pipeline, implement()] {
        let task = captured(&world, 1, target.clone()).await;

        assert_eq!(
            task_sessions(&task).await,
            Vec::<String>::new(),
            "{target:?}"
        );
        assert!(!task.join("sessions/builder").exists(), "{target:?}");
    }
}

/// Runs the task in `dir` as a trial on `world`'s pipeline, the harness
/// answering `implement` with done, and gives the turns it took, the text
/// of each copy of a session they went on in, and how its run ended.
async fn tried(world: &World, dir: &Path) -> (Vec<ScriptedTurn>, Vec<String>, Ending) {
    let pipeline = repository_files(world).await;
    let harness = Arc::new(ScriptedHarness::default());
    harness.on_stage("implement", |_| Ok(json!({ "outcome": "done" }).into()));
    let under = tempfile::tempdir().unwrap();
    let ran = ran_trial_with(dir, under.path(), &pipeline, None, harness.clone()).await;
    let ended = ran
        .ended
        .unwrap_or_else(|e| panic!("the trial did not run: {e:?}"));
    (harness.turns(), harness.copies(), ended)
}

/// Whether `turn` went on in a copy of a session, outside the task in
/// `task`.
fn in_a_copy(task: &Path, turn: &ScriptedTurn) -> bool {
    matches!(&turn.from, Some(SessionRef::Record(copy)) if !copy.starts_with(task))
}

#[test_log::test(tokio::test)]
async fn a_trial_of_the_whole_pipeline_goes_on_in_a_copy_of_the_tasks_session() {
    let world = with_a_review_answered().await;
    let task = captured(&world, 2, Target::Pipeline).await;

    let (turns, copies, ended) = tried(&world, &task).await;

    assert_eq!(ended, Ending::Done);
    let [turn] = turns.as_slice() else {
        panic!("one turn: {turns:?}");
    };
    assert_eq!(turn.purpose, Purpose::Stage("implement".into()));
    assert!(in_a_copy(&task, turn), "{:?}", turn.from);
    assert_eq!(copies, [RUN_1_TRANSCRIPT]);
}

/// Rewrites the start in `task.json` of the task in `dir` to `later` after
/// it.
fn started_later(dir: &Path, later: TimeDelta) {
    let path = dir.join("task.json");
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let start: chrono::DateTime<chrono::Utc> =
        serde_json::from_value(file["start"].clone()).unwrap();
    file["start"] = serde_json::to_value(start + later).unwrap();
    std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
}

#[test_log::test(tokio::test)]
async fn a_trial_goes_on_in_a_recorded_session_that_last_worked_over_14_days_before() {
    let world = with_a_review_answered().await;
    let task = captured(&world, 2, implement()).await;
    started_later(&task, TimeDelta::days(15));

    let (turns, copies, ended) = tried(&world, &task).await;

    assert_eq!(ended, Ending::Done);
    let [turn] = turns.as_slice() else {
        panic!("one turn: {turns:?}");
    };
    assert!(in_a_copy(&task, turn), "{:?}", turn.from);
    assert_eq!(
        copies,
        [RUN_1_TRANSCRIPT],
        "run 1's session last worked over 14 days before the trial's run"
    );
}

/// The harness of each session the task in `dir` holds, by its worker.
async fn task_harnesses(dir: &Path) -> Vec<(String, HarnessKind)> {
    Task::open(dir)
        .await
        .unwrap_or_else(|e| panic!("opening the task: {e}"))
        .sessions()
        .iter()
        .map(|(worker, harness, _)| (worker.to_string(), *harness))
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_task_keeps_the_harness_of_each_session_beside_its_transcript() {
    let world = with_a_review_answered().await;

    let task = captured(&world, 2, Target::Pipeline).await;

    assert_eq!(
        std::fs::read_to_string(task.join("sessions/builder/harness")).unwrap(),
        "claude\n"
    );
    assert_eq!(
        task_harnesses(&task).await,
        [("builder".to_owned(), HarnessKind::Claude)]
    );
}

#[test_log::test(tokio::test)]
async fn a_task_without_a_sessions_harness_takes_it_from_the_lines_of_its_transcript() {
    let world = with_a_review_answered().await;
    let task = captured(&world, 2, Target::Pipeline).await;
    std::fs::remove_file(task.join("sessions/builder/harness")).unwrap();

    assert_eq!(
        task_harnesses(&task).await,
        [("builder".to_owned(), HarnessKind::Claude)]
    );

    std::fs::write(
        task.join("sessions/builder/transcript.jsonl"),
        "{\"conversation_id\":\"c3b66b04\"}\n",
    )
    .unwrap();

    assert_eq!(
        task_harnesses(&task).await,
        [("builder".to_owned(), HarnessKind::Antigravity)]
    );
}

#[test_log::test(tokio::test)]
async fn a_trial_that_runs_a_worker_on_another_harness_than_its_recorded_session_is_refused() {
    let world = with_a_review_answered().await;
    let task = captured(&world, 2, implement()).await;
    let pipeline = repository_files(&world).await;
    let configuration = Configuration::parse(
        [(
            "config.yaml".to_string(),
            b"model: antigravity/gemini-4-neon\n".to_vec(),
        )]
        .into(),
    )
    .unwrap();
    let harness = Arc::new(ScriptedHarness::default());
    let under = tempfile::tempdir().unwrap();

    let ran = ran_trial_with(
        &task,
        under.path(),
        &pipeline,
        Some(&configuration),
        harness.clone(),
    )
    .await;

    assert_eq!(
        ran.refused(),
        "its session of `builder` ran on claude, and the trial runs `builder` on antigravity"
    );
    assert_eq!(harness.turns(), []);
}

#[test_log::test(tokio::test)]
async fn a_trial_whose_recorded_session_the_harness_cannot_continue_fails_naming_the_worker() {
    let world = with_a_review_answered().await;
    let task = captured(&world, 2, implement()).await;
    let pipeline = repository_files(&world).await;
    let harness = Arc::new(ScriptedHarness::default());
    harness.on_stage("implement", |_| {
        Err(SessionError::CannotContinue(
            "No conversation found with session ID: 0e136eb8".into(),
        ))
    });
    let under = tempfile::tempdir().unwrap();

    let ran = ran_trial_with(&task, under.path(), &pipeline, None, harness.clone()).await;

    assert_eq!(
        ran.ended.as_ref().ok(),
        Some(&Ending::Failed),
        "{:?}",
        ran.ended
    );
    let turns = harness.turns();
    assert_eq!(
        turns.len(),
        1,
        "no fresh session after the refusal: {turns:?}"
    );
    let recorded = RunFiles::new(&ran.out)
        .read(run(1))
        .unwrap()
        .expect("the trial's run, the first of its own record");
    assert_eq!(
        recorded.state.reason(),
        Some(
            "the recorded session of `builder` could not be continued: No conversation found \
             with session ID: 0e136eb8"
        )
    );
}

#[test_log::test(tokio::test)]
async fn a_trial_going_on_in_its_recorded_session_on_a_harness_not_installed_fails_saying_so() {
    let world = with_a_review_answered().await;
    let task = captured(&world, 2, implement()).await;
    let pipeline = repository_files(&world).await;
    let harness = Arc::new(ScriptedHarness::default());
    harness.on_stage("implement", |_| {
        Err(SessionError::NotInstalled(NotInstalled {
            harness: HarnessKind::Claude,
            program: "claude".into(),
        }))
    });
    let under = tempfile::tempdir().unwrap();

    let ran = ran_trial_with(&task, under.path(), &pipeline, None, harness.clone()).await;

    assert_eq!(
        ran.ended.as_ref().ok(),
        Some(&Ending::Failed),
        "{:?}",
        ran.ended
    );
    let turns = harness.turns();
    let [turn] = &turns[..] else {
        panic!("one turn, not retried: {turns:?}");
    };
    assert!(
        matches!(&turn.from, Some(SessionRef::Record(_))),
        "the turn goes on in the recorded session: {turn:?}"
    );
    let recorded = RunFiles::new(&ran.out)
        .read(run(1))
        .unwrap()
        .expect("the trial's run, the first of its own record");
    assert_eq!(
        recorded.state.reason(),
        Some("the harness claude is not installed: claude is not on `PATH`")
    );
}
