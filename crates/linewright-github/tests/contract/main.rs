//! Runs the shared `Store` contract suite against `GitHub` when
//! `LINEWRIGHT_CONTRACT_REPO` names a sandbox repository.

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use async_trait::async_trait;
use libtest_mimic::{Arguments, Trial};
use linewright_core::checks::CheckResource;
use linewright_core::domain::{CheckState, CloseAs, Login, Number, Repo, Timestamp};
use linewright_core::git::CommitId;
use linewright_core::store::contract::{self, Backend, Contract, Sandbox, sandbox};
use linewright_core::store::{Store, TOKEN_VARIABLES};
use linewright_github::GitHub;
use reqwest::Method;
use serde_json::{Value, json};
use tokio::runtime::Runtime;

const REPO_VARIABLE: &str = "LINEWRIGHT_CONTRACT_REPO";
const GITHUB_LAG: Duration = Duration::from_secs(20);
const GITHUB_RESOLUTION: Duration = Duration::from_secs(1);
const GITHUB_SKEW: chrono::TimeDelta = chrono::TimeDelta::seconds(5);
const CHECK_RUN_WAIT: Duration = Duration::from_mins(3);
const CHECK_RUN_POLL: Duration = Duration::from_secs(5);
const LONGEST_CONTRACT: chrono::TimeDelta = chrono::TimeDelta::minutes(10);
const THREAD_REVIEW: &str = "Started by a contract.";

struct GitHubBackend {
    github: GitHub,
    token: String,
}

#[async_trait]
impl Backend for GitHubBackend {
    fn store(&self) -> &dyn Store {
        &self.github
    }

    fn lag(&self) -> Duration {
        GITHUB_LAG
    }

    fn skew(&self) -> chrono::TimeDelta {
        chrono::TimeDelta::from_std(GITHUB_RESOLUTION).expect("a second is in range") + GITHUB_SKEW
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "GitHub's own lag, which only the real time waits out"
    )]
    async fn tick(&self) {
        tokio::time::sleep(GITHUB_RESOLUTION).await;
    }

    async fn reopen_pull(&self, pr: Number) -> Result<()> {
        self.github
            .repo_request(
                Method::PATCH,
                &format!("/pulls/{}", pr.0),
                Some(json!({"state": "open"})),
            )
            .await?;
        Ok(())
    }

    async fn start_thread(&self, pr: Number, path: &str, body: &str) -> Result<String> {
        sandbox::within(GITHUB_LAG, Duration::from_secs(1), async || {
            self.github
                .repo_request(
                    Method::POST,
                    &format!("/pulls/{}/reviews", pr.0),
                    Some(json!({
                        "event": "COMMENT",
                        "body": THREAD_REVIEW,
                        "comments": [{"path": path, "line": 1, "side": "RIGHT", "body": body}],
                    })),
                )
                .await
        })
        .await?;
        Ok(String::new())
    }

    async fn after_failing_workflow_pushed(
        &self,
        _pr: Number,
        head: &str,
        name: &str,
        _line: &str,
    ) -> Result<()> {
        let commit = CommitId::from(head);
        sandbox::within(CHECK_RUN_WAIT, CHECK_RUN_POLL, async || {
            let missing = match self.github.commit_checks(&commit).await {
                Ok(checks) => {
                    let failed = checks.into_checks().into_iter().any(|check| {
                        check.name.as_str() == name && check.state == CheckState::Failed
                    });
                    if failed {
                        return Ok(());
                    }
                    format!("check {name} has not failed on {head} yet")
                }
                Err(error) => format!("cannot read the checks on {head}: {error:#}"),
            };
            let runs = describe_head_runs(&self.github, &commit)
                .await
                .unwrap_or_else(|error| format!("cannot list its workflow runs: {error:#}"));
            anyhow::bail!("{missing}; {runs}")
        })
        .await
    }

    fn reading_token(&self) -> String {
        self.token.clone()
    }

    fn unreadable_token(&self) -> String {
        format!("ghp_0000{}", uuid::Uuid::new_v4().simple())
    }

    async fn create_milestone(&self, title: &str) -> Result<Number> {
        let made = self
            .github
            .repo_request(Method::POST, "/milestones", Some(json!({"title": title})))
            .await?;
        made["number"]
            .as_u64()
            .map(Number)
            .context("a milestone has a number")
    }

    async fn delete_milestone(&self, number: Number) -> Result<()> {
        self.github
            .repo_request(Method::DELETE, &format!("/milestones/{}", number.0), None)
            .await?;
        Ok(())
    }
}

/// A sentence that lists the workflow runs GitHub has on `head`, each with its
/// ID, workflow file, status, conclusion and job count, or that says it has
/// none. A run whose jobs GitHub does not list shows the error in place of its
/// job count.
///
/// # Errors
///
/// Where GitHub does not list the workflow runs on `head`.
async fn describe_head_runs(github: &GitHub, head: &CommitId) -> Result<String> {
    let resource = CheckResource::WorkflowRuns;
    let listed = github
        .repo_request(
            Method::GET,
            &format!("/{}&per_page=100", resource.path(head)),
            None,
        )
        .await?;
    let runs = listed[resource.list()]
        .as_array()
        .context("GitHub lists the workflow runs")?;
    if runs.is_empty() {
        return Ok("GitHub lists no workflow runs on it".to_owned());
    }
    let mut described = vec![];
    for run in runs {
        let id = run["id"].as_u64().context("a workflow run has an ID")?;
        let path = run["path"].as_str().context("a workflow run has a path")?;
        let status = run["status"]
            .as_str()
            .context("a workflow run has a status")?;
        let conclusion = run["conclusion"].as_str().unwrap_or("not yet");
        let jobs = match job_count(github, id).await {
            Ok(count) => count.to_string(),
            Err(error) => format!("unknown ({error:#})"),
        };
        described.push(format!(
            "run {id} of {path}: status {status}, conclusion {conclusion}, jobs {jobs}"
        ));
    }
    let total = listed["total_count"].as_u64().unwrap_or_default();
    let unlisted = total.saturating_sub(runs.len() as u64);
    if unlisted > 0 {
        described.push(format!("{unlisted} more not listed"));
    }
    Ok(format!("its workflow runs: {}", described.join("; ")))
}

