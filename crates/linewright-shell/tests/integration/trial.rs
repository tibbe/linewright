//! Running a task, through the system: a trial of a stage or of the whole
//! pipeline, on the pipeline of the benchmark run with its configuration's
//! files in place, what Linewright refuses, and what the trial keeps in its
//! output.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::TimeDelta;
use linewright_core::cost::{Figures, Spend, TurnSpend, Usd};
use linewright_core::harness::{Purpose, SessionRef, SessionSpec};
use linewright_core::name::Name;
use linewright_core::pipeline::FilesRead;
use linewright_core::repo_files::RepoLayer;
use linewright_core::runs::{Ending, RunId};
use linewright_core::task::{BenchmarkChoice, Criteria, Target};
use linewright_core::testing::*;
use linewright_core::trial::SessionSpent;
use linewright_core::work_settings::RepoSettings;
use linewright_db::benchmarks::Benchmarks;
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;
use linewright_shell::task::{self, Task};
use linewright_shell::testing::scores::*;
use linewright_shell::testing::trial_runs::under_unread;
use linewright_shell::testing::*;
use linewright_shell::trial::{self, Configuration, ConfigurationRefusal};
use serde_json::{Value, json};

use crate::scorer::{scoring, scoring_on};

/// A trial's output, how its run ended or why it did not run, and what
/// it spent.
pub(crate) struct RanTrial {
    pub(crate) out: PathBuf,
    pub(crate) ended: Result<Ending, trial::Unrun>,
    pub(crate) spent: Option<trial::Spent>,
}

/// Runs the task in `dir` as the benchmark runner does, on `pipeline`, with
/// `configuration` if one is given and the sessions `harness` scripts, its
/// output under `under`, and waits for what it leaves to remove.
pub(crate) async fn ran_trial_with(
    dir: &Path,
    under: &Path,
    pipeline: &FilesRead,
    configuration: Option<&Configuration>,
    harness: Arc<ScriptedHarness>,
) -> RanTrial {
    let task = Task::open(dir)
        .await
        .unwrap_or_else(|e| panic!("opening the case: {e}"));
    let out = under.join("out");
    let output = trial::Output::make(Arc::new(FakeClock::new()), &out)
        .unwrap_or_else(|e| panic!("the output: {e}"));
    let config = config(&under.join("work").join(REPO), crate::WRAPPER).await;
    let winding_up = config.winding_up.clone();
    let ended = trial::run(
        &task,
        &output,
        every_harness(&harness),
        config,
        pipeline,
        configuration,
        &under_unread(),
    )
    .await;
    winding_up.wait().await;
    RanTrial {
        out,
        ended,
        spent: output.spent(),
    }
}

impl RanTrial {
    pub(crate) fn read(&self, name: &str) -> String {
        let path = self.out.join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
    }

    /// Why Linewright refused the trial's task, as its reason says it.
    pub(crate) fn refused(&self) -> String {
        match &self.ended {
            Err(trial::Unrun::Refused(refused)) => refused.to_string(),
            other => panic!("not refused: {other:?}"),
        }
    }
}

/// A pipeline of one worker, `builder`, whose `design` stage comments and
/// leads to `implement`, which pushes, opens a pull request and ends the
/// run. An issue labeled `ready-for-agent` starts it.
const PIPELINE: &str = "\
workers:
  builder: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: design
stages:
  design:
    worker: builder
    prompt: prompts/design.md
    result: results/design.schema.json
    can:
      add_comment: {}
    next:
      designed:
        then: implement
  implement:
    worker: builder
    prompt: prompts/implement.md
    result: results/implement.schema.json
    can:
      create_pull_request: { draft: true }
    next:
      done: {}
";

const DESIGN_SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "designed" }
  },
  "required": ["outcome"]
}
"#;

const IMPLEMENT_SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "done" }
  },
  "required": ["outcome"]
}
"#;

const DESIGN_PROMPT: &str = "Design the item.\n\n{{item}}\n\n{{event}}\n";
const IMPLEMENT_PROMPT: &str = "Build what you designed.\n\n{{item}}\n";

/// A world whose repository holds [`PIPELINE`], seen once.
async fn with_the_pipeline() -> World {
    let mut world = World::new(crate::WRAPPER).await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/pipeline.yaml", PIPELINE),
                (".linewright/prompts/design.md", DESIGN_PROMPT),
                (".linewright/prompts/implement.md", IMPLEMENT_PROMPT),
                (".linewright/results/design.schema.json", DESIGN_SCHEMA),
                (
                    ".linewright/results/implement.schema.json",
                    IMPLEMENT_SCHEMA,
                ),
            ],
            "Add the pipeline",
        )
        .await
        .unwrap();
    world.poll().await;
    world.clock.advance(TimeDelta::minutes(1));
    world
}

