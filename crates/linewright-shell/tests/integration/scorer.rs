//! Scoring a trial's output, through the system: the scorer's session on
//! what the trial left, and the score it keeps in the output.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::Timelike as _;
use linewright_core::cost::{Figures, Spend, Tokens, TurnSpend, Usd};
use linewright_core::engine::Next;
use linewright_core::harness::{HarnessKind, NotInstalled, SessionError};
use linewright_core::runs::UnexpectedEnd;
use linewright_core::testing::*;
use linewright_core::trial::SessionSpent;
use linewright_core::usage_limit::UsageLimitHeld;
use linewright_core::work_settings::{Effort, RepoSettings, Setup, SetupCommand};
use linewright_shell::factory::FactoryConfig;
use linewright_shell::session::{Ended, LogTail};
use linewright_shell::task::Task;
use linewright_shell::testing::scores::*;
use linewright_shell::testing::trial_runs::{self, *};
use linewright_shell::testing::{Log, *};
use linewright_shell::trial::scorer::{self, Score, ScorerRecord, Unscored};
use rstest::rstest;
use serde_json::{Value, json};

use crate::trial::gh_answer;

/// Scores, as the benchmark runner does, the output `out` of a trial of the
/// task in `task` with the scorers `harness` scripts and the factory config
/// `adjust` makes of the tests' own, its work directory under `under`,
/// keeping the score it makes, and waits for what it leaves to remove. Its
/// benchmark run kept no `config.yaml` at launch.
pub(crate) async fn scoring(
    task: &Path,
    out: &Path,
    under: &Path,
    harness: Arc<ScriptedHarness>,
    adjust: impl FnOnce(&mut FactoryConfig),
) -> Result<(), Unscored> {
    let repo = RepoSettings::default();
    scoring_on(task, out, under, harness, &repo, adjust).await
}

/// [`scoring`], where the benchmark run's files kept at launch give the
/// repository's settings `repo`.
pub(crate) async fn scoring_on(
    task: &Path,
    out: &Path,
    under: &Path,
    harness: Arc<ScriptedHarness>,
    repo: &RepoSettings,
    adjust: impl FnOnce(&mut FactoryConfig),
) -> Result<(), Unscored> {
    let task = Task::open(task)
        .await
        .unwrap_or_else(|e| panic!("opening the case: {e}"));
    let scoreable = scorer::ScoreableTrial::open(out, &task)
        .await
        .unwrap_or_else(|e| panic!("opening the output: {e}"));
    let record = ScorerRecord::make(&scoreable, task.start())
        .unwrap_or_else(|e| panic!("making the scorer's record: {e}"));
    let mut config = config(&under.join("work").join(REPO), crate::WRAPPER).await;
    adjust(&mut config);
    let winding_up = config.winding_up.clone();
    let scored = scorer::run(
        &task,
        &scoreable,
        record,
        every_harness(&harness),
        config,
        repo,
        &trial_runs::under_unread(),
    )
    .await;
    let kept = scored.map(|score: Score| {
        scorer::keep(&scoreable, score).unwrap_or_else(|e| panic!("keeping the score: {e}"));
    });
    winding_up.wait().await;
    kept
}

