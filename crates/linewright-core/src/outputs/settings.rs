//! A stage's `can`: the outputs that its agent may ask for, each with its
//! settings, read from the pipeline file.

use std::collections::BTreeMap;

use super::name_glob::NameGlob;
use super::names::{Kind, OutputName, SettingName};
use crate::domain::Number;
use crate::prompts::listed;
use crate::settings_file::{Mapping, Value};
use crate::store::branch_glob::{BranchGlob, BranchGlobError};

/// The outputs that a stage's agent may ask for, in the file's order, each
/// once, with its settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Can(Vec<Settings>);

impl Can {
    pub fn iter(&self) -> impl Iterator<Item = &Settings> {
        self.0.iter()
    }

    pub fn get(&self, output: OutputName) -> Option<&Settings> {
        self.0.iter().find(|settings| settings.output == output)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// An output's settings, each one that the output takes, as a stage's
/// `can` gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    output: OutputName,
    given: BTreeMap<SettingName, Given>,
}

/// A setting's value.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Given {
    Count(u32),
    Target(Target),
    Flag(bool),
    Text(String),
    Texts(Vec<String>),
    NameGlobs(Vec<NameGlob>),
    BranchGlobs(Vec<BranchGlob>),
}

/// Which item an output writes to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    /// The run's item, or its pull request for an output on a pull
    /// request.
    #[default]
    Triggering,
    /// The item whose number the agent gives.
    Any,
    Number(Number),
}

impl Settings {
    pub fn output(&self) -> OutputName {
        self.output
    }

    /// How many of the output one result may ask for.
    pub fn max(&self) -> u32 {
        match self.given.get(&SettingName::Max) {
            Some(Given::Count(max)) => *max,
            _ => self.output.default_max(),
        }
    }

    pub fn target(&self) -> Target {
        match self.given.get(&SettingName::Target) {
            Some(Given::Target(target)) => *target,
            _ => Target::Triggering,
        }
    }

    /// The flag `setting`, at its default where it is left out.
    pub fn flag(&self, setting: SettingName) -> bool {
        match self.given.get(&setting) {
            Some(Given::Flag(flag)) => *flag,
            _ => {
                matches!(
                    setting,
                    SettingName::Draft | SettingName::AutoCloseIssue | SettingName::AllowBody
                ) || (matches!(
                    setting,
                    SettingName::Title | SettingName::Body | SettingName::Status
                ) && self.output == OutputName::UpdatePullRequest)
            }
        }
    }

    /// The count `setting`, `None` where it is left out.
    pub fn count(&self, setting: SettingName) -> Option<u32> {
        match self.given.get(&setting) {
            Some(Given::Count(count)) => Some(*count),
            _ => None,
        }
    }

    /// The text or the choice `setting`, `None` where it is left out.
    pub fn text(&self, setting: SettingName) -> Option<&str> {
        match self.given.get(&setting) {
            Some(Given::Text(text)) => Some(text),
            _ => None,
        }
    }

    /// The list `setting`, empty where it is left out.
    pub fn texts(&self, setting: SettingName) -> &[String] {
        match self.given.get(&setting) {
            Some(Given::Texts(texts)) => texts,
            _ => &[],
        }
    }

    /// The list of globs of names `setting`, empty where it is left out.
    pub fn name_globs(&self, setting: SettingName) -> &[NameGlob] {
        match self.given.get(&setting) {
            Some(Given::NameGlobs(globs)) => globs,
            _ => &[],
        }
    }

    /// The list of globs of branches `setting`, empty where it is left
    /// out.
    pub fn branch_globs(&self, setting: SettingName) -> &[BranchGlob] {
        match self.given.get(&setting) {
            Some(Given::BranchGlobs(globs)) => globs,
            _ => &[],
        }
    }

    /// Whether the list `setting` is given, even empty.
    pub fn has(&self, setting: SettingName) -> bool {
        self.given.contains_key(&setting)
    }

