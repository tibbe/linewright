//! Linewright's files in the repository, as each poll reads them from the
//! default branch.

use linewright_core::pipeline::FilesRead;
use linewright_core::repo_files::{FileError, RepoLayer};
use linewright_shell::testing::*;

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
async fn a_config_with_a_key_of_the_operators_cannot_be_used_and_says_why() {
    let world = World::new(crate::WRAPPER).await;
    commit_on(&world, "main", &[(CONFIG, "max-runs: 9\n")]).await;

    let unusable = unusable(world).await;

    let [file] = unusable.as_slice() else {
        panic!("one file: {unusable:?}");
    };
    assert_eq!(file.path, CONFIG);
    assert!(file.error.contains("`max-runs`"), "{}", file.error);
    assert!(file.error.contains("operator's"), "{}", file.error);
}

#[test_log::test(tokio::test)]
async fn a_file_on_another_branch_is_not_read() {
    let world = World::new(crate::WRAPPER).await;
    commit_on(&world, "elsewhere", &[(CONFIG, "max-runs: 9\n")]).await;

    assert_eq!(unusable(world).await, []);
}

#[test_log::test]
fn the_settings_of_kept_files_are_those_of_their_config_yaml_or_its_problems() {
    let kept = |config: &[u8]| FilesRead::new([("config.yaml".to_owned(), config.to_vec())]);

    let none = RepoLayer::settings_of(&FilesRead::new([]));
    let usable = RepoLayer::settings_of(&kept(b"model: claude/opus\n"));
    let unusable = RepoLayer::settings_of(&kept(b"model: opus\n"));

    assert!(none.is_ok() && usable.is_ok(), "{none:?} {usable:?}");
    let problems = unusable.expect_err("`model: opus` names no harness");
    assert!(
        !problems.is_empty() && problems.iter().all(|file| file.path == CONFIG),
        "{problems:?}"
    );
}
