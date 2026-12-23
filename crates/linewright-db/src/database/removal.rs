//! The records that a migration removed ([`super::Migration::Removes`]), and
//! the files of the work directory that belong to them, which are removed
//! only once the schema change that removed the records is committed.
//!
//! Before the commit, the change writes what each step removed as a plan
//! for its version, `V/` under [`REMOVING`]. A plan whose version is at most
//! the database's is committed, and is carried out; one above it was rolled
//! back, and is discarded before the change is tried again.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use super::OpenError;
use super::moves::{exists, rename, sync_dir, sync_dirs, work_dir_path};
use linewright_core::domain::Number;

/// The directory, under the work directory, that holds the plan of each
/// migration's removal, `V/` for the migration to version V, until it is
/// carried out.
const REMOVING: &str = ".removing";

/// The file, in a migration's directory in [`REMOVING`], of its removal.
const PLAN: &str = "removal.json";

/// What a migration removed: how many records of each kind, the runs that
/// are named as they go, the runs that it ended, and the paths of the work
/// directory that belong to the removed records.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Removal {
    counts: BTreeMap<RecordKind, u64>,
    runs: Vec<RemovedRun>,
    #[serde(default)]
    ended: Vec<EndedRun>,
    paths: Vec<WorkDirPath>,
}

impl Removal {
    /// Counts `count` more records of `kind` as removed.
    pub fn removed(&mut self, kind: RecordKind, count: u64) {
        if count > 0 {
            *self.counts.entry(kind).or_default() += count;
        }
    }

    /// Names `run` as removed.
    pub fn run(&mut self, run: RemovedRun) {
        self.runs.push(run);
    }

    /// Names `run` as ended.
    pub fn ended(&mut self, run: EndedRun) {
        self.ended.push(run);
    }

    /// Removes `path`, and what is under it, once the migration is
    /// committed.
    pub fn path(&mut self, path: WorkDirPath) {
        self.paths.push(path);
    }

    fn is_empty(&self) -> bool {
        self.counts.is_empty()
            && self.runs.is_empty()
            && self.ended.is_empty()
            && self.paths.is_empty()
    }

    fn log(&self) {
        for (kind, &count) in &self.counts {
            let kind = kind.name(count);
            tracing::warn!(
                count,
                "the upgrade removed {count} {kind}, as this release cannot make them whole"
            );
        }
        for RemovedRun { run, item, ended } in &self.runs {
            tracing::warn!(
                run,
                item = item.0,
                "the upgrade removed run {run} of {item}, which {ended}"
            );
        }
        for EndedRun { run, item, end } in &self.ended {
            match item {
                Some(item) => tracing::warn!(
                    run,
                    item = item.0,
                    "the upgrade {end} run {run} of {item}, as its pipeline has a wait"
                ),
                None => tracing::warn!(
                    run,
                    "the upgrade {end} run {run}, as its pipeline has a wait"
                ),
            }
        }
    }
}

/// A kind of record that a migration can remove.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RecordKind {
    Run,
    Benchmark,
    Task,
    TaskCopy,
    BenchmarkRun,
    Trial,
    Bookkeeping,
}

impl RecordKind {
    /// What `count` records of the kind are called.
    fn name(self, count: u64) -> &'static str {
        let (one, many) = match self {
            RecordKind::Run => ("run", "runs"),
            RecordKind::Benchmark => ("benchmark", "benchmarks"),
            RecordKind::Task => ("task", "tasks"),
            RecordKind::TaskCopy => (
                "copy of a task that a benchmark run kept",
                "copies of tasks that benchmark runs kept",
            ),
            RecordKind::BenchmarkRun => ("benchmark run", "benchmark runs"),
            RecordKind::Trial => ("trial", "trials"),
            RecordKind::Bookkeeping => ("row of bookkeeping", "rows of bookkeeping"),
        };
        if count == 1 { one } else { many }
    }
}

/// A removed run that is named as it goes: one of an item that waited or
/// had failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RemovedRun {
    pub run: u64,
    pub item: Number,
    pub ended: RemovedEnd,
}

/// How a [`RemovedRun`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RemovedEnd {
    Waited,
    Failed,
}

impl fmt::Display for RemovedEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RemovedEnd::Waited => "waited",
            RemovedEnd::Failed => "had failed",
        })
    }
}

/// A run that a migration ended, as this release cannot go on with it,
/// with its item, if it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct EndedRun {
    pub run: u64,
    pub item: Option<Number>,
    pub end: RunEnd,
}

/// How a migration ended an [`EndedRun`]: one in flight is cancelled, and
/// one that had failed is discarded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum RunEnd {
    Cancelled,
    Discarded,
}

impl fmt::Display for RunEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RunEnd::Cancelled => "cancelled",
            RunEnd::Discarded => "discarded",
        })
    }
}

/// A path of plain names under the work directory, in a directory of it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "PathBuf", into = "PathBuf")]
pub(crate) struct WorkDirPath(PathBuf);

impl WorkDirPath {
    /// The path `path` gives.
    ///
    /// # Errors
    ///
    /// When it is not a path of plain names under the work directory, in a
    /// directory of it.
    pub fn of(path: impl Into<PathBuf>) -> anyhow::Result<WorkDirPath> {
        work_dir_path(path.into()).map(WorkDirPath)
    }
}