    /// `output` with each setting at its default.
    pub fn defaults(output: OutputName) -> Settings {
        Settings {
            output,
            given: BTreeMap::new(),
        }
    }
}

/// The stage `stage`'s `can`, `value`, with the problem of each place that
/// does not fit. An output that has problems is left out.
pub fn can(stage: &str, value: Value) -> (Can, Vec<String>) {
    let mut problems = Vec::new();
    let Value::Mapping(outputs) = value else {
        return (
            Can::default(),
            vec![format!("the stage `{stage}`'s `can` is not a mapping")],
        );
    };
    let mut can = Vec::new();
    for (name, given) in outputs {
        let Some(output) = OutputName::from_name(&name) else {
            problems.push(format!(
                "the stage `{stage}` can ask for `{name}`, which is not an output"
            ));
            continue;
        };
        let before = problems.len();
        let (settings, refused) = match given {
            Value::Mapping(given) => settings(stage, output, given, &mut problems),
            Value::Scalar(_) | Value::List(_) => {
                problems.push(format!(
                    "the stage `{stage}`'s `can` gives `{output}` settings that are not a mapping"
                ));
                (Settings::defaults(output), Vec::new())
            }
        };
        if output == OutputName::MergePullRequest
            && !refused.contains(&SettingName::AllowedBaseBranches)
            && settings
                .branch_globs(SettingName::AllowedBaseBranches)
                .is_empty()
        {
            problems.push(format!(
                "the stage `{stage}` can ask for `merge_pull_request` without \
                 `allowed-base-branches`"
            ));
        }
        if problems.len() == before {
            can.push(settings);
        }
    }
    (Can(can), problems)
}

/// The settings that `given` gives `output`, and those of them whose
/// values it does not take, each with its problem in `problems`.
fn settings(
    stage: &str,
    output: OutputName,
    given: Mapping,
    problems: &mut Vec<String>,
) -> (Settings, Vec<SettingName>) {
    let takes = output.settings();
    let mut settings = Settings::defaults(output);
    let mut refused = Vec::new();
    for (key, value) in given {
        let Some(setting) = SettingName::from_name(&key).filter(|s| takes.contains(s)) else {
            let names: Vec<&str> = takes.iter().map(|s| s.name()).collect();
            problems.push(format!(
                "the stage `{stage}` gives `{output}` the setting `{key}`, which it does not \
                 take: its settings are {}",
                listed(&names)
            ));
            continue;
        };
        match read(setting.kind(), value) {
            Ok(read) => {
                settings.given.insert(setting, read);
            }
            Err(unfit) => {
                refused.push(setting);
                problems.push(match unfit {
                    Unfit::Value(wrong) => format!(
                        "the stage `{stage}` gives `{output}`'s `{setting}` the value `{wrong}`: {}",
                        values(setting.kind())
                    ),
                    Unfit::Glob { pattern, error } => format!(
                        "the stage `{stage}` gives `{output}`'s `{setting}` the value `{pattern}`, \
                         which is not a glob: {error}"
                    ),
                });
            }
        }
    }
    (settings, refused)
}

/// What values a setting of `kind` takes, in a problem.
fn values(kind: Kind) -> String {
    match kind {
        Kind::Count => "it is a whole number, 1 or more".to_string(),
        Kind::Target => "it is `triggering`, `\"*\"` or an item's number".to_string(),
        Kind::Flag => "it is `true` or `false`".to_string(),
        Kind::Choice(choices) => format!("it is {}", or_listed(choices)),
        Kind::Choices(choices) => format!("it is a list of {}", listed(choices)),
        Kind::Text => "it is a text".to_string(),
        Kind::Texts | Kind::NameGlobs | Kind::BranchGlobs => "it is a list of texts".to_string(),
    }
}