#[test_log::test(tokio::test)]
async fn a_scorer_keeps_its_score_in_the_output_with_its_record() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    harness.reports_model("claude-judge-1");
    harness.on_scorer(|_| Ok(scored_as("pass", &[])));
    let scorer_settings = |config: &mut FactoryConfig| {
        edit_work(config, |work| {
            work.file.model = Some(model("claude/judge-model"));
            work.file.effort = Some(Effort::High);
        });
    };

    let scored = scoring(&task, &out, under.path(), harness.clone(), scorer_settings).await;

    assert!(scored.is_ok(), "{scored:?}");
    let kept = score_in(&out);
    assert_eq!(
        kept["correctness"],
        json!({"reasoning": "It is a pass.", "verdict": "pass"})
    );
    assert_eq!(
        kept["leak"],
        json!({"reasoning": "I read every transcript.", "found": false, "calls": []})
    );
    assert_eq!(
        kept["linewright"],
        json!(format!("lw {} ({COMMIT})", env!("CARGO_PKG_VERSION")))
    );
    let record = kept["session"]["record"].as_str().unwrap().to_string();
    assert!(
        record.starts_with("scorer/") && record.ends_with("-scorer"),
        "{record}"
    );
    assert!(out.join(&record).join("brief.md").is_file(), "{record}");
    assert_eq!(kept["session"]["model"], json!("claude/judge-model"));
    assert_eq!(kept["session"]["effort"], json!("high"));
    assert_eq!(kept["session"]["reported_model"], json!("claude-judge-1"));
    assert_eq!(
        kept["session"]["layers"]["settings"]["model"],
        json!("operator")
    );
    let prompts = harness.scorer_prompts();
    let [prompt] = prompts.as_slice() else {
        panic!("one prompt: {prompts:?}");
    };
    assert!(
        prompt.contains("Judge what a trial of the stage triage made.")
            && prompt.contains(&format!("- Repository: `{REPO}`"))
            && !prompt.contains("{{"),
        "{prompt}"
    );
    let schema: Value = serde_json::from_str(include_str!(
        "../../../linewright-core/prompts/scorer.schema.json"
    ))
    .unwrap();
    let (_, fenced) = prompt.rsplit_once("```json\n").unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(fenced.strip_suffix("```\n").unwrap()).unwrap(),
        schema,
        "the scorer's schema ends its prompt"
    );
    assert_eq!(
        scorer_records(&out),
        vec![record.strip_prefix("scorer/").unwrap().to_string()]
    );
    assert_eq!(
        entries(&out),
        vec!["outcome", "score.json", "scorer", "task"]
    );
}

#[test_log::test(tokio::test)]
async fn a_scorers_settings_take_the_scorer_mapping_over_the_repository_settings_kept_at_launch() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    harness.on_scorer(|_| Ok(scored_as("pass", &[])));
    let launched = RepoSettings::parse("model: claude/launch-model\neffort: low\n").unwrap();
    let scorer_mapping = |config: &mut FactoryConfig| {
        let mut scorer = (*config.scorer).clone();
        scorer.settings.effort = Some(Effort::High);
        config.scorer = Arc::new(scorer);
    };

    let scored = scoring_on(
        &task,
        &out,
        under.path(),
        harness.clone(),
        &launched,
        scorer_mapping,
    )
    .await;

    assert!(scored.is_ok(), "{scored:?}");
    let session = &score_in(&out)["session"];
    assert_eq!(session["model"], json!("claude/launch-model"));
    assert_eq!(session["effort"], json!("high"));
    assert_eq!(
        (
            &session["layers"]["settings"]["model"],
            &session["layers"]["settings"]["effort"]
        ),
        (&json!("repository"), &json!("operator"))
    );
}

#[test_log::test(tokio::test)]
async fn a_scorer_steps_first_session_is_on_the_harness_of_the_scorer_mapping_over_the_settings_kept_at_launch()
 {
    let under = tempfile::tempdir().unwrap();
    let mut config = config(&under.path().join("work").join(REPO), crate::WRAPPER).await;
    let launched = RepoSettings::parse("model: antigravity/gemini-pro-orchestrator\n").unwrap();

    let on_launched = scorer::first_session(&config, &launched);
    let mut scorer = (*config.scorer).clone();
    scorer.settings.model = Some(model("claude/judge-model"));
    config.scorer = Arc::new(scorer);
    let on_mapping = scorer::first_session(&config, &launched);

    assert_eq!(
        (on_launched, on_mapping),
        (
            Next::Session(HarnessKind::Antigravity),
            Next::Session(HarnessKind::Claude)
        )
    );
    config.winding_up.wait().await;
}

