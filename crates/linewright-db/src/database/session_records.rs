//! The change that rewrites the output of each session that earlier releases
//! kept, which held its harness's native stream among Linewright's own lines,
//! as records ([`linewright_core::transcript::Record`]).

use std::path::Path;

use anyhow::Context as _;

use super::{Migration, UpgradeSettings};
use linewright_core::transcript::{OUTPUT, as_records};

/// The rewrite of every session's output.
pub(super) const OUTPUTS: Migration = Migration::WorkDirSettings(rewrite_outputs);

/// The directories of the work directory that keep sessions' records: those
/// of runs, and those of trials' runs and scorers in benchmark runs' outputs.
const KEPT_IN: [&str; 2] = [
    linewright_core::runs::SESSIONS,
    super::stage_tree::BENCHMARK_RUNS,
];

fn rewrite_outputs(work_dir: &Path, settings: &UpgradeSettings) -> anyhow::Result<()> {
    for dir in KEPT_IN {
        rewrite_under(&work_dir.join(dir), settings)?;
    }
    Ok(())
}

/// The directory in a session's record, or in a trial's output, of the
/// files its agents attached, which may hold a file named as a session's
/// output.
const ATTACHMENTS: &str = "attachments";

/// Rewrites each session's output under `dir`, at any depth, outside the
/// directories of attachments.
fn rewrite_under(dir: &Path, settings: &UpgradeSettings) -> anyhow::Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    for entry in entries {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .with_context(|| format!("reading {}", path.display()))?;
        if kind.is_dir() && entry.file_name() != ATTACHMENTS {
            rewrite_under(&path, settings)?;
        } else if kind.is_file() && entry.file_name() == OUTPUT {
            rewrite(&path, settings).with_context(|| format!("rewriting {}", path.display()))?;
        }
    }
    Ok(())
}

/// Rewrites the session's output at `path` as records, translating with
/// a fresh translator of the upgrade's. A line that was cut short as its
/// session stopped reads as no record, and is left out.
fn rewrite(path: &Path, settings: &UpgradeSettings) -> anyhow::Result<()> {
    let output = std::fs::read(path)?;
    let output = String::from_utf8_lossy(&output);
    let rewritten = as_records(&output, &mut *(settings.translator)());
    let written = path.with_extension("jsonl.rewritten");
    std::fs::write(&written, rewritten)?;
    std::fs::rename(&written, path)?;
    Ok(())
}