/// Names as alternatives: "`a`, `b` or `c`".
fn or_listed(names: &[&str]) -> String {
    let coded: Vec<String> = names.iter().map(|name| format!("`{name}`")).collect();
    match coded.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

/// Why a setting does not take a value.
enum Unfit {
    /// The text of the value that it does not take: the entry of a list,
    /// or else the whole value.
    Value(String),
    /// An entry of a list of globs of branches that is no glob.
    Glob {
        pattern: String,
        error: BranchGlobError,
    },
}

/// `value` as a setting of `kind`.
///
/// # Errors
///
/// Why the setting does not take the value: for a list, by its first entry
/// that it does not take.
fn read(kind: Kind, value: Value) -> Result<Given, Unfit> {
    match (kind, value) {
        (Kind::BranchGlobs, Value::List(entries)) => texts(entries)
            .map_err(Unfit::Value)?
            .into_iter()
            .map(|pattern| {
                BranchGlob::new(&pattern).map_err(|error| Unfit::Glob { pattern, error })
            })
            .collect::<Result<_, _>>()
            .map(Given::BranchGlobs),
        (kind, value) => read_value(kind, value).map_err(Unfit::Value),
    }
}

/// `value` as a setting of `kind`, which is no list of globs of branches.
///
/// # Errors
///
/// The text of the value that it does not take: the entry of a list, or
/// else the whole value.
fn read_value(kind: Kind, value: Value) -> Result<Given, String> {
    match (kind, value) {
        (Kind::Count, Value::Scalar(text)) => match text.parse::<u32>() {
            Ok(count) if count >= 1 && !text.starts_with('+') => Ok(Given::Count(count)),
            _ => Err(text),
        },
        (Kind::Target, Value::Scalar(text)) => match text.as_str() {
            "triggering" => Ok(Given::Target(Target::Triggering)),
            "*" => Ok(Given::Target(Target::Any)),
            _ => match text.parse::<u64>() {
                Ok(number) if number >= 1 && !text.starts_with('+') => {
                    Ok(Given::Target(Target::Number(Number(number))))
                }
                _ => Err(text),
            },
        },
        (Kind::Flag, Value::Scalar(text)) => match text.as_str() {
            "true" => Ok(Given::Flag(true)),
            "false" => Ok(Given::Flag(false)),
            _ => Err(text),
        },
        (Kind::Choice(choices), Value::Scalar(text)) => {
            if choices.contains(&text.as_str()) {
                Ok(Given::Text(text))
            } else {
                Err(text)
            }
        }
        (Kind::Text, Value::Scalar(text)) => Ok(Given::Text(text)),
        (Kind::Choices(choices), Value::List(entries)) => {
            let texts = texts(entries)?;
            match texts.iter().find(|text| !choices.contains(&text.as_str())) {
                Some(wrong) => Err(wrong.clone()),
                None => Ok(Given::Texts(texts)),
            }
        }
        (Kind::Texts, Value::List(entries)) => texts(entries).map(Given::Texts),
        (Kind::NameGlobs, Value::List(entries)) => texts(entries)
            .map(|texts| Given::NameGlobs(texts.iter().map(|text| NameGlob::new(text)).collect())),
        (_, value) => Err(shown(&value)),
    }
}

/// The entries of a list, each a text.
fn texts(entries: Vec<Value>) -> Result<Vec<String>, String> {
    entries
        .into_iter()
        .map(|entry| match entry {
            Value::Scalar(text) => Ok(text),
            other @ (Value::List(_) | Value::Mapping(_)) => Err(shown(&other)),
        })
        .collect()
}

/// `value` in the flow style of YAML, as a problem shows it.
fn shown(value: &Value) -> String {
    match value {
        Value::Scalar(text) => text.clone(),
        Value::List(entries) => {
            let entries: Vec<String> = entries.iter().map(shown).collect();
            format!("[{}]", entries.join(", "))
        }
        Value::Mapping(mapping) => {
            let entries: Vec<String> = mapping
                .keys()
                .map(|key| {
                    let entry = mapping.get(key).expect("a key of the mapping");
                    format!("{key}: {}", shown(entry))
                })
                .collect();
            format!("{{{}}}", entries.join(", "))
        }
    }
}
