use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Result, anyhow};
use chrono::TimeDelta;

use crate::access::providers::{
    self, ClientId, ClientSecret, GitHub, GitHubEndpoints, Google, GoogleEndpoints, Provider,
    Providers, SignUpDomains, SignUpOrgs,
};
use crate::listening::Address;
use crate::webhook::{self, Webhooks};
use linewright_core::access::people::{ManagerName, NotAManager};
use linewright_core::config::{
    FileSettings, Form, GITHUB_CLIENT_ID, GITHUB_SIGNUP_ORGS, GOOGLE_CLIENT_ID,
    GOOGLE_SIGNUP_DOMAINS, MANAGER, MAX_DAILY_COST, PASS_ENV, PUBLIC_URL, SESSION_ENV, SETTINGS,
    SETUP_COMMAND, SETUP_MAX_AGE, SETUP_TIMEOUT, Text, UI_ADDRESS, UI_ADDRESS_DEFAULT,
    dollars_above_zero, effort, flag_name, parse_model, session_timeout, set_setup, settings_in,
    setup_is_not_a_command, table_keys, variable_name,
};
pub use linewright_core::config::{LogFormat, Since, configuration_settings, parse_since};
use linewright_core::daily_cost::Limit;
use linewright_core::domain::Repo;
use linewright_core::harness::{HarnessKind, Programs};
use linewright_core::host::PublicUrl;
use linewright_core::layer::{self, Layer};
use linewright_core::runs::RepoWorkDir;
use linewright_core::secrets;
use linewright_core::session_env::{OperatorEnv, PassEnv, SetEnv};
use linewright_core::variable_names::{self, VariableNames};
use linewright_core::work_settings::{
    EnvLayers, MAINTENANCE, Maintenance, Partial, PipelineSettings, SETUP, ScorerSettings,
    SessionWork, SetupPartial, WorkSettings,
};

#[derive(Clone, Debug)]
pub struct Ui {
    pub address: Address,
    pub public_url: PublicUrl,
    pub providers: Providers,
    pub manager: Option<ManagerName>,
}