#[test_log::test(tokio::test)]
async fn a_scorer_on_a_model_without_effort_is_given_none_and_its_score_keeps_none() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    harness.supports_effort("orchestrator", &[]);
    harness.on_scorer(|_| Ok(scored_as("pass", &[])));
    let scorer_settings = |config: &mut FactoryConfig| {
        edit_work(config, |work| {
            work.file.model = Some(model("claude/orchestrator"));
            work.file.effort = Some(Effort::High);
        });
    };

    let scored = scoring(&task, &out, under.path(), harness.clone(), scorer_settings).await;

    assert!(scored.is_ok(), "{scored:?}");
    let efforts: Vec<_> = harness.turns().iter().map(|turn| turn.effort).collect();
    assert_eq!(efforts, [None]);
    let session = &score_in(&out)["session"];
    assert_eq!(session["model"], json!("claude/orchestrator"));
    assert_eq!(session.get("effort"), None, "{session}");
}

#[test_log::test(tokio::test)]
async fn a_score_keeps_what_the_scorers_session_cost_apart_from_the_trials() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    harness.reports_spend(TurnSpend::OfSessionSoFar(Figures(BTreeMap::from([(
        "claude-judge-1".to_string(),
        Spend {
            tokens: Some(Tokens {
                input: 1,
                output: 20,
                cache_write: 300,
                cache_read: 4000,
            }),
            usd: None,
        },
    )]))));
    harness.on_scorer(|_| Ok(scored_as("pass", &[])));

    scoring(&task, &out, under.path(), harness, |_| {})
        .await
        .unwrap();

    let mut cost = score_in(&out)["session"]["cost"].clone();
    let seconds = cost.as_object_mut().unwrap().remove("seconds");
    assert!(seconds.as_ref().is_some_and(Value::is_f64), "{seconds:?}");
    assert_eq!(
        cost,
        json!({"models": {"claude-judge-1": {
            "tokens": {"input": 1, "output": 20, "cache_write": 300, "cache_read": 4000},
        }}})
    );
    assert!(!out.join("cost.json").exists());
}

/// The figures of a kept score give the scorer's session, started as its
/// record was made, and what it cost.
#[test_log::test(tokio::test)]
async fn a_kept_scores_figures_give_the_scorers_session_from_its_records_start_at_its_cost() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    harness.reports_spend(TurnSpend::OfTurn(Figures(BTreeMap::from([(
        "claude-judge-1".to_string(),
        Spend {
            tokens: None,
            usd: Usd::new(0.125),
        },
    )]))));
    harness.on_scorer(|_| Ok(scored_as("pass", &[])));
    let made = Task::open(&task).await.unwrap().start();

    scoring(&task, &out, under.path(), harness, |_| {})
        .await
        .unwrap();

    let figures = scorer::kept(&out).unwrap().unwrap();
    assert_eq!(
        figures.scorer,
        SessionSpent {
            started_at: made.with_nanosecond(0).unwrap(),
            money: Usd::new(0.125),
        }
    );
}

#[test_log::test(tokio::test)]
async fn a_scorer_that_makes_no_score_keeps_nothing_of_itself() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());

    harness
        .on_scorer(|_| Ok(json!({"outcome": "gave-up", "reason": "The output is empty."}).into()));
    let gave_up = scoring(&task, &out, under.path(), harness.clone(), |_| {}).await;
    harness.on_scorer(|call| {
        Ok(match call.followup {
            None => Answer {
                message: "It passes.".to_string(),
            },
            Some(_) => json!({
                "outcome": "judged",
                "correctness": {"reasoning": "It passes.", "verdict": "pass"},
                "leak": {"reasoning": "It read the pull request.", "found": true},
            })
            .into(),
        })
    });
    let unmatched = scoring(&task, &out, under.path(), harness, |config| {
        config.result_retries = 1;
    })
    .await;

    let gave_up = gave_up.expect_err("a scorer that gives up makes no score");
    assert!(
        matches!(&gave_up, Unscored::GaveUp(reason) if reason == "The output is empty."),
        "{gave_up:?}"
    );
    let unmatched = unmatched.expect_err("a result never accepted is no score");
    let said = unmatched.to_string();
    assert_eq!(
        said.split("\n\n").next(),
        Some(
            "The scorer's session ended without a score: its result was not accepted: \
             `/leak`: \"calls\" is a required property"
        ),
        "the reason is the last result's reasons, not the follow-up prompt: {said}"
    );
    assert_eq!(entries(&out), vec!["outcome", "task"]);
}