impl TryFrom<PathBuf> for WorkDirPath {
    type Error = anyhow::Error;

    fn try_from(path: PathBuf) -> anyhow::Result<WorkDirPath> {
        WorkDirPath::of(path)
    }
}

impl From<WorkDirPath> for PathBuf {
    fn from(path: WorkDirPath) -> PathBuf {
        path.0
    }
}

/// Writes `removal`, the removal of the migration to `version`, as its plan
/// in `work_dir`, on disk, all of it or none. An empty removal writes none.
pub(super) fn plan(work_dir: &Path, version: u32, removal: &Removal) -> anyhow::Result<()> {
    if removal.is_empty() {
        return Ok(());
    }
    let removing = work_dir.join(REMOVING);
    let dir = removing.join(version.to_string());
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    let planning = dir.join(format!("{PLAN}.new"));
    let file = File::create(&planning)
        .and_then(|mut file| {
            serde_json::to_writer(&mut file, removal)?;
            Ok(file)
        })
        .with_context(|| format!("writing {}", planning.display()))?;
    file.sync_all()
        .with_context(|| format!("writing {}", planning.display()))?;
    rename(&planning, &dir.join(PLAN))?;
    sync_dir(&dir)?;
    sync_dir(&removing)?;
    sync_dir(work_dir)
}

/// Removes from `work_dir` the plans of the migrations after `version`,
/// which were rolled back.
pub(super) fn discard_rolled_back(work_dir: &Path, version: u32) -> anyhow::Result<()> {
    for (of, dir) in plans(work_dir)? {
        if of > version {
            std::fs::remove_dir_all(&dir)
                .with_context(|| format!("removing {}, a plan rolled back", dir.display()))?;
        }
    }
    Ok(())
}

/// Function used to remove a work-directory path (a directory tree, file, or
/// symlink) when carrying out a committed migration removal.
pub(super) type RemoveTree = fn(&Path) -> anyhow::Result<()>;

/// Removes `path` with `std::fs` when no custom tree remover is provided.
pub(super) fn remove_fallback(path: &Path) -> anyhow::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path)?,
        Ok(_) => std::fs::remove_file(path)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

/// Carries out the plans in `work_dir` of the migrations up to `version`,
/// which are committed, in order: removes their paths with `remover`, logs
/// what they removed, and removes them. A path that is gone already is
/// removed. Each plan is removed only once its paths are, so that what is left
/// of it is carried out the next time.
///
/// # Errors
///
/// [`OpenError::Unremoved`] where a path cannot be removed.
pub(super) fn carry_out(
    work_dir: &Path,
    version: u32,
    remover: RemoveTree,
) -> Result<(), OpenError> {
    for (_, dir) in plans(work_dir)?
        .into_iter()
        .filter(|(of, _)| *of <= version)
    {
        let plan = dir.join(PLAN);
        if exists(&plan)? {
            let text =
                std::fs::read(&plan).with_context(|| format!("reading {}", plan.display()))?;
            let removal: Removal = serde_json::from_slice(&text)
                .with_context(|| format!("reading {}", plan.display()))?;
            for path in &removal.paths {
                remove(work_dir, path, remover)?;
            }
            sync_dirs(removal.paths.iter().filter_map(|p| p.0.parent()), work_dir)?;
            removal.log();
        }
        std::fs::remove_dir_all(&dir).with_context(|| format!("removing {}", dir.display()))?;
        sync_dir(&work_dir.join(REMOVING))?;
    }
    let _left = std::fs::remove_dir(work_dir.join(REMOVING));
    Ok(())
}

/// The plan in `work_dir` of the first migration up to `version` whose
/// removal is not carried out, if any.
pub(super) fn first_pending(work_dir: &Path, version: u32) -> anyhow::Result<Option<PathBuf>> {
    Ok(plans(work_dir)?
        .into_iter()
        .find(|(of, _)| *of <= version)
        .map(|(_, dir)| dir))
}

/// The directories of the plans in `work_dir`, each with its version, in
/// order.
fn plans(work_dir: &Path) -> anyhow::Result<Vec<(u32, PathBuf)>> {
    let removing = work_dir.join(REMOVING);
    let entries = match std::fs::read_dir(&removing) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).with_context(|| format!("reading {}", removing.display())),
    };
    let mut plans = vec![];
    for entry in entries {
        let entry = entry.with_context(|| format!("reading {}", removing.display()))?;
        if let Some(version) = entry.file_name().to_str().and_then(|n| n.parse().ok()) {
            plans.push((version, entry.path()));
        }
    }
    plans.sort();
    Ok(plans)
}

/// Removes what is at `path` under `work_dir`, all under it if it is a
/// directory. Nothing is at it where something above it, under `work_dir`,
/// is not a directory, as a symbolic link is not, so that nothing outside
/// `work_dir` is removed.
fn remove(work_dir: &Path, path: &WorkDirPath, remover: RemoveTree) -> Result<(), OpenError> {
    let mut above = work_dir.to_path_buf();
    for name in path.0.parent().into_iter().flat_map(Path::components) {
        above.push(name);
        match std::fs::symlink_metadata(&above) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => {
                return Err(anyhow::Error::new(e)
                    .context(format!("looking for {}", above.display()))
                    .into());
            }
        }
    }
    let path = work_dir.join(&path.0);
    remover(&path).map_err(|error| OpenError::Unremoved { path, error })
}