#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// The YAML config file [default: linewright.yaml in the working directory]
    pub config: Option<PathBuf>,
    /// The repository, `owner/name` (required)
    pub repo: Option<String>,
    /// How often to poll [default: 60s]
    pub poll_interval: Option<String>,
    /// The host and port `serve` listens on for webhook deliveries
    /// [default: 0.0.0.0:8080 with `LINEWRIGHT_WEBHOOK_SECRET` set, none
    /// without it]
    pub webhook_address: Option<String>,
    /// The host and port `serve` serves the web UI on, while `public-url`
    /// is set [default: 127.0.0.1:8081]
    pub ui_address: Option<String>,
    /// The HTTPS URL people reach the web UI at [default: none: no web UI]
    pub public_url: Option<String>,
    /// The client ID Google gave Linewright, its secret in
    /// `LINEWRIGHT_GOOGLE_CLIENT_SECRET` [default: none: no sign-in with
    /// Google]
    pub google_client_id: Option<String>,
    /// The domains whose verified Google emails may sign in,
    /// comma-separated, and added to those the environment and the config
    /// file give [default: none]
    pub google_signup_domains: Option<String>,
    /// The client ID GitHub gave Linewright, its secret in
    /// `LINEWRIGHT_GITHUB_CLIENT_SECRET` [default: none: no sign-in with
    /// GitHub]
    pub github_client_id: Option<String>,
    /// The GitHub organizations, and `org/team` for a team, whose members
    /// may sign in, comma-separated, and added to those the
    /// environment and the config file give [default: none]
    pub github_signup_orgs: Option<String>,
    /// The identity that is always a manager: `google:EMAIL` or
    /// `github:LOGIN` [default: none]
    pub manager: Option<String>,
    /// How long a finished item stays in the board's Done column [default: 7d]
    pub done_window: Option<String>,
    /// The ceiling on runs in flight [default: 4]
    pub max_runs: Option<String>,
    /// The day's cost in US dollars, above 0, at which no run starts until
    /// the next 00:00 UTC [default: none: no limit]
    pub max_daily_cost: Option<String>,
    /// The ceiling on trials and scorers of benchmark runs in flight
    /// [default: 1]
    pub max_trials: Option<String>,
    /// Where clones and session transcripts go [default: linewright/ under the user's data directory]
    pub work_dir: Option<String>,
    /// The model of every session (required, for `serve`)
    pub model: Option<String>,
    /// How hard the agent thinks: `low`, `medium`, `high`, `xhigh` or `max`,
    /// in every session [default: medium]
    pub effort: Option<String>,
    /// A variable to set in agent sessions, its value taken as written and
    /// replacing a passed variable of the same name; given once per
    /// variable, and added to the config file's [default: none]
    pub session_env: Vec<String>,
    /// The variables of Linewright's environment that agent sessions are given
    /// besides the ones they always get, comma-separated, and added to those
    /// the environment and the config file name; a name ending in `*` names
    /// every variable with that prefix [default: none]
    pub session_pass_env: Option<String>,
    /// The variables of Linewright's environment whose values are secrets,
    /// redacted and refused in commits, besides the ones Linewright reads a
    /// credential from, comma-separated, and added to those the environment
    /// and the config file name; a name ending in `*` names every variable
    /// with that prefix [default: none]
    pub secrets: Option<String>,
    /// Each agent session's timeout [default: 6h]
    pub session_timeout: Option<String>,
    /// The command that makes each agent session's clone ready before the
    /// agent's first prompt, run by `bash` [default: none]
    pub maintenance: Option<String>,
    /// Refused, naming `--setup-command` and `--maintenance`.
    pub setup: Option<String>,
    /// The command that builds the environment, the repository made ready
    /// for agents' work once, that every agent session's clone starts
    /// from, run by `bash` [default: none]
    pub setup_command: Option<String>,
    /// How old the environment grows before it is built again [default: 24h]
    pub setup_max_age: Option<String>,
    /// How long a build of the environment may run [default: 60m]
    pub setup_timeout: Option<String>,
    /// How often an unparseable result goes back to its session [default: 1]
    pub result_retries: Option<String>,
    /// Start work only on issues carrying this label [default: every issue]
    pub require_label: Option<String>,
    /// `text` or `json` [default: text on a terminal, json otherwise]
    pub log_format: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub repo: Option<String>,
    pub poll_interval: Duration,
    pub webhooks: Option<Webhooks>,
    /// `None` when `public-url` is not set.
    pub ui: Option<Ui>,
    pub done_window: TimeDelta,
    pub max_runs: usize,
    /// `None` without a daily cost limit.
    pub max_daily_cost: Option<Limit>,
    pub max_trials: usize,
    pub work_dir: PathBuf,
    /// `model`, `effort`, `session-timeout` and `maintenance`, and where
    /// `session-env` and `session-pass-env` came from.
    pub work: WorkSettings,
    /// The operator's `session-env` and `session-pass-env`.
    pub operator_env: OperatorEnv,
    /// The session settings of a scorer, from the operator's config file.
    pub scorer: ScorerSettings,
    pub secrets: VariableNames,
    pub result_retries: u32,
    pub require_label: Option<String>,
    pub log_format: LogFormat,
    /// The operator's config file that was read, or the working directory
    /// that had none.
    pub file: ConfigFile,
}

pub use linewright_core::config::{CONFIG_FILE, ConfigFile};

impl Settings {
    fn flags(&self) -> BTreeMap<&'static str, &String> {
        [
            ("repo", &self.repo),
            ("poll-interval", &self.poll_interval),
            ("webhook-address", &self.webhook_address),
            ("ui-address", &self.ui_address),
            (PUBLIC_URL, &self.public_url),
            (GOOGLE_CLIENT_ID, &self.google_client_id),
            (GOOGLE_SIGNUP_DOMAINS, &self.google_signup_domains),
            (GITHUB_CLIENT_ID, &self.github_client_id),
            (GITHUB_SIGNUP_ORGS, &self.github_signup_orgs),
            (MANAGER, &self.manager),
            ("done-window", &self.done_window),
            ("max-runs", &self.max_runs),
            (MAX_DAILY_COST, &self.max_daily_cost),
            ("max-trials", &self.max_trials),
            ("work-dir", &self.work_dir),
            ("model", &self.model),
            ("effort", &self.effort),
            ("session-pass-env", &self.session_pass_env),
            ("secrets", &self.secrets),
            ("session-timeout", &self.session_timeout),
            ("maintenance", &self.maintenance),
            (SETUP_COMMAND, &self.setup_command),
            (SETUP_MAX_AGE, &self.setup_max_age),
            (SETUP_TIMEOUT, &self.setup_timeout),
            ("result-retries", &self.result_retries),
            ("require-label", &self.require_label),
            ("log-format", &self.log_format),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some((key, value.as_ref()?)))
        .collect()
    }

    /// The tables given as flags, each as its `NAME=value` entries.
    fn tables(&self) -> BTreeMap<&'static str, &[String]> {
        [(SESSION_ENV, &self.session_env)]
            .into_iter()
            .filter(|(_, entries)| !entries.is_empty())
            .map(|(key, entries)| (key, entries.as_slice()))
            .collect()
    }
}

