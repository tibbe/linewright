//! The changes that bring each pipeline file that earlier releases kept to
//! the syntax of groups, so that a run or a trial of one can be checked
//! again: a loop's `then` becomes a `next` with an entry for each outcome
//! that ends the loop, each leading where the `then` led. That covers the
//! files of the runs in the database, and the pipeline files that the
//! benchmark runs kept in the work directory: those of the repository as
//! they launched, of their configurations, and of each trial's copy of its
//! configuration.
//!
//! The files are read in the format of those releases, by a reader of the
//! change's own: a loop is an entry of the top-level `stages` with `loop`,
//! and its stages are those of its own `stages`. The change edits the text
//! where a loop's `then` is, or where its keys end, so that the rest of the
//! file stays as it was. Where the edit does not read back as the change
//! means it to, the whole file is written again from what was read.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap as _, SerializeSeq as _, Serializer};
use sha2::{Digest as _, Sha256};
use sqlx::SqliteConnection;

use super::Migration;
use super::stage_tree::{BENCHMARK_RUNS, PIPELINE_FILE, subdirs, trial_outputs};

/// The change of the files of the runs in the database.
pub(super) const RUN_FILES: Migration = Migration::Rows(run_files);

/// The change of the pipeline files that the benchmark runs kept.
pub(super) const KEPT_FILES: Migration = Migration::WorkDir(kept_files);

fn run_files(conn: &mut SqliteConnection) -> BoxFuture<'_, anyhow::Result<()>> {
    Box::pin(async move {
        let rows: Vec<(i64, String)> =
            sqlx::query_as("SELECT id, files FROM run_files ORDER BY id")
                .fetch_all(&mut *conn)
                .await?;
        for (id, files) in rows {
            rewrite_run_files(&mut *conn, id, &files)
                .await
                .with_context(|| format!("bringing the run files {id} to the syntax of groups"))?;
        }
        Ok(())
    })
}

/// Rewrites the pipeline file of the run files `id`, `files`, where it has
/// a loop of the earlier syntax.
async fn rewrite_run_files(
    conn: &mut SqliteConnection,
    id: i64,
    files: &str,
) -> anyhow::Result<()> {
    let mut files: BTreeMap<String, String> = serde_json::from_str(files)?;
    let Some(rewritten) = files.get(PIPELINE_FILE).and_then(|text| rewrite(text)) else {
        return Ok(());
    };
    files.insert(PIPELINE_FILE.to_owned(), rewritten);
    replace_run_files(conn, id, &files).await
}

