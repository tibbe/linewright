//! `lw serve`, over whichever store, harness and clock its caller starts the
//! factory with, and what starting one takes.

use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use axum::Router;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

use crate::api::{self, Api, Publish, Sources};
use crate::bash_command::Bash;
use crate::config::{Config, Ui};
use crate::factory::{Factory, FactoryConfig, ServeEnd, SessionToken};
use crate::listening::Listening;
use crate::run::LinewrightEnv;
use crate::webhook::{Listener, Pending};
use linewright_core::child::Located;
use linewright_core::clock::Clock;
use linewright_core::ending::{Ends, Event, Signals, Step};
use linewright_core::harness::{ByHarness, HarnessKind, HarnessProgram, HarnessSettings, Programs};
use linewright_core::secrets::Secrets;
use linewright_core::session_env::variables_set_for_sessions;
use linewright_core::status;
use linewright_core::store::SESSION_TOKEN_VARIABLE;
use linewright_core::variable_names::VariableNames;
use linewright_core::winding_up::WindingUp;
use linewright_core::work_settings::{Environments, SessionWork, Split};
use linewright_db::access::people::People;
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;

/// Serves `config`'s repository, its database upgraded with `upgrade`:
/// claims its local API in `socket_dir`, listens for webhooks and serves the
/// web UI, `ui`'s router, where `config` says, and only then calls `start` for the factory and serves with it
/// until a drain or a stop. It tells `start` the address the web UI listens
/// on, with the port the system chose where `ui-address` has port 0, or
/// `None` when `config` serves no web UI. The pages and the API tell the
/// time by `clock`. A signal ends it as [`Ends`] says, and exits the process
/// at once when it says so.
///
/// # Errors
///
/// When it cannot listen for signals, claim the API or bind a listener,
/// when `start` fails, or when serving fails.
#[expect(
    clippy::too_many_arguments,
    reason = "serve takes the config, upgrade settings, clock, socket dir, winding-up handle, webhook receiver, UI router, and factory starter"
)]
pub async fn serve<Start, Started>(
    config: &Config,
    upgrade: &UpgradeSettings,
    clock: Arc<dyn Clock>,
    socket_dir: &Path,
    winding_up: &WindingUp,
    receiver: Arc<dyn crate::webhook::Receiver>,
    ui: UiRouter,
    start: Start,
) -> Result<()>
where
    Start: FnOnce(Ends, Database, Option<SocketAddr>) -> Started,
    Started: Future<Output = Result<Factory>>,
{
    // PID 1, as `lw` can be in a container, is sent only the signals it has
    // a handler for:
    // https://man7.org/linux/man-pages/man2/kill.2.html#NOTES
    let signals = Signals::new().context("listening for stop signals")?;
    let ends = Ends::new();
    end_on(signals, ends.clone());
    let since = clock.now();
    let work_dir = config.repo_work_dir()?;
    let claimed = api::claim(socket_dir, &work_dir.repo)?;
    let upgrade = upgrade.clone().with_remover(crate::tree::remove);
    let database = Database::upgrade(&work_dir.resolve(), &upgrade).await?;
    let pending = Pending::default();
    let listener = match &config.webhooks {
        Some(webhooks) => {
            Some(Listener::bind(webhooks, receiver, pending.clone(), clock.clone()).await?)
        }
        None => None,
    };
    let (publish, links) = Publish::new();
    let sources = Sources {
        serving: status::Serving {
            since,
            max_runs: config.max_runs,
            max_daily_cost: config.max_daily_cost,
        },
        served: links.served,
        polling: links.polling,
        deliveries: listener.as_ref().map(Listener::tally),
        clock,
        work_dir,
        runs: Runs::new(database.clone()),
        ends: ends.clone(),
        environment: links.environment,
        benchmark_runs: links.benchmark_runs,
        failed_runs: links.failed_runs,
        exiting: winding_up.exiting(),
    };
    let ui = match &config.ui {
        Some(settings) => Some(UiListener::bind(settings, sources.clone(), ui).await?),
        None => {
            info!(reason = "`public-url` is not set", "serving no web UI");
            None
        }
    };
    let ui_address = ui.as_ref().map(UiListener::local_address);
    let listeners = Listeners {
        webhooks: listener,
        ui,
        api: Api::serve(claimed, sources),
    };
    let stopped = run_factory(config, &ends, &pending, &publish, |ends| {
        start(ends, database, ui_address)
    })
    .await;
    listeners.let_go_after(winding_up).await;
    stopped
}

/// The router of the web UI over what `serve` answers from, signing people
/// in as the settings say, its event streams ended by the token.
pub type UiRouter = fn(Sources, &Ui, CancellationToken) -> Router;

/// The web UI listening on its port, until [`UiListener::stop`].
pub struct UiListener {
    address: SocketAddr,
    /// Ends the event streams.
    stopping: CancellationToken,
    listening: Listening,
}

