use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::TimeDelta;

use crate::cost::Money;
use crate::daily_cost::Limit;
use crate::domain::Timestamp;
use crate::harness::Programs;
use crate::prompts;
use crate::session_env::{PassEnv, SetEnv};
use crate::settings_file::{self, Value};
use crate::work_settings::{
    Effort, MAINTENANCE, Maintenance, Model, Partial, RepoSettings, RepositorySetting, SCORER,
    SETUP, ScorerSettings, SessionSetting, Setup, SetupPartial,
};

/// Which config file the operator's settings were read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigFile {
    /// The file at the path.
    Read(PathBuf),
    /// None: `--config` was not given, and the working directory `dir`
    /// has no `linewright.yaml`.
    NotRead { dir: PathBuf },
}

impl ConfigFile {
    /// The file, read or looked for.
    pub fn path(&self) -> PathBuf {
        match self {
            ConfigFile::Read(path) => path.clone(),
            ConfigFile::NotRead { dir } => dir.join(CONFIG_FILE),
        }
    }
}

/// The operator's config file in the working directory, without `--config`.
pub const CONFIG_FILE: &str = "linewright.yaml";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Since {
    At(Timestamp),
    Ago(Duration),
}

impl Since {
    pub fn at(self, now: Timestamp) -> Timestamp {
        match self {
            Since::At(at) => at,
            Since::Ago(ago) => TimeDelta::from_std(ago)
                .ok()
                .and_then(|ago| now.checked_sub_signed(ago))
                .unwrap_or(Timestamp::MIN_UTC),
        }
    }
}

pub fn parse_since(value: &str) -> Result<Since, String> {
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(value) {
        return Ok(Since::At(at.to_utc()));
    }
    if let Ok(date) = chrono::NaiveDate::parse_from_str(value, "%Y-%m-%d") {
        return Ok(Since::At(date.and_time(chrono::NaiveTime::MIN).and_utc()));
    }
    humantime::parse_duration(value).map(Since::Ago).map_err(|_| {
        format!("{value:?} is not a time (2026-10-14T12:00:00Z), a date (2026-10-14) or a duration (2h)")
    })
}

/// The arguments of `logs` that say which run to show: an item, a run ID,
/// or both.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    Text,
    Json,
}

#[derive(Clone, Copy, Debug)]
pub enum Form {
    /// Held as the text its flag takes, and also an environment variable,
    /// `LINEWRIGHT_<FLAG>`.
    Text(Text),
    /// Variables' values by name, as `session-env` holds them: a flag given
    /// once per entry, or a table in a file.
    Table,
}

