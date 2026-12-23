//! What a trial changes: files of the repository's `.linewright/`, and
//! settings of the sessions of its run, over every other layer.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use anyhow::{Context, Result};

use crate::config;
use linewright_core::pipeline::{self, CONFIG_FILE, FilesRead, Problem};
use linewright_core::repo_files::FileError;
use linewright_core::store::Blob;
use linewright_core::work_settings::Partial;

use super::write_whole;

/// A trial's configuration: its settings, each of which Linewright can
/// use, and its files of `.linewright/`, by their paths under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Configuration {
    settings: Partial,
    /// Each file, as it was given, by its path under CONFIG: `config.yaml`
    /// among them where it has one.
    files: BTreeMap<String, Vec<u8>>,
}

/// Why a configuration cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigurationRefusal {
    #[error("{error:#}")]
    Unreadable { error: anyhow::Error },
    /// Each file with an error, by its path in the configuration.
    #[error("{}", self.joined("; "))]
    Errors { errors: Vec<FileError> },
}

impl ConfigurationRefusal {
    /// Its errors, each as "FILE has an error: ERROR".
    pub fn errors(&self) -> Vec<String> {
        match self {
            ConfigurationRefusal::Unreadable { error } => vec![format!("{error:#}")],
            ConfigurationRefusal::Errors { errors } => errors
                .iter()
                .map(|file| format!("{} has an error: {}", file.path, file.error))
                .collect(),
        }
    }

    /// Its errors, as "FILE has an error: ERROR", joined by `between`.
    pub fn joined(&self, between: &str) -> String {
        self.errors().join(between)
    }
}

/// Why a path is no file that a configuration may hold.
const LEAVES: &str = "not a file a configuration may hold: its path leaves the configuration";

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

/// Whether `path` stays in the directory it is under: relative, and with
/// no part that leads out of it.
fn stays_in(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

impl Configuration {
    /// The configuration in the directory `dir`, hidden entries aside.
    ///
    /// # Errors
    ///
    /// When `dir` cannot be read, and, naming each, when a file cannot be
    /// read or [`Configuration::parse`] refuses it.
    pub fn read(dir: &Path) -> Result<Configuration, ConfigurationRefusal> {
        let unreadable = |error| ConfigurationRefusal::Unreadable { error };
        let metadata = std::fs::metadata(dir)
            .with_context(|| format!("reading {}", dir.display()))
            .map_err(unreadable)?;
        if !metadata.is_dir() {
            return Err(unreadable(anyhow::anyhow!(
                "{} is not a directory",
                dir.display()
            )));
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
                Err(ConfigurationRefusal::Errors { errors })
            }
        }
    }

    /// The configuration of `files`, by their paths under CONFIG.
    ///
    /// # Errors
    ///
    /// Each file with an error, in order: a path that leaves the
    /// configuration, and a `config.yaml` that does not parse or holds a key
    /// other than `model`, `effort` and `session-timeout`.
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
            if !stays_in(path) {
                refuse(path, LEAVES.into());
            } else if path == CONFIG_FILE {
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

    /// Its files of the pipeline: each but `config.yaml`, by its path under
    /// CONFIG.
    fn pipeline_files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.files
            .iter()
            .filter(|(path, _)| *path != CONFIG_FILE)
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
    }

    /// `read`, the repository's files, with its files of the pipeline in
    /// place of theirs.
    pub fn over(&self, read: &FilesRead) -> FilesRead {
        let mut files: BTreeMap<String, Vec<u8>> = read
            .iter()
            .map(|(path, bytes)| (path.to_string(), bytes.to_vec()))
            .collect();
        for (path, bytes) in self.pipeline_files() {
            files.insert(path.to_string(), bytes.to_vec());
        }
        FilesRead::new(files)
    }

    /// Checks the pipeline of its trial, `read` with its files in place of
    /// theirs, as `lw validate` does.
    ///
    /// # Errors
    ///
    /// Each problem of that pipeline, as an error of its file.
    pub fn check_over(&self, read: &FilesRead) -> Result<(), ConfigurationRefusal> {
        pipeline::check(&self.over(read), None)
            .map(drop)
            .map_err(|problems| ConfigurationRefusal::Errors {
                errors: problems.iter().map(error_of).collect(),
            })
    }

    /// Writes a copy of the configuration into `dir`, each file as it was
    /// read at its path under CONFIG, so that a reader sees each file
    /// whole or not at all.
    ///
    /// # Errors
    ///
    /// When a file cannot be written.
    pub fn keep(&self, dir: &Path) -> Result<()> {
        keep_files(
            dir,
            self.files
                .iter()
                .map(|(path, bytes)| (path.as_str(), bytes.as_slice())),
        )
    }
}