impl UiListener {
    /// Serves the web UI `router` gives on `ui`'s address, with an error
    /// naming `ui-address` when it cannot.
    pub async fn bind(ui: &Ui, sources: Sources, router: UiRouter) -> Result<UiListener> {
        let socket = crate::listening::bind_address(&ui.address, "ui-address").await?;
        let address = socket.local_addr()?;
        let stopping = CancellationToken::new();
        if let Some(manager) = &ui.manager {
            let made = People::new(sources.runs.database().clone())
                .at_startup(manager)
                .await?;
            for person in made {
                info!(
                    person = %person.id,
                    identity = person.logged(),
                    "made the person `manager` names an enabled manager"
                );
            }
        }
        let router = router(sources, ui, stopping.clone());
        let listening = Listening::spawn(socket, router, "serving the web UI");
        info!(address = %address, "serving the web UI");
        Ok(UiListener {
            address,
            stopping,
            listening,
        })
    }

    /// The address it listens on, with the port the system chose for port 0.
    pub fn local_address(&self) -> SocketAddr {
        self.address
    }

    /// Ends the event streams, and returns once it no longer listens.
    pub async fn stop(self) {
        self.stopping.cancel();
        self.listening.stop().await;
    }
}

/// What `serve` listens on, the API holding the repository's claim.
pub struct Listeners {
    pub webhooks: Option<Listener>,
    pub ui: Option<UiListener>,
    pub api: Api,
}

impl Listeners {
    /// Once all `winding_up` waits for has ended, stops the webhook
    /// listener, then the web UI, and only once it has stopped the API,
    /// releasing the claim, so that a `serve` that starts once the claim is
    /// released can listen on the same `ui-address`.
    pub async fn let_go_after(self, winding_up: &WindingUp) {
        winding_up.wait().await;
        if let Some(webhooks) = self.webhooks {
            webhooks.stop().await;
        }
        if let Some(ui) = self.ui {
            ui.stop().await;
        }
        self.api.stop().await;
    }
}

async fn run_factory<Start, Started>(
    config: &Config,
    ends: &Ends,
    pending: &Pending,
    publish: &Publish,
    start: Start,
) -> Result<()>
where
    Start: FnOnce(Ends) -> Started,
    Started: Future<Output = Result<Factory>>,
{
    let mut factory = tokio::select! {
        factory = start(ends.clone()) => factory?,
        () = ends.drain_or_stop_begun() => {
            info!("ended while starting");
            return Ok(());
        }
    };
    match factory.serve(config.poll_interval, pending, publish).await {
        ServeEnd::Drained => {}
        ServeEnd::Stop => {
            info!(
                "stopping: ending the sessions of the working runs, which go on at the next start"
            );
            factory.stop().await;
        }
    }
    Ok(())
}

/// Takes each signal as `ends` has it, exiting at once when it says so.
fn end_on(mut signals: Signals, ends: Ends) {
    tokio::spawn(async move {
        loop {
            let signal = signals.next().await;
            if let (_, Step::Exit) = ends.on(Event::Signal(signal)) {
                #[expect(
                    clippy::exit,
                    reason = "a signal while stopping exits at once, without waiting for the runs in flight"
                )]
                std::process::exit(signal.exit_status());
            }
        }
    });
}

/// What a factory starts with besides its store and its clock: `bash` and
/// the wrapper of the programs it starts, the operator's settings for
/// sessions, the token sessions are given and the secrets redacted from
/// what they say, and their environments.
pub struct Starting {
    programs: Programs,
    commit: &'static str,
    bash: Bash,
    work: SessionWork,
    sessions: SessionCredentials,
    environments: Environments,
    trial_environments: Environments,
    linewright_env: LinewrightEnv,
    trial_linewright_env: LinewrightEnv,
}

impl Starting {
    /// Reads them from `config` and Linewright's environment, for sessions
    /// of the harnesses whose programs are `programs`, given what `token`
    /// reads, once the tools are found: `git`, `bash`, and the program of
    /// each harness that the operator's `model` or `scorer` model names.
    /// Every program the factory starts, a harness's turns and the setup
    /// and maintenance commands, runs inside `container`'s wrapper
    /// ([`linewright_core::contain`]).
    ///
    /// # Errors
    ///
    /// When `git`, `bash` or such a program is not on the path, `token`
    /// fails, or a secret cannot be read.
    pub fn new(
        config: &Config,
        programs: Programs,
        commit: &'static str,
        container: PathBuf,
        token: impl FnOnce() -> Result<SessionToken>,
    ) -> Result<Starting> {
        let work = config.session_work()?;
        Located::on_path("git")?;
        let bash = Bash::new(Located::on_path("bash")?, container);
        for kind in config.harnesses_named() {
            Located::on_path(programs.get(kind).name)?;
        }
        let sessions = SessionCredentials::new(token()?, &config.secrets, &programs)?;
        let environments = environments(config, &programs);
        let trial_environments = split_environments(config, &programs, true).environments;
        let variables = Arc::new(std::env::vars_os().collect::<Vec<_>>());
        let harnesses = ByHarness::new(|kind| programs.get(kind).variables);
        let linewright_env = LinewrightEnv {
            variables: variables.clone(),
            set_by_linewright: variables_set_for_sessions(&programs, false),
            harnesses: harnesses.clone(),
        };
        let trial_linewright_env = LinewrightEnv {
            variables,
            set_by_linewright: variables_set_for_sessions(&programs, true),
            harnesses,
        };
        Ok(Starting {
            programs,
            commit,
            bash,
            work,
            sessions,
            environments,
            trial_environments,
            linewright_env,
            trial_linewright_env,
        })
    }