/// The form of a setting held as the text its flag takes.
#[derive(Clone, Copy, Debug)]
pub enum Text {
    /// A string, number or boolean.
    Value,
    /// Entries separated by commas, or an array in a file, each entry
    /// being `holds`.
    List { holds: &'static str },
}

pub const VALUE: Form = Form::Text(Text::Value);

pub const fn list(holds: &'static str) -> Form {
    Form::Text(Text::List { holds })
}

/// The keys of `session-env` and `session-pass-env`.
pub const SESSION_ENV: &str = SessionSetting::SessionEnv.name();
pub const PASS_ENV: &str = SessionSetting::SessionPassEnv.name();

/// A variable's name, what `session-pass-env` and `secrets` hold.
pub const VARIABLE_NAME: &str = "a variable's name";

/// The form of `setting`, a session setting.
pub const fn session_form(setting: SessionSetting) -> Form {
    match setting {
        SessionSetting::Repository(_) => VALUE,
        SessionSetting::SessionPassEnv => list(VARIABLE_NAME),
        SessionSetting::SessionEnv => Form::Table,
    }
}

/// `setting`, a session setting, as an entry of `SETTINGS`.
pub const fn session_entry(setting: SessionSetting) -> (&'static str, Form) {
    (setting.name(), session_form(setting))
}

pub const UI_ADDRESS: &str = "ui-address";
pub const PUBLIC_URL: &str = "public-url";
pub const GOOGLE_CLIENT_ID: &str = "google-client-id";
pub const GOOGLE_SIGNUP_DOMAINS: &str = "google-signup-domains";
pub const GITHUB_CLIENT_ID: &str = "github-client-id";
pub const GITHUB_SIGNUP_ORGS: &str = "github-signup-orgs";
pub const MANAGER: &str = "manager";
pub const MAX_DAILY_COST: &str = "max-daily-cost";

/// `ui-address`'s default.
pub const UI_ADDRESS_DEFAULT: &str = "127.0.0.1:8081";

/// The `setup` table's settings.
pub const SETUP_COMMAND: &str = "setup.command";
pub const SETUP_MAX_AGE: &str = "setup.max-age";
pub const SETUP_TIMEOUT: &str = "setup.timeout";

/// The operator's settings, each with its form. A setting whose name holds
/// a dot is a key of the mapping named before the dot.
pub const SETTINGS: [(&str, Form); 28] = [
    ("repo", VALUE),
    ("poll-interval", VALUE),
    ("webhook-address", VALUE),
    (UI_ADDRESS, VALUE),
    (PUBLIC_URL, VALUE),
    (GOOGLE_CLIENT_ID, VALUE),
    (GOOGLE_SIGNUP_DOMAINS, list("a domain")),
    (GITHUB_CLIENT_ID, VALUE),
    (GITHUB_SIGNUP_ORGS, list("an organization or a team")),
    (MANAGER, VALUE),
    ("done-window", VALUE),
    ("max-runs", VALUE),
    (MAX_DAILY_COST, VALUE),
    ("max-trials", VALUE),
    ("work-dir", VALUE),
    session_entry(SessionSetting::Repository(RepositorySetting::Model)),
    session_entry(SessionSetting::Repository(RepositorySetting::Effort)),
    session_entry(SessionSetting::SessionEnv),
    session_entry(SessionSetting::SessionPassEnv),
    ("secrets", list(VARIABLE_NAME)),
    session_entry(SessionSetting::Repository(
        RepositorySetting::SessionTimeout,
    )),
    (MAINTENANCE, VALUE),
    (SETUP_COMMAND, VALUE),
    (SETUP_MAX_AGE, VALUE),
    (SETUP_TIMEOUT, VALUE),
    ("result-retries", VALUE),
    ("require-label", VALUE),
    ("log-format", VALUE),
];

/// The form of the setting `key`, `None` when it is no setting.
pub fn form(key: &str) -> Option<Form> {
    SETTINGS
        .iter()
        .find_map(|&(setting, form)| (setting == key).then_some(form))
}

/// The keys of the table of settings `table`, such as `command` for
/// `setup.command`: none when `table` is no table of settings.
pub fn table_keys(table: &str) -> Vec<&'static str> {
    SETTINGS
        .iter()
        .filter_map(|&(setting, _)| setting.strip_prefix(table)?.strip_prefix('.'))
        .collect()
}

/// `value`, of the table of settings `table`, as each setting it sets by
/// its name, `table.key`, and the text its flag takes.
pub fn settings_table(table: &str, value: Value) -> Result<Vec<(String, String)>> {
    let keys = table_keys(table);
    let holds = prompts::listed(&keys);
    let Value::Mapping(entries) = value else {
        let maintenance = if table == SETUP {
            format!("; the command each session starts with is `{MAINTENANCE}`")
        } else {
            String::new()
        };
        bail!(
            "the setting `{table}` is {value}, not a mapping: `{table}` is a mapping accepting \
             {holds}{maintenance}"
        );
    };
    entries
        .into_iter()
        .map(|(key, entry)| {
            if !keys.contains(&key.as_str()) {
                bail!("`{table}` has an unknown setting `{key}`: it accepts {holds}");
            }
            let name = format!("{table}.{key}");
            let Some(Form::Text(form)) = form(&name) else {
                unreachable!("a table's settings are held as text");
            };
            let text = setting_value(&name, form, entry)?;
            Ok((name, text))
        })
        .collect()
}

