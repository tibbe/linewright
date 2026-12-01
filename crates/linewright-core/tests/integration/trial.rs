//! Running a task, through the system: Linewright refuses every task, as no
//! task holds an event, and what the trial keeps in its output.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use linewright_core::harness::SessionSpec;
use linewright_core::runs::Ending;
use linewright_core::task::Task;
use linewright_core::testing::*;
use linewright_core::trial::{self, Configuration, ConfigurationRefusal};
use serde_json::Value;

/// A trial's output, and how its run ended or why it did not run.
pub(crate) struct RanTrial {
    pub(crate) out: PathBuf,
    ended: Result<Ending, trial::Unrun>,
}

/// Runs the task in `dir` as the benchmark runner does, with `configuration`
/// if one is given, its output under `under`.
pub(crate) async fn ran_trial_with(
    dir: &Path,
    under: &Path,
    configuration: Option<&Configuration>,
) -> RanTrial {
    let task = Task::open(dir)
        .await
        .unwrap_or_else(|e| panic!("opening the case: {e}"));
    let out = under.join("out");
    let output = trial::Output::make(&out).unwrap_or_else(|e| panic!("the output: {e}"));
    let ended = trial::run(&task, &output, COMMIT, configuration);
    RanTrial { out, ended }
}

impl RanTrial {
    fn read(&self, name: &str) -> String {
        let path = self.out.join(name);
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
    }
}

#[test_log::test(tokio::test)]
async fn a_task_is_refused_as_it_has_no_event_keeping_the_version_the_task_and_the_time() {
    let mut world = World::new().await;
    let (issue, task) = triage_task(&mut world).await;
    let under = tempfile::tempdir().unwrap();

    let ran_trial = ran_trial_with(&task, under.path(), None).await;

    let refused = ran_trial.ended.as_ref().unwrap_err();
    assert!(matches!(refused, trial::Unrun::Refused(_)), "{refused:?}");
    assert_eq!(
        refused.to_string(),
        "Linewright cannot run the task: it has no event"
    );
    assert_eq!(
        ran_trial.read("version"),
        format!("lw {} ({COMMIT})\n", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(ran_trial.read("task"), format!("{}/triage-1\n", issue.0));
    assert!(!ran_trial.out.join("outcome").exists());
    assert!(!ran_trial.out.join("writes").exists());
    let cost: Value = serde_json::from_str(&ran_trial.read("cost.json")).unwrap();
    assert!(cost["seconds"].as_f64().is_some_and(|s| s >= 0.0), "{cost}");
    assert!(cost.get("run").is_none(), "{cost}");
}

#[test_log::test(tokio::test)]
async fn a_refused_trial_keeps_a_copy_of_its_configuration() {
    let mut world = World::new().await;
    let (_, task) = triage_task(&mut world).await;
    let under = tempfile::tempdir().unwrap();
    let dir = under.path().join("configuration");
    write_files(&dir, &[("config.yaml", "model: haiku\n")]);
    let configuration = Configuration::read(&dir).unwrap();

    let ran_trial = ran_trial_with(&task, under.path(), Some(&configuration)).await;

    assert!(ran_trial.ended.is_err());
    assert_eq!(
        ran_trial.read("configuration/config.yaml"),
        "model: haiku\n"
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
async fn a_scorers_setting_refuses_a_task_whose_config_yaml_cannot_be_used() {
    let mut world = World::new().await;
    let (_, task) = triage_task(&mut world).await;
    commit_to_task(&task, &[(".linewright/config.yaml", "model: [\n")]);
    let task = Task::open(&task).await.unwrap();
    let under = tempfile::tempdir().unwrap();
    let config = config(&under.path().join("work").join(REPO)).await;

    let prepared = trial::Setting::prepare(
        &task,
        &config,
        Arc::new(ScriptedHarness::default()),
        &under.path().join("store"),
        &under.path().join("commits.git"),
        |_| Ok(()),
    )
    .await;

    let error = format!("{:#}", prepared.err().unwrap());
    assert!(
        error.contains(".linewright/config.yaml") && error.contains("cannot be used"),
        "{error}"
    );
    config.winding_up.wait().await;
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
fn a_configuration_is_refused_naming_each_file_with_an_error_hidden_files_aside() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[
            ("config.yaml", "model: opus\ntemperature: 1\n"),
            ("briefs/prompts/triage.md", "Triage.\n"),
            ("notes.md", "Mine.\n"),
            (".notes.md", "Mine.\n"),
            ("briefs/.DS_Store", "\0"),
        ],
    );

    let refused = refused_files(Configuration::read(dir.path()));

    let paths: Vec<&str> = refused.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(
        paths,
        ["briefs/prompts/triage.md", "config.yaml", "notes.md"],
        "{refused:?}"
    );
    assert!(
        refused[0].1.contains("not a file a configuration may hold"),
        "{refused:?}"
    );
    assert!(refused[1].1.contains("`temperature`"), "{refused:?}");
}

#[test_log::test]
fn a_configurations_settings_with_a_stages_mapping_are_refused_as_an_unknown_setting() {
    let dir = tempfile::tempdir().unwrap();
    write_files(
        dir.path(),
        &[("config.yaml", "stages:\n  triage:\n    model: opus\n")],
    );

    let refused = refused_files(Configuration::read(dir.path()));

    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].0, "config.yaml");
    assert!(refused[0].1.contains("`stages`"), "{refused:?}");
}

/// The settings are in `config.yaml`, so a `config.toml` is a file a
/// configuration may not hold.
#[test_log::test]
fn a_configurations_config_toml_is_refused_as_a_file_it_may_not_hold() {
    let dir = tempfile::tempdir().unwrap();
    write_files(dir.path(), &[("config.toml", "model = \"opus\"\n")]);

    let refused = refused_files(Configuration::read(dir.path()));

    assert_eq!(refused.len(), 1, "{refused:?}");
    assert_eq!(refused[0].0, "config.toml");
    assert!(
        refused[0].1.contains("not a file a configuration may hold"),
        "{refused:?}"
    );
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
