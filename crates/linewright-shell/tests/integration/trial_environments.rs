//! The environments of trials: one per task head and setup command, shared
//! and aged out across trials.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::TimeDelta;
use linewright_core::clock::Clock as _;
use linewright_core::domain::Timestamp;
use linewright_core::git::CommitId;
use linewright_core::redaction::Redaction;
use linewright_core::session_env::{PassEnv, SessionEnv, SetEnv};
use linewright_core::store::Store as _;
use linewright_core::testing::*;
use linewright_core::work_settings::{SetupCommand, SetupSettings};
use linewright_db::database::{Database, UpgradeSettings};
use linewright_shell::environment::trials::{self, BuildFailed, InUse, Unprepared};
use linewright_shell::environment::{self, Builder, Environment, SetupRead};
use linewright_shell::testing::{Log, *};

const MAX_AGE: TimeDelta = TimeDelta::days(1);

/// What builds `world`'s repository in the work directory of `database`,
/// with `GREETING` set to `greeting`.
fn builder(world: &World, database: &Database, greeting: &str) -> Builder {
    let given = SessionEnv::new(
        PassEnv::default(),
        SetEnv::new(
            [("GREETING".to_string(), greeting.to_string())],
            &programs(),
        )
        .unwrap(),
    )
    .split([], &[], &VARIABLES)
    .given;
    Builder {
        store: world.store.clone(),
        github_token: "session-token".into(),
        bash: bash(crate::WRAPPER),
        clock: world.clock.clone(),
        redaction: Redaction::default(),
        given: Arc::new(given),
        default_branch: "main".into(),
        winding_up: linewright_core::winding_up::WindingUp::new(world.clock.clone()),
        database: database.clone(),
    }
}

fn setup(command: &str) -> SetupSettings {
    SetupSettings {
        command: SetupCommand::new(command.into()).unwrap(),
        max_age: Duration::from_hours(24),
        timeout: Duration::from_mins(60),
    }
}

/// The head of the default branch of `world`'s repository.
async fn head(world: &World) -> CommitId {
    let heads = world
        .store
        .heads(&["main".to_string()])
        .await
        .unwrap_or_else(|e| panic!("reading the head failed: {e:#}"));
    heads
        .get("main")
        .unwrap_or_else(|| panic!("the repository has no `main`"))
        .clone()
}

/// The environments of trials of `world`'s repository, from its head, in
/// a work directory.
struct Trials<'a> {
    world: &'a World,
    database: Database,
    base: PathBuf,
    head: CommitId,
}

impl Trials<'_> {
    /// The environments of trials in the work directory `work_dir`.
    async fn new<'a>(world: &'a World, work_dir: &Path) -> Trials<'a> {
        let database = Database::upgrade(work_dir, &UpgradeSettings::for_tests())
            .await
            .unwrap_or_else(|e| panic!("opening the database failed: {e:#}"));
        Trials {
            world,
            database,
            base: trials::dir(work_dir),
            head: head(world).await,
        }
    }

    /// Prepares the environment with `command`, with `GREETING` set to
    /// `greeting`, at `now`.
    async fn prepare(
        &self,
        command: Option<&str>,
        greeting: &str,
        now: Timestamp,
    ) -> Result<InUse, Unprepared> {
        trials::prepare(
            &self.base,
            &self.head,
            builder(self.world, &self.database, greeting),
            command.map(setup),
            now,
            MAX_AGE,
        )
        .await
    }

    /// Prepares the environment as [`Trials::prepare`] does, which is
    /// ready.
    async fn ready(&self, command: Option<&str>, greeting: &str, now: Timestamp) -> InUse {
        self.prepare(command, greeting, now)
            .await
            .unwrap_or_else(|e| panic!("preparing failed: {e:#}"))
    }

    /// The environments kept, by name.
    fn kept(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&self.base)
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }
}

/// What a session copying from `in_use` finds in `file`, or `None` without
/// an environment.
async fn copied(in_use: &InUse, file: &str) -> Option<String> {
    let lease = in_use.source().lease()?;
    let dest = tempfile::tempdir().unwrap_or_else(|e| panic!("making a directory failed: {e}"));
    let copy = dest.path().join("clone");
    lease
        .copy_to(&copy)
        .await
        .unwrap_or_else(|e| panic!("copying the environment failed: {e:#}"));
    let read = std::fs::read_to_string(copy.join(file))
        .unwrap_or_else(|e| panic!("reading `{file}` failed: {e}"));
    Some(read)
}