/// Sets the setting `name` of the `setup` mapping in `setup` to `text`.
pub fn set_setup(setup: &mut SetupPartial, name: &str, text: String) -> Result<()> {
    let duration = |given: &str| {
        humantime::parse_duration(given)
            .with_context(|| format!("the setting `{name}` is {given:?}"))
    };
    match name {
        SETUP_COMMAND => setup.command = Some(Setup::from(text)),
        SETUP_MAX_AGE => setup.max_age = Some(duration(&text)?),
        SETUP_TIMEOUT => setup.timeout = Some(duration(&text)?),
        other => unreachable!("`{other}` is not a setting of the `setup` table"),
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSettings {
    pub file: ConfigFile,
    /// Each value as the text its flag takes, but for the tables'.
    pub top: BTreeMap<String, String>,
    /// The tables' values, by setting.
    pub tables: BTreeMap<String, SetEnv>,
    pub scorer: ScorerSettings,
}

pub fn setup_is_not_a_command(setup: &str, command: &str, maintenance: &str) -> anyhow::Error {
    anyhow!(
        "`{setup}` is not a setting: the setup command is `{command}`, and the command each \
         session starts with is `{maintenance}`"
    )
}

/// The flag of the setting `key`, its dots as `-`.
pub fn flag_name(key: &str) -> String {
    format!("--{}", key.replace('.', "-"))
}

/// The environment variable of the setting `key`, its dots and `-` as `_`.
pub fn variable_name(key: &str) -> String {
    format!("LINEWRIGHT_{}", key.to_uppercase().replace(['-', '.'], "_"))
}

/// The session setting `key` names in the repository's file, `at` naming
/// where, which accepts the keys `accepted`, as a list in an error. An error
/// says when the key is the operator's.
pub fn repository_setting(key: &str, at: &str, accepted: &str) -> Result<RepositorySetting> {
    if let Some(setting) = RepositorySetting::named(key) {
        return Ok(setting);
    }
    let accepts = format!("{at} accepts {accepted}");
    if form(key).is_some() || key == SCORER {
        bail!("the setting `{key}` is the operator's: {accepts}");
    }
    bail!("{at} has an unknown setting `{key}`: {accepts}")
}

/// Sets `setting` in `settings` to `value`, as the repository's file and
/// a trial's configuration set it.
pub(crate) fn set_session(
    settings: &mut Partial,
    setting: RepositorySetting,
    value: Value,
) -> Result<()> {
    let text = |given| setting_value(setting.name(), Text::Value, given);
    match setting {
        RepositorySetting::Model => settings.model = Some(parse_model(&text(value)?)?),
        RepositorySetting::Effort => settings.effort = Some(effort(&text(value)?)?),
        RepositorySetting::SessionTimeout => {
            settings.session_timeout = Some(session_timeout(&text(value)?)?);
        }
    }
    Ok(())
}

pub fn settings_in(path: &Path, text: &str, programs: &Programs) -> Result<FileSettings> {
    let table =
        settings_file::parse(text).with_context(|| format!("parsing {}", path.display()))?;
    let mut settings = FileSettings {
        file: ConfigFile::Read(path.to_path_buf()),
        top: BTreeMap::new(),
        tables: BTreeMap::new(),
        scorer: ScorerSettings::default(),
    };
    for (key, value) in table {
        if key == SCORER {
            settings.scorer =
                scorer_settings(value, programs).with_context(|| path.display().to_string())?;
            continue;
        }
        if !table_keys(&key).is_empty() {
            let entries =
                settings_table(&key, value).with_context(|| path.display().to_string())?;
            settings.top.extend(entries);
            continue;
        }
        let Some(form) = form(&key) else {
            bail!("{} has an unknown setting `{key}`", path.display());
        };
        match form {
            Form::Text(form) => {
                let value = setting_value(&key, form, value)
                    .with_context(|| format!("{}", path.display()))?;
                settings.top.insert(key, value);
            }
            Form::Table => {
                let values =
                    set_env(&key, value, programs).with_context(|| path.display().to_string())?;
                settings.tables.insert(key, values);
            }
        }
    }
    Ok(settings)
}

impl RepoSettings {
    /// The repository's `.linewright/config.yaml`.
    ///
    /// # Errors
    ///
    /// Each problem of the file, a key's once, in the order of its keys,
    /// each naming the key at fault and saying so when the key is the
    /// operator's.
    pub fn parse(file: &str) -> Result<RepoSettings, Vec<String>> {
        let keys =
            settings_file::parse(file).map_err(|e| vec![format!("it does not parse: {e:#}")])?;
        let mut settings = RepoSettings::default();
        let mut problems = Vec::new();
        for (key, value) in keys {
            if let Err(error) = settings.set(&key, value) {
                problems.push(format!("{error:#}"));
            }
        }
        if problems.is_empty() {
            Ok(settings)
        } else {
            Err(problems)
        }
    }

    fn set(&mut self, key: &str, value: Value) -> Result<()> {
        match key {
            MAINTENANCE => {
                let text = setting_value(MAINTENANCE, Text::Value, value)?;
                self.pipeline.maintenance = Some(Maintenance::from(text));
            }
            SETUP => {
                let mut setup = SetupPartial::default();
                for (name, text) in settings_table(SETUP, value)? {
                    set_setup(&mut setup, &name, text)?;
                }
                self.pipeline.setup = setup;
            }
            SESSION_ENV => self.session_env = Some(session_env_values(value)?),
            PASS_ENV => self.session_pass_env = Some(session_pass_env(value)?),
            key => {
                let holds = prompts::listed(
                    &SessionSetting::ALL
                        .map(SessionSetting::name)
                        .into_iter()
                        .chain([MAINTENANCE, SETUP])
                        .collect::<Vec<_>>(),
                );
                let setting = repository_setting(key, "the repository's file", &holds)?;
                set_session(&mut self.top, setting, value)?;
            }
        }
        Ok(())
    }
}

/// `value`, the operator's `scorer` mapping, as the session settings it
/// sets, `session-env`'s checked against the harnesses whose programs are
/// `programs`.
fn scorer_settings(value: Value, programs: &Programs) -> Result<ScorerSettings> {
    let Value::Mapping(keys) = value else {
        bail!("`{SCORER}` is {value}, not a mapping of session settings");
    };
    let mut scorer = ScorerSettings::default();
    for (key, given) in keys {
        match SessionSetting::named(&key) {
            None => bail!(
                "`{SCORER}` has an unknown setting `{key}`: it accepts {}",
                SessionSetting::ALL
                    .map(|setting| format!("`{}`", setting.name()))
                    .join(", ")
            ),
            Some(SessionSetting::Repository(setting)) => {
                set_session(&mut scorer.settings, setting, given)?;
            }
            Some(SessionSetting::SessionEnv) => {
                scorer.session_env = Some(set_env(SESSION_ENV, given, programs)?);
            }
            Some(SessionSetting::SessionPassEnv) => {
                scorer.session_pass_env = Some(session_pass_env(given)?);
            }
        }
    }
    Ok(scorer)
}

/// A trial's configuration's `config.yaml`, which holds only `model`,
/// `effort` and `session-timeout`. An error names the key at fault.
pub fn configuration_settings(file: &str) -> Result<Partial> {
    let keys = settings_file::parse(file).context("it does not parse")?;
    let mut settings = Partial::default();
    for (key, value) in keys {
        let setting = repository_setting(
            &key,
            "the configuration's `config.yaml`",
            &RepositorySetting::keys(),
        )?;
        set_session(&mut settings, setting, value)?;
    }
    Ok(settings)
}

pub fn parse_model(text: &str) -> Result<Model> {
    Model::new(text).map_err(|e| anyhow!(e))
}

pub fn effort(text: &str) -> Result<Effort> {
    text.parse().map_err(|e: String| anyhow!("the setting {e}"))
}

/// `text` as an amount of US dollars above 0, as `max-daily-cost` takes
/// it, such as `50` or `12.50`.
/// An amount above 0 but below a micro-dollar is a micro-dollar.
pub fn dollars_above_zero(text: &str) -> Result<Limit, String> {
    let refused = || "it is a number of US dollars above 0, such as `50` or `12.50`".to_owned();
    let dollars: f64 = text.trim().parse().map_err(|_| refused())?;
    if dollars <= 0.0 {
        return Err(refused());
    }
    let amount = Money::try_from(dollars).map_err(|_| refused())?;
    Ok(Limit::new(amount).unwrap_or(Limit::LEAST))
}

pub fn session_timeout(text: &str) -> Result<Duration> {
    humantime::parse_duration(text)
        .with_context(|| format!("the setting `session-timeout` is {text:?}"))
}

/// `value`, of the setting `key` with form `form`, as the text its flag
/// takes.
pub fn setting_value(key: &str, form: Text, value: Value) -> Result<String> {
    Ok(match (form, value) {
        (_, Value::Scalar(text)) => text,
        (Text::List { holds }, Value::List(entries)) => entries
            .into_iter()
            .map(|entry| match entry {
                Value::Scalar(entry) if !entry.is_empty() && !entry.contains(',') => Ok(entry),
                entry @ (Value::Scalar(_) | Value::List(_) | Value::Mapping(_)) => {
                    bail!("the setting `{key}` contains {entry}, not {holds}")
                }
            })
            .collect::<Result<Vec<_>>>()?
            .join(","),
        (Text::Value | Text::List { .. }, other @ (Value::List(_) | Value::Mapping(_))) => {
            bail!("the setting `{key}` is {other}, not a string, number or boolean")
        }
    })
}

/// `value`, of the table setting `key`, `session-env`, as the values it
/// sets. The error for an array points to `session-pass-env`.
pub fn set_env(key: &str, value: Value, programs: &Programs) -> Result<SetEnv> {
    SetEnv::new(env_values(key, value)?, programs).map_err(|e| anyhow!(e))
}

/// `value`, of `session-env`, as the values it sets, by name, whatever the
/// harness. The error names the setting, and for an array points to
/// `session-pass-env`.
pub(crate) fn session_env_values(value: Value) -> Result<BTreeMap<String, String>> {
    crate::session_env::held(env_values(SESSION_ENV, value)?).map_err(|e| anyhow!(e))
}

/// `value`, of `session-pass-env`, as the names it passes. The error names
/// the setting and the entry at fault.
pub(crate) fn session_pass_env(value: Value) -> Result<PassEnv> {
    let Form::Text(form) = session_form(SessionSetting::SessionPassEnv) else {
        unreachable!("`session-pass-env` is held as text");
    };
    setting_value(PASS_ENV, form, value)?
        .parse()
        .map_err(|e: String| anyhow!(e))
}

pub fn env_values(key: &str, value: Value) -> Result<Vec<(String, String)>> {
    let Value::Mapping(table) = value else {
        let pass = match value {
            Value::List(_) => "; `session-pass-env` lists variables to pass",
            Value::Scalar(_) | Value::Mapping(_) => "",
        };
        bail!(
            "the setting `{key}` is {value}, not a mapping of variables' values such as \
             `RUST_LOG: info`{pass}"
        );
    };
    table
        .into_iter()
        .map(|(name, entry)| match entry {
            Value::Scalar(text) => Ok((name, text)),
            other @ (Value::List(_) | Value::Mapping(_)) => {
                bail!("the setting `{key}` sets `{name}` to {other}, not a string")
            }
        })
        .collect::<Result<Vec<_>>>()
}
