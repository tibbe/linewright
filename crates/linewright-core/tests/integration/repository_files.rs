//! Linewright's files in the repository, as each poll reads them from the
//! default branch.

use linewright_core::repo_files::FileError;
use linewright_core::testing::*;

const CONFIG: &str = ".linewright/config.yaml";

async fn commit_on(world: &World, branch: &str, files: &[(&str, &str)]) {
    world
        .store
        .commit("maintainer", branch, files, "Tell Linewright")
        .await
        .unwrap();
}

/// The files of the repository's that `serve`'s view holds it cannot use.
async fn unusable(world: World) -> Vec<FileError> {
    view_served(world).await.unusable
}

#[test_log::test(tokio::test)]
async fn a_repository_whose_files_linewright_can_use_shows_none_it_cannot() {
    let world = World::new().await;
    commit_on(&world, "main", &[(CONFIG, "effort: high\n")]).await;

    assert_eq!(unusable(world).await, []);
}

#[test_log::test(tokio::test)]
async fn a_config_with_a_key_of_the_operators_cannot_be_used_and_says_why() {
    let world = World::new().await;
    commit_on(&world, "main", &[(CONFIG, "max-runs: 9\n")]).await;

    let unusable = unusable(world).await;

    let [file] = unusable.as_slice() else {
        panic!("one file: {unusable:?}");
    };
    assert_eq!(file.path, CONFIG);
    assert!(file.error.contains("`max-runs`"), "{}", file.error);
    assert!(file.error.contains("operator's"), "{}", file.error);
}

/// A file under `.linewright/briefs/` or `.linewright/automations/` is not
/// one of Linewright's files.
#[test_log::test(tokio::test)]
async fn a_brief_or_an_automation_file_is_no_file_of_linewrights() {
    let world = World::new().await;
    commit_on(
        &world,
        "main",
        &[
            (".linewright/briefs/prompts/triage.md", "Triage.\n"),
            (".linewright/automations/hourly.md", "Look around.\n"),
            (".linewright/.hidden", "Mine.\n"),
        ],
    )
    .await;

    let unusable = unusable(world).await;

    assert_eq!(
        unusable,
        [
            FileError {
                path: ".linewright/automations/hourly.md".into(),
                error: "not one of Linewright's files".into(),
            },
            FileError {
                path: ".linewright/briefs/prompts/triage.md".into(),
                error: "not one of Linewright's files".into(),
            },
        ]
    );
}

#[test_log::test(tokio::test)]
async fn a_file_on_another_branch_is_not_read() {
    let world = World::new().await;
    commit_on(&world, "elsewhere", &[(CONFIG, "max-runs: 9\n")]).await;

    assert_eq!(unusable(world).await, []);
}
