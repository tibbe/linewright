//! `serve-fake`: `lw serve` over fakes, for an agent to drive Linewright's
//! web UI in a browser. A local store the seed sets up stands in for GitHub,
//! and `fake-claude`, playing the seed's scenario, for Claude Code, so
//! nothing it does reaches either. It serves the web UI over HTTPS, with a
//! self-signed certificate, on a free port of `127.0.0.1`, and once the
//! factory has started prints its URL and then the `playwright-cli` command
//! that sets the browser's clock to its own. It keeps all it writes in a
//! temporary directory it removes once a signal stops it, but for the work
//! directory when `SERVE_FAKE_WORK_DIR` names one: so that one release can
//! serve the work directory another left. With `SERVE_FAKE_UNPOLLED` set, each
//! poll fails, so that the web UI stays as it is before Linewright's first
//! poll. With `SERVE_FAKE_UNNAMED` set, the `manager` setting names no one, so
//! that the seed's manager is only the last manager. With
//! `SERVE_FAKE_UNUSABLE_CONFIG` set, the default branch's
//! `.linewright/config.yaml` does not parse, so that the seed's items wait on
//! its hold. With `SERVE_FAKE_TWO_NOTICES` set, the default branch's
//! `config.yaml` has a setup command that runs until `setup.timeout`, in place
//! of the seed's, and its pipeline file has a problem, so that the notices of
//! the environment and of the file show together. With `SERVE_FAKE_WAITS`
//! set, the seed has a ticket ready for a run, which waits for any hold in
//! force, such as `SERVE_FAKE_UNUSABLE_CONFIG`'s, and one that two issues
//! block. With `SERVE_FAKE_RELATED` set, the seed has an issue whose
//! sub-issues are the tracking issue that heads a lane and a reporter's
//! issue that `serve` holds no copy of, and one with more sub-issues than a
//! table's page shows. With `SERVE_FAKE_RESUMED` set, `max-runs` is 0, so
//! that no run starts or goes on, and the seed has a failed run on a ticket
//! of its own, so that a resume of it waits for its place, or for any hold
//! in force that keeps a run from going on, such as the environment's of
//! `SERVE_FAKE_TWO_NOTICES`. With `SERVE_FAKE_ANTIGRAVITY` set, the seed's
//! splitter runs its sessions on Antigravity, through `fake-agy` playing the
//! seed's scenario for it. With `SERVE_FAKE_CODEX` set, it runs them on
//! Codex instead, through `fake-codex` playing the seed's scenario for it.
//! With `SERVE_FAKE_CODEX_USAGE_LIMIT` set too, each splitter's session on
//! Codex reaches the usage limit in its first turn, which resets two minutes
//! after `serve-fake` starts, and its thread then goes on as the seed's
//! scenario's.
//! With `SERVE_FAKE_DAILY_COST` set, `max-daily-cost` is 20 and the seed's
//! runs' turns cost more than that today, so that the daily cost limit holds
//! runs about to start, such as `SERVE_FAKE_WAITS`'s ticket's.
//!
//! The seed's pipeline runs on its issue labeled `ready-for-agent` as
//! `serve-fake` starts, through its two stages to its end.
//!
//! It runs `lw`, `fake-claude`, `fake-agy` and `fake-codex` from beside
//! itself, as `cargo build --package linewright --features fake-claude`
//! leaves them.

mod seed;
mod tls;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use linewright::COMMIT;
use linewright_antigravity::Antigravity;
use linewright_claude::{ClaudeCode, PROGRAM};
use linewright_codex::Codex;
use linewright_core::clock::{Clock, RunningFrom, SystemClock};
use linewright_core::harness::{Harness, HarnessKind, Harnesses, Program, Programs};
use linewright_core::variable_names::{GITHUB_SECRET_VARIABLE, GOOGLE_SECRET_VARIABLE};
use linewright_core::winding_up::WindingUp;
use linewright_db::database::UpgradeSettings;
use linewright_shell::access::providers::fake::{FakeGitHub, FakeGoogle};
use linewright_shell::config::{Config, Settings};
use linewright_shell::factory::{Factory, SessionToken};
use linewright_shell::serving::{self, Starting};
use linewright_shell::store::local::LocalStore;

use linewright_core::testing::scenario::Scenario;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,rmcp=warn")),
        )
        .init();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(serve())
}

