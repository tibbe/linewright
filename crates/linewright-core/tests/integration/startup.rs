use linewright_core::domain::MergeMethod;
use linewright_core::testing::*;

#[test_log::test(tokio::test)]
async fn a_merge_method_the_repository_does_not_allow_stops_startup_naming_those_it_does() {
    let linear_history = Repository {
        linear_history: true,
        ..Repository::allowing([MergeMethod::Merge, MergeMethod::Squash])
    };
    let started = World::start(linear_history, |config| {
        config.merge_method = Some(MergeMethod::Merge);
    })
    .await;

    let error = format!("{:#}", started.err().expect("startup went ahead"));
    assert!(error.contains("only `squash`"), "{error}");
}

#[test_log::test(tokio::test)]
async fn the_merge_method_in_effect_is_logged() {
    let (log, _guard) = Log::capture();
    World::start(Repository::default(), |_| {}).await.unwrap();

    let started: Vec<String> = log
        .lines("INFO")
        .into_iter()
        .filter(|line| line.contains("started"))
        .collect();
    assert_eq!(started.len(), 1, "{started:?}");
    assert!(started[0].contains("merge_method=merge"), "{}", started[0]);
}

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