    /// What the harness `kind` runs its sessions with, each turn of its
    /// program run inside the wrapper ([`linewright_core::child::contained`])
    /// and told when it started by `clock`.
    pub fn harness(&self, kind: HarnessKind, clock: Arc<dyn Clock>) -> HarnessSettings {
        HarnessSettings {
            program: HarnessProgram {
                harness: kind,
                name: self.programs.get(kind).name.into(),
            },
            bash: self.bash.bash().to_path_buf(),
            github_token: self.sessions.token.given().to_string(),
            redaction: self.sessions.secrets.redaction().clone(),
            container: self.bash.container().to_path_buf(),
            clock,
        }
    }

    /// The factory's config, keeping its work in `work_dir`, upgrading the
    /// databases it opens with `upgrade`.
    pub fn factory_config(
        self,
        config: &Config,
        work_dir: PathBuf,
        database: Database,
        ends: Ends,
        winding_up: WindingUp,
        upgrade: UpgradeSettings,
    ) -> FactoryConfig {
        FactoryConfig {
            max_runs: config.max_runs,
            max_daily_cost: config.max_daily_cost,
            done_window: config.done_window,
            require_label: config.require_label.clone(),
            operator_env: config.operator_env.clone(),
            linewright_env: self.linewright_env,
            max_trials: config.max_trials,
            result_retries: config.result_retries,
            bash: self.bash,
            work: self.work,
            scorer: Arc::new(config.scorer.clone()),
            environments: self.environments,
            trial_environments: self.trial_environments,
            trial_linewright_env: self.trial_linewright_env,
            work_dir,
            database,
            upgrade,
            session_token: self.sessions.token,
            secrets: self.sessions.secrets,
            ends,
            winding_up,
            commit: self.commit,
        }
    }
}

/// The token sessions are given, and Linewright's secrets, which are
/// redacted from what sessions say.
struct SessionCredentials {
    token: SessionToken,
    secrets: Secrets,
}

impl SessionCredentials {
    /// Reads the secrets to redact from Linewright's environment, `names`
    /// being the `secrets` setting, warning of those too short to redact,
    /// and of sessions given Linewright's token, which can write to GitHub.
    fn new(
        token: SessionToken,
        names: &VariableNames,
        programs: &Programs,
    ) -> Result<SessionCredentials> {
        let secrets = Secrets::of(names, std::env::vars_os(), programs).map_err(|e| anyhow!(e))?;
        for variable in secrets.short() {
            warn!(
                variable,
                "this secret is 1 to 5 characters, so Linewright neither redacts it \
                 nor refuses commits that hold it"
            );
        }
        if let SessionToken::Linewright(_) = token {
            warn!(
                "sessions can write to GitHub: they are given Linewright's token; set \
                 {SESSION_TOKEN_VARIABLE} to a token that only reads to keep them from it"
            );
        }
        Ok(SessionCredentials { token, secrets })
    }
}

/// What sessions are given of Linewright's environment, and what they are
/// not, their `gh` reaching GitHub through a gate when `gh_through_gate`.
fn split_environments(config: &Config, programs: &Programs, gh_through_gate: bool) -> Split {
    config.work.environments(
        &config.operator_env,
        std::env::vars_os(),
        &variables_set_for_sessions(programs, gh_through_gate),
    )
}

/// What sessions are given of Linewright's environment. Logs the names of
/// the variables they are not given, which leave out those every session of
/// a harness is given, and the names, never the values, that `session-env`
/// sets.
fn environments(config: &Config, programs: &Programs) -> Environments {
    let split = split_environments(config, programs, false);
    let withheld: Vec<&str> = split
        .withheld
        .iter()
        .map(String::as_str)
        .filter(|name| !programs.variables().any(|variables| variables.passes(name)))
        .collect();
    info!(
        variables = withheld.join(" "),
        "agent sessions are not given these variables of Linewright's environment; \
         `session-pass-env` names the ones they need"
    );
    if !split.set.is_empty() {
        info!(
            set = split.set.join(" "),
            "`session-env` sets these variables in agent sessions"
        );
    }
    split.environments
}
