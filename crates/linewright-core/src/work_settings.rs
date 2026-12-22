//! What a session runs with: the settings a run takes when it starts, each
//! from the first layer that sets it.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::harness::HarnessKind;
use crate::layer::{Layer, Sourced};
use crate::pipeline::WorkerSettings;
use crate::session_env::{Given, OperatorEnv, PassEnv, SessionEnv, SetEnv};

/// `session-timeout`'s default.
pub const SESSION_TIMEOUT: Duration = Duration::from_hours(6);

/// `setup.max-age`'s default.
pub const SETUP_MAX_AGE: Duration = Duration::from_hours(24);

/// `setup.timeout`'s default.
pub const SETUP_TIMEOUT: Duration = Duration::from_mins(60);

/// How hard the harness thinks: the `effort` setting's levels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl Effort {
    pub const ALL: [Effort; 5] = [
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::Xhigh,
        Effort::Max,
    ];

    /// The level of `levels` nearest it, the lower of two as near: `None`
    /// when `levels` is empty.
    pub fn nearest(self, levels: &[Effort]) -> Option<Effort> {
        levels
            .iter()
            .copied()
            .min_by_key(|level| (self.rank().abs_diff(level.rank()), level.rank()))
    }

    fn rank(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Xhigh => "xhigh",
            Effort::Max => "max",
        }
    }
}

/// The error names the setting and the levels it takes.
impl std::str::FromStr for Effort {
    type Err = String;

    fn from_str(name: &str) -> Result<Effort, String> {
        Effort::ALL
            .into_iter()
            .find(|effort| effort.name() == name)
            .ok_or_else(|| {
                let levels = Effort::ALL.map(|effort| format!("`{effort}`"));
                let (last, rest) = levels.split_last().expect("there are levels");
                format!("`effort` is {name:?}: it is {} or {last}", rest.join(", "))
            })
    }
}

impl fmt::Display for Effort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A model's name, as its harness's program takes it: never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelName(String);

impl ModelName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ModelName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The model a session runs on, and the harness that runs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    harness: HarnessKind,
    name: ModelName,
}

impl Model {
    /// The model `text` gives as `HARNESS/MODEL`, split at its first `/`.
    ///
    /// # Errors
    ///
    /// Naming the setting, when `text` is empty or only whitespace, when it
    /// has no `/` or leaves the harness or the model's name empty, and when
    /// it names no harness, listing the harnesses.
    pub fn new(text: &str) -> Result<Model, String> {
        if text.trim().is_empty() {
            return Err("the setting `model` is empty: specify `HARNESS/MODEL`".into());
        }
        let Some((harness, name)) = text
            .split_once('/')
            .filter(|(harness, name)| !harness.trim().is_empty() && !name.trim().is_empty())
        else {
            return Err(format!(
                "the setting `model` is {text:?}: specify `HARNESS/MODEL`, such as `claude/opus`"
            ));
        };
        let harness: HarnessKind = harness
            .parse()
            .map_err(|unknown| format!("the setting `model` specifies the harness {unknown}"))?;
        Ok(Model {
            harness,
            name: ModelName(name.to_string()),
        })
    }

    /// The harness that runs it.
    pub fn harness(&self) -> HarnessKind {
        self.harness
    }

    /// Its name, as its harness's program takes it.
    pub fn name(&self) -> &ModelName {
        &self.name
    }
}

/// As `HARNESS/MODEL`.
impl fmt::Display for Model {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.harness, self.name)
    }
}

/// The session settings: those a worker can set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SessionSetting {
    Repository(RepositorySetting),
    SessionEnv,
    SessionPassEnv,
}

/// The settings a run's sessions run with: the session settings, and
/// `maintenance`, which only the whole pipeline sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema)]
#[schemars(with = "String")]
pub enum Setting {
    Session(SessionSetting),
    Maintenance,
}

/// The session settings that the repository's file can set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RepositorySetting {
    Model,
    Effort,
    SessionTimeout,
}

impl RepositorySetting {
    pub const ALL: [RepositorySetting; 3] = [
        RepositorySetting::Model,
        RepositorySetting::Effort,
        RepositorySetting::SessionTimeout,
    ];