/// Has `harness` design and build as asked: the build commits a file in the
/// session's clone.
pub(crate) fn scripted_to_build(harness: &ScriptedHarness) {
    harness.on_stage("design", |_| {
        Ok(json!({
            "outcome": "designed",
            "outputs": [{ "type": "add_comment", "body": "Stream the report." }]
        })
        .into())
    });
    harness.on_stage("implement", |call| {
        commit_in(
            &call.spec.dir,
            &[("report.txt", "streamed\n")],
            "Stream the report",
        );
        Ok(json!({
            "outcome": "done",
            "outputs": [
                { "type": "create_pull_request", "title": "Stream the report", "body": "It streams." }
            ]
        })
        .into())
    });
}

/// A world in which an issue labeled `ready-for-agent` was worked by run 1
/// through `design` and `implement`, in one session of `builder`, to its
/// end.
pub(crate) async fn worked() -> World {
    let mut world = with_the_pipeline().await;
    scripted_to_build(&world.harness);
    world.store.open_issue(
        "alice",
        "Export the report",
        "It fails.",
        &["ready-for-agent"],
    );
    world.poll().await;
    world
}

/// Captures run 1 of `world` as the task `export` of a new benchmark
/// `name` of `target`, and gives the task's directory.
pub(crate) async fn captured(world: &World, name: &str, target: Target) -> PathBuf {
    let runs = Runs::new(
        Database::upgrade(&world.work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );
    let benchmarks = Benchmarks::new(runs.database().clone());
    let task_name: Name = "export".parse().unwrap();
    let choice = BenchmarkChoice::New {
        name: name.parse().unwrap(),
        target,
    };
    let run = RunId::new(1).unwrap();
    let capturable = task::capturable(&runs, &benchmarks, &run, &task_name, &choice)
        .await
        .unwrap_or_else(|e| panic!("capturing run 1: {e}"));
    let criteria = Criteria::parse("It streams the report.\n").unwrap();
    task::capture(&*world.store, capturable, &criteria, &benchmarks)
        .await
        .unwrap_or_else(|e| panic!("capturing run 1: {e}"))
        .dir
}

/// Linewright's files on the default branch of `world`'s repository, as a
/// benchmark run that starts now keeps them.
pub(crate) async fn repository_files(world: &World) -> FilesRead {
    RepoLayer::read_with_files(&*world.store, "main")
        .await
        .unwrap()
        .1
}

/// The stages that the trial in `out` went through, each with its outcome.
pub(crate) fn stages_gone(out: &Path) -> Vec<(String, Option<String>)> {
    let stages: Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("stages.json")).unwrap()).unwrap();
    stages
        .as_array()
        .unwrap()
        .iter()
        .map(|stage| {
            (
                stage["stage"].as_str().unwrap().to_owned(),
                stage["outcome"].as_str().map(str::to_owned),
            )
        })
        .collect()
}

#[test_log::test(tokio::test)]
async fn a_trial_of_the_second_stage_goes_on_in_a_copy_of_the_session_under_the_changed_prompt() {
    let world = worked().await;
    let task = captured(
        &world,
        "implements",
        Target::Stage("implement".parse().unwrap()),
    )
    .await;
    let pipeline = repository_files(&world).await;
    let configuration = Configuration::parse(
        [(
            "prompts/implement.md".to_string(),
            b"Build it better.\n\n{{item}}\n".to_vec(),
        )]
        .into(),
    )
    .unwrap();
    let harness = Arc::new(ScriptedHarness::default());
    scripted_to_build(&harness);
    harness.on_scorer(|_| Ok(scored_as("pass", &[])));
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
        ran.ended.as_ref().ok(),
        Some(&Ending::Done),
        "{:?}",
        ran.ended
    );
    let turns = harness.turns();
    let [turn] = turns.as_slice() else {
        panic!("one turn: {turns:?}");
    };
    assert_eq!(turn.purpose, Purpose::Stage("implement".into()));
    let Some(SessionRef::Record(copy)) = &turn.from else {
        panic!(
            "the stage goes on in a copy of the session: {:?}",
            turn.from
        );
    };
    assert!(!copy.starts_with(&task), "a copy: {}", copy.display());
    assert_eq!(
        std::fs::read_to_string(task.join("sessions/builder/transcript.jsonl")).unwrap(),
        "{\"type\":\"scripted\"}\n",
        "the task holds the session as the design stage left it"
    );
    assert!(
        turn.prompt.starts_with("Build it better."),
        "{}",
        turn.prompt
    );
    assert_eq!(ran.read("outcome"), "done\n");
    assert_eq!(
        stages_gone(&ran.out),
        [("implement".to_owned(), Some("done".to_owned()))]
    );
    assert_eq!(
        ran.read("configuration/prompts/implement.md"),
        "Build it better.\n\n{{item}}\n"
    );

    let scored = scoring(&task, &ran.out, under.path(), harness.clone(), |_| {}).await;

    assert!(scored.is_ok(), "{scored:?}");
    assert_eq!(score_in(&ran.out)["correctness"]["verdict"], json!("pass"));
    let prompts = harness.scorer_prompts();
    assert!(
        prompts[0].contains("Judge what a trial of the stage implement made."),
        "{}",
        prompts[0]
    );
}

