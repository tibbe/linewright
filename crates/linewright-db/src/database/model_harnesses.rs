//! The changes that give each model that earlier releases kept the harness
//! that ran it, as `HARNESS/MODEL`: every earlier session ran on Claude
//! Code, so each model becomes `claude/MODEL`. That covers what each
//! session ran with, in the database and in the records of trials' runs
//! and scorers, and the models that kept files set: those of the runs in
//! the database, and those that the benchmark runs kept of the repository
//! as they launched, of their configurations, and of each trial's copy of
//! its configuration.
//!
//! A model that already names the harness is left as it is, so that the
//! changes can run again on what a failed run left. A file is edited where
//! its `model` keys are, so that the rest stays as it was; a file whose
//! edit does not read back as each of its models prefixed, or that does not
//! read, is left as it is, as no release could read it as it means.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use serde_json::Value as Json;
use sqlx::SqliteConnection;

use super::Migration;
use super::group_syntax::replace_run_files;
use super::stage_tree::{BENCHMARK_RUNS, PIPELINE_FILE, records_in, subdirs, trial_outputs};
use linewright_core::settings_file::{self, Value};

/// The change of what each session in the database ran with, and of the
/// files of the runs in the database.
pub(super) const IN_DATABASE: Migration = Migration::Rows(in_database);

/// The change of what the benchmark runs kept in the work directory.
pub(super) const IN_WORK_DIR: Migration = Migration::WorkDir(in_work_dir);

/// The harness every earlier session ran on, as a model's prefix names it.
const PREFIX: &str = "claude/";

/// The repository's settings file, as Linewright's files hold it.
const CONFIG_FILE: &str = "config.yaml";

/// The files of Linewright's that set models, by their paths among them.
const SETTING_MODELS: [(&str, Holds); 2] = [
    (CONFIG_FILE, Holds::Config),
    (PIPELINE_FILE, Holds::Pipeline),
];

fn in_database(conn: &mut SqliteConnection) -> BoxFuture<'_, anyhow::Result<()>> {
    Box::pin(async move {
        sqlx::query(
            "UPDATE sessions SET ran = json_set(ran, '$.model', ? || json_extract(ran, '$.model'))
                WHERE json_type(ran, '$.model') = 'text'
                    AND substr(json_extract(ran, '$.model'), 1, length(?)) <> ?",
        )
        .bind(PREFIX)
        .bind(PREFIX)
        .bind(PREFIX)
        .execute(&mut *conn)
        .await
        .context("naming the harness of each session's model")?;
        let rows: Vec<(i64, String)> =
            sqlx::query_as("SELECT id, files FROM run_files ORDER BY id")
                .fetch_all(&mut *conn)
                .await?;
        for (id, files) in rows {
            let mut files: BTreeMap<String, String> = serde_json::from_str(&files)
                .with_context(|| format!("reading the run files {id}"))?;
            if prefix_files(&mut files) {
                replace_run_files(&mut *conn, id, &files)
                    .await
                    .with_context(|| format!("naming the harness in the run files {id}"))?;
            }
        }
        Ok(())
    })
}

/// Prefixes the models that `files`, Linewright's files by their paths, set
/// in place, and gives whether it changed any.
fn prefix_files(files: &mut BTreeMap<String, String>) -> bool {
    let mut changed = false;
    for (path, holds) in SETTING_MODELS {
        if let Some(rewritten) = files.get(path).and_then(|text| prefixed(text, holds, path)) {
            files.insert(path.to_owned(), rewritten);
            changed = true;
        }
    }
    changed
}

fn in_work_dir(work_dir: &Path) -> anyhow::Result<()> {
    for benchmark_run in subdirs(&work_dir.join(BENCHMARK_RUNS))? {
        let kept = benchmark_run.join(".kept");
        let mut dirs = vec![kept.join("pipeline")];
        dirs.extend(subdirs(&kept.join("configurations"))?);
        let outputs = trial_outputs(&benchmark_run)?;
        dirs.extend(outputs.iter().map(|output| output.join("configuration")));
        for dir in dirs {
            prefix_dir(&dir).with_context(|| format!("naming the harness in {}", dir.display()))?;
        }
        for output in outputs {
            prefix_output(&output)
                .with_context(|| format!("naming the harness in {}", output.display()))?;
        }
    }
    Ok(())
}

/// Prefixes the models that the settings and the pipeline files in `dir`,
/// which holds Linewright's files, set.
fn prefix_dir(dir: &Path) -> anyhow::Result<()> {
    for (name, holds) in SETTING_MODELS {
        let path = dir.join(name);
        let Some(text) = read_text(&path)? else {
            continue;
        };
        if let Some(rewritten) = prefixed(&text, holds, &path.display().to_string()) {
            let building = dir.join(format!(".{name}"));
            std::fs::write(&building, rewritten)?;
            std::fs::rename(&building, &path)?;
        }
    }
    Ok(())
}