async fn serve() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let dir = dir.path();
    let beside = std::env::current_exe()?
        .parent()
        .context("serve-fake is in a directory")?
        .to_path_buf();
    let clock: Arc<dyn Clock> =
        Arc::new(RunningFrom::new(Arc::new(SystemClock), seed::started_at()));
    let agent: &'static str = fake_agent(dir, &beside.join("fake-claude"), clock.as_ref())?.leak();
    let agy: &'static str = fake_agy(dir, &beside.join("fake-agy"))?.leak();
    let codex: &'static str = fake_codex(dir, &beside.join("fake-codex"), clock.as_ref())?.leak();
    let front = tls::Front::bind().await?;
    let url = front.url()?;
    let google = FakeGoogle::serve(seed::google_accounts(), clock.clone()).await?;
    let github = FakeGitHub::serve(seed::github_accounts()).await?;
    let mut config = config(dir, &url)?;
    let ui = config.ui.as_mut().context("serve-fake serves the web UI")?;
    ui.providers
        .google_mut()
        .context("serve-fake signs people in with Google")?
        .endpoints = google.endpoints();
    ui.providers
        .github_mut()
        .context("serve-fake signs people in with GitHub")?
        .endpoints = github.endpoints();
    let store =
        Arc::new(LocalStore::create(&dir.join("store"), seed::repository()?, clock.clone()).await?);
    seed::seed(&store).await?;
    seed::benchmarks(&store, &config.work_dir.join(seed::REPO)).await?;
    seed::interrupted_run(&config.work_dir.join(seed::REPO)).await?;
    seed::waited_run(&config.work_dir.join(seed::REPO)).await?;
    seed::started_runs(&config.work_dir.join(seed::REPO)).await?;
    seed::walked_runs(&config.work_dir.join(seed::REPO)).await?;
    seed::earlier_runs(&config.work_dir.join(seed::REPO)).await?;
    seed::gone_on_run(&config.work_dir.join(seed::REPO)).await?;
    seed::first_session_run(&config.work_dir.join(seed::REPO)).await?;
    seed::waiting_run(&config.work_dir.join(seed::REPO)).await?;
    seed::working_run(&config.work_dir.join(seed::REPO)).await?;
    seed::looped_runs(&config.work_dir.join(seed::REPO)).await?;
    seed::itemless_runs(&config.work_dir.join(seed::REPO)).await?;
    seed::seen_before(&config.work_dir.join(seed::REPO)).await?;
    seed::close_done(&store)?;
    seed::board_runs(&store, &config.work_dir.join(seed::REPO)).await?;
    seed::merged_runs(&store, &config.work_dir.join(seed::REPO)).await?;
    seed::phone_lane(&store, &config.work_dir.join(seed::REPO)).await?;
    seed::merged_closing_run(&store, &config.work_dir.join(seed::REPO)).await?;
    if std::env::var_os(UNUSABLE_CONFIG).is_some() {
        seed::break_settings(&store).await?;
    }
    if std::env::var_os(WAITS).is_some() {
        seed::waits(&store).await?;
    }
    if std::env::var_os(RELATED).is_some() {
        seed::related(&store)?;
    }
    if std::env::var_os(TWO_NOTICES).is_some() {
        seed::two_notices(&store).await?;
    }
    if std::env::var_os(RESUMED).is_some() {
        seed::failed_run(&store, &config.work_dir.join(seed::REPO)).await?;
    }
    if std::env::var_os(ANTIGRAVITY).is_some() {
        seed::split_on_antigravity(&store).await?;
    }
    if std::env::var_os(CODEX).is_some() {
        seed::split_on_codex(&store).await?;
    }
    if std::env::var_os(COSTS).is_some() {
        seed::costed_runs(&config.work_dir.join(seed::REPO)).await?;
    }
    if std::env::var_os(DAILY_COST).is_some() {
        seed::spent_today(&config.work_dir.join(seed::REPO)).await?;
    }
    if std::env::var_os(UNPOLLED).is_some() {
        store.fail_reads("serve-fake was started with SERVE_FAKE_UNPOLLED");
    }
    let config = &config;
    let winding_up = &WindingUp::new(clock.clone());
    let upgrade = &UpgradeSettings::new(config.operator_env.clone(), PROGRAM.translator);
    serving::serve(
        config,
        upgrade,
        clock.clone(),
        &dir.join("run"),
        winding_up,
        Arc::new(linewright_github::webhook::GitHubWebhooks),
        linewright_web::router,
        |ends, database, ui_address| async move {
            let ui_address = ui_address.context("serve-fake serves the web UI")?;
            tokio::spawn(front.forward(ui_address));
            let programs = Programs::new(|kind| match kind {
                HarnessKind::Antigravity => Program {
                    name: agy,
                    ..linewright_antigravity::PROGRAM
                },
                HarnessKind::Claude => Program {
                    name: agent,
                    ..PROGRAM
                },
                HarnessKind::Codex => Program {
                    name: codex,
                    ..linewright_codex::PROGRAM
                },
            });
            let starting = Starting::new(config, programs, COMMIT, || {
                Ok(SessionToken::Separate("serve-fake".into()))
            })?;
            seed::people(&database).await?;
            let harnesses = Harnesses::new(|kind| {
                let settings = starting.harness(kind, beside.join("lw"), clock.clone());
                match kind {
                    HarnessKind::Antigravity => Arc::new(Antigravity(settings)) as Arc<dyn Harness>,
                    HarnessKind::Claude => Arc::new(ClaudeCode(settings)) as Arc<dyn Harness>,
                    HarnessKind::Codex => Arc::new(Codex(settings)) as Arc<dyn Harness>,
                }
            });
            let factory_config = starting.factory_config(
                config,
                config.work_dir.join(seed::REPO),
                database,
                ends,
                winding_up.clone(),
                upgrade.clone(),
            );
            let factory = Factory::start(store, harnesses, clock.clone(), factory_config).await?;
            println!("{url}");
            println!("{}", browser_clock(clock.as_ref()));
            Ok(factory)
        },
    )
    .await
}