/// What a setting holds, which says how it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OperatorLayer {
    Flag,
    Environment,
    File,
}

/// What each operator's layer sets of a setting, highest first.
#[derive(Clone)]
enum Layers {
    /// Each layer's text, as its flag takes it.
    Text {
        form: Text,
        set: Vec<(OperatorLayer, String)>,
    },
    /// Each layer's values by name.
    Table(Vec<(OperatorLayer, BTreeMap<String, String>)>),
}

/// A value, or one entry of a list or a table, and the layer it came from.
#[derive(Clone, Debug)]
struct Entry {
    value: String,
    layer: OperatorLayer,
}

/// A setting's layers combined by what it holds.
enum Combined {
    Value(Option<Entry>),
    List(Vec<Entry>),
    Table(BTreeMap<String, Entry>),
}

impl Layers {
    /// The layers that set the setting, even to nothing, highest first.
    fn layers(&self) -> Vec<OperatorLayer> {
        match self {
            Layers::Text { set, .. } => set.iter().map(|&(layer, _)| layer).collect(),
            Layers::Table(set) => set.iter().map(|&(layer, _)| layer).collect(),
        }
    }

    /// The highest layer that sets the setting.
    fn highest(&self) -> Option<OperatorLayer> {
        self.layers().first().copied()
    }

    /// The setting's value: a value is the highest layer's, a list every
    /// layer's entries and a table every layer's names, each with the
    /// highest layer's value.
    fn combine(self) -> Combined {
        match self {
            Layers::Text {
                form: Text::Value,
                set,
            } => Combined::Value(
                set.into_iter()
                    .next()
                    .map(|(layer, value)| Entry { value, layer }),
            ),
            Layers::Text {
                form: Text::List { .. },
                set,
            } => Combined::List(layer::list(
                set.into_iter().map(|(layer, text)| {
                    variable_names::comma_separated(&text)
                        .map(move |value| Entry { value, layer })
                        .collect::<Vec<_>>()
                }),
                |entry| &entry.value,
            )),
            Layers::Table(set) => {
                Combined::Table(layer::table(set.into_iter().map(|(layer, values)| {
                    values
                        .into_iter()
                        .map(move |(name, value)| (name, Entry { value, layer }))
                })))
            }
        }
    }
}

/// A list setting's `entries`, each parsed by `parse` and joined by `and`.
/// An entry that does not parse is blamed by `blame_on` on the layer that
/// gave it.
fn joined<T: Default>(
    entries: Vec<Entry>,
    blame_on: &dyn Fn(Option<OperatorLayer>, anyhow::Error) -> ResolveError,
    parse: impl Fn(String) -> Result<T, String>,
    and: fn(&T, &T) -> T,
) -> Result<T, ResolveError> {
    entries.into_iter().try_fold(T::default(), |joined, entry| {
        let one = parse(entry.value).map_err(|e| blame_on(Some(entry.layer), anyhow!(e)))?;
        Ok(and(&joined, &one))
    })
}

/// A feature and what turns it on or off: a setting only it uses is an
/// error while it is off unless the setting is at its default.
struct Feature {
    setting: &'static str,
    /// The settings that turn it on or off, which an error is blamed on.
    switches: &'static [&'static str],
    /// What is off and how to turn it on, after "is set, but".
    when_off: fn() -> String,
}