/// `problem`, of a trial's pipeline, as an error of its file.
fn error_of(problem: &Problem) -> FileError {
    FileError {
        path: problem.file.clone(),
        error: problem.text.clone(),
    }
}

/// Writes each of `files` into `dir`, at its path under it, so that a reader
/// sees each file whole or not at all.
///
/// # Errors
///
/// When a file cannot be written.
pub(crate) fn keep_files<'a>(
    dir: &Path,
    files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    for (path, bytes) in files {
        let file = dir.join(path);
        let parent = file.parent().context("a file sits in a directory")?;
        let name = file
            .file_name()
            .context("a file has a name")?
            .to_string_lossy();
        std::fs::create_dir_all(parent).with_context(|| format!("making {}", parent.display()))?;
        write_whole(&file, &parent.join(format!(".{name}")), bytes)?;
    }
    Ok(())
}

/// The files that [`keep_files`] kept in `dir`, hidden ones aside, by their
/// paths under it: `None` where there is no `dir`.
///
/// # Errors
///
/// When `dir` or a file in it cannot be read.
pub(crate) fn kept_files(dir: &Path) -> Result<Option<FilesRead>> {
    if !dir.is_dir() {
        return Ok(None);
    }
    let mut files = Vec::new();
    for path in files_under(dir)? {
        let bytes = std::fs::read(dir.join(&path)).with_context(|| format!("reading {path}"))?;
        files.push((path, bytes));
    }
    Ok(Some(FilesRead::new(files)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(path: &str, text: &str) -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([(path.to_string(), text.as_bytes().to_vec())])
    }

    #[test_log::test]
    fn a_path_that_leaves_the_configuration_is_not_held() {
        for path in ["../outside.md", "/etc/passwd", "prompts/../../x.md", ""] {
            let errors = Configuration::parse(one(path, "text")).unwrap_err();

            assert_eq!(
                errors,
                [FileError {
                    path: path.to_string(),
                    error: LEAVES.to_string(),
                }],
                "{path}"
            );
        }
    }

    #[test_log::test]
    fn a_pipeline_file_takes_the_place_of_the_repositorys() {
        let configuration =
            Configuration::parse(one("prompts/design.md", "Design it better.")).unwrap();
        let read = FilesRead::new([
            ("pipeline.yaml".to_string(), b"on: []".to_vec()),
            ("prompts/design.md".to_string(), b"Design it.".to_vec()),
        ]);

        let over = configuration.over(&read);

        assert_eq!(
            over.get("prompts/design.md"),
            Some(&b"Design it better."[..])
        );
        assert_eq!(over.get("pipeline.yaml"), Some(&b"on: []"[..]));
    }

    #[test_log::test]
    fn each_problem_of_the_trials_pipeline_is_an_error_of_its_file() {
        let configuration = Configuration::parse(one("extra.md", "Nothing names it.")).unwrap();
        let read = FilesRead::new([]);

        let refused = configuration.check_over(&read).unwrap_err();

        assert_eq!(
            refused.joined("; "),
            "pipeline.yaml has an error: the file is not there; \
             extra.md has an error: is not used by Linewright: the pipeline does not reference it"
        );
    }
}