#[rstest]
#[case::giving_up(
    Unscored::GaveUp("The output is empty.".into()),
    "The scorer gave up: The output is empty."
)]
#[case::its_build_failing_with_its_log(
    Unscored::BuildFailed {
        log_tail: LogTail::maintenance("npm ci\nnpm ERR! no package.json\n"),
    },
    "The scorer's environment could not be built.\n\nnpm ci\nnpm ERR! no package.json"
)]
#[case::its_build_failing_with_no_log(
    Unscored::BuildFailed { log_tail: None },
    "The scorer's environment could not be built."
)]
#[case::its_score_not_kept(
    Unscored::NotKept(std::io::Error::from(std::io::ErrorKind::StorageFull)),
    "The score could not be kept: no storage space"
)]
#[test_log::test]
fn a_scorer_that_makes_no_score_says_why(#[case] unscored: Unscored, #[case] why: &str) {
    assert_eq!(unscored.to_string(), why);
}

#[test_log::test]
fn the_cause_of_a_scorer_that_stopped_unexpectedly_is_logged_and_not_told() {
    let (log, _guard) = Log::capture();

    let told = Unscored::Unexpected(anyhow::anyhow!("no such file")).told();

    assert_eq!(told, "The scorer stopped unexpectedly.");
    let errors = log.lines("ERROR");
    assert!(
        errors.len() == 1 && errors[0].contains("no such file"),
        "{errors:?}"
    );
}

#[test_log::test(tokio::test)]
async fn a_scorer_whose_environment_cannot_be_built_says_so_with_the_builds_log() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());

    let scored = scoring(&task, &out, under.path(), harness.clone(), |config| {
        edit_work(config, |work| {
            work.pipeline_flags_and_env.setup.command = Some(Setup::Command(
                SetupCommand::new("echo the build broke; exit 3".into()).unwrap(),
            ));
        });
    })
    .await;

    let unscored = scored.expect_err("a scorer with no environment makes no score");
    assert!(
        matches!(
            &unscored,
            Unscored::BuildFailed { log_tail: Some(tail) } if tail.text() == "the build broke"
        ),
        "{unscored:?}"
    );
    assert_eq!(harness.scorer_prompts().len(), 0);
    assert_eq!(entries(&out), vec!["outcome", "task"]);
}

#[test_log::test(tokio::test)]
async fn a_scorers_session_that_the_harness_ends_with_an_error_is_its_typed_end() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    harness.on_scorer(|_| {
        Err(SessionError::Errored {
            kind: "error_max_turns".into(),
            result: Some("stuck".into()),
            log_tail: "Reading the diff.".into(),
        })
    });

    let scored = scoring(&task, &out, under.path(), harness, |_| {}).await;

    let unscored = scored.expect_err("a session the harness ended makes no score");
    let Unscored::Ended(Ended { end, log_tail }) = &unscored else {
        panic!("expected an unexpected end, got {unscored:?}");
    };
    assert_eq!(
        (end, log_tail.as_ref().map(LogTail::text)),
        (
            &UnexpectedEnd::HarnessError {
                kind: "error_max_turns".into(),
            },
            Some("Reading the diff.")
        )
    );
    assert_eq!(
        unscored.to_string(),
        "The scorer's session ended without a score: the harness ended it with \
         `error_max_turns`\n\nReading the diff."
    );
}