    /// Its key in a config file and in front matter.
    pub const fn name(self) -> &'static str {
        match self {
            RepositorySetting::Model => "model",
            RepositorySetting::Effort => "effort",
            RepositorySetting::SessionTimeout => "session-timeout",
        }
    }

    /// The setting whose key is `key`, if it is one of these.
    pub fn named(key: &str) -> Option<RepositorySetting> {
        RepositorySetting::ALL
            .into_iter()
            .find(|setting| setting.name() == key)
    }

    /// Their keys, as a list in an error: "`model`, `effort`, …".
    pub fn keys() -> String {
        format!(
            "`{}`",
            RepositorySetting::ALL
                .map(RepositorySetting::name)
                .join("`, `")
        )
    }
}

impl SessionSetting {
    pub const ALL: [SessionSetting; 5] = [
        SessionSetting::Repository(RepositorySetting::Model),
        SessionSetting::Repository(RepositorySetting::Effort),
        SessionSetting::Repository(RepositorySetting::SessionTimeout),
        SessionSetting::SessionEnv,
        SessionSetting::SessionPassEnv,
    ];

    /// Its key in a config file.
    pub const fn name(self) -> &'static str {
        match self {
            SessionSetting::Repository(setting) => setting.name(),
            SessionSetting::SessionEnv => "session-env",
            SessionSetting::SessionPassEnv => "session-pass-env",
        }
    }

    /// The setting whose key is `key`, if it is one of these.
    pub fn named(key: &str) -> Option<SessionSetting> {
        SessionSetting::ALL
            .into_iter()
            .find(|setting| setting.name() == key)
    }
}

impl Setting {
    pub const MODEL: Setting =
        Setting::Session(SessionSetting::Repository(RepositorySetting::Model));
    pub const EFFORT: Setting =
        Setting::Session(SessionSetting::Repository(RepositorySetting::Effort));
    pub const SESSION_TIMEOUT: Setting = Setting::Session(SessionSetting::Repository(
        RepositorySetting::SessionTimeout,
    ));
    pub const SESSION_ENV: Setting = Setting::Session(SessionSetting::SessionEnv);
    pub const SESSION_PASS_ENV: Setting = Setting::Session(SessionSetting::SessionPassEnv);

    /// Its key in a config file.
    pub const fn name(self) -> &'static str {
        match self {
            Setting::Session(setting) => setting.name(),
            Setting::Maintenance => MAINTENANCE,
        }
    }
}

/// The key of the `maintenance` setting.
pub const MAINTENANCE: &str = "maintenance";

/// The key of the operator's mapping of a scorer's session settings.
pub const SCORER: &str = "scorer";

/// The key of the `setup` mapping.
pub const SETUP: &str = "setup";

impl std::str::FromStr for Setting {
    type Err = String;

    fn from_str(name: &str) -> Result<Setting, String> {
        match name {
            MAINTENANCE => Ok(Setting::Maintenance),
            name => SessionSetting::named(name)
                .map(Setting::Session)
                .ok_or_else(|| format!("{name:?} is not a session's setting")),
        }
    }
}

