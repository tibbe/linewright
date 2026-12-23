//! The change that keeps a trial's cost by stage over the stages of its
//! target. Earlier releases kept the cost of each agent stage that a
//! trial's run went through, at any depth, for every target: in the
//! trial's row, and in the cost of its output. The row keeps the cost of
//! each stage of the target: none for a trial of an agent stage, and for a
//! trial of the whole pipeline each stage outside every group, with each
//! group at its top as one stage at the cost of the agent stages in it.
//! The cost in the output keeps each agent stage and group that the run
//! went through, with the stages of the target by name.
//!
//! The group around each agent stage is read from the record of the
//! trial's run in its output, which an earlier change brought to a tree.
//! Where that record does not read, the trial keeps no cost by stage: what
//! each group cost cannot be told.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context as _;
use futures_util::future::BoxFuture;
use serde_json::{Map, Value};
use sqlx::{Row as _, SqliteConnection};

use super::Migration;
use super::removal::Removal;
use super::stage_tree::{BENCHMARK_RUNS, subdirs, trial_outputs};

/// The change.
pub(super) const BY_TARGET: Migration = Migration::WorkDirRemoves(by_target);

/// The part of a trial's output that keeps its cost.
const COST: &str = "cost.json";

/// The directory of a trial's output that keeps its run's record.
const RUNS: &str = "runs";

fn by_target<'a>(
    conn: &'a mut SqliteConnection,
    work_dir: &'a Path,
) -> BoxFuture<'a, anyhow::Result<Removal>> {
    Box::pin(async move {
        let trials = sqlx::query(
            "SELECT trials.benchmark_run, trials.repetition, trials.task_seq,
                    trials.configuration_seq, trials.stages, benchmark_run_tasks.task,
                    benchmarks.stage
                FROM trials
                JOIN benchmark_run_tasks ON benchmark_run_tasks.benchmark_run = trials.benchmark_run
                    AND benchmark_run_tasks.seq = trials.task_seq
                JOIN benchmark_runs ON benchmark_runs.id = trials.benchmark_run
                JOIN benchmarks ON benchmarks.id = benchmark_runs.benchmark
                WHERE trials.stages IS NOT NULL",
        )
        .fetch_all(&mut *conn)
        .await?
        .iter()
        .map(KeptTrial::of)
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
        for KeptTrial {
            benchmark_run,
            repetition,
            task_seq,
            configuration_seq,
            stages,
            task,
            target,
        } in trials
        {
            let output = work_dir
                .join(BENCHMARK_RUNS)
                .join(benchmark_run.to_string())
                .join((configuration_seq + 1).to_string())
                .join(task.to_string())
                .join(repetition.to_string());
            let stages: Vec<Value> = serde_json::from_str(&stages).with_context(|| {
                format!("reading the stages of a trial of {}", output.display())
            })?;
            let by_target = match (target, top_groups_in(&output)) {
                (None, Some(groups)) => over_target(&stages, &groups, "money", money_plus),
                (Some(_), _) | (None, None) => vec![],
            };
            sqlx::query(
                "UPDATE trials SET stages = ?
                    WHERE benchmark_run = ? AND repetition = ? AND task_seq = ?
                        AND configuration_seq = ?",
            )
            .bind(serde_json::to_string(&by_target)?)
            .bind(benchmark_run)
            .bind(repetition)
            .bind(task_seq)
            .bind(configuration_seq)
            .execute(&mut *conn)
            .await?;
        }
        for benchmark_run in subdirs(&work_dir.join(BENCHMARK_RUNS))? {
            let Some(id) = benchmark_run
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.parse::<i64>().ok())
            else {
                continue;
            };
            let target: Option<Option<String>> = sqlx::query_scalar(
                "SELECT benchmarks.stage FROM benchmark_runs
                    JOIN benchmarks ON benchmarks.id = benchmark_runs.benchmark
                    WHERE benchmark_runs.id = ?",
            )
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
            let Some(target) = target else {
                continue;
            };
            for output in trial_outputs(&benchmark_run)? {
                kept_cost(&output, target.is_none()).with_context(|| {
                    format!("keeping the cost by stage of {}", output.display())
                })?;
            }
        }
        Ok(Removal::default())
    })
}

/// A trial whose run kept its cost by stage, as an earlier release kept it,
/// with its task and its benchmark's stage, `None` for the whole pipeline.
struct KeptTrial {
    benchmark_run: i64,
    repetition: i64,
    task_seq: i64,
    configuration_seq: i64,
    stages: String,
    task: i64,
    target: Option<String>,
}

impl KeptTrial {
    fn of(row: &sqlx::sqlite::SqliteRow) -> Result<KeptTrial, sqlx::Error> {
        Ok(KeptTrial {
            benchmark_run: row.try_get("benchmark_run")?,
            repetition: row.try_get("repetition")?,
            task_seq: row.try_get("task_seq")?,
            configuration_seq: row.try_get("configuration_seq")?,
            stages: row.try_get("stages")?,
            task: row.try_get("task")?,
            target: row.try_get("stage")?,
        })
    }
}