#[test_log::test(tokio::test)]
async fn a_score_is_not_kept_over_one_the_output_came_to_hold_while_it_was_made() {
    let under = tempfile::tempdir().unwrap();
    let (task_dir, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let task = Task::open(&task_dir).await.unwrap();
    let scoreable = scorer::ScoreableTrial::open(&out, &task).await.unwrap();
    let record = ScorerRecord::make(&scoreable, task.start()).unwrap();
    let harness = Arc::new(ScriptedHarness::default());
    harness.on_scorer(|_| Ok(scored_as("pass", &[])));
    let config = config(&under.path().join("work").join(REPO), crate::WRAPPER).await;
    let winding_up = config.winding_up.clone();
    let score = scorer::run(
        &task,
        &scoreable,
        record,
        every_harness(&harness),
        config,
        &RepoSettings::default(),
        &trial_runs::under_unread(),
    )
    .await
    .unwrap();
    winding_up.wait().await;
    std::fs::write(out.join("score.json"), "{}\n").unwrap();

    let kept = scorer::keep(&scoreable, score);

    let refused = kept.expect_err("a score is never kept over another");
    assert!(
        matches!(&refused, Unscored::NotKept(e) if e.kind() == std::io::ErrorKind::AlreadyExists),
        "{refused:?}"
    );
    assert_eq!(
        std::fs::read_to_string(out.join("score.json")).unwrap(),
        "{}\n"
    );
    assert_eq!(entries(&out), vec!["outcome", "score.json", "task"]);
}

/// The usage limit applies to a scorer as to a run of the pipeline.
#[test_log::test(tokio::test)]
async fn a_scorers_session_refused_for_the_usage_limit_holds_runs_while_it_waits_and_resumes_once_it_resets()
 {
    let under = tempfile::tempdir().unwrap();
    let (task_dir, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let task = Task::open(&task_dir).await.unwrap();
    let reset = task.start() + chrono::TimeDelta::seconds(1);
    let scoreable = scorer::ScoreableTrial::open(&out, &task).await.unwrap();
    let record = ScorerRecord::make(&scoreable, task.start()).unwrap();
    let harness = Arc::new(ScriptedHarness::default());
    let followups = Arc::new(Mutex::new(vec![]));
    harness.on_scorer({
        let followups = followups.clone();
        move |call| {
            let mut followups = followups.lock().unwrap();
            followups.push(call.followup.map(str::to_string));
            if followups.len() == 1 {
                refused_until(reset, call)
            } else {
                Ok(scored_as("pass", &[]))
            }
        }
    });
    let config = config(&under.path().join("work").join(REPO), crate::WRAPPER).await;
    let winding_up = config.winding_up.clone();
    let clock = Arc::new(FakeClock::new());
    let (runner_under, held) = trial_runs::under_reporting(clock.clone());

    let repo = RepoSettings::default();
    let (scored, ()) = tokio::join!(
        scorer::run(
            &task,
            &scoreable,
            record,
            every_harness(&harness),
            config,
            &repo,
            &runner_under
        ),
        async {
            held.until(|values| values.last().is_some_and(|limits| !limits.is_empty()))
                .await;
            clock.advance(chrono::TimeDelta::seconds(1));
        }
    );
    winding_up.wait().await;

    assert!(scored.is_ok(), "{scored:?}");
    held.until(|values| values.last().is_some_and(BTreeMap::is_empty))
        .await;
    assert_eq!(
        held.values(),
        [
            BTreeMap::from([(
                HarnessKind::Claude,
                UsageLimitHeld {
                    resets_at: Some(reset)
                }
            )]),
            BTreeMap::new()
        ]
    );
    let follow_up = linewright_core::prompts::usage_limit_reset();
    assert_eq!(*followups.lock().unwrap(), [None, Some(follow_up)]);
}

#[test_log::test(tokio::test)]
async fn a_scorers_session_that_fails_on_its_infrastructure_is_retried_once() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    harness.on_scorer(move |_| {
        if counted.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(SessionError::Infrastructure("the harness lost it".into()));
        }
        Ok(scored_as("pass", &[]))
    });

    let scored = scoring(&task, &out, under.path(), harness, |_| {}).await;

    assert!(scored.is_ok(), "{scored:?}");
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(scorer_records(&out).len(), 1);
}