impl Serialize for Setting {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Setting {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Setting, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// The `maintenance` setting: the maintenance command each session's clone
/// is made ready with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Maintenance {
    /// Runs nothing. Set in a layer, it wins over a command set below it.
    Empty,
    Command(MaintenanceCommand),
}

/// A maintenance command, never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaintenanceCommand(String);

impl MaintenanceCommand {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An empty string is [`Maintenance::Empty`].
impl From<String> for Maintenance {
    fn from(text: String) -> Maintenance {
        if text.is_empty() {
            Maintenance::Empty
        } else {
            Maintenance::Command(MaintenanceCommand(text))
        }
    }
}

/// The `setup` table's `command`: the setup command the environment is
/// built with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setup {
    /// Builds no environment. Set in a layer, it wins over a command set
    /// below it.
    Empty,
    Command(SetupCommand),
}

/// A setup command, never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupCommand(String);

impl SetupCommand {
    /// `None` for an empty `text`.
    pub fn new(text: String) -> Option<SetupCommand> {
        (!text.is_empty()).then_some(SetupCommand(text))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An empty string is [`Setup::Empty`].
impl From<String> for Setup {
    fn from(text: String) -> Setup {
        SetupCommand::new(text).map_or(Setup::Empty, Setup::Command)
    }
}

/// The `setup` table one layer sets, `None` where it sets a key not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SetupPartial {
    pub command: Option<Setup>,
    pub max_age: Option<Duration>,
    pub timeout: Option<Duration>,
}

/// What the environment is built with, when there is a setup command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupSettings {
    pub command: SetupCommand,
    /// The environment grown older than this is built again.
    pub max_age: Duration,
    /// A build still running after this long fails.
    pub timeout: Duration,
}

/// The model, effort and session timeout one layer sets, `None` where it
/// sets none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Partial {
    pub model: Option<Model>,
    pub effort: Option<Effort>,
    pub session_timeout: Option<Duration>,
}

/// The whole-pipeline settings one layer sets, `None` where it sets none:
/// those that are no session setting.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PipelineSettings {
    pub maintenance: Option<Maintenance>,
    pub setup: SetupPartial,
}

/// The operator's settings for sessions, each of its layers kept apart.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct WorkSettings {
    pub flags_and_env: Partial,
    /// The operator's config file, but for the settings `flags_and_env`
    /// sets.
    pub file: Partial,
    /// The whole-pipeline settings the flags and environment variables set.
    pub pipeline_flags_and_env: PipelineSettings,
    /// The whole-pipeline settings the operator's config file sets, but for
    /// those `pipeline_flags_and_env` sets.
    pub pipeline_file: PipelineSettings,
    /// The layers the whole pipeline's `session-env` and
    /// `session-pass-env` came from.
    pub env_layers: EnvLayers,
}

/// The layers `session-env` and `session-pass-env` came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnvLayers {
    pub set: Layer,
    pub pass: Layer,
}

impl Default for EnvLayers {
    fn default() -> EnvLayers {
        EnvLayers {
            set: Layer::Linewright,
            pass: Layer::Linewright,
        }
    }
}

/// The repository's settings for sessions: those of its `config.yaml`.
#[derive(Clone, Debug, Default)]
pub struct RepoSettings {
    pub(crate) top: Partial,
    pub(crate) pipeline: PipelineSettings,
    /// `session-env`'s values by name, each one that an environment can
    /// hold, a setting apart from the operator's.
    pub(crate) session_env: Option<BTreeMap<String, String>>,
    /// `session-pass-env`, a setting apart from the operator's.
    pub(crate) session_pass_env: Option<PassEnv>,
}

/// The environment each session is given.
#[derive(Clone, Debug, Default)]
pub struct Environments {
    /// The whole pipeline's, which a build of the environment is given too.
    pub pipeline: Arc<Given>,
}

/// Linewright's environment, split by what the sessions are given.
#[derive(Debug, Default)]
pub struct Split {
    pub environments: Environments,
    /// The names of the variables the whole pipeline's sessions are not
    /// given, sorted, but for those Linewright sets for sessions itself.
    pub withheld: Vec<String>,
    /// The names the whole pipeline's `session-env` sets, sorted.
    pub set: Vec<String>,
}

/// The setting a session's timeout came from, the one that would give the
/// next run longer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeoutSetting {
    /// The whole pipeline's `session-timeout`.
    Pipeline,
    /// `session-timeout` in a trial's configuration.
    Configuration,
}

impl fmt::Display for TimeoutSetting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TimeoutSetting::Pipeline => f.write_str("`session-timeout`"),
            TimeoutSetting::Configuration => f.write_str("`session-timeout` in the configuration"),
        }
    }
}

/// What one run's sessions run with.
#[derive(Clone, Debug)]
pub struct SessionSettings {
    pub model: Sourced<Model>,
    pub effort: Sourced<Effort>,
    pub session_timeout: Sourced<Duration>,
    pub timeout_setting: TimeoutSetting,
    /// The maintenance command, which runs within its session's timeout,
    /// `session_timeout`, having none of its own.
    pub maintenance: Sourced<Maintenance>,
    pub environment: Arc<Given>,
    pub env_layers: EnvLayers,
}