/// How far `clock` runs ahead of the system's, in milliseconds.
#[expect(
    clippy::disallowed_methods,
    reason = "a fake program, which keeps the real time of what it stands for"
)]
fn ahead_millis(clock: &dyn Clock) -> i64 {
    (clock.now() - chrono::Utc::now()).num_milliseconds()
}

/// The `playwright-cli` command that has the browser tell the time `clock`
/// does, as the pages work out how long ago and how long for in the browser.
fn browser_clock(clock: &dyn Clock) -> String {
    let ahead = ahead_millis(clock);
    format!(
        "playwright-cli run-code \"async page => {{ await page.clock.setSystemTime(Date.now() + ({ahead})); }}\""
    )
}

/// `fake-claude` as `dir/claude`, with the seed's scenario beside it, its
/// events stamped by `clock`.
fn fake_agent(dir: &Path, fake_claude: &Path, clock: &dyn Clock) -> Result<String> {
    let program = dir.join("claude");
    std::os::unix::fs::symlink(fake_claude, &program)?;
    let scenario = Scenario {
        stamped_ahead_millis: Some(ahead_millis(clock)),
        ..seed::scenario()
    };
    std::fs::write(dir.join("claude.json"), serde_json::to_string(&scenario)?)?;
    program
        .into_os_string()
        .into_string()
        .map_err(|path| anyhow::anyhow!("{} is not UTF-8", PathBuf::from(path).display()))
}

/// `fake-agy` as `dir/agy`, with the seed's scenario beside it.
fn fake_agy(dir: &Path, fake_agy: &Path) -> Result<String> {
    let program = dir.join("agy");
    std::os::unix::fs::symlink(fake_agy, &program)?;
    std::fs::write(
        dir.join("agy.json"),
        serde_json::to_string(&seed::agy_scenario())?,
    )?;
    program
        .into_os_string()
        .into_string()
        .map_err(|path| anyhow::anyhow!("{} is not UTF-8", PathBuf::from(path).display()))
}

/// `fake-codex` as `dir/codex`, with the seed's scenario beside it, the
/// times it tells told by `clock`.
fn fake_codex(dir: &Path, fake_codex: &Path, clock: &dyn Clock) -> Result<String> {
    let program = dir.join("codex");
    std::os::unix::fs::symlink(fake_codex, &program)?;
    let seeded = if std::env::var_os(CODEX_USAGE_LIMIT).is_some() {
        seed::codex_usage_limit_scenario((clock.now() + CODEX_RESETS_AFTER).timestamp())
    } else {
        seed::codex_scenario()
    };
    let scenario = linewright::fake_codex::scenario::Scenario {
        stamped_ahead_millis: Some(ahead_millis(clock)),
        ..seeded
    };
    std::fs::write(dir.join("codex.json"), serde_json::to_string(&scenario)?)?;
    program
        .into_os_string()
        .into_string()
        .map_err(|path| anyhow::anyhow!("{} is not UTF-8", PathBuf::from(path).display()))
}

/// The variable that, set, has the seed's splitter run its sessions on
/// Antigravity, through `fake-agy`.
const ANTIGRAVITY: &str = "SERVE_FAKE_ANTIGRAVITY";