/// How many jobs GitHub lists for the latest attempt of workflow run `id`
/// (<https://docs.github.com/en/rest/actions/workflow-jobs#list-jobs-for-a-workflow-run>).
///
/// # Errors
///
/// Where GitHub does not count them.
async fn job_count(github: &GitHub, id: u64) -> Result<u64> {
    let listed = github
        .repo_request(Method::GET, &format!("/actions/runs/{id}/jobs"), None)
        .await?;
    listed["total_count"]
        .as_u64()
        .context("GitHub counts a workflow run's jobs")
}

struct Reached {
    github: GitHub,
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
    for (area, contracts) in contract::areas() {
        for (name, contract) in contracts {
            let on_github = runtime.clone();
            let reached = reached.clone();
            let trial = Trial::test(format!("github::{area}::{name}"), move || {
                let reached = reached.with_context(|| format!("{REPO_VARIABLE} is not set"));
                on_github
                    .block_on(async move {
                        let Reached {
                            github,
                            token,
                            repo,
                        } = &*reached?;
                        let backend = Arc::new(GitHubBackend {
                            github: github.clone(),
                            token: token.clone(),
                        });
                        let sandbox = Sandbox::new(backend, repo.clone(), tempfile::tempdir()?);
                        checked(contract, sandbox).await
                    })
                    .map_err(|error| format!("{error:#}").into())
            });
            trials.push(trial.with_ignored_flag(named.is_none()));
        }
    }
    libtest_mimic::run(&args, trials).exit_code()
}

async fn reach(repo: &str) -> Result<Reached> {
    let repo: Repo = repo.parse()?;
    let token = TOKEN_VARIABLES
        .into_iter()
        .find_map(|name| std::env::var(name).ok().filter(|t| !t.is_empty()))
        .context("set GH_TOKEN or GITHUB_TOKEN to the token of the sandbox's account")?;
    let github = GitHub::connect(&repo, token.clone()).await?;
    github.identity().await?;
    if let Err(error) = sweep(&github).await {
        eprintln!("cannot close what earlier runs left open in {repo}: {error:#}");
    }
    Ok(Reached {
        github,
        token,
        repo,
    })
}

async fn checked(contract: Contract, sandbox: Sandbox) -> Result<()> {
    let made = sandbox.made();
    let checked = contract(sandbox).await;
    if let Err(error) = made.clean_up().await {
        eprintln!("cannot clean up after a contract: {error:#}");
    }
    checked
}

#[expect(
    clippy::disallowed_methods,
    reason = "GitHub's own lag, which only the real time waits out"
)]
async fn sweep(github: &GitHub) -> Result<()> {
    let linewright = github.linewright();
    let before = chrono::Utc::now() - LONGEST_CONTRACT;
    let path = |page: u32| format!("/issues?state=open&per_page=100&page={page}");
    let mut left = vec![];
    for page in 1.. {
        let items = github.repo_request(Method::GET, &path(page), None).await?;
        let items = items.as_array().context("GitHub lists the open issues")?;
        for item in items {
            if left_over(item, &linewright, before) {
                let number = item["number"].as_u64().context("an issue has a number")?;
                left.push((Number(number), item.get("pull_request").is_some()));
            }
        }
        if items.len() < 100 {
            break;
        }
    }
    for (number, pull) in left {
        if pull {
            let pr = github
                .repo_request(Method::GET, &format!("/pulls/{}", number.0), None)
                .await?;
            github.close_pull(number).await?;
            if let Some(branch) = pr["head"]["ref"].as_str() {
                github.delete_branch(branch).await?;
            }
        } else {
            github.close_issue(number, CloseAs::NotPlanned).await?;
        }
    }
    let refs = github
        .repo_request(Method::GET, "/git/matching-refs/heads/", None)
        .await?;
    let refs = refs.as_array().context("GitHub lists the matching refs")?;
    for branch in refs {
        let name = branch["ref"].as_str().context("a ref has a name")?;
        let name = name.strip_prefix("refs/heads/").unwrap_or(name);
        let unnumbered = name
            .split_once('-')
            .filter(|(number, _)| number.bytes().all(|b| b.is_ascii_digit()))
            .map_or(name, |(_, rest)| rest);
        if !unnumbered.starts_with(sandbox::MARK) {
            continue;
        }
        let sha = branch["object"]["sha"]
            .as_str()
            .context("a ref has a commit")?;
        let commit = github
            .repo_request(Method::GET, &format!("/commits/{sha}"), None)
            .await?;
        let committed: Option<Timestamp> = commit["commit"]["committer"]["date"]
            .as_str()
            .and_then(|at| at.parse().ok());
        if committed.is_some_and(|at| at < before) {
            github.delete_branch(name).await?;
        }
    }
    Ok(())
}

fn left_over(item: &Value, linewright: &Login, before: Timestamp) -> bool {
    let opener = item["user"]["login"].as_str().map(Login::new);
    let updated: Option<Timestamp> = item["updated_at"].as_str().and_then(|at| at.parse().ok());
    let made = item["title"]
        .as_str()
        .is_some_and(|t| t.starts_with(sandbox::MARK));
    made && opener.as_ref() == Some(linewright) && updated.is_some_and(|at| at < before)
}