/// Each stage that the record of the run in the trial's output `output`
/// went through inside a group at its top, at any depth, with that group;
/// `None` where there is no such record, or it does not read.
fn top_groups_in(output: &Path) -> Option<BTreeMap<String, String>> {
    let mut records = std::fs::read_dir(output.join(RUNS))
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        });
    let record: Value =
        serde_json::from_str(&std::fs::read_to_string(records.next()?).ok()?).ok()?;
    let mut groups = BTreeMap::new();
    for visit in record.get("stages")?.as_array()? {
        if visit.get("kind").and_then(Value::as_str) == Some("group") {
            let group = visit.get("stage")?.as_str()?;
            each_stage_inside(visit, &mut |stage| {
                groups.insert(stage.to_owned(), group.to_owned());
            });
        }
    }
    Some(groups)
}

/// Calls `f` on the stage of each visit inside the group visit `group`, at
/// any depth.
fn each_stage_inside(group: &Value, f: &mut impl FnMut(&str)) {
    for visit in group
        .get("stages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(stage) = visit.get("stage").and_then(Value::as_str) {
            f(stage);
        }
        each_stage_inside(visit, f);
    }
}

/// `stages`, the cost of each agent stage that a trial of the whole
/// pipeline went through as an earlier release kept it under `key`, over
/// the stages of its target: each agent stage inside a group of `groups` as
/// that group, its cost summed by `plus`, in the order of the first stage
/// of each.
fn over_target(
    stages: &[Value],
    groups: &BTreeMap<String, String>,
    key: &str,
    plus: fn(&Value, &Value) -> Value,
) -> Vec<Value> {
    let mut over: Vec<(String, Value)> = vec![];
    for stage in stages {
        let Some(name) = stage.get("stage").and_then(Value::as_str) else {
            continue;
        };
        let name = groups.get(name).map_or(name, String::as_str);
        let cost = stage.get(key).cloned().unwrap_or(Value::Null);
        match over.iter_mut().find(|(seen, _)| seen == name) {
            Some((_, summed)) => *summed = plus(summed, &cost),
            None => over.push((name.to_owned(), cost)),
        }
    }
    over.into_iter()
        .map(|(stage, cost)| {
            let mut kept = Map::new();
            kept.insert("stage".to_owned(), Value::from(stage));
            kept.insert(key.to_owned(), cost);
            Value::Object(kept)
        })
        .collect()
}

/// The sum of two amounts of money: none where either is none.
fn money_plus(a: &Value, b: &Value) -> Value {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => Value::from(a + b),
        _ => Value::Null,
    }
}

/// The sum of two spends: each figure that both hold, summed, and none of
/// those that either lacks.
fn spend_plus(a: &Value, b: &Value) -> Value {
    match (a, b) {
        (Value::Object(a), Value::Object(b)) => Value::Object(
            a.iter()
                .filter_map(|(key, a)| {
                    let summed = spend_plus(a, b.get(key)?);
                    (!summed.is_null()).then(|| (key.clone(), summed))
                })
                .collect(),
        ),
        (Value::Number(a), Value::Number(b)) => match (a.as_u64(), b.as_u64()) {
            (Some(a), Some(b)) => a.checked_add(b).map_or(Value::Null, Value::from),
            _ => a
                .as_f64()
                .zip(b.as_f64())
                .map_or(Value::Null, |(a, b)| Value::from(a + b)),
        },
        _ => Value::Null,
    }
}

/// Brings the cost of the trial's output `output` to this release's form,
/// where it holds one of an earlier release's: each group at the top of its
/// run's record, at the cost of the agent stages inside it, comes before the
/// first of them, and the stages of its target are those of the whole
/// pipeline where `whole_pipeline`, else none.
fn kept_cost(output: &Path, whole_pipeline: bool) -> anyhow::Result<()> {
    let path = output.join(COST);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let Ok(mut cost) = serde_json::from_str::<Map<String, Value>>(&text) else {
        return Ok(());
    };
    if cost.contains_key("target_stages") {
        return Ok(());
    }
    let stages = match cost.get("stages") {
        Some(Value::Array(stages)) => stages.clone(),
        _ => vec![],
    };
    let groups = top_groups_in(output);
    let summed = groups
        .as_ref()
        .map(|groups| over_target(&stages, groups, "all", spend_plus))
        .unwrap_or_default();
    let target_stages: Vec<Value> = if whole_pipeline {
        summed
            .iter()
            .filter_map(|stage| stage.get("stage").cloned())
            .collect()
    } else {
        vec![]
    };
    let mut every = vec![];
    for stage in &stages {
        let group = stage
            .get("stage")
            .and_then(Value::as_str)
            .and_then(|name| groups.as_ref()?.get(name));
        if let Some(group) = group
            && !every
                .iter()
                .any(|kept: &Value| kept.get("stage").and_then(Value::as_str) == Some(group))
            && let Some(of_group) = summed
                .iter()
                .find(|kept| kept.get("stage").and_then(Value::as_str) == Some(group))
        {
            every.push(of_group.clone());
        }
        every.push(stage.clone());
    }
    cost.insert("stages".to_owned(), Value::Array(every));
    cost.insert("target_stages".to_owned(), Value::Array(target_stages));
    linewright_core::records::save(&path, &cost, "a trial's cost")
}
