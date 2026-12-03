//! A pipeline's files as one whole: the pipeline file, the prompts and
//! result schemas that it names and `config.yaml`, checked into what a run
//! uses, or every problem they have.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use jsonschema::Validator;
use serde_json::Value;

use super::schema::{Checked, Schema};
use super::walk::{Draft, KindDraft, NextDraft, StageDraft};
use super::{FilePath, Outcome, PIPELINE_FILE, Pipeline, Problem, StageName, walk_file};
use crate::outputs::Can;
use crate::prompts::listed;
use crate::session_env::SessionEnv;
use crate::store::schemas;
use crate::work_settings::RepoSettings;

#[cfg(test)]
mod tests;

/// The path of the repository's file of settings under `.linewright/`.
pub const CONFIG_FILE: &str = "config.yaml";

/// The placeholders that a prompt may use.
const PLACEHOLDERS: [&str; 3] = ["facts", "item", "event"];

/// Linewright's files as read: each file under `.linewright/`, by its path
/// under it with `/` between its names, hidden files included.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FilesRead(BTreeMap<String, Vec<u8>>);

impl FilesRead {
    pub fn new(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> FilesRead {
        FilesRead(files.into_iter().collect())
    }

    /// The contents of the file at `path`, `None` where there is none.
    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.0.get(path).map(Vec::as_slice)
    }

    /// Each file, by its path, with its bytes, in the order of the paths.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.0
            .iter()
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
    }

    /// The paths of the files, in order.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }
}

/// A pipeline's files, checked: what a run uses of them.
#[derive(Clone, Debug)]
pub struct Files {
    pipeline: Pipeline,
    contracts: BTreeMap<StageName, Contract>,
    prompts: BTreeMap<String, String>,
    settings: RepoSettings,
    read: FilesRead,
}

impl Files {
    pub fn pipeline(&self) -> &Pipeline {
        &self.pipeline
    }

    /// The contract of the agent stage `stage`, `None` for any other.
    pub fn contract(&self, stage: &StageName) -> Option<&Contract> {
        self.contracts.get(stage)
    }

    /// The text of the prompt at `path` under `.linewright/`, `None` where
    /// no stage names it.
    pub fn prompt(&self, path: &str) -> Option<&str> {
        self.prompts.get(path).map(String::as_str)
    }

    /// The settings of `config.yaml`.
    pub fn settings(&self) -> &RepoSettings {
        &self.settings
    }

    /// The files as they were read.
    pub fn read(&self) -> &FilesRead {
        &self.read
    }
}

/// What an agent stage's result is checked against.
#[derive(Clone)]
pub struct Contract {
    outcomes: BTreeSet<Outcome>,
    /// The outcomes in the order of the schema's shapes, each with the
    /// index in `oneOf` of its shape, `None` for the root.
    shapes: Vec<(Outcome, Option<usize>)>,
    validator: Arc<Validator>,
    schema: Arc<Value>,
    written_out: Arc<Value>,
}

impl Contract {
    /// The outcomes that its schema allows.
    pub fn outcomes(&self) -> &BTreeSet<Outcome> {
        &self.outcomes
    }

    /// The outcomes in the order of the schema's shapes, each with the
    /// index in the schema's `oneOf` of its shape: `None` for a schema of
    /// one shape, at its root.
    pub fn shapes(&self) -> &[(Outcome, Option<usize>)] {
        &self.shapes
    }

    /// The validator of the stage's schema with the `outputs` that its
    /// `can` allows.
    pub fn validator(&self) -> &Validator {
        &self.validator
    }

    /// The schema that the validator checks against: the stage's result
    /// schema with the `outputs` that its `can` allows and the parts of the
    /// store's outputs schema that those reach, each `$ref` pointing within
    /// it, and with `type: object` at its root.
    pub fn schema(&self) -> &Arc<Value> {
        &self.schema
    }

    /// The same schema as the validator's, as the agent reads it: each
    /// `$ref` written out where it is used, but for one that leads back to
    /// a schema holding it.
    pub fn written_out(&self) -> &Arc<Value> {
        &self.written_out
    }
}

impl fmt::Debug for Contract {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Contract")
            .field("outcomes", &self.outcomes)
            .field("schema", &self.schema)
            .finish_non_exhaustive()
    }
}

