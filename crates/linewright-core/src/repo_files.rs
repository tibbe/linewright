//! Linewright's files in the repository: its settings for the work, read
//! from the default branch.

use std::collections::BTreeMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::pipeline::{CONFIG_FILE, FilesRead, Problem};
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
    /// `config.yaml`'s problems, where it cannot be used.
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
        Ok(RepoLayer::parse(read_blobs(store, branch).await?))
    }

    /// Linewright's files as they are now on `branch`, as [`RepoLayer::read`]
    /// gives them, and as a pipeline's check reads them.
    pub async fn read_with_files(
        store: &dyn Store,
        branch: &str,
    ) -> Result<(RepoLayer, FilesRead)> {
        let blobs = read_blobs(store, branch).await?;
        let read = FilesRead::new(blobs.iter().filter_map(|(path, blob)| {
            let under = path.strip_prefix(DIR)?.strip_prefix('/')?;
            let bytes = match blob {
                Blob::Text(text) => text.clone().into_bytes(),
                Blob::Binary | Blob::TooLarge => Vec::new(),
            };
            Some((under.to_string(), bytes))
        }));
        Ok((RepoLayer::parse(blobs), read))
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
    /// give: the settings of `config.yaml`, and its problems where it cannot
    /// be used.
    pub fn parse(mut files: BTreeMap<String, Blob>) -> RepoLayer {
        let mut unusable = Vec::new();
        let mut settings = RepoSettings::default();
        if let Some(blob) = files.remove(CONFIG) {
            let parsed = blob
                .text()
                .map_err(|error| vec![error.to_string()])
                .and_then(|text| RepoSettings::parse(&text));
            match parsed {
                Ok(parsed) => settings = parsed,
                Err(errors) => unusable.extend(errors.into_iter().map(|error| FileError {
                    path: CONFIG.to_string(),
                    error,
                })),
            }
        }
        RepoLayer { settings, unusable }
    }

    /// The settings of the `config.yaml` of `read`, Linewright's files by
    /// their paths under `.linewright/`, its bytes read as UTF-8 with any
    /// that are not replaced; none set where it has none.
    ///
    /// # Errors
    ///
    /// Each problem of `config.yaml`, where it cannot be used.
    pub fn settings_of(read: &FilesRead) -> Result<RepoSettings, Vec<FileError>> {
        let config = read.get(CONFIG_FILE).map(|bytes| {
            let text = String::from_utf8_lossy(bytes).into_owned();
            (CONFIG.to_string(), Blob::Text(text))
        });
        let layer = RepoLayer::parse(config.into_iter().collect());
        if layer.unusable.is_empty() {
            Ok(layer.settings)
        } else {
            Err(layer.unusable)
        }
    }
}

/// Every file under `.linewright/` on `branch`, hidden ones aside, by its
/// path in the repository.
async fn read_blobs(store: &dyn Store, branch: &str) -> Result<BTreeMap<String, Blob>> {
    let listed = store.list_files(branch, DIR).await?;
    store.read_files(branch, &RepoLayer::paths(listed)).await
}

/// `problem`, of a pipeline's files, as a file of the repository's that
/// Linewright cannot use.
pub fn unusable(problem: &Problem) -> FileError {
    FileError {
        path: format!("{DIR}/{}", problem.file),
        error: problem.text.clone(),
    }
}