impl SessionSettings {
    /// The model, effort and session timeout these hold, as one layer
    /// would set them.
    pub fn chosen(&self) -> Partial {
        Partial {
            model: Some(self.model.value.clone()),
            effort: Some(self.effort.value),
            session_timeout: Some(self.session_timeout.value),
        }
    }

    /// These with each of `model`, `effort` and `session-timeout` that `by`
    /// sets in place of the value they hold, as the configuration's.
    #[must_use]
    pub fn overridden(self, by: &Partial) -> SessionSettings {
        let (session_timeout, timeout_setting) = match by.session_timeout {
            Some(timeout) => (
                Sourced::new(timeout, Layer::Configuration),
                TimeoutSetting::Configuration,
            ),
            None => (self.session_timeout, self.timeout_setting),
        };
        SessionSettings {
            model: by.model.clone().map_or(self.model, |model| {
                Sourced::new(model, Layer::Configuration)
            }),
            effort: by.effort.map_or(self.effort, |effort| {
                Sourced::new(effort, Layer::Configuration)
            }),
            session_timeout,
            timeout_setting,
            ..self
        }
    }

    /// Where each setting came from.
    pub fn sources(&self) -> BTreeMap<Setting, Layer> {
        BTreeMap::from([
            (Setting::MODEL, self.model.layer),
            (Setting::EFFORT, self.effort.layer),
            (Setting::SESSION_TIMEOUT, self.session_timeout.layer),
            (Setting::Maintenance, self.maintenance.layer),
            (Setting::SESSION_ENV, self.env_layers.set),
            (Setting::SESSION_PASS_ENV, self.env_layers.pass),
        ])
    }
}

/// The session settings of the operator's `scorer` mapping, each `None`
/// where it leaves the setting out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScorerSettings {
    pub settings: Partial,
    pub session_env: Option<SetEnv>,
    pub session_pass_env: Option<PassEnv>,
}

/// What a worker's sessions run with, and where each setting came from.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub model: Sourced<Model>,
    pub effort: Sourced<Effort>,
    pub session_timeout: Sourced<Duration>,
    pub timeout_setting: TimeoutSetting,
    pub maintenance: Sourced<Maintenance>,
    /// The variables of Linewright's environment that the session is
    /// given, and the values set in it.
    pub session_env: SessionEnv,
    pub env_layers: EnvLayers,
}

impl Resolved {
    /// Where each setting came from.
    pub fn sources(&self) -> BTreeMap<Setting, Layer> {
        BTreeMap::from([
            (Setting::MODEL, self.model.layer),
            (Setting::EFFORT, self.effort.layer),
            (Setting::SESSION_TIMEOUT, self.session_timeout.layer),
            (Setting::Maintenance, self.maintenance.layer),
            (Setting::SESSION_ENV, self.env_layers.set),
            (Setting::SESSION_PASS_ENV, self.env_layers.pass),
        ])
    }

    /// These as a session takes them, given `environment`, what
    /// [`SessionEnv::split`] gives of Linewright's environment by
    /// `session_env`.
    pub fn settings(self, environment: Arc<Given>) -> SessionSettings {
        SessionSettings {
            model: self.model,
            effort: self.effort,
            session_timeout: self.session_timeout,
            timeout_setting: self.timeout_setting,
            maintenance: self.maintenance,
            environment,
            env_layers: self.env_layers,
        }
    }
}

/// A wrong value of the repository's `session-env` or `session-pass-env`
/// beside the operator's.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct SettingProblem(pub String);

/// One layer's settings for a run.
#[derive(Clone, Copy)]
struct Rung<'a> {
    settings: &'a Partial,
    layer: Layer,
    /// What a timeout from here is.
    timeout_setting: TimeoutSetting,
}

