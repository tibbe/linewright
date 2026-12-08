//! The environment: the repository made ready for agents once, by the setup
//! command, that every session's clone starts from.

use std::path::{Path, PathBuf};
use std::time::Duration;

use linewright_core::factory::FactoryConfig;
use linewright_core::session_env::{OperatorEnv, PassEnv, SetEnv};
use linewright_core::testing::*;
use linewright_core::webhook::Pending;

const CONFIG: &str = ".linewright/config.yaml";

/// Commits `files` to the default branch.
async fn commit(world: &World, files: &[(&str, &str)]) {
    if let Err(e) = world
        .store
        .commit("maintainer", "main", files, "Change")
        .await
    {
        panic!("committing failed: {e:#}");
    }
}

#[test_log::test(tokio::test)]
#[expect(clippy::disallowed_methods, reason = "waits on the real clock")]
async fn a_build_that_ends_while_each_poll_overruns_the_interval_is_taken_in() {
    let marks = Marks::new();
    let world = World::new().await;
    let go = Turnstile::new(marks.path("go"));
    set_up_with(
        &world,
        &format!(
            "{}; mkdir -p node_modules && touch node_modules/x",
            go.shell_wait()
        ),
    )
    .await;
    let World {
        factory,
        harness: _harness,
        store: _store,
        dir: _dir,
        ..
    } = world;
    let serving = Serving::start(factory, Duration::ZERO, Pending::default());
    let mut served = serving.served.clone();
    served.wait_for(Option::is_some).await.unwrap();

    go.turn();
    let built = tokio::time::timeout(
        Duration::from_secs(20),
        served.wait_for(|served| {
            served
                .as_ref()
                .is_some_and(|served| !served.view().memory.awaits_environment)
        }),
    )
    .await
    .is_ok_and(|built| built.is_ok());

    assert!(built, "the build's end was not taken in");
    serving.stop().await;
}

#[test_log::test(tokio::test)]
async fn a_first_build_that_fails_leaves_none_until_the_next_trigger_builds_one() {
    let marks = Marks::new();
    let mut world = World::new().await;
    let failing = format!("{}; exit 1", marks.installing("v1"));
    set_up_with(&world, &failing).await;

    world.poll().await;
    world.poll().await;

    assert_eq!(marks.builds(), 1, "a failed build is not tried again");

    commit(&world, &[(CONFIG, &setup_config(&marks.installing("v2")))]).await;
    world.poll().await;
    world.poll().await;

    assert_eq!(marks.builds(), 2);
    assert_eq!(installed_in(&world).await, Some("v2\n".to_string()));
}

/// What the environment's latest build that succeeded installed in
/// `node_modules/x`, once the builds it replaced are removed.
async fn installed_in(world: &World) -> Option<String> {
    world.factory.winding_up().wait().await;
    std::fs::read_to_string(built_repo(world).join("node_modules/x")).ok()
}

#[test_log::test(tokio::test)]
async fn a_rebuild_that_fails_leaves_the_last_good_environment() {
    let marks = Marks::new();
    let mut world = World::new().await;
    set_up_with(&world, &marks.installing("v1")).await;
    world.poll().await;
    let failing = format!("{}; exit 1", marks.installing("v2"));
    commit(&world, &[(CONFIG, &setup_config(&failing))]).await;

    world.poll().await;

    assert_eq!(marks.builds(), 2);
    assert_eq!(installed_in(&world).await, Some("v1\n".to_string()));
}

/// Sets `GREETING` to `greeting` for every session, and for builds.
fn greeting(config: &mut FactoryConfig, greeting: &str) {
    let operator_env = OperatorEnv::new(
        PassEnv::default(),
        SetEnv::new([("GREETING".to_string(), greeting.to_string())], &VARIABLES).unwrap(),
    );
    config.environments = config
        .work
        .layers()
        .environments(&operator_env, [], &[])
        .environments;
}

