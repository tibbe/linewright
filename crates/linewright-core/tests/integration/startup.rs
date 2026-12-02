use linewright_core::testing::*;

#[test_log::test(tokio::test)]
async fn startup_creates_and_describes_no_label() {
    let repository = Repository {
        labels: vec![linewright_core::domain::label::Label {
            name: "linewright:stalled",
            description: "As a person left it",
        }],
        ..Repository::default()
    };

    let world = World::start(repository, |_| {}).await.unwrap();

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

/// `serve` polls, but starts no run and writes nothing to the repository,
/// whatever its issues ask for.
#[test_log::test(tokio::test)]
async fn a_poll_of_labeled_and_assigned_issues_starts_no_run_and_writes_nothing() {
    let mut world = World::new().await;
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