const WEBHOOKS: Feature = Feature {
    setting: "webhook-address",
    switches: &[],
    when_off: || {
        format!(
            "`{}` is not: set it to the webhook's secret to turn webhooks on",
            webhook::SECRET_VARIABLE
        )
    },
};

/// `setting`, `feature`'s setting parsed with `None` at its default, unless
/// it is not at its default while `feature` is off.
fn refuse_while_off<T>(
    feature: &Feature,
    on: bool,
    setting: Option<T>,
    blame: impl Fn(&[&str], anyhow::Error) -> ResolveError,
) -> Result<Option<T>, ResolveError> {
    match setting {
        Some(_) if !on => Err(blame(
            feature.switches,
            anyhow!(
                "the setting `{}` is set, but {}",
                feature.setting,
                (feature.when_off)()
            ),
        )),
        setting => Ok(setting),
    }
}

/// An identity provider's settings and the variable of its client secret.
struct ProviderSettings {
    provider: Provider,
    client_id: &'static str,
    signup: &'static str,
    secret_variable: &'static str,
}

const GOOGLE: ProviderSettings = ProviderSettings {
    provider: Provider::Google,
    client_id: GOOGLE_CLIENT_ID,
    signup: GOOGLE_SIGNUP_DOMAINS,
    secret_variable: providers::GOOGLE_SECRET_VARIABLE,
};

const GITHUB: ProviderSettings = ProviderSettings {
    provider: Provider::GitHub,
    client_id: GITHUB_CLIENT_ID,
    signup: GITHUB_SIGNUP_ORGS,
    secret_variable: providers::GITHUB_SECRET_VARIABLE,
};

impl ProviderSettings {
    fn of(provider: Provider) -> &'static ProviderSettings {
        match provider {
            Provider::Google => &GOOGLE,
            Provider::GitHub => &GITHUB,
        }
    }

    /// How to turn the provider on, as an error says it.
    fn turn_on(&self) -> String {
        format!(
            "set `{}` to sign people in with {}",
            self.client_id,
            self.provider.name()
        )
    }
}

/// `webhook-address`'s default with the webhook secret set.
const WEBHOOK_ADDRESS: &str = "0.0.0.0:8080";

impl Config {
    pub fn required_repo(&self) -> Result<Repo> {
        self.repo
            .as_deref()
            .ok_or_else(|| self.missing(anyhow!("set `repo` (owner/name)")))?
            .parse()
    }

    /// The operator's settings for sessions, which need `model`.
    pub fn session_work(&self) -> Result<SessionWork> {
        self.work
            .clone()
            .for_sessions()
            .map_err(|e| self.missing(e))
    }

    /// The harnesses that the operator's layers name, in `model` and the
    /// `scorer` mapping's `model`.
    pub fn harnesses_named(&self) -> BTreeSet<HarnessKind> {
        [
            &self.work.flags_and_env,
            &self.work.file,
            &self.scorer.settings,
        ]
        .into_iter()
        .filter_map(|partial| Some(partial.model.as_ref()?.harness()))
        .collect()
    }

    /// The error for a required setting that is missing, `setting_error`
    /// where a config file was read, and else that followed by a sentence
    /// saying none was.
    fn missing(&self, setting_error: impl Into<anyhow::Error>) -> anyhow::Error {
        let setting_error = setting_error.into();
        match &self.file {
            ConfigFile::Read(_) => setting_error,
            ConfigFile::NotRead { dir } => anyhow!(
                "{setting_error:#}. No config file was read: there is no `{CONFIG_FILE}` in {}.",
                dir.display()
            ),
        }
    }

    /// The work directory of `repo`, whatever `repo` is set to.
    pub fn work_dir_for(&self, repo: &Repo) -> PathBuf {
        self.work_dir.join(&**repo)
    }

    pub fn repo_work_dir(&self) -> Result<RepoWorkDir> {
        Ok(RepoWorkDir {
            base: self.work_dir.clone(),
            repo: self.required_repo()?,
        })
    }

