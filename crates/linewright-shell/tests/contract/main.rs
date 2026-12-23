//! Runs the shared `Store` contract suite against `LocalStore`.

use std::num::NonZeroU64;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use async_trait::async_trait;
use libtest_mimic::{Arguments, Trial};
use linewright_core::checks::{Check, JobId, NonBlank, Reporter, WorkflowId};
use linewright_core::clock::{Clock, SystemClock};
use linewright_core::domain::{CheckState, Login, MergeMethods, Number, Repo, ReviewState};
use linewright_core::store::Store;
use linewright_core::store::contract::{self, Backend, Contract, Sandbox};
use linewright_shell::store::local::{CheckRecord, LocalStore, Seed};
use tokio::runtime::Runtime;

const LOCAL_REPO: &str = "contract/sandbox";
const LOCAL_LINEWRIGHT: &str = "contract-linewright";
const LOCAL_READER: &str = "contract-reader";
const LOCAL_OWNER: &str = "contract-owner";
const THREAD_REVIEW: &str = "Started by a contract.";
const LOCAL_RESOLUTION: chrono::TimeDelta = chrono::TimeDelta::nanoseconds(1);

struct LocalBackend {
    store: Arc<LocalStore>,
    clock: Arc<dyn Clock>,
}

#[async_trait]
impl Backend for LocalBackend {
    fn store(&self) -> &dyn Store {
        &*self.store
    }

    fn lag(&self) -> Duration {
        Duration::ZERO
    }

    fn skew(&self) -> chrono::TimeDelta {
        chrono::TimeDelta::zero()
    }

    async fn tick(&self) {
        let start = self.clock.now();
        self.clock.sleep_until(start + LOCAL_RESOLUTION).await;
    }

    async fn reopen_pull(&self, pr: Number) -> Result<()> {
        self.store.reopen_pull_as(LOCAL_LINEWRIGHT, pr)
    }

    async fn start_thread(&self, pr: Number, path: &str, body: &str) -> Result<String> {
        self.store
            .review_as(
                LOCAL_LINEWRIGHT,
                pr,
                ReviewState::Commented,
                THREAD_REVIEW,
                &[(path, body)],
            )
            .await?;
        Ok(String::new())
    }

    async fn after_failing_workflow_pushed(
        &self,
        pr: Number,
        _head: &str,
        name: &str,
        line: &str,
    ) -> Result<()> {
        self.tick().await;
        self.store
            .set_checks(
                pr,
                vec![CheckRecord {
                    check: Check {
                        name: NonBlank::new(name).context("a blank check name")?,
                        reporter: Reporter::Job {
                            job: JobId(NonZeroU64::MIN),
                            workflow: WorkflowId(NonZeroU64::MIN),
                            event: NonBlank::new("push").context("a blank event")?,
                        },
                        state: CheckState::Failed,
                        description: None,
                        url: None,
                    },
                    log: line.into(),
                }],
            )
            .await?;
        Ok(())
    }

    fn reading_token(&self) -> String {
        LOCAL_READER.into()
    }

    fn unreadable_token(&self) -> String {
        let token = format!("ghp_0000{}", uuid::Uuid::new_v4().simple());
        self.store.refuse_reads_by(&token);
        token
    }

    async fn create_milestone(&self, title: &str) -> Result<Number> {
        Ok(self.store.create_milestone(title))
    }

    async fn delete_milestone(&self, _number: Number) -> Result<()> {
        Ok(())
    }
}

async fn local_sandbox() -> Result<Sandbox> {
    let scratch = tempfile::tempdir()?;
    let repo: Repo = LOCAL_REPO.parse()?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let store = LocalStore::create(
        &scratch.path().join("store"),
        Seed {
            repo: repo.clone(),
            default_branch: "main".into(),
            linewright: Login::new(LOCAL_LINEWRIGHT),
            issue_types: None,
            linear_history: false,
            requires_up_to_date: false,
            allowed_merge_methods: MergeMethods::all(),
        },
        clock.clone(),
    )
    .await?;
    store
        .commit(
            LOCAL_OWNER,
            "main",
            &[("README.md", "# The sandbox\n")],
            "Initial commit",
        )
        .await?;
    Ok(Sandbox::new(
        Arc::new(LocalBackend {
            store: Arc::new(store),
            clock,
        }),
        repo,
        scratch,
    ))
}

async fn checked(contract: Contract, sandbox: Sandbox) -> Result<()> {
    let made = sandbox.made();
    let checked = contract(sandbox).await;
    if let Err(error) = made.clean_up().await {
        eprintln!("cannot clean up after a contract: {error:#}");
    }
    checked
}

fn main() -> ExitCode {
    let args = Arguments::from_args();
    let runtime = Arc::new(Runtime::new().expect("the contracts have a runtime"));
    let mut trials = vec![];
    for (area, contracts) in contract::areas() {
        for (name, contract) in contracts {
            let rt = runtime.clone();
            trials.push(Trial::test(format!("local::{area}::{name}"), move || {
                rt.block_on(async move { checked(contract, local_sandbox().await?).await })
                    .map_err(|error| format!("{error:#}").into())
            }));
        }
    }
    libtest_mimic::run(&args, trials).exit_code()
}