/// Prefixes the model of each session that the trial's output `output`
/// keeps: in the records of its run, and in its score.
fn prefix_output(output: &Path) -> anyhow::Result<()> {
    for record in records_in(&output.join("runs"))? {
        rewrite_json(&record, |record| {
            let mut changed = false;
            let sessions = record.get_mut("sessions").and_then(Json::as_array_mut);
            for session in sessions.into_iter().flatten() {
                changed |= prefix_json(session);
            }
            changed
        })?;
    }
    let score = output.join(linewright_core::trial::SCORE);
    if score.exists() {
        rewrite_json(&score, |score| {
            score.get_mut("session").is_some_and(prefix_json)
        })?;
    }
    Ok(())
}

/// Prefixes the `model` of `ran`, what a session ran with, in place, and
/// gives whether it changed it.
fn prefix_json(ran: &mut Json) -> bool {
    match ran.get_mut("model") {
        Some(Json::String(model)) => prefix_model(model),
        _ => false,
    }
}

/// Prefixes `model` in place where it lacks the prefix, and gives whether
/// it did.
fn prefix_model(model: &mut String) -> bool {
    if model.starts_with(PREFIX) {
        return false;
    }
    model.insert_str(0, PREFIX);
    true
}

/// Writes the JSON file at `path` again where `change` changes it.
fn rewrite_json(path: &Path, change: impl FnOnce(&mut Json) -> bool) -> anyhow::Result<()> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut json: Json =
        serde_json::from_str(&text).with_context(|| format!("reading {}", path.display()))?;
    if change(&mut json) {
        linewright_core::records::save(path, &json, "a kept record")?;
    }
    Ok(())
}

/// The text of the file at `path`, `None` where there is none or it is not
/// UTF-8, which no release read as Linewright's file.
fn read_text(path: &Path) -> anyhow::Result<Option<String>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8(bytes).ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Where a file of Linewright's sets models.
#[derive(Clone, Copy)]
enum Holds {
    /// The settings file: its top-level `model`.
    Config,
    /// The pipeline file: each worker's `model`.
    Pipeline,
}

/// `text`, of a file shown as `shown_as`, holding models as `holds` says,
/// with each model prefixed, where any lacks the prefix and the edit reads
/// back as meant. A file that does not read, or whose edit does not read
/// back as meant, is warned of.
fn prefixed(text: &str, holds: Holds, shown_as: &str) -> Option<String> {
    let Ok(mut meant) = settings_file::from_str::<Value>(text, 0) else {
        tracing::warn!(
            file = shown_as,
            "a kept file does not read, so the upgrade cannot name the harness of its models; \
             it is left as it is"
        );
        return None;
    };
    if !prefix_value(&mut meant, holds) {
        return None;
    }
    let edited: String = text
        .split_inclusive('\n')
        .map(|line| prefix_line(line, holds).unwrap_or_else(|| line.to_owned()))
        .collect();
    if settings_file::from_str::<Value>(&edited, 0).is_ok_and(|edited| edited == meant) {
        Some(edited)
    } else {
        tracing::warn!(
            file = shown_as,
            "a kept file sets a model in a form the upgrade cannot edit; it is left as it is"
        );
        None
    }
}

/// Prefixes each model that `file` sets as `holds` says, in place, and
/// gives whether any lacked the prefix.
fn prefix_value(file: &mut Value, holds: Holds) -> bool {
    let prefix = |value: Option<&mut Value>| match value {
        Some(Value::Scalar(model)) => prefix_model(model),
        _ => false,
    };
    let Value::Mapping(top) = file else {
        return false;
    };
    match holds {
        Holds::Config => prefix(top.get_mut("model")),
        Holds::Pipeline => match top.get_mut("workers") {
            Some(Value::Mapping(workers)) => {
                let mut changed = false;
                for worker in workers.values_mut() {
                    if let Value::Mapping(settings) = worker {
                        changed |= prefix(settings.get_mut("model"));
                    }
                }
                changed
            }
            _ => false,
        },
    }
}

/// `line` with the prefix before the model it sets, where it is a `model`
/// key of a file holding models as `holds` says, giving a model without
/// the prefix on the line.
fn prefix_line(line: &str, holds: Holds) -> Option<String> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let at_its_depth = match holds {
        Holds::Config => indent == 0,
        Holds::Pipeline => indent > 0,
    };
    let rest = line[indent..].strip_prefix("model:")?;
    let value_at = indent + "model:".len() + (rest.len() - rest.trim_start_matches(' ').len());
    let value = &line[value_at..];
    let model_at = match value.chars().next()? {
        '"' | '\'' => value_at + 1,
        c if c.is_whitespace() || "[{|>&*!#".contains(c) => return None,
        _ => value_at,
    };
    if !at_its_depth || line[model_at..].starts_with(PREFIX) {
        return None;
    }
    Some(format!(
        "{}{PREFIX}{}",
        &line[..model_at],
        &line[model_at..]
    ))
}
