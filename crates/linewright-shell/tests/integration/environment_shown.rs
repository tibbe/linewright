//! Showing and rebuilding the environment: `environment`, `environment
//! rebuild`, `status` and the server page.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use linewright_core::clock::Clock as _;
use linewright_core::redaction::Redaction;
use linewright_core::work_settings::{SetupCommand, SetupSettings};
use linewright_db::database::{Database, UpgradeSettings};
use linewright_shell::environment::{
    BuildEnded, Builder, Environment, RebuildTaken, SetupRead, Tallied,
};
use linewright_shell::testing::*;

/// The environment of `world`'s repository, kept in the work directory
/// `dir`, as `serve` drives it.
async fn environment_of(world: &World, dir: &Path) -> Environment {
    let builder = Builder {
        store: world.store.clone(),
        github_token: "session-token".into(),
        bash: bash(crate::WRAPPER),
        clock: world.clock.clone(),
        redaction: Redaction::default(),
        given: Arc::default(),
        default_branch: "main".into(),
        winding_up: linewright_core::winding_up::WindingUp::new(world.clock.clone()),
        database: Database::upgrade(dir, &UpgradeSettings::for_tests())
            .await
            .unwrap_or_else(|e| panic!("opening the database failed: {e:#}")),
    };
    Environment::open(linewright_shell::environment::dir(dir), builder)
        .await
        .unwrap_or_else(|e| panic!("opening the environment failed: {e:#}"))
}

fn setting_up(command: &str) -> SetupRead {
    SetupRead::Given(Some(SetupSettings {
        command: SetupCommand::new(command.into()).unwrap(),
        max_age: Duration::from_hours(24),
        timeout: Duration::from_mins(60),
    }))
}

#[test_log::test(tokio::test)]
async fn a_rebuild_starts_now_or_after_the_build_in_progress_and_a_drain_refuses_it_and_ends_one_queued()
 {
    let world = World::new(crate::WRAPPER).await;
    let dir = tempfile::tempdir().unwrap();
    let mut environment = environment_of(&world, dir.path()).await;
    environment
        .poll(setting_up("true"), world.clock.now())
        .await;
    environment.settle().await;

    let started = environment.rebuild();
    let queued = environment.rebuild();
    environment.drain();
    let refused = environment.rebuild();
    environment.settle().await;

    assert_eq!(
        (started.build(), queued.build()),
        (Ok(tallied(2)), Ok(tallied(3)))
    );
    assert_eq!(
        [started, queued, refused.clone()],
        [
            RebuildTaken::Started { build: tallied(2) },
            RebuildTaken::Queued { build: tallied(3) },
            RebuildTaken::Refused {
                reason: "`serve` is draining, and a drain starts no build".into()
            },
        ]
    );
    assert_eq!(
        refused.build(),
        Err("`serve` is draining, and a drain starts no build".into())
    );
    assert_eq!(
        environment.tally().ended.get(&tallied(3)),
        Some(&BuildEnded::NotStarted {
            reason: "a drain started no more builds".into()
        })
    );
}

#[test_log::test(tokio::test)]
async fn a_config_file_linewright_cannot_use_goes_on_with_the_last_setup_command_and_from_the_start_there_is_none()
 {
    let world = World::new(crate::WRAPPER).await;
    let dir = tempfile::tempdir().unwrap();
    let mut environment = environment_of(&world, dir.path()).await;

    environment
        .poll(SetupRead::Given(None), world.clock.now())
        .await;
    let none = environment.rebuild();
    environment
        .poll(setting_up("true"), world.clock.now())
        .await;
    environment.settle().await;
    environment
        .poll(SetupRead::Unusable, world.clock.now())
        .await;
    let started = environment.rebuild();
    let other_dir = tempfile::tempdir().unwrap();
    let mut unusable_from_the_start = environment_of(&world, other_dir.path()).await;
    unusable_from_the_start
        .poll(SetupRead::Unusable, world.clock.now())
        .await;
    let refused_from_the_start = unusable_from_the_start.rebuild();
    environment.settle().await;

    assert_eq!(
        [none, started, refused_from_the_start],
        [
            RebuildTaken::NoSetupCommand,
            RebuildTaken::Started { build: tallied(2) },
            RebuildTaken::NoSetupCommand,
        ]
    );
}

#[test_log::test(tokio::test)]
async fn without_a_setup_command_a_rebuild_under_a_drain_says_there_is_none() {
    let world = World::new(crate::WRAPPER).await;
    let dir = tempfile::tempdir().unwrap();
    let mut environment = environment_of(&world, dir.path()).await;
    environment
        .poll(SetupRead::Given(None), world.clock.now())
        .await;
    environment.drain();

    let refused = environment.rebuild();

    assert_eq!(refused, RebuildTaken::NoSetupCommand);
    assert_eq!(
        refused.build(),
        Err("there is no setup command: set `setup.command` to build the environment".into())
    );
}

/// The `n`th build since the environment was opened.
fn tallied(n: u64) -> Tallied {
    serde_json::from_value(serde_json::json!(n)).unwrap()
}