impl<'a> Rung<'a> {
    fn new(settings: &'a Partial, layer: Layer, timeout_setting: TimeoutSetting) -> Rung<'a> {
        Rung {
            settings,
            layer,
            timeout_setting,
        }
    }
}

/// The first value `get` finds on `ladder`, and the rung it found it on.
fn first<'a, T>(
    ladder: &[Rung<'a>],
    get: impl Fn(&'a Partial) -> Option<T>,
) -> Option<(T, Rung<'a>)> {
    ladder
        .iter()
        .find_map(|&rung| Some((get(rung.settings)?, rung)))
}

/// The operator's settings for sessions, as a command that starts them
/// takes them: what each run's settings are taken from.
#[derive(Clone, Debug)]
pub struct SessionWork {
    layers: WorkSettings,
    /// The whole pipeline's model, from the operator's layers.
    model: Model,
}

/// The operator's layers set no `model`, which a session needs.
#[derive(Debug, thiserror::Error)]
#[error(
    "`model` is required to start a session: set it with `--model`, `LINEWRIGHT_MODEL` or \
     `model` in the operator's config file"
)]
pub struct MissingModel;

impl SessionWork {
    /// The operator's settings for sessions when its flags and environment
    /// set `model` and nothing else.
    pub fn with_model(model: Model) -> SessionWork {
        SessionWork {
            layers: WorkSettings {
                flags_and_env: Partial {
                    model: Some(model.clone()),
                    ..Partial::default()
                },
                ..WorkSettings::default()
            },
            model,
        }
    }

    /// A session setting takes the first value set among: the flags and
    /// environment, the repository's file, the operator's file, and the
    /// default, which for `model` is the whole pipeline's and for `effort`
    /// is medium. `maintenance` takes the first among the flags and
    /// environment, the repository's file, the operator's file, and the
    /// default.
    pub fn for_session(&self, repo: &RepoSettings, environments: &Environments) -> SessionSettings {
        let ladder = [
            Rung::new(
                &self.layers.flags_and_env,
                Layer::Operator,
                TimeoutSetting::Pipeline,
            ),
            Rung::new(&repo.top, Layer::Repository, TimeoutSetting::Pipeline),
            Rung::new(&self.layers.file, Layer::Operator, TimeoutSetting::Pipeline),
        ];
        self.resolve(&ladder, repo, SessionEnv::default(), self.layers.env_layers)
            .settings(environments.pipeline.clone())
    }

    /// `maintenance`, from the first among the flags and environment, the
    /// repository's file, the operator's file, and the default.
    fn maintenance(&self, repo: &RepoSettings) -> Sourced<Maintenance> {
        [
            (&self.layers.pipeline_flags_and_env, Layer::Operator),
            (&repo.pipeline, Layer::Repository),
            (&self.layers.pipeline_file, Layer::Operator),
        ]
        .into_iter()
        .find_map(|(pipeline, layer)| Some(Sourced::new(pipeline.maintenance.clone()?, layer)))
        .unwrap_or(Sourced::new(Maintenance::Empty, Layer::Linewright))
    }

