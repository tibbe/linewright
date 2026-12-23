use std::path::PathBuf;

use clap::{ArgAction, Args, Parser, Subcommand};

use linewright_core::benchmarks::{
    BenchmarkId, BenchmarkRunId, ConfigurationId, Repetitions, TaskId,
};
use linewright_core::config::{Since, parse_since};
use linewright_core::domain::Number;
use linewright_core::drain::Timeout;
use linewright_core::name::Name;
use linewright_core::pipeline::StageName;
use linewright_core::runs::RunId;
use linewright_shell::config::Settings;
use linewright_shell::logs::Which;

#[derive(Parser, Debug)]
#[command(
    name = linewright_core::COMMAND,
    about = "A spec-driven software factory"
)]
pub struct Cli {
    #[command(subcommand)]
    pub invocation: Invocation,
    #[command(flatten)]
    pub settings: SettingsArgs,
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
    /// #N, else of its latest run that started a session.
    Logs {
        #[command(flatten)]
        which: WhichFlag,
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

#[derive(Args, Clone, Copy, Debug)]
#[group(required = true, multiple = true)]
pub struct WhichFlag {
    /// The run's issue or pull request.
    #[arg(value_name = "N")]
    item: Option<u64>,
    /// Another run, by its run ID, such as 1234.
    #[arg(long, value_name = "ID")]
    run: Option<RunId>,
}

impl WhichFlag {
    pub fn into_which(self) -> Result<Which, &'static str> {
        Which::new(self.item.map(Number), self.run)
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
pub struct SettingsArgs {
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

impl From<SettingsArgs> for Settings {
    fn from(s: SettingsArgs) -> Settings {
        Settings {
            config: s.config,
            repo: s.repo,
            poll_interval: s.poll_interval,
            webhook_address: s.webhook_address,
            ui_address: s.ui_address,
            public_url: s.public_url,
            google_client_id: s.google_client_id,
            google_signup_domains: s.google_signup_domains,
            github_client_id: s.github_client_id,
            github_signup_orgs: s.github_signup_orgs,
            manager: s.manager,
            done_window: s.done_window,
            max_runs: s.max_runs,
            max_daily_cost: s.max_daily_cost,
            max_trials: s.max_trials,
            work_dir: s.work_dir,
            model: s.model,
            effort: s.effort,
            session_env: s.session_env,
            session_pass_env: s.session_pass_env,
            secrets: s.secrets,
            session_timeout: s.session_timeout,
            maintenance: s.maintenance,
            setup: s.setup,
            setup_command: s.setup_command,
            setup_max_age: s.setup_max_age,
            setup_timeout: s.setup_timeout,
            result_retries: s.result_retries,
            require_label: s.require_label,
            log_format: s.log_format,
        }
    }
}
