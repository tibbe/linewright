//! The environment: the repository made ready for agents once, by the setup
//! command, that every session's clone starts from.

use std::path::{Path, PathBuf};
use std::time::Duration;

use linewright_core::session_env::{OperatorEnv, PassEnv, SetEnv};
use linewright_core::testing::*;
use linewright_shell::factory::FactoryConfig;
use linewright_shell::testing::*;
use linewright_shell::webhook::Pending;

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
async fn a_build_that_ends_while_each_poll_overruns_the_interval_is_taken_in() {
    let marks = Marks::new();
    let world = World::new(crate::WRAPPER).await;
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
    served
        .wait_for(|served| {
            served
                .as_ref()
                .is_some_and(|served| !served.view().memory.awaits_environment)
        })
        .await
        .unwrap();

    serving.stop().await;
}

#[test_log::test(tokio::test)]
async fn a_first_build_that_fails_leaves_none_until_the_next_trigger_builds_one() {
    let marks = Marks::new();
    let mut world = World::new(crate::WRAPPER).await;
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
    let mut world = World::new(crate::WRAPPER).await;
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
        SetEnv::new(
            [("GREETING".to_string(), greeting.to_string())],
            &programs(),
        )
        .unwrap(),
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
    let mut world = World::with(crate::WRAPPER, |config| greeting(config, "hello")).await;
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

#[test_log::test(tokio::test)]
async fn a_build_once_ended_leaves_no_process_its_setup_command_started_running() {
    let marks = Marks::new();
    let mut world = World::new(crate::WRAPPER).await;
    set_up_with(
        &world,
        &marks.leaving_a_process("left", crate::IN_OWN_SESSION),
    )
    .await;

    world.poll().await;

    assert!(marks.was_running("left"), "running once it was left");
    assert!(!marks.is_running("left"));
}

#[test_log::test(tokio::test)]
async fn a_build_is_given_a_mark_that_a_restart_does_not_take_for_a_change() {
    let marks = Marks::new();
    let mut world = World::new(crate::WRAPPER).await;
    let command = format!(
        "{}; printf '%s' \"${}\" > '{}'",
        marks.installing("v1"),
        linewright_core::contain::MARK_VARIABLE,
        marks.path("mark").display()
    );
    set_up_with(&world, &command).await;
    world.poll().await;

    world.restart(|_| {}).await;
    world.poll().await;

    assert_ne!(std::fs::read_to_string(marks.path("mark")).unwrap(), "");
    assert_eq!(marks.builds(), 1);
}

#[test_log::test(tokio::test)]
async fn a_build_is_given_the_session_token_and_none_of_a_harnesss_variables() {
    let marks = Marks::new();
    let mut world = World::with(crate::WRAPPER, |config| {
        config.environments = config
            .work
            .layers()
            .environments(
                &OperatorEnv::default(),
                [
                    ("CLAUDE_SCRIPTED_MODE".into(), "fast".into()),
                    ("ANTHROPIC_API_KEY".into(), "sk-1".into()),
                ],
                &[],
            )
            .environments;
    })
    .await;
    let command = format!(
        "{}; echo \"$GH_TOKEN ${{CLAUDE_SCRIPTED_MODE-none}} ${{ANTHROPIC_API_KEY-none}}\" \
         >> node_modules/x",
        marks.installing("v1")
    );
    set_up_with(&world, &command).await;

    world.poll().await;

    assert_eq!(
        installed_in(&world).await,
        Some("v1\nsession-token none none\n".to_string())
    );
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
    let mut world = World::with(crate::WRAPPER, |config| {
        config.secrets = secrets_of(&[("REGISTRY_TOKEN", secret)]);
        let operator_env = OperatorEnv::new(
            PassEnv::default(),
            SetEnv::new(
                [("REGISTRY_TOKEN".to_string(), secret.to_string())],
                &programs(),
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
    let state = linewright_db::testing::BackDoor::open(&world.dir.path().join("work"))
        .await
        .unwrap()
        .environment_rows()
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
async fn a_build_in_progress_is_abandoned_when_serve_exits() {
    let marks = Marks::new();
    let world = World::new(crate::WRAPPER).await;
    let mut started = Bell::new(marks.path("started"));
    let never = Turnstile::new(marks.path("never"));
    set_up_with(
        &world,
        &format!("{}; {}", started.shell_ring(), never.shell_wait()),
    )
    .await;
    let work = world.dir.path().join("work");
    let winding_up = world.winding_up.clone();
    let serving = Serving::start(world.factory, Duration::from_hours(1), Pending::default());
    started.rung().await;

    serving.stop().await;
    winding_up.wait().await;

    let builds = std::fs::read_dir(work.join("environment/builds"))
        .map(std::iter::Iterator::count)
        .unwrap_or(0);
    assert_eq!(builds, 0, "the abandoned build is removed");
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