#[test_log::test(tokio::test)]
async fn a_scorers_session_that_fails_on_its_infrastructure_again_on_the_retry_ends_without_a_score()
 {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    harness.on_scorer(|_| Err(SessionError::Infrastructure("the harness lost it".into())));

    let scored = scoring(&task, &out, under.path(), harness, |_| {}).await;

    let unscored = scored.expect_err("a session that failed again on the retry makes no score");
    assert_eq!(
        unscored.to_string(),
        "The scorer's session ended without a score: it failed on its infrastructure: the \
         harness lost it"
    );
    assert_eq!(entries(&out), vec!["outcome", "task"]);
}

#[test_log::test(tokio::test)]
async fn a_scorer_whose_harness_is_not_installed_ends_without_a_score_and_is_not_retried() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    harness.on_scorer(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        Err(SessionError::NotInstalled(NotInstalled {
            harness: HarnessKind::Claude,
            program: "claude".into(),
        }))
    });

    let scored = scoring(&task, &out, under.path(), harness, |_| {}).await;

    let unscored = scored.expect_err("a scorer whose harness is not installed makes no score");
    assert_eq!(
        unscored.to_string(),
        "The scorer's session ended without a score: the harness claude is not installed: \
         claude is not on `PATH`"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1, "not retried");
}

/// The path in backticks after `label` in the scorer's `prompt`, as
/// `prompts/parts/trial-output.md` names a part of the trial.
fn named_path(prompt: &str, label: &str) -> PathBuf {
    let after = prompt
        .split_once(&format!("{label}: `"))
        .unwrap_or_else(|| panic!("no {label:?} in {prompt}"))
        .1;
    PathBuf::from(after.split_once('`').unwrap().0)
}

/// What a scorer saw of the trial in its copy, from the paths its prompt
/// names.
#[derive(Debug)]
struct Copied {
    root: PathBuf,
    entries: Vec<String>,
    outcome: String,
    brief: String,
    write: String,
    attachments: Vec<String>,
    attachment: Vec<u8>,
}

/// What the scorer called with `call` sees in its copy of the trial, which
/// it then overwrites the copy's first write of in place.
fn seen_then_overwritten(call: &Call) -> Copied {
    let prompt = &call.spec.prompt;
    let outcome = named_path(prompt, "How its run ended");
    let sessions = named_path(
        prompt,
        "Each session's record, with its prompt and its transcript",
    );
    let writes = named_path(
        prompt,
        "What Linewright would have written to GitHub, in order",
    );
    let root = outcome.parent().unwrap().to_path_buf();
    assert_eq!(sessions, root.join("sessions"));
    assert_eq!(writes, root.join("writes"));
    let seen = Copied {
        entries: entries(&root),
        outcome: std::fs::read_to_string(&outcome).unwrap(),
        brief: std::fs::read_to_string(sessions.join("triage/1/brief.md")).unwrap(),
        write: std::fs::read_to_string(writes.join("0001-comment.json")).unwrap(),
        attachments: entries(&root.join("attachments")),
        attachment: std::fs::read(root.join("attachments/shot.png")).unwrap(),
        root,
    };
    std::fs::OpenOptions::new()
        .write(true)
        .open(writes.join("0001-comment.json"))
        .unwrap()
        .write_all(b"{\"overwritten\"")
        .unwrap();
    seen
}

