//! The store's contracts: each promise of the `Store` trait, checked against
//! a fresh local store and, when `LINEWRIGHT_CONTRACT_REPO` names a sandbox
//! repository, against the GitHub store on it, so that the local store stays
//! faithful to GitHub (`CODING_STANDARDS.md`, "A fake, against its adapter").
//!
//! A contract goes through the trait, and sets up what the trait can't
//! through its sandbox, which knows which store it runs against.
//!
//! Each contract is a trial per store, `local::<area>::<contract>` and
//! `github::<area>::<contract>`. Without a sandbox the GitHub trials are
//! ignored. With one the store cannot reach, the run says so and runs none.

use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use libtest_mimic::{Arguments, Trial};
use linewright_core::domain::Repo;
use linewright_core::store::Store;
use linewright_core::store::TOKEN_VARIABLES;
use linewright_github::GitHub;
use tokio::runtime::Runtime;

mod attachments;
mod branches;
mod changes;
mod check;
mod files;
mod issues;
mod labels;
mod lookups;
mod merges;
mod pulls;
mod recording;
mod repository;
mod sandbox;

use sandbox::{Contract, Sandbox};

/// Names the sandbox repository, such as `tibbe/linewright-contract`.
const REPO_VARIABLE: &str = "LINEWRIGHT_CONTRACT_REPO";

/// Each area of the trait, with its contracts.
fn areas() -> Vec<(&'static str, Vec<(&'static str, Contract)>)> {
    vec![
        ("repository", repository::contracts()),
        ("labels", labels::contracts()),
        ("issues", issues::contracts()),
        ("branches", branches::contracts()),
        ("changes", changes::contracts()),
        ("files", files::contracts()),
        ("pulls", pulls::contracts()),
        ("merges", merges::contracts()),
        ("lookups", lookups::contracts()),
        ("attachments", attachments::contracts()),
        ("recording", recording::contracts()),
    ]
}

/// The GitHub store on the sandbox repository.
struct Reached {
    github: GitHub,
    /// The token it was reached with.
    token: String,
    repo: Repo,
}

fn main() -> ExitCode {
    let args = Arguments::from_args();
    let runtime = Arc::new(Runtime::new().expect("the contracts have a runtime"));
    let named = std::env::var(REPO_VARIABLE).ok().filter(|r| !r.is_empty());
    let reached = match &named {
        Some(repo) if !args.list => match runtime.block_on(reach(repo)) {
            Ok(reached) => Some(Arc::new(reached)),
            Err(error) => {
                eprintln!("cannot reach the sandbox repository {repo}: {error:#}");
                return ExitCode::FAILURE;
            }
        },
        Some(_) | None => None,
    };
    let mut trials = vec![];
    for (area, contracts) in areas() {
        for (name, contract) in contracts {
            let local = runtime.clone();
            trials.push(Trial::test(format!("local::{area}::{name}"), move || {
                run(&local, async move {
                    checked(contract, Sandbox::local().await?).await
                })
            }));
            let on_github = runtime.clone();
            let reached = reached.clone();
            let trial = Trial::test(format!("github::{area}::{name}"), move || {
                let reached = reached.with_context(|| format!("{REPO_VARIABLE} is not set"));
                run(&on_github, async move {
                    let Reached {
                        github,
                        token,
                        repo,
                    } = &*reached?;
                    let sandbox = Sandbox::github(github.clone(), token.clone(), repo.clone())?;
                    checked(contract, sandbox).await
                })
            });
            trials.push(trial.with_ignored_flag(named.is_none()));
        }
    }
    libtest_mimic::run(&args, trials).exit_code()
}

/// Connects to the sandbox repository `repo` with the token `gh` would use,
/// checks that Linewright can push to it, and sweeps up what earlier runs
/// left open in it: failing only when it cannot connect or push.
async fn reach(repo: &str) -> Result<Reached> {
    let repo: Repo = repo.parse()?;
    let token = TOKEN_VARIABLES
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|t| !t.is_empty()))
        .context("set GH_TOKEN or GITHUB_TOKEN to the token of the sandbox's account")?;
    let github = GitHub::connect(&repo, token.clone()).await?;
    github.identity().await?;
    if let Err(error) = sandbox::sweep(&github).await {
        eprintln!("cannot close what earlier runs left open in {repo}: {error:#}");
    }
    Ok(Reached {
        github,
        token,
        repo,
    })
}

/// Runs `contract` in `sandbox`, then cleans up what it made, which is no
/// part of what it checks: a cleanup that fails is reported, and leaves what
/// it could not close to the next run's sweep.
async fn checked(contract: Contract, sandbox: Sandbox) -> Result<()> {
    let made = sandbox.made();
    let checked = contract(sandbox).await;
    if let Err(error) = made.clean_up().await {
        eprintln!("cannot clean up after a contract: {error:#}");
    }
    checked
}

fn run(
    runtime: &Runtime,
    contract: impl Future<Output = Result<()>>,
) -> Result<(), libtest_mimic::Failed> {
    runtime
        .block_on(contract)
        .map_err(|error| format!("{error:#}").into())
}