/// `read`, the files under `.linewright/`, checked. With `operator`, the
/// operator's `session-env` and `session-pass-env`, the repository's and
/// each worker's are checked against them; without it, they are not.
///
/// # Errors
///
/// Every problem of the files, each once: those of the pipeline file first,
/// then those of each other file in the order of their paths.
pub fn check(read: &FilesRead, operator: Option<&SessionEnv>) -> Result<Files, Vec<Problem>> {
    let mut found: Vec<Problem> = Vec::new();
    let pipeline_text = read.get(PIPELINE_FILE).map(String::from_utf8_lossy);
    let (draft, pipeline_problems) = walk_file(pipeline_text.as_deref());
    found.extend(in_file(PIPELINE_FILE, pipeline_problems));

    let settings = match read.get(CONFIG_FILE) {
        None => RepoSettings::default(),
        Some(bytes) => match RepoSettings::parse(&String::from_utf8_lossy(bytes)) {
            Ok(settings) => settings,
            Err(problems) => {
                found.extend(in_file(CONFIG_FILE, problems));
                RepoSettings::default()
            }
        },
    };
    if let Some(operator) = operator {
        let wrong = operator.wrong_values(
            settings.session_env.as_ref(),
            settings.session_pass_env.as_ref(),
        );
        found.extend(in_file(CONFIG_FILE, wrong));
    }

    let mut named = BTreeSet::from([PIPELINE_FILE.to_string(), CONFIG_FILE.to_string()]);
    let mut prompts = BTreeMap::new();
    let mut schemas: BTreeMap<String, Schema> = BTreeMap::new();
    let mut contracted: Vec<Contracted<'_>> = Vec::new();
    if let Some(draft) = &draft {
        if let Some(operator) = operator {
            for worker in &draft.workers {
                let wrong = operator.wrong_values(
                    worker.settings.session_env.as_ref(),
                    worker.settings.session_pass_env.as_ref(),
                );
                found.extend(in_file(
                    PIPELINE_FILE,
                    wrong
                        .into_iter()
                        .map(|error| format!("the worker `{}`: {error}", worker.text)),
                ));
            }
        }
        for stage in agent_stages(&draft.stages) {
            if let Some(prompt) = stage.prompt {
                match file_named(read, prompt.as_str()) {
                    Some(path) => {
                        if !prompts.contains_key(&path) {
                            let text = String::from_utf8_lossy(read.get(&path).unwrap_or_default());
                            found.extend(in_file(&path, placeholder_problems(&text)));
                            prompts.insert(path.clone(), text.into_owned());
                        }
                        named.insert(path);
                    }
                    None => found.extend(in_file(
                        PIPELINE_FILE,
                        [format!(
                            "the stage `{}` names the prompt `{prompt}`, which is not a file \
                             under `.linewright/`",
                            stage.text
                        )],
                    )),
                }
            }
            let Some(result) = stage.result else {
                continue;
            };
            let Some(path) = file_named(read, result.as_str()) else {
                found.extend(in_file(
                    PIPELINE_FILE,
                    [format!(
                        "the stage `{}` names the result schema `{result}`, which is not a file \
                         under `.linewright/`",
                        stage.text
                    )],
                ));
                continue;
            };
            let schema = schemas.entry(path.clone()).or_insert_with(|| {
                let schema = Schema::read(&path, read);
                found.extend(schema.problems.iter().cloned());
                schema
            });
            named.insert(path.clone());
            let (Some(checked), Some(next)) = (&schema.checked, stage.next) else {
                continue;
            };
            found.extend(in_file(
                PIPELINE_FILE,
                next_problems(stage.text, result.as_str(), &checked.outcomes(), next),
            ));
            contracted.push(Contracted {
                stage: stage.name,
                path,
                can: stage.can,
            });
        }
    }
    if pipeline_text.is_none() || draft.is_some() {
        for path in read.paths() {
            if !named.contains(path) && !path.split('/').any(|name| name.starts_with('.')) {
                found.push(Problem {
                    file: path.to_string(),
                    text: "is no file that Linewright uses: the pipeline does not name it"
                        .to_string(),
                });
            }
        }
    }
    if found.is_empty() {
        let mut contracts = BTreeMap::new();
        for Contracted {
            stage: name,
            path,
            can,
        } in contracted
        {
            let checked = schemas[&path]
                .checked
                .as_ref()
                .expect("a schema without problems is checked");
            match contract(checked, can) {
                Ok(contract) => {
                    contracts.extend(name.map(|name| (name.clone(), contract)));
                }
                Err(text) => found.push(Problem { file: path, text }),
            }
        }
        if found.is_empty()
            && let Some(pipeline) = draft.and_then(Draft::finish)
        {
            return Ok(Files {
                pipeline,
                contracts,
                prompts,
                settings,
                read: read.clone(),
            });
        }
    }
    Err(ordered(found))
}

/// The path under `.linewright/` of the file that the pipeline names as
/// `path`, `None` where it is no file under `.linewright/`.
fn file_named(read: &FilesRead, path: &str) -> Option<String> {
    under(PIPELINE_FILE, path).filter(|path| read.get(path).is_some())
}