/// What a session copying from `in_use` finds in `node_modules/x`, or
/// `None` without an environment.
async fn installed(in_use: &InUse) -> Option<String> {
    copied(in_use, "node_modules/x").await
}

/// A setup command that notes each build in `marks`, then installs
/// `node_modules/x` holding `version` and the greeting.
fn installing(marks: &Marks, version: &str) -> String {
    format!(
        "echo built >> '{}'; mkdir -p node_modules && echo \"{version} $GREETING\" > node_modules/x",
        marks.path("builds").display()
    )
}

#[test_log::test(tokio::test)]
async fn two_trials_of_the_same_head_and_setup_build_once_the_second_waiting_for_the_first() {
    let (log, _guard) = Log::capture();
    let marks = Marks::new();
    let world = World::new(crate::WRAPPER).await;
    let work_dir = tempfile::tempdir().unwrap();
    let trials = Trials::new(&world, work_dir.path()).await;
    let mut building = Bell::new(marks.path("building"));
    let go = Turnstile::new(marks.path("go"));
    let command = format!(
        "{}; {}; {}",
        installing(&marks, "v1"),
        building.shell_ring(),
        go.shell_wait()
    );
    let now = world.clock.now();

    let first = trials.ready(Some(&command), "hi", now);
    let second = async {
        building.rung().await;
        let mut second = std::pin::pin!(trials.ready(Some(&command), "hi", now));
        tokio::select! {
            _ = &mut second => panic!("the second replay did not wait"),
            () = log.until(|logged| logged.contains("waits for its build in progress")) => {}
        }
        go.turn();
        second.await
    };
    let (first, second) = tokio::join!(first, second);

    assert_eq!(marks.builds(), 1);
    assert_eq!(installed(&first).await.as_deref(), Some("v1 hi\n"));
    assert_eq!(installed(&second).await.as_deref(), Some("v1 hi\n"));
    assert!(first.built().is_some());
    assert_eq!(second.built(), None);
}

#[test_log::test(tokio::test)]
async fn a_changed_setup_command_or_variable_builds_a_new_environment_beside_the_old() {
    let marks = Marks::new();
    let world = World::new(crate::WRAPPER).await;
    let work_dir = tempfile::tempdir().unwrap();
    let trials = Trials::new(&world, work_dir.path()).await;
    let now = world.clock.now();
    let (v1, v2) = (installing(&marks, "v1"), installing(&marks, "v2"));

    let first = trials.ready(Some(&v1), "hi", now).await;
    let command_changed = trials.ready(Some(&v2), "hi", now).await;
    let variable_changed = trials.ready(Some(&v1), "bye", now).await;
    let as_first = trials.ready(Some(&v1), "hi", now).await;

    assert_eq!(marks.builds(), 3);
    assert_eq!(trials.kept().len(), 3);
    let mut seen = vec![];
    for in_use in [first, command_changed, variable_changed, as_first] {
        seen.push(installed(&in_use).await);
    }
    assert_eq!(
        seen,
        ["v1 hi\n", "v2 hi\n", "v1 bye\n", "v1 hi\n"].map(|x| Some(x.to_string()))
    );
}

#[test_log::test]
fn an_environment_is_outlived_once_older_than_max_age_or_without_a_build() {
    let built = at("2026-11-01T12:00:00Z");

    assert!(!trials::outlived(
        Some(built),
        at("2026-11-02T12:00:00Z"),
        MAX_AGE
    ));
    assert!(trials::outlived(
        Some(built),
        at("2026-11-02T12:00:01Z"),
        MAX_AGE
    ));
    assert!(trials::outlived(None, built, MAX_AGE));
}

