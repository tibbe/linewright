//! What a trial changes: settings of the sessions of its run, over every
//! other layer.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::config;
use crate::repo_files::FileError;
use crate::store::Blob;
use crate::work_settings::Partial;

use super::write_whole;

/// The configuration's settings file, by its path in CONFIG.
const SETTINGS: &str = "config.yaml";

/// A trial's configuration, each of whose files Linewright can use.
#[derive(Debug)]
pub struct Configuration {
    settings: Partial,
    /// Each file read, as it was read, by its path under CONFIG.
    files: BTreeMap<String, Vec<u8>>,
}

/// Why a configuration cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigurationRefusal {
    #[error("the configuration {} cannot be used: {error:#}", dir.display())]
    Unreadable { dir: PathBuf, error: anyhow::Error },
    /// Each file with an error, by its path under CONFIG.
    #[error("the configuration {} cannot be used:{}", dir.display(), listed(errors))]
    Errors {
        dir: PathBuf,
        errors: Vec<FileError>,
    },
}

/// `errors`, each on a line of its own.
fn listed(errors: &[FileError]) -> String {
    errors
        .iter()
        .map(|file| format!("\n- {}: {}", file.path, file.error))
        .collect()
}

const NOT_HELD: &str = "not a file a configuration may hold: it holds `config.yaml`";

/// The path under `dir` of every file in it and its subdirectories, in
/// order, with `/` between the parts, leaving out hidden entries and what
/// is under them.
fn files_under(dir: &Path) -> Result<Vec<String>> {
    let mut files = Vec::new();
    let mut dirs = vec![(dir.to_path_buf(), String::new())];
    while let Some((at, prefix)) = dirs.pop() {
        let entries = std::fs::read_dir(&at)
            .with_context(|| format!("reading the configuration {}", at.display()))?;
        for entry in entries {
            let entry =
                entry.with_context(|| format!("reading the configuration {}", at.display()))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = format!("{prefix}{name}");
            if entry.path().is_dir() {
                dirs.push((entry.path(), format!("{path}/")));
            } else {
                files.push(path);
            }
        }
    }
    files.sort();
    Ok(files)
}

impl Configuration {
    /// The configuration in the directory `dir`, hidden entries aside: its
    /// `config.yaml`.
    ///
    /// # Errors
    ///
    /// When `dir` cannot be read, and, naming each, when a file cannot be
    /// read or [`Configuration::parse`] refuses it.
    pub fn read(dir: &Path) -> Result<Configuration, ConfigurationRefusal> {
        let unreadable = |error| ConfigurationRefusal::Unreadable {
            dir: dir.to_path_buf(),
            error,
        };
        let metadata = std::fs::metadata(dir)
            .with_context(|| format!("reading {}", dir.display()))
            .map_err(unreadable)?;
        if !metadata.is_dir() {
            return Err(unreadable(anyhow::anyhow!("it is not a directory")));
        }
        let paths = files_under(dir).map_err(unreadable)?;
        let mut files = BTreeMap::new();
        let mut unread = Vec::new();
        for path in paths {
            match std::fs::read(dir.join(&path)) {
                Ok(bytes) => {
                    files.insert(path, bytes);
                }
                Err(e) => unread.push(FileError {
                    path,
                    error: format!("it cannot be read: {e}"),
                }),
            }
        }
        match Configuration::parse(files) {
            Ok(configuration) if unread.is_empty() => Ok(configuration),
            parsed => {
                let mut errors = unread;
                errors.extend(parsed.err().into_iter().flatten());
                errors.sort();
                Err(ConfigurationRefusal::Errors {
                    dir: dir.to_path_buf(),
                    errors,
                })
            }
        }
    }

    /// The configuration of `files`, by their paths under CONFIG.
    ///
    /// # Errors
    ///
    /// Each file with an error, in order: a `config.yaml` that does not
    /// parse or holds a key other than `model`, `effort` and
    /// `session-timeout`, and any other file.
    pub fn parse(files: BTreeMap<String, Vec<u8>>) -> Result<Configuration, Vec<FileError>> {
        let mut errors = Vec::new();
        let mut refuse = |path: &str, error: String| {
            errors.push(FileError {
                path: path.to_string(),
                error,
            });
        };
        let mut settings = Partial::default();
        for (path, bytes) in &files {
            if path == SETTINGS {
                let parsed = Blob::from_bytes(bytes.clone())
                    .text()
                    .map_err(str::to_string)
                    .and_then(|text| {
                        config::configuration_settings(&text).map_err(|e| format!("{e:#}"))
                    });
                match parsed {
                    Ok(parsed) => settings = parsed,
                    Err(error) => refuse(path, error),
                }
            } else {
                refuse(path, NOT_HELD.into());
            }
        }
        if !errors.is_empty() {
            errors.sort();
            return Err(errors);
        }
        Ok(Configuration { settings, files })
    }

    /// The settings of its sessions it sets.
    pub fn settings(&self) -> &Partial {
        &self.settings
    }

    /// Writes a copy of the configuration into `dir`, each file as it was
    /// read at its path under CONFIG, so that a reader sees each file
    /// whole or not at all.
    ///
    /// # Errors
    ///
    /// When a file cannot be written.
    pub fn keep(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        for (path, bytes) in &self.files {
            let file = dir.join(path);
            let parent = file.parent().expect("a file sits in a directory");
            let name = file
                .file_name()
                .expect("a file has a name")
                .to_string_lossy();
            std::fs::create_dir_all(parent)
                .with_context(|| format!("making {}", parent.display()))?;
            write_whole(&file, &parent.join(format!(".{name}")), bytes)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test_log::test]
    fn a_file_other_than_config_yaml_is_not_held() {
        for path in ["briefs/prompts/implement.md", "pipeline.yaml", "../escaped"] {
            let files = BTreeMap::from([(path.to_string(), b"text".to_vec())]);

            let errors = Configuration::parse(files).unwrap_err();

            assert_eq!(
                errors,
                [FileError {
                    path: path.to_string(),
                    error: NOT_HELD.to_string(),
                }],
                "{path}"
            );
        }
    }
}
