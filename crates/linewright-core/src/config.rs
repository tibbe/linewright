use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::TimeDelta;
use clap::{ArgAction, Args, Parser, Subcommand};

use crate::access::people::{ManagerName, NotAManager};
use crate::access::providers::{
    self, ClientId, ClientSecret, GitHub, GitHubEndpoints, Google, GoogleEndpoints, Provider,
    Providers, SignUpDomains, SignUpOrgs,
};
use crate::benchmarks::{BenchmarkId, BenchmarkRunId, ConfigurationId, Repetitions, TaskId};
use crate::cost::Money;
use crate::daily_cost::Limit;
use crate::domain::{Number, Repo, Timestamp};
use crate::drain::Timeout;
use crate::harness::{HarnessKind, Programs};
use crate::host::PublicUrl;
use crate::layer::{self, Layer};
use crate::listening::Address;
use crate::logs::Which;
use crate::name::Name;
use crate::pipeline::StageName;
use crate::prompts;
use crate::runs::{RepoWorkDir, RunId};
use crate::secrets;
use crate::session_env::{OperatorEnv, PassEnv, SetEnv};
use crate::settings_file::{self, Value};
use crate::variable_names::{self, VariableNames};
use crate::webhook::{self, Webhooks};
use crate::work_settings::{
    Effort, EnvLayers, MAINTENANCE, Maintenance, Model, Partial, PipelineSettings, RepoSettings,
    RepositorySetting, SCORER, SETUP, ScorerSettings, SessionSetting, SessionWork, Setup,
    SetupPartial, WorkSettings,
};

/// Where the web UI is served, where people reach it, and how it signs
/// them in.
#[derive(Clone, Debug)]
pub struct Ui {
    pub address: Address,
    pub public_url: PublicUrl,
    pub providers: Providers,
    pub manager: Option<ManagerName>,
}

#[derive(Parser, Debug)]
#[command(
    name = crate::COMMAND,
    about = "A spec-driven software factory"
)]
pub struct Cli {
    #[command(subcommand)]
    pub invocation: Invocation,
    #[command(flatten)]
    pub settings: Settings,
}