    /// What the sessions of the worker that gives `worker` run with, and
    /// where each setting came from, where `repo` is the repository's
    /// `config.yaml`, `operator_env` the operator's `session-env` and
    /// `session-pass-env`, and `configuration` a trial's configuration.
    ///
    /// `model`, `effort` and `session-timeout` take the first value set
    /// among: the configuration, the worker, the flags and environment,
    /// the repository's file, the operator's file and the default.
    /// `maintenance` is the whole pipeline's, as [`SessionWork::for_session`]
    /// takes it. The repository's `session-env` and `session-pass-env` are
    /// the worker's, or else `config.yaml`'s: the session is given the
    /// variables that the repository's `session-pass-env` names, and the
    /// values of the operator's `session-env` and of the repository's.
    ///
    /// # Errors
    ///
    /// The first wrong value of the repository's `session-env` and
    /// `session-pass-env` beside the operator's.
    pub fn for_worker(
        &self,
        worker: &WorkerSettings,
        repo: &RepoSettings,
        operator_env: &OperatorEnv,
        configuration: Option<&Partial>,
    ) -> Result<Resolved, SettingProblem> {
        let none = Partial::default();
        let ladder = [
            Rung::new(
                configuration.unwrap_or(&none),
                Layer::Configuration,
                TimeoutSetting::Configuration,
            ),
            Rung::new(&worker.settings, Layer::Worker, TimeoutSetting::Pipeline),
            Rung::new(
                &self.layers.flags_and_env,
                Layer::Operator,
                TimeoutSetting::Pipeline,
            ),
            Rung::new(&repo.top, Layer::Repository, TimeoutSetting::Pipeline),
            Rung::new(&self.layers.file, Layer::Operator, TimeoutSetting::Pipeline),
        ];
        let given_by = |by_worker: bool, by_repository: bool| {
            if by_worker {
                Some(Layer::Worker)
            } else if by_repository {
                Some(Layer::Repository)
            } else {
                None
            }
        };
        let set = worker.session_env.as_ref().or(repo.session_env.as_ref());
        let pass = worker
            .session_pass_env
            .as_ref()
            .or(repo.session_pass_env.as_ref());
        let env_layers = EnvLayers {
            set: given_by(worker.session_env.is_some(), repo.session_env.is_some())
                .unwrap_or(self.layers.env_layers.set),
            pass: given_by(
                worker.session_pass_env.is_some(),
                repo.session_pass_env.is_some(),
            )
            .unwrap_or(Layer::Linewright),
        };
        let session_env = operator_env
            .for_repository(set, pass)
            .map_err(SettingProblem)?;
        Ok(self.resolve(&ladder, repo, session_env, env_layers))
    }

    /// What a scorer's session runs with, and where each setting came
    /// from, where `scorer` is the operator's `scorer` mapping, `repo` the
    /// repository's `config.yaml` and `operator_env` the operator's
    /// `session-env` and `session-pass-env`.
    ///
    /// `model`, `effort` and `session-timeout` take the first value set
    /// among: the `scorer` mapping, the flags and environment, the
    /// repository's file, the operator's file and the default.
    /// `maintenance` is the whole pipeline's. The mapping's `session-env`
    /// and `session-pass-env` take the place of the repository's: the
    /// session is given the variables that the mapping's
    /// `session-pass-env` names, and the values of the operator's
    /// `session-env` and of the mapping's, the mapping's where both set a
    /// name.
    pub fn for_scorer(
        &self,
        scorer: &ScorerSettings,
        repo: &RepoSettings,
        operator_env: &OperatorEnv,
    ) -> Resolved {
        let ladder = [
            Rung::new(&scorer.settings, Layer::Operator, TimeoutSetting::Pipeline),
            Rung::new(
                &self.layers.flags_and_env,
                Layer::Operator,
                TimeoutSetting::Pipeline,
            ),
            Rung::new(&repo.top, Layer::Repository, TimeoutSetting::Pipeline),
            Rung::new(&self.layers.file, Layer::Operator, TimeoutSetting::Pipeline),
        ];
        self.resolve(
            &ladder,
            repo,
            operator_env.for_scorer(
                scorer.session_env.as_ref(),
                scorer.session_pass_env.as_ref(),
            ),
            EnvLayers {
                set: Layer::Operator,
                pass: if scorer.session_pass_env.is_some() {
                    Layer::Operator
                } else {
                    Layer::Linewright
                },
            },
        )
    }