/// Makes `files` the run files `id`. As the files are kept once by their
/// hash, files that become those of another row are that row's: the runs
/// of `id` are given it, and `id` goes.
pub(super) async fn replace_run_files(
    conn: &mut SqliteConnection,
    id: i64,
    files: &BTreeMap<String, String>,
) -> anyhow::Result<()> {
    let text = serde_json::to_string(files)?;
    let hash = hex::encode(Sha256::digest(text.as_bytes()));
    let same: Option<i64> =
        sqlx::query_scalar("SELECT id FROM run_files WHERE hash = ? AND id <> ?")
            .bind(&hash)
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    if let Some(same) = same {
        sqlx::query("UPDATE runs SET files = ? WHERE files = ?")
            .bind(same)
            .bind(id)
            .execute(&mut *conn)
            .await?;
        sqlx::query("DELETE FROM run_files WHERE id = ?")
            .bind(id)
            .execute(&mut *conn)
            .await?;
    } else {
        sqlx::query("UPDATE run_files SET hash = ?, files = ? WHERE id = ?")
            .bind(&hash)
            .bind(&text)
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

/// Rewrites each pipeline file that a benchmark run under `work_dir` kept,
/// where it has a loop of the earlier syntax.
fn kept_files(work_dir: &Path) -> anyhow::Result<()> {
    for benchmark_run in subdirs(&work_dir.join(BENCHMARK_RUNS))? {
        let kept = benchmark_run.join(".kept");
        let mut dirs = vec![kept.join("pipeline")];
        dirs.extend(subdirs(&kept.join("configurations"))?);
        dirs.extend(
            trial_outputs(&benchmark_run)?
                .into_iter()
                .map(|output| output.join("configuration")),
        );
        for dir in dirs {
            rewrite_file(&dir)
                .with_context(|| format!("bringing {} to the syntax of groups", dir.display()))?;
        }
    }
    Ok(())
}

/// Rewrites the pipeline file in `dir`, where there is one with a loop of
/// the earlier syntax, so that a reader sees it whole, before or after. A
/// file that is not text, which no release read as a pipeline, is left as
/// it is.
fn rewrite_file(dir: &Path) -> anyhow::Result<()> {
    let path = dir.join(PIPELINE_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let Ok(text) = String::from_utf8(bytes) else {
        tracing::warn!(
            path = %path.display(),
            "a kept pipeline file is not UTF-8; it is left as it is"
        );
        return Ok(());
    };
    let Some(rewritten) = rewrite(&text) else {
        return Ok(());
    };
    let building = dir.join(format!(".{PIPELINE_FILE}"));
    std::fs::write(&building, rewritten)?;
    std::fs::rename(&building, &path)?;
    Ok(())
}

/// `text`, a pipeline file, with each loop of the earlier syntax given a
/// `next` in place of its `then`; `None` where it has no such loop, does
/// not read, or neither the edit nor the file written again reads back as
/// meant.
fn rewrite(text: &str) -> Option<String> {
    let read = read(text)?;
    let loops = earlier_loops(&read);
    if loops.is_empty() {
        return None;
    }
    let meant = with_next(read, &loops);
    if let Some(edited) = edit(text, &loops)
        && self::read(&edited).as_ref() == Some(&meant)
    {
        return Some(edited);
    }
    serde_saphyr::to_string(&meant)
        .ok()
        .filter(|written| self::read(written).as_ref() == Some(&meant))
}

/// A YAML value as the earlier format read it, each mapping in its order.
#[derive(Clone, Debug, PartialEq)]
enum Yaml {
    Null,
    Scalar(String),
    List(Vec<Yaml>),
    Mapping(Vec<(String, Yaml)>),
}

impl Yaml {
    fn get(&self, key: &str) -> Option<&Yaml> {
        match self {
            Yaml::Mapping(entries) => entries
                .iter()
                .find_map(|(given, value)| (given == key).then_some(value)),
            Yaml::Null | Yaml::Scalar(_) | Yaml::List(_) => None,
        }
    }

    fn entries(&self) -> &[(String, Yaml)] {
        match self {
            Yaml::Mapping(entries) => entries,
            Yaml::Null | Yaml::Scalar(_) | Yaml::List(_) => &[],
        }
    }
}

/// `text` as YAML, read as the earlier releases read a pipeline file:
/// YAML 1.2's booleans and numbers, a key given once; `None` where it does
/// not read. A local tag, such as `!str`, which some of those releases
/// took, does not read.
fn read(text: &str) -> Option<Yaml> {
    let options = serde_saphyr::options! {
        strict_booleans: true,
        allow_numeric_underscores: false,
        lowercase_radix_prefixes_only: true,
        leading_zero_numbers_as_strings: true,
        reject_unsupported_tags: true,
        duplicate_keys: serde_saphyr::DuplicateKeyPolicy::Error,
    };
    serde_saphyr::from_str_with_options(text, options).ok()
}

impl<'de> Deserialize<'de> for Yaml {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Yaml, D::Error> {
        deserializer.deserialize_any(YamlVisitor)
    }
}

struct YamlVisitor;

impl<'de> Visitor<'de> for YamlVisitor {
    type Value = Yaml;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a YAML value")
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Yaml, E> {
        Ok(Yaml::Scalar(value.to_string()))
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Yaml, E> {
        Ok(Yaml::Scalar(value.to_string()))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Yaml, E> {
        Ok(Yaml::Scalar(value.to_string()))
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Yaml, E> {
        Ok(Yaml::Scalar(value.to_string()))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Yaml, E> {
        Ok(Yaml::Scalar(value.to_owned()))
    }

    fn visit_unit<E: de::Error>(self) -> Result<Yaml, E> {
        Ok(Yaml::Null)
    }

    fn visit_none<E: de::Error>(self) -> Result<Yaml, E> {
        Ok(Yaml::Null)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Yaml, D::Error> {
        Yaml::deserialize(deserializer)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Yaml, A::Error> {
        let mut values = Vec::new();
        while let Some(value) = seq.next_element()? {
            values.push(value);
        }
        Ok(Yaml::List(values))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Yaml, A::Error> {
        let mut entries = Vec::new();
        while let Some(key) = map.next_key::<Yaml>()? {
            let Yaml::Scalar(key) = key else {
                return Err(de::Error::custom("a key is not one value"));
            };
            entries.push((key, map.next_value()?));
        }
        Ok(Yaml::Mapping(entries))
    }
}

impl Serialize for Yaml {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Yaml::Null => serializer.serialize_unit(),
            Yaml::Scalar(text) => serializer.serialize_str(text),
            Yaml::List(values) => {
                let mut seq = serializer.serialize_seq(Some(values.len()))?;
                for value in values {
                    seq.serialize_element(value)?;
                }
                seq.end()
            }
            Yaml::Mapping(entries) => {
                let mut map = serializer.serialize_map(Some(entries.len()))?;
                for (key, value) in entries {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
    }
}

/// A loop of the earlier syntax and the `next` that it gets: an entry for
/// each outcome that ends it, in the file's order.
struct EarlierLoop {
    name: String,
    next: Vec<NextEntry>,
}

/// An entry of a loop's new `next`.
struct NextEntry {
    outcome: String,
    /// The stage that the loop's `then` names; `None` for the end.
    then: Option<String>,
}

/// The loops of `pipeline` that have `loop` and no `next`, in the file's
/// order.
fn earlier_loops(pipeline: &Yaml) -> Vec<EarlierLoop> {
    let Some(stages) = pipeline.get("stages") else {
        return Vec::new();
    };
    let mut loops = Vec::new();
    for (name, stage) in stages.entries() {
        if stage.get("loop").is_none() || stage.get("next").is_some() {
            continue;
        }
        let then = match stage.get("then") {
            Some(Yaml::Scalar(then)) if then != "end" => Some(then.clone()),
            Some(_) | None => None,
        };
        let mut next: Vec<NextEntry> = Vec::new();
        for (_, own) in stage.get("stages").map(Yaml::entries).unwrap_or_default() {
            for (outcome, entry) in own.get("next").map(Yaml::entries).unwrap_or_default() {
                let ends = match entry.get("then") {
                    Some(Yaml::Scalar(to)) => to == "end",
                    Some(_) | None => true,
                };
                if ends && !next.iter().any(|given| &given.outcome == outcome) {
                    next.push(NextEntry {
                        outcome: outcome.clone(),
                        then: then.clone(),
                    });
                }
            }
        }
        loops.push(EarlierLoop {
            name: name.clone(),
            next,
        });
    }
    loops
}

/// `pipeline` with each of `loops` given its `next`, where its `then` was
/// or after its last key.
fn with_next(mut pipeline: Yaml, loops: &[EarlierLoop]) -> Yaml {
    let Yaml::Mapping(top) = &mut pipeline else {
        return pipeline;
    };
    for (key, stages) in top.iter_mut() {
        if key != "stages" {
            continue;
        }
        let Yaml::Mapping(stages) = stages else {
            continue;
        };
        for (name, stage) in stages.iter_mut() {
            let (Some(earlier), Yaml::Mapping(keys)) =
                (loops.iter().find(|earlier| &earlier.name == name), stage)
            else {
                continue;
            };
            let next = Yaml::Mapping(
                earlier
                    .next
                    .iter()
                    .map(|entry| {
                        let then = entry
                            .then
                            .iter()
                            .map(|to| ("then".to_owned(), Yaml::Scalar(to.clone())))
                            .collect();
                        (entry.outcome.clone(), Yaml::Mapping(then))
                    })
                    .collect(),
            );
            match keys.iter().position(|(given, _)| given == "then") {
                Some(at) => keys[at] = ("next".to_owned(), next),
                None => keys.push(("next".to_owned(), next)),
            }
        }
    }
    pipeline
}

/// A line of a block mapping: its indent and its key, where its value is
/// on the lines below it, or `rest` holds the value given on the line.
struct KeyLine<'a> {
    indent: usize,
    key: String,
    rest: &'a str,
}

/// `line` as a key of a block mapping; `None` for a blank line, a comment,
/// or any other line.
fn key_line(line: &str) -> Option<KeyLine<'_>> {
    let (indent, content) = content(line)?;
    let (key, after) = if let Some(quoted) = content.strip_prefix('"') {
        let end = quoted.find('"')?;
        (
            serde_json::from_str::<String>(&content[..end + 2]).ok()?,
            &quoted[end + 1..],
        )
    } else if let Some(quoted) = content.strip_prefix('\'') {
        let end = quoted.find('\'')?;
        (quoted[..end].to_owned(), &quoted[end + 1..])
    } else {
        let end = content.find(':')?;
        (content[..end].trim_end().to_owned(), &content[end..])
    };
    let rest = after.strip_prefix(':')?;
    if !rest.is_empty() && !rest.starts_with(' ') {
        return None;
    }
    let rest = rest.trim();
    let rest = if rest.starts_with('#') { "" } else { rest };
    Some(KeyLine { indent, key, rest })
}

/// The indent of `line` and what follows it, without its line ending;
/// `None` for a blank line or a comment, which end no block.
fn content(line: &str) -> Option<(usize, &str)> {
    let line = line.trim_end_matches(['\n', '\r']);
    let content = line.trim_start_matches(' ');
    (!content.is_empty() && !content.starts_with('#'))
        .then(|| (line.len() - content.len(), content))
}

/// The indent of `line`, `None` for a blank line or a comment.
fn content_indent(line: &str) -> Option<usize> {
    content(line).map(|(indent, _)| indent)
}

/// `text` with each of `loops` given its `next` in place of its `then`, or
/// after its last key, at the indent of its keys; `None` where the file's
/// `stages` or a loop is not a block mapping that the edit can find.
fn edit(text: &str, loops: &[EarlierLoop]) -> Option<String> {
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let top = lines.iter().position(|line| {
        key_line(line)
            .is_some_and(|key| key.indent == 0 && key.key == "stages" && key.rest.is_empty())
    })?;
    let region_end = block_end(&lines, top + 1, 0);
    let stage_indent = (top + 1..region_end).find_map(|i| content_indent(&lines[i]))?;
    let mut edits: Vec<(std::ops::Range<usize>, Vec<String>)> = Vec::new();
    for earlier in loops {
        let named = (top + 1..region_end).find(|&i| {
            key_line(&lines[i]).is_some_and(|key| {
                key.indent == stage_indent && key.key == earlier.name && key.rest.is_empty()
            })
        })?;
        let body_end = block_end(&lines, named + 1, stage_indent);
        let key_indent = (named + 1..body_end).find_map(|i| content_indent(&lines[i]))?;
        let then = (named + 1..body_end).find(|&i| {
            key_line(&lines[i]).is_some_and(|key| key.indent == key_indent && key.key == "then")
        });
        let replaced = match then {
            Some(then) => {
                let mut end = then + 1;
                while end < body_end
                    && content_indent(&lines[end]).is_some_and(|at| at > key_indent)
                {
                    end += 1;
                }
                then..end
            }
            None => {
                let last = (named + 1..body_end)
                    .rev()
                    .find(|&i| content_indent(&lines[i]).is_some())?;
                last + 1..last + 1
            }
        };
        let indent_step = key_indent.saturating_sub(stage_indent).max(1);
        edits.push((
            replaced,
            next_lines(&earlier.next, key_indent, indent_step, ending),
        ));
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, new) in edits {
        if range.start > 0 && !lines[range.start - 1].ends_with('\n') {
            lines[range.start - 1].push_str(ending);
        }
        lines.splice(range, new);
    }
    Some(lines.concat())
}

/// The end of the block of `lines` that starts at `from`: the first line
/// with content at `indent` or less, or the end of `lines`.
fn block_end(lines: &[String], from: usize, indent: usize) -> usize {
    (from..lines.len())
        .find(|&i| content_indent(&lines[i]).is_some_and(|at| at <= indent))
        .unwrap_or(lines.len())
}

/// The lines of a `next` of `entries`, at `indent`, each level
/// `indent_step` deeper, each ending with `ending`.
fn next_lines(
    entries: &[NextEntry],
    indent: usize,
    indent_step: usize,
    ending: &str,
) -> Vec<String> {
    let pad = |depth: usize| " ".repeat(indent + depth * indent_step);
    if entries.is_empty() {
        return vec![format!("{}next: {{}}{ending}", pad(0))];
    }
    let mut lines = vec![format!("{}next:{ending}", pad(0))];
    for entry in entries {
        let outcome = plain(&entry.outcome);
        match &entry.then {
            None => lines.push(format!("{}{outcome}: {{}}{ending}", pad(1))),
            Some(to) => {
                lines.push(format!("{}{outcome}:{ending}", pad(1)));
                lines.push(format!("{}then: {}{ending}", pad(2), plain(to)));
            }
        }
    }
    lines
}

/// `text` as a YAML scalar that reads back as it: as it is where it is
/// lowercase letters, digits, `-` and `_` that YAML reads as no other
/// value, and else quoted.
fn plain(text: &str) -> String {
    let simple = !text.is_empty()
        && text.starts_with(|c: char| c.is_ascii_lowercase())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
        && !matches!(text, "true" | "false" | "null");
    if simple {
        text.to_owned()
    } else {
        serde_json::to_string(text).expect("a string is JSON")
    }
}