/// What `lw` is run for: a command of the operator's, or Linewright's own
/// wrapper for its sessions, which reads no settings.
#[derive(Subcommand, Debug)]
pub enum Invocation {
    /// Run PROGRAM, and end everything it starts once it ends or `serve`
    /// ends it (`crate::contain`).
    #[command(hide = true)]
    Contain {
        #[arg(last = true, required = true, value_name = "PROGRAM")]
        program: Vec<std::ffi::OsString>,
    },
    #[command(flatten)]
    Command(Command),
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Poll the repository until drained or stopped.
    Serve,
    /// Tell the running `serve` to drain.
    ///
    /// `serve` claims no item and starts no run, and exits once no run is in
    /// flight. Prints the runs it waits for and each as it ends, and returns
    /// once `serve` has exited.
    Drain {
        /// Return once `serve` has taken the request.
        #[arg(long)]
        no_wait: bool,
        /// After this long, such as 2h, the drain becomes a stop: the runs in
        /// flight are cancelled, keeping their unfinished work. Replaces the
        /// deadline of a drain already under way.
        #[arg(long, value_name = "DURATION", value_parser = Timeout::parse)]
        timeout: Option<Timeout>,
        /// Print one JSON object per line.
        #[arg(long)]
        json: bool,
    },
    /// Show what the running `serve` is doing and what holds it back.
    Status {
        /// Print `serve`'s answer as JSON, as it sent it.
        #[arg(long)]
        json: bool,
    },
    /// List the runs, newest first: all of them, or issue or pull request
    /// #N's.
    Runs {
        /// Only the runs on issue or pull request #N.
        #[arg(value_name = "N")]
        item: Option<u64>,
        /// Only the runs that went through this stage.
        #[arg(long)]
        stage: Option<String>,
        /// Only the runs started since this time, as RFC 3339
        /// (2026-10-14T12:00:00Z) or a date (2026-10-14) in UTC, or this
        /// long ago (2h).
        #[arg(long, value_parser = parse_since)]
        since: Option<Since>,
        /// At most this many runs, the newest.
        #[arg(long)]
        limit: Option<usize>,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show where issue or pull request #N stands and what Linewright waits
    /// for before it acts on it next.
    Explain {
        #[arg(value_name = "N")]
        number: u64,
        /// Print `serve`'s answer as JSON, as it sent it.
        #[arg(long)]
        json: bool,
    },
    /// Show the transcript of the run that works on issue or pull request
    /// #N, else of the run that waits on it, else of its latest run that
    /// started a session.
    Logs {
        #[command(flatten)]
        which: Which,
        /// Show everything the transcript holds: also the thinking, each
        /// tool's full input and result, the brief and follow-ups, and the
        /// harness's other events.
        #[arg(long)]
        verbose: bool,
        /// Print one JSON object per transcript entry and line.
        #[arg(long)]
        json: bool,
        /// Show the transcript so far, then each entry as it happens, until
        /// the run ends.
        #[arg(long)]
        follow: bool,
    },
    /// Write run ID, such as 1234, into DIR as the output of a
    /// trial gives its run: its outcome, its record and its sessions, as
    /// they are now.
    Export {
        id: RunId,
        /// Made if missing, and refused unless empty.
        dir: PathBuf,
    },
    #[command(about = "Resume the failed run ID: it goes on from where it failed.")]
    Resume {
        id: RunId,
        #[arg(long, help = "Print serve's answer as JSON, as it sent it.")]
        json: bool,
    },
    #[command(about = "Discard the failed run ID: its clone is removed, and it cannot be resumed.")]
    Discard {
        id: RunId,
        #[arg(long, help = "Print serve's answer as JSON, as it sent it.")]
        json: bool,
    },
    /// Check the pipeline in DIR as `serve` would.
    ///
    /// Needs neither `serve` nor the network. Prints each problem with its
    /// file, and fails if it found any.
    Validate {
        #[arg(
            default_value = ".linewright",
            help = "The directory of Linewright's files."
        )]
        dir: PathBuf,
    },
    /// Show the environment and the output of its builds: the latest, and
    /// the latest that failed when the latest succeeded. `environment
    /// rebuild` asks `serve` to build it now.
    #[command(args_conflicts_with_subcommands = true)]
    Environment {
        #[command(subcommand)]
        command: Option<EnvironmentCommand>,
        /// Show a build in progress so far, then follow it until it ends.
        #[arg(long)]
        follow: bool,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Capture run ID, such as 1234, as a task named NAME in the
    /// benchmark BENCHMARK, in `tasks/` under the work directory, and write
    /// the task's ID.
    Capture {
        id: RunId,
        /// The ID of the benchmark the task goes into: one of the run's stage.
        #[arg(long)]
        benchmark: BenchmarkId,
        /// The task's name, kept clean, and refused when it is no name.
        #[arg(long)]
        name: Name,
        /// What a good result is, as `criteria.md` in the task: refused
        /// when it holds only white space.
        #[arg(long, value_name = "FILE")]
        criteria: PathBuf,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List the benchmarks, each with its ID, its stage and how many tasks it
    /// holds.
    Benchmarks {
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Benchmarks: `benchmark show` shows one, `benchmark add` makes one,
    /// `benchmark rename` renames one, `benchmark edit-task` changes a task of
    /// one, and `benchmark remove-task` removes a task from one.
    Benchmark {
        #[command(subcommand)]
        command: BenchmarkCommand,
    },
    /// Benchmark runs: `benchmark-run show` shows one, `benchmark-run launch`
    /// launches one, `benchmark-run rename-configuration` renames a
    /// configuration of one, and `benchmark-run cancel` cancels one.
    BenchmarkRun {
        #[command(subcommand)]
        command: BenchmarkRunCommand,
    },
}

#[derive(Subcommand, Debug)]
pub enum BenchmarkRunCommand {
    /// Show the benchmark run ID: its state, its configurations with their
    /// IDs, its trials and its results.
    Show {
        id: BenchmarkRunId,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Launch a benchmark run on the tasks of the benchmark whose ID is
    /// BENCHMARK, under `as-is` and each configuration given.
    Launch {
        benchmark: BenchmarkId,
        /// A configuration named NAME, the text before the first `=`, laid
        /// out in the directory DIR as a repository's `.linewright/`: its
        /// `config.yaml`.
        #[arg(long = "configuration", value_name = "NAME=DIR", value_parser = parse_configuration)]
        configurations: Vec<(Name, PathBuf)>,
        /// How many trials to make of each task under each configuration.
        #[arg(long, value_name = "N", default_value = "1")]
        repetitions: Repetitions,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Change the name of the configuration whose ID is CONFIGURATION, of the
    /// benchmark run ID, to NAME; `as-is`, configuration 1, keeps its name.
    RenameConfiguration {
        id: BenchmarkRunId,
        configuration: ConfigurationId,
        /// Kept clean, and refused when it is no name.
        name: Name,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Cancel the benchmark run ID.
    Cancel {
        id: BenchmarkRunId,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
}

/// A configuration given as `NAME=DIR`, NAME the text before the first `=`.
fn parse_configuration(value: &str) -> Result<(Name, PathBuf), String> {
    let (name, dir) = value
        .split_once('=')
        .ok_or_else(|| format!("{value:?} is not NAME=DIR"))?;
    if dir.is_empty() {
        return Err(format!("{value:?} names no directory"));
    }
    Ok((
        Name::parse(name).map_err(|e| e.to_string())?,
        PathBuf::from(dir),
    ))
}

#[derive(Subcommand, Debug)]
pub enum BenchmarkCommand {
    /// Show the benchmark whose ID is BENCHMARK: its tasks with their IDs and
    /// criteria, and its benchmark runs.
    Show {
        benchmark: BenchmarkId,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Make the benchmark NAME, of STAGE, or of the whole pipeline without
    /// `--stage`, and write its ID.
    Add {
        /// Kept clean, and refused when it is no name.
        name: Name,
        /// An agent stage or a group of the pipeline, by its name.
        #[arg(long)]
        stage: Option<StageName>,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Change the name of the benchmark whose ID is BENCHMARK to NAME.
    Rename {
        benchmark: BenchmarkId,
        /// Kept clean, and refused when it is no name.
        name: Name,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Change the name, the criteria, or both, of the task whose ID is TASK
    /// in the benchmark whose ID is BENCHMARK.
    #[command(group = clap::ArgGroup::new("change").required(true).multiple(true))]
    EditTask {
        benchmark: BenchmarkId,
        task: TaskId,
        /// The task's new name, kept clean, and refused when it is no name.
        #[arg(long, group = "change")]
        name: Option<Name>,
        /// The file that holds the task's new criteria.
        #[arg(long, value_name = "FILE", group = "change")]
        criteria: Option<PathBuf>,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Remove the task whose ID is TASK from the benchmark whose ID is
    /// BENCHMARK, and with it the task's directory.
    RemoveTask {
        benchmark: BenchmarkId,
        task: TaskId,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
}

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
#[derive(Args, Debug)]
#[group(required = true, multiple = true)]
struct WhichArgs {
    /// The run's issue or pull request.
    #[arg(value_name = "N")]
    item: Option<u64>,
    /// Another run, by its run ID, such as 1234.
    #[arg(long, value_name = "ID")]
    run: Option<RunId>,
}

impl clap::FromArgMatches for Which {
    fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Which, clap::Error> {
        let args = WhichArgs::from_arg_matches(matches)?;
        Which::new(args.item.map(Number), args.run)
            .map_err(|e| clap::Error::raw(clap::error::ErrorKind::MissingRequiredArgument, e))
    }

    fn update_from_arg_matches(&mut self, matches: &clap::ArgMatches) -> Result<(), clap::Error> {
        *self = Which::from_arg_matches(matches)?;
        Ok(())
    }
}

impl Args for Which {
    fn augment_args(command: clap::Command) -> clap::Command {
        WhichArgs::augment_args(command)
    }

    fn augment_args_for_update(command: clap::Command) -> clap::Command {
        WhichArgs::augment_args_for_update(command)
    }
}

#[derive(Subcommand, Debug)]
pub enum EnvironmentCommand {
    /// Ask the running `serve` to build the environment, and return once
    /// the build ends, with a non-zero status when it fails.
    Rebuild {
        /// Return once `serve` has taken the request.
        #[arg(long)]
        no_wait: bool,
        /// Print one JSON object per line.
        #[arg(long)]
        json: bool,
    },
}

/// The settings as flags, unparsed: a string, or a string per entry for a
/// table.
#[derive(Args, Debug, Default)]
pub struct Settings {
    /// The YAML config file [default: linewright.yaml in the working directory]
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,
    /// The repository, `owner/name` (required)
    #[arg(long, global = true)]
    pub repo: Option<String>,
    /// How often to poll [default: 60s]
    #[arg(long, global = true)]
    pub poll_interval: Option<String>,
    /// The host and port `serve` listens on for webhook deliveries
    /// [default: 0.0.0.0:8080 with `LINEWRIGHT_WEBHOOK_SECRET` set, none
    /// without it]
    #[arg(long, global = true)]
    pub webhook_address: Option<String>,
    /// The host and port `serve` serves the web UI on, while `public-url`
    /// is set [default: 127.0.0.1:8081]
    #[arg(long, global = true)]
    pub ui_address: Option<String>,
    /// The HTTPS URL people reach the web UI at [default: none: no web UI]
    #[arg(long, global = true, value_name = "URL")]
    pub public_url: Option<String>,
    /// The client ID Google gave Linewright, its secret in
    /// `LINEWRIGHT_GOOGLE_CLIENT_SECRET` [default: none: no sign-in with
    /// Google]
    #[arg(long, global = true)]
    pub google_client_id: Option<String>,
    /// The domains whose verified Google emails may sign in,
    /// comma-separated, and added to those the environment and the config
    /// file give [default: none]
    #[arg(long, global = true, value_name = "DOMAINS")]
    pub google_signup_domains: Option<String>,
    /// The client ID GitHub gave Linewright, its secret in
    /// `LINEWRIGHT_GITHUB_CLIENT_SECRET` [default: none: no sign-in with
    /// GitHub]
    #[arg(long, global = true)]
    pub github_client_id: Option<String>,
    /// The GitHub organizations, and `org/team` for a team, whose members
    /// may sign in, comma-separated, and added to those the
    /// environment and the config file give [default: none]
    #[arg(long, global = true, value_name = "ORGS")]
    pub github_signup_orgs: Option<String>,
    /// The identity that is always a manager: `google:EMAIL` or
    /// `github:LOGIN` [default: none]
    #[arg(long, global = true, value_name = "IDENTITY")]
    pub manager: Option<String>,
    /// How long a finished item stays in the board's Done column [default: 7d]
    #[arg(long, global = true)]
    pub done_window: Option<String>,
    /// The ceiling on runs in flight [default: 4]
    #[arg(long, global = true)]
    pub max_runs: Option<String>,
    /// The day's cost in US dollars, above 0, at which no run starts until
    /// the next 00:00 UTC [default: none: no limit]
    #[arg(long, global = true, value_name = "DOLLARS")]
    pub max_daily_cost: Option<String>,
    /// The ceiling on trials and scorers of benchmark runs in flight
    /// [default: 1]
    #[arg(long, global = true)]
    pub max_trials: Option<String>,
    /// Where clones and session transcripts go [default: linewright/ under the user's data directory]
    #[arg(long, global = true)]
    pub work_dir: Option<String>,
    /// The model of every session (required, for `serve`)
    #[arg(long, global = true)]
    pub model: Option<String>,
    /// How hard the agent thinks: `low`, `medium`, `high`, `xhigh` or `max`,
    /// in every session [default: medium]
    #[arg(long, global = true)]
    pub effort: Option<String>,
    /// A variable to set in agent sessions, its value taken as written and
    /// replacing a passed variable of the same name; given once per
    /// variable, and added to the config file's [default: none]
    #[arg(long, global = true, value_name = "NAME=VALUE", action = ArgAction::Append)]
    pub session_env: Vec<String>,
    /// The variables of Linewright's environment that agent sessions are given
    /// besides the ones they always get, comma-separated, and added to those
    /// the environment and the config file name; a name ending in `*` names
    /// every variable with that prefix [default: none]
    #[arg(long, global = true, value_name = "NAMES")]
    pub session_pass_env: Option<String>,
    /// The variables of Linewright's environment whose values are secrets,
    /// redacted and refused in commits, besides the ones Linewright reads a
    /// credential from, comma-separated, and added to those the environment
    /// and the config file name; a name ending in `*` names every variable
    /// with that prefix [default: none]
    #[arg(long, global = true, value_name = "NAMES")]
    pub secrets: Option<String>,
    /// Each agent session's timeout [default: 6h]
    #[arg(long, global = true)]
    pub session_timeout: Option<String>,
    /// The command that makes each agent session's clone ready before the
    /// agent's first prompt, run by `bash` [default: none]
    #[arg(long, global = true, value_name = "COMMAND")]
    pub maintenance: Option<String>,
    /// Refused, naming `--setup-command` and `--maintenance`.
    #[arg(long, global = true, hide = true, value_name = "COMMAND")]
    pub setup: Option<String>,
    /// The command that builds the environment, the repository made ready
    /// for agents' work once, that every agent session's clone starts
    /// from, run by `bash` [default: none]
    #[arg(long, global = true, value_name = "COMMAND")]
    pub setup_command: Option<String>,
    /// How old the environment grows before it is built again [default: 24h]
    #[arg(long, global = true, value_name = "DURATION")]
    pub setup_max_age: Option<String>,
    /// How long a build of the environment may run [default: 60m]
    #[arg(long, global = true, value_name = "DURATION")]
    pub setup_timeout: Option<String>,
    /// How often an unparseable result goes back to its session [default: 1]
    #[arg(long, global = true)]
    pub result_retries: Option<String>,
    /// Start work only on issues carrying this label [default: every issue]
    #[arg(long, global = true)]
    pub require_label: Option<String>,
    /// `text` or `json` [default: text on a terminal, json otherwise]
    #[arg(long, global = true)]
    pub log_format: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogFormat {
    Text,
    Json,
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
    fn path(&self) -> PathBuf {
        match self {
            ConfigFile::Read(path) => path.clone(),
            ConfigFile::NotRead { dir } => dir.join(CONFIG_FILE),
        }
    }
}

/// The operator's config file in the working directory, without `--config`.
const CONFIG_FILE: &str = "linewright.yaml";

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
#[derive(Clone, Copy, Debug)]
enum Form {
    /// Held as the text its flag takes, and also an environment variable,
    /// `LINEWRIGHT_<FLAG>`.
    Text(Text),
    /// Variables' values by name, as `session-env` holds them: a flag given
    /// once per entry, or a table in a file.
    Table,
}

/// The form of a setting held as the text its flag takes.
#[derive(Clone, Copy, Debug)]
enum Text {
    /// A string, number or boolean.
    Value,
    /// Entries separated by commas, or an array in a file, each entry
    /// being `holds`.
    List { holds: &'static str },
}

const VALUE: Form = Form::Text(Text::Value);

const fn list(holds: &'static str) -> Form {
    Form::Text(Text::List { holds })
}

/// The keys of `session-env` and `session-pass-env`.
const SESSION_ENV: &str = SessionSetting::SessionEnv.name();
const PASS_ENV: &str = SessionSetting::SessionPassEnv.name();

/// A variable's name, what `session-pass-env` and `secrets` hold.
const VARIABLE_NAME: &str = "a variable's name";

/// The form of `setting`, a session setting.
const fn session_form(setting: SessionSetting) -> Form {
    match setting {
        SessionSetting::Repository(_) => VALUE,
        SessionSetting::SessionPassEnv => list(VARIABLE_NAME),
        SessionSetting::SessionEnv => Form::Table,
    }
}

/// `setting`, a session setting, as an entry of `SETTINGS`.
const fn session_entry(setting: SessionSetting) -> (&'static str, Form) {
    (setting.name(), session_form(setting))
}

const UI_ADDRESS: &str = "ui-address";
const PUBLIC_URL: &str = "public-url";
const GOOGLE_CLIENT_ID: &str = "google-client-id";
const GOOGLE_SIGNUP_DOMAINS: &str = "google-signup-domains";
const GITHUB_CLIENT_ID: &str = "github-client-id";
const GITHUB_SIGNUP_ORGS: &str = "github-signup-orgs";
const MANAGER: &str = "manager";
const MAX_DAILY_COST: &str = "max-daily-cost";

/// `ui-address`'s default.
const UI_ADDRESS_DEFAULT: &str = "127.0.0.1:8081";

/// The `setup` table's settings.
const SETUP_COMMAND: &str = "setup.command";
const SETUP_MAX_AGE: &str = "setup.max-age";
const SETUP_TIMEOUT: &str = "setup.timeout";

/// The operator's settings, each with its form. A setting whose name holds
/// a dot is a key of the mapping named before the dot.
const SETTINGS: [(&str, Form); 28] = [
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
fn form(key: &str) -> Option<Form> {
    SETTINGS
        .iter()
        .find_map(|&(setting, form)| (setting == key).then_some(form))
}

/// The keys of the table of settings `table`, such as `command` for
/// `setup.command`: none when `table` is no table of settings.
fn table_keys(table: &str) -> Vec<&'static str> {
    SETTINGS
        .iter()
        .filter_map(|&(setting, _)| setting.strip_prefix(table)?.strip_prefix('.'))
        .collect()
}

/// `value`, of the table of settings `table`, as each setting it sets by
/// its name, `table.key`, and the text its flag takes.
fn settings_table(table: &str, value: Value) -> Result<Vec<(String, String)>> {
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
fn set_setup(setup: &mut SetupPartial, name: &str, text: String) -> Result<()> {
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

/// An operator's layer a setting is set in, highest first.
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
                        ManagerName::parse(&name, &providers).map_err(|e| match e {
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

/// The operator's config file.
struct FileSettings {
    file: ConfigFile,
    /// Each value as the text its flag takes, but for the tables'.
    top: BTreeMap<String, String>,
    /// The tables' values, by setting.
    tables: BTreeMap<String, SetEnv>,
    scorer: ScorerSettings,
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

/// The error for `setup` given as a command, as `setup` names it where it
/// was given, and `command` and `maintenance` name those settings there.
fn setup_is_not_a_command(setup: &str, command: &str, maintenance: &str) -> anyhow::Error {
    anyhow!(
        "`{setup}` is not a setting: the setup command is `{command}`, and the command each \
         session starts with is `{maintenance}`"
    )
}

/// The flag of the setting `key`, its dots as `-`.
fn flag_name(key: &str) -> String {
    format!("--{}", key.replace('.', "-"))
}

/// The environment variable of the setting `key`, its dots and `-` as `_`.
fn variable_name(key: &str) -> String {
    format!("LINEWRIGHT_{}", key.to_uppercase().replace(['-', '.'], "_"))
}

/// The session setting `key` names in the repository's file, `at` naming
/// where, which accepts the keys `accepted`, as a list in an error. An error
/// says when the key is the operator's.
fn repository_setting(key: &str, at: &str, accepted: &str) -> Result<RepositorySetting> {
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

fn settings_in(path: &Path, text: &str, programs: &Programs) -> Result<FileSettings> {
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

fn parse_model(text: &str) -> Result<Model> {
    Model::new(text).map_err(|e| anyhow!(e))
}

fn effort(text: &str) -> Result<Effort> {
    text.parse().map_err(|e: String| anyhow!("the setting {e}"))
}

/// `text` as an amount of US dollars above 0, as `max-daily-cost` takes
/// it, such as `50` or `12.50`.
/// An amount above 0 but below a micro-dollar is a micro-dollar.
fn dollars_above_zero(text: &str) -> Result<Limit, String> {
    let refused = || "it is a number of US dollars above 0, such as `50` or `12.50`".to_owned();
    let dollars: f64 = text.trim().parse().map_err(|_| refused())?;
    if dollars <= 0.0 {
        return Err(refused());
    }
    let amount = Money::try_from(dollars).map_err(|_| refused())?;
    Ok(Limit::new(amount).unwrap_or(Limit::LEAST))
}

fn session_timeout(text: &str) -> Result<Duration> {
    humantime::parse_duration(text)
        .with_context(|| format!("the setting `session-timeout` is {text:?}"))
}

/// `value`, of the setting `key` with form `form`, as the text its flag
/// takes.
fn setting_value(key: &str, form: Text, value: Value) -> Result<String> {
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
fn set_env(key: &str, value: Value, programs: &Programs) -> Result<SetEnv> {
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

fn env_values(key: &str, value: Value) -> Result<Vec<(String, String)>> {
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
