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

/// A file under `.linewright/` that the pipeline does not name, such as an
/// earlier release's brief or automation, is a problem of the files.
#[test_log::test(tokio::test)]
async fn a_file_that_the_pipeline_does_not_name_is_a_problem_but_a_hidden_one_is_not() {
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

    let named = "is no file that Linewright uses: the pipeline does not name it";
    assert_eq!(
        unusable,
        [
            FileError {
                path: ".linewright/automations/hourly.md".into(),
                error: named.into(),
            },
            FileError {
                path: ".linewright/briefs/prompts/triage.md".into(),
                error: named.into(),
            },
        ]
    );
}

#[test_log::test(tokio::test)]
async fn a_repository_without_a_pipeline_file_names_it() {
    let world = World::with_repository(
        Repository {
            pipeline: None,
            ..Repository::default()
        },
        |_| {},
    )
    .await;

    assert_eq!(
        unusable(world).await,
        [FileError {
            path: ".linewright/pipeline.yaml".into(),
            error: "the file is not there".into(),
        }]
    );
}

#[test_log::test(tokio::test)]
async fn a_file_on_another_branch_is_not_read() {
    let world = World::new().await;
    commit_on(&world, "elsewhere", &[(CONFIG, "max-runs: 9\n")]).await;

    assert_eq!(unusable(world).await, []);
}