    /// The config `settings`, the file, and the environment `env` reads
    /// give, the file found from `cwd`, for sessions of the harnesses whose
    /// programs are `programs`.
    pub fn resolve(
        settings: &Settings,
        cwd: &Path,
        env: &dyn Fn(&str) -> Option<String>,
        on_terminal: bool,
        programs: &Programs,
    ) -> Result<Config, ResolveError> {
        let FileSettings {
            file: config_file,
            top: file,
            tables: file_tables,
            scorer,
        } = read_file(settings.config.as_deref(), cwd, programs)?;
        let variable = |key: &str| env(&variable_name(key));
        if settings.setup.is_some() {
            return Err(ResolveError::CommandLine(setup_is_not_a_command(
                &format!("--{SETUP}"),
                &flag_name(SETUP_COMMAND),
                &flag_name(MAINTENANCE),
            )));
        }
        if variable(SETUP).is_some() {
            return Err(ResolveError::Elsewhere(setup_is_not_a_command(
                &variable_name(SETUP),
                &variable_name(SETUP_COMMAND),
                &variable_name(MAINTENANCE),
            )));
        }
        let flags = settings.flags();
        let text_layers: BTreeMap<&str, Layers> = SETTINGS
            .iter()
            .filter_map(|&(key, form)| {
                let Form::Text(form) = form else {
                    return None;
                };
                let set = [
                    (
                        OperatorLayer::Flag,
                        flags.get(key).map(|&text| text.clone()),
                    ),
                    (OperatorLayer::Environment, variable(key)),
                    (OperatorLayer::File, file.get(key).cloned()),
                ]
                .into_iter()
                .filter_map(|(layer, text)| Some((layer, text?)))
                .collect();
                Some((key, Layers::Text { form, set }))
            })
            .collect();
        let layers = |key: &str| -> &Layers {
            text_layers
                .get(key)
                .unwrap_or_else(|| panic!("`{key}` is not a setting held as text"))
        };
        let flag_tables = settings.tables();
        let table_layers = |key: &str| -> Result<Layers, ResolveError> {
            let flag = flag_tables
                .get(key)
                .map(|&entries| SetEnv::from_flags(entries, programs))
                .transpose()
                .map_err(|e| ResolveError::CommandLine(anyhow!(e)))?;
            let set = [
                (OperatorLayer::Flag, flag.as_ref()),
                (OperatorLayer::File, file_tables.get(key)),
            ]
            .into_iter()
            .filter_map(|(layer, values)| Some((layer, values?.values().clone())))
            .collect();
            Ok(Layers::Table(set))
        };
        let combined = |key: &str| layers(key).clone().combine();
        let value_of = |key: &str| match combined(key) {
            Combined::Value(entry) => entry,
            Combined::List(_) | Combined::Table(_) => panic!("`{key}` is not a value"),
        };
        let get = |key: &str| value_of(key).map(|entry| entry.value);
        let list_of = |key: &str| match combined(key) {
            Combined::List(entries) => entries,
            Combined::Value(_) | Combined::Table(_) => panic!("`{key}` is not a list"),
        };
        let blame_on = |layer: Option<OperatorLayer>, error: anyhow::Error| match layer {
            Some(OperatorLayer::Flag) => ResolveError::CommandLine(error),
            Some(OperatorLayer::File) => {
                ResolveError::Elsewhere(error.context(config_file.path().display().to_string()))
            }
            Some(OperatorLayer::Environment) | None => ResolveError::Elsewhere(error),
        };
        let blame = |keys: &[&str], error: anyhow::Error| {
            if keys
                .iter()
                .any(|key| layers(key).highest() == Some(OperatorLayer::Flag))
            {
                ResolveError::CommandLine(error)
            } else {
                ResolveError::Elsewhere(error)
            }
        };
        let refused = |key: &str, error: anyhow::Error| blame_on(layers(key).highest(), error);
        let not_one = |key: &str, value: &str, error: anyhow::Error| {
            refused(
                key,
                error.context(format!("the setting `{key}` is {value:?}")),
            )
        };
        let wrong = |key: &str, error: String| refused(key, anyhow!(error));
        let value = |key: &str, default: &str| get(key).unwrap_or_else(|| default.to_string());
        let duration = |key: &str, default: &str| {
            let value = value(key, default);
            humantime::parse_duration(&value).map_err(|e| not_one(key, &value, e.into()))
        };
        let delta = |key: &str, default: &str| -> Result<TimeDelta, ResolveError> {
            TimeDelta::from_std(duration(key, default)?).map_err(|e| refused(key, e.into()))
        };
        let number = |key: &str, default: &str| {
            let value = value(key, default);
            value
                .parse::<u32>()
                .map_err(|e| not_one(key, &value, e.into()))
        };
        let log_format = match get("log-format").as_deref() {
            None if on_terminal => LogFormat::Text,
            None => LogFormat::Json,
            Some("text") => LogFormat::Text,
            Some("json") => LogFormat::Json,
            Some(other) => {
                return Err(wrong(
                    "log-format",
                    format!("the setting `log-format` is {other:?}: it is `text` or `json`"),
                ));
            }
        };
        let work_dir = match get("work-dir") {
            Some(dir) => PathBuf::from(dir),
            None => dirs::data_dir()
                .ok_or_else(|| {
                    wrong(
                        "work-dir",
                        "no data directory for the default `work-dir`; set it".into(),
                    )
                })?
                .join("linewright"),
        };
        let secret = env(webhook::SECRET_VARIABLE).and_then(webhook::Secret::new);
        let parse_webhook_address = |address: &str| {
            address
                .parse()
                .map_err(|e| not_one("webhook-address", address, e))
        };
        let webhook_address = refuse_while_off(
            &WEBHOOKS,
            secret.is_some(),
            get("webhook-address")
                .map(|address| parse_webhook_address(&address))
                .transpose()?,
            blame,
        )?;
        let webhooks = match secret {
            Some(secret) => Some(Webhooks {
                address: match webhook_address {
                    Some(address) => address,
                    None => parse_webhook_address(WEBHOOK_ADDRESS)?,
                },
                secret,
            }),
            None => None,
        };
        let given = |key: &str| get(key).filter(|text| !text.is_empty());
        let public_url = given(PUBLIC_URL)
            .map(|url| PublicUrl::parse(&url).map_err(|e| not_one(PUBLIC_URL, &url, anyhow!(e))))
            .transpose()?;
        let ui_address = value(UI_ADDRESS, UI_ADDRESS_DEFAULT);
        let google_id = given(GOOGLE_CLIENT_ID).and_then(ClientId::new);
        let github_id = given(GITHUB_CLIENT_ID).and_then(ClientId::new);
        let google_signup = joined(
            list_of(GOOGLE_SIGNUP_DOMAINS),
            &blame_on,
            |domain| {
                SignUpDomains::of(&domain)
                    .map_err(|e| format!("the setting `{GOOGLE_SIGNUP_DOMAINS}` {e}"))
            },
            SignUpDomains::and,
        )?;
        let github_signup = joined(
            list_of(GITHUB_SIGNUP_ORGS),
            &blame_on,
            |name| {
                SignUpOrgs::of(&name).map_err(|e| format!("the setting `{GITHUB_SIGNUP_ORGS}` {e}"))
            },
            SignUpOrgs::and,
        )?;
        let google_signup_set = !google_signup.is_empty();
        let github_signup_set = !github_signup.is_empty();
        let manager = given(MANAGER);
        if public_url.is_none() {
            let ui_settings = [
                (UI_ADDRESS, ui_address != UI_ADDRESS_DEFAULT),
                (GOOGLE_CLIENT_ID, google_id.is_some()),
                (GOOGLE_SIGNUP_DOMAINS, google_signup_set),
                (GITHUB_CLIENT_ID, github_id.is_some()),
                (GITHUB_SIGNUP_ORGS, github_signup_set),
                (MANAGER, manager.is_some()),
            ];
            if let Some((key, _)) = ui_settings.into_iter().find(|&(_, set)| set) {
                return Err(blame(
                    &[key, PUBLIC_URL],
                    anyhow!(
                        "the setting `{key}` is set, but `{PUBLIC_URL}` is not: set \
                         `{PUBLIC_URL}` to serve the web UI, or unset `{key}`"
                    ),
                ));
            }
        }
        let client = |keys: &ProviderSettings, id: Option<ClientId>, signup_set: bool| {
            let ProviderSettings {
                provider,
                client_id: id_key,
                signup: signup_key,
                secret_variable,
            } = *keys;
            match (id, env(secret_variable).and_then(ClientSecret::new)) {
                (None, _) if signup_set => Err(blame(
                    &[signup_key, id_key],
                    anyhow!(
                        "the setting `{signup_key}` is set, but `{id_key}` is not: {}, or unset \
                         `{signup_key}`",
                        keys.turn_on()
                    ),
                )),
                (None, Some(_)) => Err(blame(
                    &[id_key],
                    anyhow!(
                        "`{secret_variable}` is set, but the setting `{id_key}` is not: {}, or \
                         unset `{secret_variable}`",
                        keys.turn_on()
                    ),
                )),
                (None, None) => Ok(None),
                (Some(_), None) => Err(blame(
                    &[id_key],
                    anyhow!(
                        "the setting `{id_key}` is set, but `{secret_variable}` is not: set it \
                         to the client secret {} gave",
                        provider.name()
                    ),
                )),
                (Some(id), Some(client_secret)) => Ok(Some((id, client_secret))),
            }
        };
        let google =
            client(&GOOGLE, google_id, google_signup_set)?.map(|(client_id, client_secret)| {
                Google {
                    client_id,
                    secret: client_secret,
                    signup: google_signup,
                    endpoints: GoogleEndpoints::default(),
                }
            });
        let github =
            client(&GITHUB, github_id, github_signup_set)?.map(|(client_id, client_secret)| {
                GitHub {
                    client_id,
                    secret: client_secret,
                    signup: github_signup,
                    endpoints: GitHubEndpoints::default(),
                }
            });
        let ui = match public_url {
            None => None,
            Some(public_url) => {
                if ui_address.is_empty() {
                    return Err(blame(
                        &[PUBLIC_URL, UI_ADDRESS],
                        anyhow!(
                            "the setting `{PUBLIC_URL}` is set, but `{UI_ADDRESS}` is empty: \
                             set `{UI_ADDRESS}` to serve the web UI on it, or unset `{PUBLIC_URL}`"
                        ),
                    ));
                }
                let providers = Providers::of(google, github).ok_or_else(|| {
                    blame(
                        &[PUBLIC_URL],
                        anyhow!(
                            "the setting `{PUBLIC_URL}` is set, but no identity provider is: \
                             set `{GOOGLE_CLIENT_ID}`, `{GITHUB_CLIENT_ID}` or both"
                        ),
                    )
                })?;
                let manager = manager
                    .map(|name| {
                        ManagerName::parse(&name, |p| providers.offer(p)).map_err(|e| match e {
                            NotAManager::Malformed(why) => not_one(MANAGER, &name, anyhow!(why)),
                            NotAManager::NotOffered(provider) => {
                                let keys = ProviderSettings::of(provider);
                                blame(
                                    &[MANAGER, keys.client_id],
                                    anyhow!(
                                        "the setting `{MANAGER}` names a {} identity, but `{}` \
                                         is not set: {}, or name a {} identity",
                                        provider.name(),
                                        keys.client_id,
                                        keys.turn_on(),
                                        provider.other().name()
                                    ),
                                )
                            }
                        })
                    })
                    .transpose()?;
                Some(Ui {
                    address: ui_address
                        .parse()
                        .map_err(|e| not_one(UI_ADDRESS, &ui_address, e))?,
                    public_url,
                    providers,
                    manager,
                })
            }
        };
        let pass = joined(
            list_of(PASS_ENV),
            &blame_on,
            |name| name.parse(),
            PassEnv::and,
        )?;
        let session_env_layers = table_layers(SESSION_ENV)?;
        let session_env_set = !session_env_layers.layers().is_empty();
        let Combined::Table(entries) = session_env_layers.combine() else {
            panic!("`{SESSION_ENV}` is a table");
        };
        let values = SetEnv::new(
            entries.into_iter().map(|(name, entry)| (name, entry.value)),
            programs,
        )
        .expect("each layer's values were checked as it was read, and a name is set once");
        let operator_env = OperatorEnv::new(pass, values);
        let secrets = joined(
            list_of(secrets::SETTING),
            &blame_on,
            |name| VariableNames::new(secrets::SETTING, [name]),
            VariableNames::and,
        )?;
        let session_timeout = |set: Option<String>| {
            set.map(|text| session_timeout(&text).map_err(|e| refused("session-timeout", e)))
                .transpose()
        };
        let effort = |set: Option<String>| {
            set.map(|text| effort(&text).map_err(|e| refused("effort", e)))
                .transpose()
        };
        let model = |set: Option<String>| {
            set.map(|text| parse_model(&text).map_err(|e| refused("model", e)))
                .transpose()
        };
        let operator_if = |set: bool| {
            if set {
                Layer::Operator
            } else {
                Layer::Linewright
            }
        };
        let flag_or_env =
            |key: &str| value_of(key).filter(|entry| entry.layer != OperatorLayer::File);
        let in_file = |key: &str| value_of(key).filter(|entry| entry.layer == OperatorLayer::File);
        let text = |entry: Option<Entry>| entry.map(|entry| entry.value);
        let setup = |pick: &dyn Fn(&str) -> Option<Entry>| {
            let mut setup = SetupPartial::default();
            for key in table_keys(SETUP) {
                let name = format!("{SETUP}.{key}");
                if let Some(entry) = pick(&name) {
                    set_setup(&mut setup, &name, entry.value).map_err(|e| refused(&name, e))?;
                }
            }
            Ok::<_, ResolveError>(setup)
        };
        let work = WorkSettings {
            flags_and_env: Partial {
                model: model(text(flag_or_env("model")))?,
                effort: effort(text(flag_or_env("effort")))?,
                session_timeout: session_timeout(text(flag_or_env("session-timeout")))?,
            },
            file: Partial {
                model: model(text(in_file("model")))?,
                effort: effort(text(in_file("effort")))?,
                session_timeout: session_timeout(text(in_file("session-timeout")))?,
            },
            pipeline_flags_and_env: PipelineSettings {
                maintenance: text(flag_or_env(MAINTENANCE)).map(Maintenance::from),
                setup: setup(&flag_or_env)?,
            },
            pipeline_file: PipelineSettings {
                maintenance: text(in_file(MAINTENANCE)).map(Maintenance::from),
                setup: setup(&in_file)?,
            },
            env_layers: EnvLayers {
                set: operator_if(session_env_set),
                pass: operator_if(!layers(PASS_ENV).layers().is_empty()),
            },
        };
        Ok(Config {
            repo: get("repo"),
            poll_interval: duration("poll-interval", "60s")?,
            webhooks,
            ui,
            done_window: delta("done-window", "7d")?,
            max_runs: number("max-runs", "4")? as usize,
            max_daily_cost: get(MAX_DAILY_COST)
                .map(|limit| {
                    dollars_above_zero(&limit)
                        .map_err(|e| not_one(MAX_DAILY_COST, &limit, anyhow!(e)))
                })
                .transpose()?,
            max_trials: number("max-trials", "1")? as usize,
            work_dir,
            work,
            operator_env,
            scorer,
            secrets,
            result_retries: number("result-retries", "2")?,
            require_label: get("require-label"),
            log_format,
            file: config_file,
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    /// A flag, or the file `--config` names, which cannot be read.
    #[error("{0:#}")]
    CommandLine(anyhow::Error),
    /// The environment or the config file's contents.
    #[error("{0:#}")]
    Elsewhere(anyhow::Error),
}

fn read_file(
    explicit: Option<&Path>,
    cwd: &Path,
    programs: &Programs,
) -> Result<FileSettings, ResolveError> {
    let path = explicit
        .map(Path::to_path_buf)
        .unwrap_or_else(|| cwd.join(CONFIG_FILE));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if explicit.is_none() && e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(FileSettings {
                file: ConfigFile::NotRead {
                    dir: cwd.to_path_buf(),
                },
                top: BTreeMap::new(),
                tables: BTreeMap::new(),
                scorer: ScorerSettings::default(),
            });
        }
        Err(e) => {
            let error = anyhow!(e).context(format!("reading {}", path.display()));
            return Err(match explicit {
                Some(_) => ResolveError::CommandLine(error),
                None => ResolveError::Elsewhere(error),
            });
        }
    };
    settings_in(&path, &text, programs).map_err(ResolveError::Elsewhere)
}
