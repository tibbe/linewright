use linewright_core::testing::*;
use linewright_db::testing::*;
use linewright_shell::testing::*;

#[test_log::test(tokio::test)]
async fn startup_creates_and_describes_no_label() {
    let repository = Repository {
        labels: vec![linewright_core::domain::label::Label {
            name: "linewright:stalled",
            description: "As a person left it",
        }],
        ..Repository::default()
    };

    let world = World::start(crate::WRAPPER, repository, |_| {})
        .await
        .unwrap();

    for name in ["needs-triage", "ready-for-agent", "linewright:designed"] {
        assert!(!world.store.has_label(name), "{name}");
    }
    assert_eq!(
        world
            .store
            .label_description("linewright:stalled")
            .as_deref(),
        Some("As a person left it")
    );
}

#[test_log::test(tokio::test)]
async fn an_upgrade_with_the_shell_remover_deletes_a_read_only_directory() {
    use std::os::unix::fs::PermissionsExt as _;

    if rustix::process::geteuid().is_root() {
        return;
    }
    let work_dir = tempfile::tempdir().unwrap();
    let settings = linewright_db::database::UpgradeSettings::for_tests()
        .with_remover(linewright_shell::tree::remove);
    drop(
        linewright_db::database::Database::upgrade(work_dir.path(), &settings)
            .await
            .unwrap(),
    );
    let locked = work_dir.path().join("sessions/old-session");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("output.jsonl"), "{}\n").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let plan_dir = work_dir.path().join(".removing/1");
    std::fs::create_dir_all(&plan_dir).unwrap();
    std::fs::write(
        plan_dir.join("removal.json"),
        serde_json::json!({
            "counts": {},
            "runs": [],
            "paths": ["sessions/old-session"],
        })
        .to_string(),
    )
    .unwrap();

    drop(
        linewright_db::database::Database::upgrade(work_dir.path(), &settings)
            .await
            .unwrap(),
    );

    assert!(!locked.exists());
    assert!(!work_dir.path().join(".removing").exists());
}

/// `serve` polls, but starts no run and writes nothing to the repository,
/// whatever its issues ask for.
#[test_log::test(tokio::test)]
async fn a_poll_of_labeled_and_assigned_issues_starts_no_run_and_writes_nothing() {
    let mut world = World::new(crate::WRAPPER).await;
    world
        .store
        .open_issue("reporter", "Export fails", "It crashes.", &["needs-triage"]);
    let ready = world.store.open_issue(
        "maintainer",
        "Add gadgets",
        "Please.",
        &["ready-for-agent", "linewright:designed"],
    );
    world
        .store
        .assign_as("maintainer", ready, LINEWRIGHT)
        .unwrap();
    let before = format!("{:?}", world.store.issues());

    world.poll().await;
    world.poll().await;

    assert_eq!(format!("{:?}", world.store.issues()), before);
    assert_eq!(world.store.pulls(), []);
    assert!(!world.store.has_label("needs-info"));
    let runs = runs_in(&world.work_dir).await.read().await.unwrap();
    assert!(runs.is_empty(), "{runs:?}");
    assert_eq!(world.harness.scorer_prompts().len(), 0);
}