#[test_log::test(tokio::test)]
async fn each_scorer_reads_a_copy_of_only_the_parts_it_scores_removed_once_it_is_done() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let write = r#"{"body": "See ![the export](../attachments/shot.png)."}"#;
    std::fs::create_dir_all(out.join("sessions/triage/1")).unwrap();
    std::fs::write(out.join("sessions/triage/1/brief.md"), "Triage it.\n").unwrap();
    std::fs::create_dir(out.join("writes")).unwrap();
    std::fs::write(out.join("writes/0001-comment.json"), write).unwrap();
    std::fs::create_dir(out.join("attachments")).unwrap();
    std::fs::write(out.join("attachments/shot.png"), b"PNG").unwrap();
    std::fs::write(out.join("version"), "lw 1.0.0\n").unwrap();
    std::fs::write(out.join("build.log"), "built\n").unwrap();
    let harness = Arc::new(ScriptedHarness::default());
    let seen = Arc::new(Mutex::new(vec![]));
    let scored = seen.clone();
    harness.on_scorer(move |call| {
        scored.lock().unwrap().push(seen_then_overwritten(call));
        Ok(scored_as("pass", &[]))
    });

    scoring(&task, &out, under.path(), harness, |_| {})
        .await
        .unwrap();

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    for copy in seen.iter() {
        assert!(!copy.root.starts_with(&out), "{}", copy.root.display());
        assert_eq!(
            copy.entries,
            vec!["attachments", "outcome", "sessions", "writes"]
        );
        assert_eq!(copy.outcome, "done\n");
        assert_eq!(copy.brief, "Triage it.\n");
        assert_eq!(copy.write, write);
        assert_eq!(copy.attachments, vec!["shot.png"]);
        assert_eq!(copy.attachment, b"PNG");
        assert!(!copy.root.exists(), "{}", copy.root.display());
    }
    assert_eq!(
        std::fs::read_to_string(out.join("writes/0001-comment.json")).unwrap(),
        write
    );
}

#[test_log::test(tokio::test)]
async fn an_output_is_refused_naming_its_outcome_or_its_task_part() {
    let under = tempfile::tempdir().unwrap();
    let (task_dir, done) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let task = Task::open(&task_dir).await.unwrap();
    let run = task.run().to_string();
    let changed = |name: &str, change: &dyn Fn(&Path)| {
        let copy = under.path().join(name);
        copy_dir(&done, &copy);
        change(&copy);
        copy
    };
    let interrupted = changed("interrupted", &|copy| {
        std::fs::write(copy.join("outcome"), "interrupted\n").unwrap();
    });
    let failed = changed("failed", &|copy| {
        std::fs::write(copy.join("outcome"), "failed\n").unwrap();
    });
    let no_task = changed("no-case", &|copy| {
        std::fs::remove_file(copy.join("task")).unwrap();
    });
    let other = changed("other", &|copy| {
        std::fs::write(copy.join("task"), "99\n").unwrap();
    });
    let waiting = changed("waiting", &|copy| {
        std::fs::write(copy.join("outcome"), "waiting\n").unwrap();
    });
    let holds_one = changed("judged", &|copy| {
        std::fs::write(copy.join("score.json"), "{}\n").unwrap();
    });
    let scored_as_a_dir = changed("judged-as-a-dir", &|copy| {
        std::fs::create_dir(copy.join("score.json")).unwrap();
    });
    let dangling = changed("dangling", &|copy| {
        std::os::unix::fs::symlink(copy.join("nowhere"), copy.join("score.json")).unwrap();
    });
    let mut refusals = vec![];

    for scored in [
        &interrupted,
        &failed,
        &no_task,
        &other,
        &waiting,
        &done,
        &holds_one,
        &scored_as_a_dir,
        &dangling,
    ] {
        let opened = scorer::ScoreableTrial::open(scored, &task).await;
        refusals.push(opened.err().map(|e| e.to_string()).unwrap_or_default());
    }

    assert!(refusals[0].contains("`interrupted`"), "{}", refusals[0]);
    assert!(refusals[1].contains("`failed`"), "{}", refusals[1]);
    assert!(refusals[2].contains("no `task` part"), "{}", refusals[2]);
    assert!(refusals[3].contains("the run 99,"), "{}", refusals[3]);
    assert!(refusals[3].contains(&run), "{}", refusals[3]);
    assert!(refusals[4].contains("`waiting`"), "{}", refusals[4]);
    assert_eq!(refusals[5], "");
    for refusal in &refusals[6..] {
        assert_eq!(refusal, "the output already holds a score, `score.json`");
    }
}