/// The variable that, set, has the seed's splitter run its sessions on
/// Codex, through `fake-codex`.
const CODEX: &str = "SERVE_FAKE_CODEX";

/// The variable that, set with [`CODEX`], has each splitter's session on
/// Codex reach the usage limit in its first turn.
const CODEX_USAGE_LIMIT: &str = "SERVE_FAKE_CODEX_USAGE_LIMIT";

/// How long after `serve-fake` starts the usage limit of
/// [`CODEX_USAGE_LIMIT`] resets.
const CODEX_RESETS_AFTER: chrono::TimeDelta = chrono::TimeDelta::minutes(2);

/// The variable that names the work directory to keep.
const WORK_DIR: &str = "SERVE_FAKE_WORK_DIR";

/// The variable that, set, fails each poll.
const UNPOLLED: &str = "SERVE_FAKE_UNPOLLED";

/// The variable that, set, leaves the `manager` setting out.
const UNNAMED: &str = "SERVE_FAKE_UNNAMED";

/// The variable that, set, leaves a `.linewright/config.yaml` that does not
/// parse on the default branch.
const UNUSABLE_CONFIG: &str = "SERVE_FAKE_UNUSABLE_CONFIG";

/// The variable that, set, has the environment build until `setup.timeout`
/// and the pipeline file hold a problem.
const TWO_NOTICES: &str = "SERVE_FAKE_TWO_NOTICES";

/// The variable that, set, has the seed hold a ticket ready for a run and one
/// that two issues block.
const WAITS: &str = "SERVE_FAKE_WAITS";

/// The variable that, set, has the seed hold an issue whose sub-issues are
/// the tracking issue that heads a lane and a reporter's issue that `serve`
/// holds no copy of, and one with more sub-issues than a table's page shows.
const RELATED: &str = "SERVE_FAKE_RELATED";

/// The variable that, set, has the seed hold runs of nine stages, with what
/// each visit cost, over the 89 days before its clock starts.
const COSTS: &str = "SERVE_FAKE_COSTS";

/// The variable that, set, has `max-runs` be 0 and the seed hold a failed
/// run for a person to resume.
const RESUMED: &str = "SERVE_FAKE_RESUMED";

/// The variable that, set, has `max-daily-cost` be 20 and the seed's runs'
/// turns cost more than that on the day its clock starts.
const DAILY_COST: &str = "SERVE_FAKE_DAILY_COST";

/// Serving the seed's repository from `dir`, on a port of `127.0.0.1` the
/// system chooses, at the public URL `url`, with the work directory
/// [`WORK_DIR`] names or one in `dir`, the `manager` setting naming the
/// seed's manager unless [`UNNAMED`] is set, a `max-runs` of 0 where
/// [`RESUMED`] is set, and a `max-daily-cost` of 20 where [`DAILY_COST`] is
/// set.
fn config(dir: &Path, url: &str) -> Result<Config> {
    let work = std::env::var_os(WORK_DIR).map_or_else(|| dir.join("work"), PathBuf::from);
    let mut text = format!(
        "repo: {repo}\nwork-dir: {work}\nui-address: \"127.0.0.1:0\"\n\
         public-url: \"{url}\"\ngoogle-client-id: serve-fake\n\
         google-signup-domains: [\"{domain}\"]\ngithub-client-id: serve-fake\n\
         github-signup-orgs: [\"{organization}\"]\n\
         poll-interval: 1s\nmodel: claude/claude-opus-5-5\n",
        repo = seed::REPO,
        work = serde_json::Value::from(work.display().to_string()),
        domain = seed::SIGNUP_DOMAIN,
        organization = seed::SIGNUP_ORGANIZATION,
    );
    if std::env::var_os(UNNAMED).is_none() {
        writeln!(text, "manager: \"google:{}\"", seed::MANAGER)?;
    }
    if std::env::var_os(RESUMED).is_some() {
        writeln!(text, "max-runs: 0")?;
    }
    if std::env::var_os(DAILY_COST).is_some() {
        writeln!(text, "max-daily-cost: 20")?;
    }
    let path = dir.join("linewright.yaml");
    std::fs::write(&path, text)?;
    let settings = Settings {
        config: Some(path),
        ..Settings::default()
    };
    let env = |name: &str| {
        [GOOGLE_SECRET_VARIABLE, GITHUB_SECRET_VARIABLE]
            .contains(&name)
            .then(|| "serve-fake".to_string())
    };
    Config::resolve(&settings, dir, &env, false, &Programs::new(|_| PROGRAM))
        .map_err(|e| anyhow::anyhow!("{e}"))
}