#[test_log::test(tokio::test)]
async fn a_trial_of_the_whole_pipeline_goes_through_two_stages_to_its_end_and_is_scored() {
    let world = worked().await;
    let task = captured(&world, "exports", Target::Pipeline).await;
    let pipeline = repository_files(&world).await;
    let harness = Arc::new(ScriptedHarness::default());
    scripted_to_build(&harness);
    harness.on_scorer(|_| Ok(scored_as("pass", &[])));
    harness.reports_spend(TurnSpend::OfTurn(Figures(BTreeMap::from([(
        "opus".to_string(),
        Spend {
            tokens: None,
            usd: Usd::new(0.25),
        },
    )]))));
    let under = tempfile::tempdir().unwrap();

    let ran = ran_trial_with(&task, under.path(), &pipeline, None, harness.clone()).await;

    assert_eq!(
        ran.ended.as_ref().ok(),
        Some(&Ending::Done),
        "{:?}",
        ran.ended
    );
    let turns = harness.turns();
    assert_eq!(
        turns.iter().map(|t| t.purpose.clone()).collect::<Vec<_>>(),
        [
            Purpose::Stage("design".into()),
            Purpose::Stage("implement".into())
        ]
    );
    assert_eq!(turns[0].from, None, "the trial starts the worker's session");
    assert!(
        matches!(turns[1].from, Some(SessionRef::Id(_))),
        "{:?}",
        turns[1].from
    );
    assert_eq!(ran.read("outcome"), "done\n");
    assert_eq!(
        stages_gone(&ran.out),
        [
            ("design".to_owned(), Some("designed".to_owned())),
            ("implement".to_owned(), Some("done".to_owned())),
        ]
    );
    let cost: Value = serde_json::from_str(&ran.read("cost.json")).unwrap();
    assert_eq!(
        cost["stages"],
        json!([
            { "stage": "design", "all": { "usd": 0.25 } },
            { "stage": "implement", "all": { "usd": 0.25 } },
        ]),
        "each agent stage's cost, in the pipeline file's order: {cost}"
    );
    assert_eq!(cost["run"]["all"]["usd"], json!(0.5), "{cost}");
    let record: Value = serde_json::from_str(&ran.read("runs/1.json")).unwrap();
    assert_eq!(record["stages"][0]["stage"], json!("design"));
    assert_eq!(
        ran.spent.as_ref().map(|spent| spent.sessions.clone()),
        Some(vec![SessionSpent {
            started_at: record["stages"][0]["started_at"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap(),
            money: Usd::new(0.5),
        }]),
        "the worker's one session, started with the first stage that worked in it"
    );
    let writes = std::fs::read_dir(ran.out.join("writes"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<Vec<_>>();
    assert!(
        writes.iter().any(|name| name.ends_with("-pull.json")),
        "{writes:?}"
    );

    let scored = scoring(&task, &ran.out, under.path(), harness.clone(), |_| {}).await;

    assert!(scored.is_ok(), "{scored:?}");
    assert!(
        harness.scorer_prompts()[0].contains("Judge what a trial of the whole pipeline made."),
        "{:?}",
        harness.scorer_prompts()
    );
}

/// A pipeline file that has every other file of [`PIPELINE`] but no stage
/// `implement`, and whose `on` starts nothing on a labeled issue.
const WITHOUT_IMPLEMENT: &str = "\
workers:
  builder: {}
on:
  - event: issue_assigned
    then: design
stages:
  design:
    worker: builder
    prompt: prompts/design.md
    result: results/design.schema.json
    can:
      add_comment: {}
    next:
      designed: {}
";

/// `read` with `pipeline` as its pipeline file, and without the files that
/// that pipeline does not name.
fn with_pipeline_file(read: &FilesRead, pipeline: &str) -> FilesRead {
    FilesRead::new(read.paths().filter_map(|path| {
        let bytes = match path {
            "pipeline.yaml" => pipeline.as_bytes().to_vec(),
            "prompts/implement.md" | "results/implement.schema.json" => return None,
            _ => read.get(path).unwrap().to_vec(),
        };
        Some((path.to_owned(), bytes))
    }))
}

#[test_log::test(tokio::test)]
async fn each_task_that_linewright_cannot_run_is_refused_with_its_reason() {
    let world = worked().await;
    let stage = captured(
        &world,
        "implements",
        Target::Stage("implement".parse().unwrap()),
    )
    .await;
    let whole = captured(&world, "exports", Target::Pipeline).await;
    let pipeline = repository_files(&world).await;
    let without_implement = with_pipeline_file(&pipeline, WITHOUT_IMPLEMENT);
    let refused = async |task: &Path, on: &FilesRead| {
        let under = tempfile::tempdir().unwrap();
        let harness = Arc::new(ScriptedHarness::default());
        ran_trial_with(task, under.path(), on, None, harness)
            .await
            .refused()
    };

    assert_eq!(
        refused(&stage, &without_implement).await,
        "the pipeline has no agent stage or group named `implement`"
    );
    assert_eq!(
        refused(&whole, &without_implement).await,
        "its event, `issue_labeled`, fits no entry of the pipeline's `on`"
    );
    assert_eq!(
        refused(&whole, &FilesRead::new([])).await,
        "Linewright cannot use the trial's pipeline: pipeline.yaml: the file is not there"
    );
}

#[test_log::test(tokio::test)]
async fn a_refused_trial_keeps_the_version_the_task_the_time_and_a_copy_of_its_configuration() {
    let mut world = World::new(crate::WRAPPER).await;
    let (_, task) = triage_task(&mut world).await;
    let under = tempfile::tempdir().unwrap();
    let dir = under.path().join("configuration");
    write_files(&dir, &[("config.yaml", "model: claude/haiku\n")]);
    let configuration = Configuration::read(&dir).unwrap();

    let ran_trial = ran_trial_with(
        &task,
        under.path(),
        &FilesRead::new([]),
        Some(&configuration),
        Arc::new(ScriptedHarness::default()),
    )
    .await;

    assert!(matches!(ran_trial.ended, Err(trial::Unrun::Refused(_))));
    assert_eq!(
        ran_trial.read("version"),
        format!("lw {} ({COMMIT})\n", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(ran_trial.read("task"), "1\n");
    assert!(!ran_trial.out.join("outcome").exists());
    assert!(!ran_trial.out.join("writes").exists());
    let cost: Value = serde_json::from_str(&ran_trial.read("cost.json")).unwrap();
    assert!(cost["seconds"].as_f64().is_some_and(|s| s >= 0.0), "{cost}");
    assert!(cost.get("run").is_none(), "{cost}");
    assert_eq!(cost["stages"], json!([]), "no stage without a run: {cost}");
    assert_eq!(
        ran_trial.read("configuration/config.yaml"),
        "model: claude/haiku\n"
    );
}

/// What the socket that the configuration of `gh` in the environment of
/// `spec`'s session names answers a `GET` of `target`, as `gh` sends it:
/// the whole answer, or why there is none.
pub(crate) fn gh_answer(spec: &SessionSpec, target: &str) -> String {
    use std::io::{Read as _, Write as _};

    let environment = fake_environment(&spec.environment, &spec.scratch, &spec.gh);
    let Some((_, config)) = environment
        .iter()
        .rev()
        .find(|(name, _)| name == "GH_CONFIG_DIR")
    else {
        return "no GH_CONFIG_DIR".into();
    };
    let yaml = std::fs::read_to_string(Path::new(config).join("config.yml")).unwrap();
    let yaml: serde_json::Value = serde_saphyr::from_str(&yaml).unwrap();
    let socket = yaml["http_unix_socket"].as_str().unwrap();
    let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
    write!(
        stream,
        "GET {target} HTTP/1.1\r\nHost: api.github.com\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

/// Commits `files` to the default branch of the task in `task`.
fn commit_to_task(task: &Path, files: &[(&str, &str)]) {
    let checkout = tempfile::tempdir().unwrap();
    let repository = task.join("repository.git");
    git_in(
        checkout.path(),
        &[
            "clone",
            "--quiet",
            "--branch",
            "main",
            repository.to_str().unwrap(),
            ".",
        ],
    );
    git_in(checkout.path(), &["config", "user.name", "Maintainer"]);
    git_in(
        checkout.path(),
        &["config", "user.email", "maintainer@example.com"],
    );
    commit_in(checkout.path(), files, "Change Linewright's files");
    git_in(checkout.path(), &["push", "--quiet", "origin", "HEAD:main"]);
}

#[test_log::test(tokio::test)]
async fn a_task_whose_config_yaml_this_release_rejects_is_trialled_and_scored_on_the_files_kept_at_launch()
 {
    let world = worked().await;
    let task = captured(&world, "exports", Target::Pipeline).await;
    let rejected = "model: opus\n";
    assert!(
        RepoSettings::parse(rejected).is_err(),
        "this release rejects it"
    );
    commit_to_task(&task, &[(".linewright/config.yaml", rejected)]);
    let pipeline = repository_files(&world).await;
    let harness = Arc::new(ScriptedHarness::default());
    scripted_to_build(&harness);
    harness.on_scorer(|_| Ok(scored_as("pass", &[])));
    let under = tempfile::tempdir().unwrap();

    let ran = ran_trial_with(&task, under.path(), &pipeline, None, harness.clone()).await;
    let repo = RepoLayer::settings_of(&pipeline).unwrap();
    let scored = scoring_on(
        &task,
        &ran.out,
        under.path(),
        harness.clone(),
        &repo,
        |_| {},
    )
    .await;

    assert_eq!(
        ran.ended.as_ref().ok(),
        Some(&Ending::Done),
        "{:?}",
        ran.ended
    );
    assert!(scored.is_ok(), "{scored:?}");
    assert_eq!(score_in(&ran.out)["correctness"]["verdict"], json!("pass"));
}

#[test_log::test(tokio::test)]
async fn a_trials_environment_is_built_with_the_setup_command_of_the_files_kept_at_launch() {
    let world = worked().await;
    let task = captured(&world, "exports", Target::Pipeline).await;
    commit_to_task(
        &task,
        &[(
            ".linewright/config.yaml",
            "setup:\n  command: echo set up as the task was\n",
        )],
    );
    let launched = repository_files(&world).await;
    let pipeline = FilesRead::new(
        launched
            .iter()
            .map(|(path, bytes)| (path.to_owned(), bytes.to_vec()))
            .chain([(
                "config.yaml".to_owned(),
                b"setup:\n  command: echo set up as launched\n".to_vec(),
            )]),
    );
    let harness = Arc::new(ScriptedHarness::default());
    scripted_to_build(&harness);
    let under = tempfile::tempdir().unwrap();

    let ran = ran_trial_with(&task, under.path(), &pipeline, None, harness).await;

    assert_eq!(
        ran.ended.as_ref().ok(),
        Some(&Ending::Done),
        "{:?}",
        ran.ended
    );
    assert_eq!(ran.read("build.log").trim(), "set up as launched");
}

/// The path of each file the refusal `refused` names, and its error.
fn refused_files(refused: Result<Configuration, ConfigurationRefusal>) -> Vec<(String, String)> {
    match refused {
        Err(ConfigurationRefusal::Errors { errors, .. }) => errors
            .into_iter()
            .map(|file| (file.path, file.error))
            .collect(),
        other => panic!("not a refusal naming files: {other:?}"),
    }
}

#[test_log::test]
fn a_configuration_is_refused_naming_its_config_yaml_with_another_key_hidden_files_aside() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            ("config.yaml", "model: claude/opus\ntemperature: 1\n"),
            ("prompts/triage.md", "Triage.\n"),
            (".notes.md", "Mine.\n"),
            ("prompts/.DS_Store", "\0"),
        ],
    );

    let refused = refused_files(Configuration::read(dir.path()));

    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].0, "config.yaml");
    assert!(refused[0].1.contains("`temperature`"), "{refused:?}");
}

#[test_log::test]
fn a_missing_configuration_is_refused_and_an_empty_one_is_read() {
    let dir = tempfile::tempdir().unwrap();

    let missing = Configuration::read(&dir.path().join("missing"));
    let empty = Configuration::read(dir.path());

    assert!(
        matches!(missing, Err(ConfigurationRefusal::Unreadable { .. })),
        "{missing:?}"
    );
    assert!(empty.is_ok(), "{empty:?}");
}