/// The branch checked out in the clone `dir`.
fn checked_out(dir: &Path) -> String {
    git_in(dir, &["rev-parse", "--abbrev-ref", "HEAD"])
        .trim()
        .to_string()
}

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn the_scorers_clone_is_at_the_default_branch_and_its_gh_is_refused_the_tasks_repository() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let harness = Arc::new(ScriptedHarness::default());
    let seen = Arc::new(Mutex::new(vec![]));
    let kept = seen.clone();
    harness.on_scorer(move |call| {
        kept.lock().unwrap().push((
            checked_out(&call.spec.dir),
            gh_answer(call.spec, &format!("/repos/{REPO}/issues")),
        ));
        Ok(scored_as("pass", &[]))
    });

    let scored = scoring(&task, &out, under.path(), harness, |_| {}).await;

    assert!(scored.is_ok(), "{scored:?}");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert_eq!(seen[0].0, "main");
    assert!(seen[0].1.starts_with("HTTP/1.1 403 "), "{}", seen[0].1);
}

/// Writes the push of `branch` as the output `out` keeps it, as its write
/// number `n`.
fn kept_push(out: &Path, n: u32, branch: &str) {
    let writes = out.join("writes");
    std::fs::create_dir_all(&writes).unwrap();
    std::fs::write(
        writes.join(format!("{n:04}-push.json")),
        json!({"branch": branch, "commit": "0000000", "lease": null}).to_string(),
    )
    .unwrap();
}

#[test_log::test(tokio::test)]
async fn the_scorers_clone_has_the_last_branch_the_trial_pushed_checked_out() {
    let under = tempfile::tempdir().unwrap();
    let (task, out) = triage_output(crate::WRAPPER, under.path(), "done").await;
    let commits = out.join("commits.git");
    git_in(
        under.path(),
        &[
            "clone",
            "--bare",
            "--quiet",
            task.join("repository.git").to_str().unwrap(),
            commits.to_str().unwrap(),
        ],
    );
    let work = under.path().join("pushing");
    git_in(
        under.path(),
        &[
            "clone",
            "--quiet",
            commits.to_str().unwrap(),
            work.to_str().unwrap(),
        ],
    );
    git_in(&work, &["checkout", "--quiet", "-b", "1-count-the-widgets"]);
    std::fs::write(work.join("count.txt"), "7\n").unwrap();
    git_in(&work, &["add", "count.txt"]);
    git_in(
        &work,
        &[
            "-c",
            "user.name=Replay",
            "-c",
            "user.email=replay@example.com",
            "commit",
            "--quiet",
            "-m",
            "Count the widgets",
        ],
    );
    git_in(&work, &["push", "--quiet", "origin", "1-count-the-widgets"]);
    kept_push(&out, 9, "1-count-the-widgets");
    kept_push(&out, 10, "1-refused");
    let harness = Arc::new(ScriptedHarness::default());
    let seen = Arc::new(Mutex::new(vec![]));
    let kept = seen.clone();
    harness.on_scorer(move |call| {
        kept.lock().unwrap().push((
            checked_out(&call.spec.dir),
            std::fs::read_to_string(call.spec.dir.join("count.txt")).ok(),
        ));
        Ok(scored_as("pass", &[]))
    });

    let scored = scoring(&task, &out, under.path(), harness, |_| {}).await;

    assert!(scored.is_ok(), "{scored:?}");
    let seen = seen.lock().unwrap();
    assert_eq!(
        *seen,
        vec![("1-count-the-widgets".to_string(), Some("7\n".to_string()))]
    );
}