/// The contract of a stage whose result schema is `schema` and whose agent
/// `can` ask for outputs.
///
/// # Errors
///
/// The problem of the schema where its validator cannot be built.
fn contract(schema: &Checked, can: &Can) -> Result<Contract, String> {
    let composed = schema.contract(can);
    let validator =
        schemas::validator(&composed).map_err(|error| format!("is not a JSON Schema: {error}"))?;
    let written_out = schemas::written_out(&composed)
        .map_err(|error| format!("is not a JSON Schema: {error}"))?;
    Ok(Contract {
        outcomes: schema
            .outcomes()
            .into_iter()
            .map(|outcome| Outcome(outcome.to_string()))
            .collect(),
        shapes: schema
            .shape_of_outcomes()
            .into_iter()
            .map(|(outcome, index)| (Outcome(outcome.to_string()), index))
            .collect(),
        validator: Arc::new(validator),
        schema: Arc::new(composed),
        written_out: Arc::new(written_out),
    })
}

/// An agent stage whose contract is to be made, where the files have no
/// problem: its name, the path of its result schema and the outputs that
/// its agent can ask for.
struct Contracted<'a> {
    stage: Option<&'a StageName>,
    path: String,
    can: &'a Can,
}

/// An agent stage as the pipeline file gives it.
struct AgentDraft<'a> {
    text: &'a str,
    name: Option<&'a StageName>,
    prompt: Option<&'a FilePath>,
    result: Option<&'a FilePath>,
    can: &'a Can,
    next: Option<&'a NextDraft>,
}

/// Each agent stage of `stages`, loops' own included, in the file's order.
fn agent_stages(stages: &[StageDraft]) -> Vec<AgentDraft<'_>> {
    let mut agents = Vec::new();
    for stage in stages {
        match &stage.kind {
            KindDraft::Agent {
                prompt,
                result,
                can,
                next,
                ..
            } => agents.push(AgentDraft {
                text: &stage.text,
                name: stage.name.as_ref(),
                prompt: prompt.as_ref(),
                result: result.as_ref(),
                can,
                next: next.as_ref(),
            }),
            KindDraft::Wait { .. } => {}
            KindDraft::Loop { stages: inner, .. } => agents.extend(agent_stages(inner)),
        }
    }
    agents
}

/// The problems of the stage `stage`'s `next`, where its result schema at
/// `path` allows `outcomes`.
fn next_problems(stage: &str, path: &str, outcomes: &[&str], next: &NextDraft) -> Vec<String> {
    let mut problems = Vec::new();
    for outcome in outcomes {
        if !next.iter().any(|(given, _)| given.as_str() == *outcome) {
            problems.push(format!(
                "the stage `{stage}`'s `next` has no entry for the outcome `{outcome}`, which \
                 `{path}` allows"
            ));
        }
    }
    for (given, _) in next {
        if !outcomes.contains(&given.as_str()) {
            problems.push(format!(
                "the stage `{stage}`'s `next` has an entry for `{given}`, which is not an \
                 outcome that `{path}` allows"
            ));
        }
    }
    problems
}

/// The problem of each placeholder of `prompt` that a prompt may not use,
/// each once, in the order of the text.
fn placeholder_problems(prompt: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let mut rest = prompt;
    while let Some(start) = rest.find("{{") {
        let Some(length) = rest[start + 2..].find("}}") else {
            break;
        };
        let name = &rest[start + 2..start + 2 + length];
        if !PLACEHOLDERS.contains(&name) {
            let placeholders = PLACEHOLDERS.map(|allowed| format!("{{{{{allowed}}}}}"));
            let problem = format!(
                "uses the placeholder `{{{{{name}}}}}`: a prompt's placeholders are {}",
                listed(&placeholders)
            );
            if !problems.contains(&problem) {
                problems.push(problem);
            }
        }
        rest = &rest[start + 2 + length + 2..];
    }
    problems
}

/// The path under `.linewright/` that `relative`, given in the file at
/// `from`, names, `None` where it leaves `.linewright/`.
fn under(from: &str, relative: &str) -> Option<String> {
    if relative.starts_with('/') {
        return None;
    }
    let mut names: Vec<&str> = from.split('/').collect();
    names.pop();
    for name in relative.split('/') {
        match name {
            "" | "." => {}
            ".." => {
                names.pop()?;
            }
            name => names.push(name),
        }
    }
    Some(names.join("/"))
}

fn in_file(file: &str, problems: impl IntoIterator<Item = String>) -> Vec<Problem> {
    problems
        .into_iter()
        .map(|text| Problem {
            file: file.to_string(),
            text,
        })
        .collect()
}

/// `found`, each once: the pipeline file's first, then each other file's
/// in the order of their paths, each file's in the order found.
fn ordered(found: Vec<Problem>) -> Vec<Problem> {
    let mut problems: Vec<Problem> = Vec::new();
    for problem in found {
        if !problems.contains(&problem) {
            problems.push(problem);
        }
    }
    problems.sort_by_key(|problem| (problem.file != PIPELINE_FILE, problem.file.clone()));
    problems
}

/// "FILE: PROBLEM" for each problem, FILE under the directory `dir`.
pub fn lines(dir: &str, problems: &[Problem]) -> Vec<String> {
    let dir = dir.trim_end_matches('/');
    problems
        .iter()
        .map(|problem| format!("{dir}/{problem}"))
        .collect()
}