#[test_log::test(tokio::test)]
async fn an_environment_older_than_max_age_is_removed_at_the_next_trial_unless_one_uses_it() {
    let marks = Marks::new();
    let world = World::new(crate::WRAPPER).await;
    let work_dir = tempfile::tempdir().unwrap();
    let trials = Trials::new(&world, work_dir.path()).await;
    let start = world.clock.now();
    let later = start + MAX_AGE + TimeDelta::minutes(1);
    let (unused, used) = (installing(&marks, "v1"), installing(&marks, "v2"));
    trials.ready(Some(&unused), "hi", start).await;
    let in_use = trials.ready(Some(&used), "hi", start).await;
    let source = in_use.source();
    drop(in_use);

    let next = trials.ready(None, "hi", later).await;

    assert_eq!(installed(&next).await, None);
    assert_eq!(trials.kept().len(), 1);
    let used_again = trials.ready(Some(&used), "hi", later).await;
    assert_eq!(marks.builds(), 2);
    assert_eq!(installed(&used_again).await.as_deref(), Some("v2 hi\n"));
    drop((source, used_again));
    let unused_again = trials.ready(Some(&unused), "hi", later).await;
    assert_eq!(marks.builds(), 3);
    assert_eq!(installed(&unused_again).await.as_deref(), Some("v1 hi\n"));
    assert_eq!(trials.kept().len(), 1);
}

#[test_log::test(tokio::test)]
async fn a_failed_build_gives_its_output_and_a_later_trial_builds_anew() {
    let marks = Marks::new();
    let world = World::new(crate::WRAPPER).await;
    let work_dir = tempfile::tempdir().unwrap();
    let trials = Trials::new(&world, work_dir.path()).await;
    let now = world.clock.now();
    let fail = marks.path("fail");
    let command = format!(
        "{}; if [ -e '{}' ]; then echo 'npm ERR! missing lockfile'; exit 3; fi",
        installing(&marks, "v1"),
        fail.display()
    );
    std::fs::write(&fail, "").unwrap();

    let failed = trials.prepare(Some(&command), "hi", now).await;
    std::fs::remove_file(&fail).unwrap();
    let later = trials.ready(Some(&command), "hi", now).await;

    let Err(Unprepared::Failed(BuildFailed { why, output })) = failed else {
        panic!("the build did not fail");
    };
    assert_eq!(
        output.map(|log| log.output).as_deref(),
        Some("npm ERR! missing lockfile\n")
    );
    assert!(
        why.starts_with("the setup command exited with status 3;"),
        "{why}"
    );
    assert_eq!(marks.builds(), 2);
    assert_eq!(installed(&later).await.as_deref(), Some("v1 hi\n"));
}

#[test_log::test(tokio::test)]
async fn an_environment_is_built_from_the_head_it_is_given() {
    let world = World::new(crate::WRAPPER).await;
    let work_dir = tempfile::tempdir().unwrap();
    let trials = Trials::new(&world, work_dir.path()).await;
    world
        .store
        .commit("maintainer", "main", &[("README.md", "later\n")], "Change")
        .await
        .unwrap();

    let in_use = trials
        .ready(Some("git rev-parse HEAD > head"), "hi", world.clock.now())
        .await;

    assert_eq!(
        copied(&in_use, "head").await,
        Some(format!("{}\n", trials.head))
    );
}

#[test_log::test(tokio::test)]
async fn a_trial_leaves_the_environment_of_serve_as_it_is() {
    let marks = Marks::new();
    let world = World::new(crate::WRAPPER).await;
    let work_dir = tempfile::tempdir().unwrap();
    let start = world.clock.now();
    let serving = environment::dir(work_dir.path());
    let database = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();
    let mut served = Environment::open(serving.clone(), builder(&world, &database, "hi"))
        .await
        .unwrap();
    let command = installing(&marks, "v1");
    served
        .poll(SetupRead::Given(Some(setup(&command))), start)
        .await;
    served.settle().await;
    let before = files_under(&serving);
    let trials = Trials::new(&world, work_dir.path()).await;

    let in_use = trials
        .ready(Some(&command), "hi", start + MAX_AGE * 2)
        .await;

    assert_eq!(files_under(&serving), before);
    assert_eq!(installed(&in_use).await.as_deref(), Some("v1 hi\n"));
    assert_eq!(marks.builds(), 2);
}

/// The paths of the files under `dir`, sorted.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(next) = dirs.pop() {
        for entry in std::fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() && !path.is_symlink() {
                dirs.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}
