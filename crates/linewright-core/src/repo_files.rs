//! Linewright's files in the repository: its settings for the work, read
//! from the default branch.

use std::collections::BTreeMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::store::{Blob, Store};
use crate::work_settings::RepoSettings;

/// The path of `under` in the directory of Linewright's files, as a literal.
macro_rules! linewright_path {
    ($under:literal) => {
        concat!(".linewright", $under)
    };
}

/// The directory of Linewright's files.
const DIR: &str = linewright_path!("");

/// The repository's file.
pub const CONFIG: &str = linewright_path!("/config.yaml");

/// A file of the repository's Linewright cannot use, and why.
#[derive(
    Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
pub struct FileError {
    /// Its path in the repository.
    pub path: String,
    pub error: String,
}

/// What the repository's files give Linewright, from one read of them.
#[derive(Clone, Debug, Default)]
pub struct RepoLayer {
    pub settings: RepoSettings,
    /// The files Linewright cannot use, by path.
    pub unusable: Vec<FileError>,
}

/// Whether `path` is hidden: a name on it starts with `.`.
fn is_hidden(path: &str) -> bool {
    path.split('/').any(|name| name.starts_with('.'))
}

impl RepoLayer {
    /// Linewright's files as they are now on `branch`: every file under
    /// `.linewright/`, hidden ones aside.
    pub async fn read(store: &dyn Store, branch: &str) -> Result<RepoLayer> {
        let listed = store.list_files(branch, DIR).await?;
        let files = store.read_files(branch, &RepoLayer::paths(listed)).await?;
        Ok(RepoLayer::parse(files))
    }

    /// The path in the repository of each file among `listed`, the files
    /// under `.linewright/` by their paths under it.
    fn paths(listed: Vec<String>) -> Vec<String> {
        listed
            .into_iter()
            .filter(|path| !is_hidden(path))
            .map(|path| format!("{DIR}/{path}"))
            .collect()
    }

    /// What the repository's `files`, by their paths in the repository,
    /// give: the settings of `config.yaml`, and each file that cannot be
    /// used, a file that is not one of Linewright's among them.
    pub fn parse(files: BTreeMap<String, Blob>) -> RepoLayer {
        let mut unusable = Vec::new();
        let mut settings = RepoSettings::default();
        for (path, blob) in files {
            if path == CONFIG {
                let parsed = blob
                    .text()
                    .map_err(|error| vec![error.to_string()])
                    .and_then(|text| RepoSettings::parse(&text));
                match parsed {
                    Ok(parsed) => settings = parsed,
                    Err(errors) => unusable.extend(errors.into_iter().map(|error| FileError {
                        path: path.clone(),
                        error,
                    })),
                }
            } else {
                unusable.push(FileError {
                    path,
                    error: NOT_LINEWRIGHTS.into(),
                });
            }
        }
        unusable.sort_by(|a, b| a.path.cmp(&b.path));
        RepoLayer { settings, unusable }
    }
}

const NOT_LINEWRIGHTS: &str = "not one of Linewright's files";