#[test_log::test(tokio::test)]
async fn a_variable_changed_while_serve_was_down_rebuilds_the_environment() {
    let marks = Marks::new();
    let mut world = World::with(|config| greeting(config, "hello")).await;
    let command = format!(
        "{}; echo \"$GREETING\" >> node_modules/x",
        marks.installing("v1")
    );
    set_up_with(&world, &command).await;
    world.poll().await;
    world.restart(|config| greeting(config, "hello")).await;
    world.poll().await;
    assert_eq!(
        marks.builds(),
        1,
        "a restart with nothing changed builds nothing"
    );

    world.restart(|config| greeting(config, "hi")).await;
    world.poll().await;

    assert_eq!(marks.builds(), 2);
    assert_eq!(installed_in(&world).await, Some("v1\nhi\n".to_string()));
}

/// Every file under `dir`, but in the environment's clones.
fn kept_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = vec![];
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name != "repo") {
                files.extend(kept_files(&path));
            }
        } else {
            files.push(path);
        }
    }
    files
}

#[test_log::test(tokio::test)]
async fn no_secret_is_kept_in_a_builds_record_its_output_or_the_environments_state() {
    let secret = "sk-registry-0123456789";
    let mut world = World::with(|config| {
        config.secrets = secrets_of(&[("REGISTRY_TOKEN", secret)]);
        let operator_env = OperatorEnv::new(
            PassEnv::default(),
            SetEnv::new(
                [("REGISTRY_TOKEN".to_string(), secret.to_string())],
                &VARIABLES,
            )
            .unwrap(),
        );
        config.environments = config
            .work
            .layers()
            .environments(&operator_env, [], &[])
            .environments;
    })
    .await;
    set_up_with(
        &world,
        &format!("echo \"token $REGISTRY_TOKEN\"; echo 'and {secret}'"),
    )
    .await;

    world.poll().await;

    let environment = world.dir.path().join("work/environment");
    let kept = kept_files(&environment);
    let pool = back_door(&world.dir.path().join("work")).await;
    let state: Vec<(String, i64, String, String, String)> =
        sqlx::query_as("SELECT dir, build, built_from, built_at, fingerprint FROM environments")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(state.len(), 1, "{state:?}");
    assert!(!format!("{state:?}").contains(secret), "{state:?}");
    let output = kept
        .iter()
        .find(|file| file.ends_with("output.log"))
        .expect("the build's output is kept");
    assert_eq!(
        std::fs::read_to_string(output).unwrap(),
        "token [redacted]\nand [redacted]\n"
    );
    for file in kept {
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains(secret), "{}: {text}", file.display());
    }
}

#[test_log::test(tokio::test)]
#[expect(clippy::disallowed_methods, reason = "waits on the real clock")]
async fn a_build_in_progress_is_abandoned_when_serve_exits() {
    let marks = Marks::new();
    let world = World::new().await;
    let started = marks.path("started");
    set_up_with(&world, &format!("touch '{}'; sleep 60", started.display())).await;
    let work = world.dir.path().join("work");
    let serving = Serving::start(world.factory, Duration::from_hours(1), Pending::default());
    eventually(|| started.exists()).await;

    tokio::time::timeout(Duration::from_secs(10), serving.stop())
        .await
        .expect("serve exits without waiting for the build");

    let builds = work.join("environment/builds");
    eventually(|| {
        std::fs::read_dir(&builds)
            .map(std::iter::Iterator::count)
            .unwrap_or(0)
            == 0
    })
    .await;
}

#[test_log::test(tokio::test)]
async fn a_config_file_linewright_cannot_use_starts_no_build() {
    let marks = Marks::new();
    let mut world = World::new().await;
    set_up_with(&world, &marks.installing("v1")).await;
    world.poll().await;
    commit(&world, &[(CONFIG, "setup:\n  command: 3.5\n")]).await;

    world.poll().await;

    assert_eq!(marks.builds(), 1, "an unusable file starts no build");
}

/// The repository of the environment's one build.
fn built_repo(world: &World) -> PathBuf {
    let builds = world.dir.path().join("work/environment/builds");
    let mut repos: Vec<PathBuf> = std::fs::read_dir(&builds)
        .unwrap()
        .map(|entry| entry.unwrap().path().join("repo"))
        .filter(|repo| repo.is_dir())
        .collect();
    assert_eq!(repos.len(), 1, "{repos:?}");
    repos.pop().unwrap()
}