    /// Each of `model`, `effort` and `session-timeout` from the first rung
    /// of `ladder` that sets it, else its default, with the whole
    /// pipeline's `maintenance`, and `session_env` and `env_layers` as
    /// given.
    fn resolve(
        &self,
        ladder: &[Rung<'_>],
        repo: &RepoSettings,
        session_env: SessionEnv,
        env_layers: EnvLayers,
    ) -> Resolved {
        let model = first(ladder, |partial| partial.model.clone()).map_or_else(
            || Sourced::new(self.model.clone(), Layer::Operator),
            |(model, rung)| Sourced::new(model, rung.layer),
        );
        let effort = first(ladder, |partial| partial.effort).map_or(
            Sourced::new(Effort::Medium, Layer::Linewright),
            |(effort, rung)| Sourced::new(effort, rung.layer),
        );
        let (session_timeout, timeout_setting) =
            match first(ladder, |partial| partial.session_timeout) {
                Some((timeout, rung)) => (Sourced::new(timeout, rung.layer), rung.timeout_setting),
                None => (
                    Sourced::new(SESSION_TIMEOUT, Layer::Linewright),
                    TimeoutSetting::Pipeline,
                ),
            };
        Resolved {
            model,
            effort,
            session_timeout,
            timeout_setting,
            maintenance: self.maintenance(repo),
            session_env,
            env_layers,
        }
    }

    /// The operator's layers these were resolved from.
    pub fn layers(&self) -> &WorkSettings {
        &self.layers
    }

    /// As [`WorkSettings::setup`].
    pub fn setup(&self, repo: &RepoSettings) -> Option<SetupSettings> {
        self.layers.setup(repo)
    }

    /// As [`WorkSettings::setup_max_age`].
    pub fn setup_max_age(&self, repo: &RepoSettings) -> Duration {
        self.layers.setup_max_age(repo)
    }

    /// As [`WorkSettings::environments`].
    pub fn environments(
        &self,
        operator_env: &OperatorEnv,
        environment: impl IntoIterator<Item = (OsString, OsString)>,
        set_by_linewright: &[&str],
    ) -> Split {
        self.layers
            .environments(operator_env, environment, set_by_linewright)
    }
}

impl WorkSettings {
    /// These, as a command that starts sessions takes them.
    ///
    /// # Errors
    ///
    /// When neither the flags and environment nor the operator's file set
    /// `model`.
    pub fn for_sessions(self) -> Result<SessionWork, MissingModel> {
        let model = self
            .flags_and_env
            .model
            .clone()
            .or_else(|| self.file.model.clone())
            .ok_or(MissingModel)?;
        Ok(SessionWork {
            layers: self,
            model,
        })
    }

    /// The `setup` table, each key from the first layer that sets it: the
    /// flags and environment, the repository's file, the operator's file,
    /// and the default. `None` without a setup command.
    pub fn setup(&self, repo: &RepoSettings) -> Option<SetupSettings> {
        let layers = self.setup_layers(repo);
        let Setup::Command(command) = layers.iter().find_map(|layer| layer.command.clone())? else {
            return None;
        };
        Some(SetupSettings {
            command,
            max_age: self.setup_max_age(repo),
            timeout: first_set(&layers, |layer| layer.timeout).unwrap_or(SETUP_TIMEOUT),
        })
    }

    /// `setup.max-age`, from the first layer that sets it, as
    /// [`WorkSettings::setup`] takes it, whether or not there is a setup
    /// command.
    pub fn setup_max_age(&self, repo: &RepoSettings) -> Duration {
        first_set(&self.setup_layers(repo), |layer| layer.max_age).unwrap_or(SETUP_MAX_AGE)
    }

    /// The layers of the `setup` mapping, highest first.
    fn setup_layers<'a>(&'a self, repo: &'a RepoSettings) -> [&'a SetupPartial; 3] {
        [
            &self.pipeline_flags_and_env.setup,
            &repo.pipeline.setup,
            &self.pipeline_file.setup,
        ]
    }

    /// Splits `environment` by what the sessions are given: the whole
    /// pipeline's, by the operator's `operator_env`. `set_by_linewright`
    /// names the variables Linewright sets for sessions itself, which are
    /// not withheld.
    pub fn environments(
        &self,
        operator_env: &OperatorEnv,
        environment: impl IntoIterator<Item = (OsString, OsString)>,
        set_by_linewright: &[&str],
    ) -> Split {
        let pipeline = operator_env.split(environment, set_by_linewright);
        Split {
            environments: Environments {
                pipeline: Arc::new(pipeline.given),
            },
            withheld: pipeline.withheld,
            set: operator_env.set_names(),
        }
    }
}

fn first_set(
    layers: &[&SetupPartial],
    get: fn(&SetupPartial) -> Option<Duration>,
) -> Option<Duration> {
    layers.iter().find_map(|layer| get(layer))
}
