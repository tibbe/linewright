use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use linewright::COMMIT;
use linewright::cli::{self, Systems};
use linewright_antigravity::Antigravity;
use linewright_claude::ClaudeCode;
use linewright_codex::Codex;
use linewright_core::domain::Repo;
use linewright_core::harness::{Harness, HarnessKind, HarnessSettings, Program};
use linewright_core::store::Store;
use linewright_github::GitHub;
use linewright_shell::serving::UiRouter;

/// GitHub, the harnesses and the web UI.
struct Real;

#[async_trait(?Send)]
impl Systems for Real {
    async fn store(&self, repo: &Repo, token: String) -> Result<Arc<dyn Store>> {
        Ok(Arc::new(GitHub::connect(repo, token).await?))
    }

    fn program(&self, kind: HarnessKind) -> Program {
        match kind {
            HarnessKind::Antigravity => linewright_antigravity::PROGRAM,
            HarnessKind::Claude => linewright_claude::PROGRAM,
            HarnessKind::Codex => linewright_codex::PROGRAM,
        }
    }

    fn harness(&self, kind: HarnessKind, settings: HarnessSettings) -> Arc<dyn Harness> {
        match kind {
            HarnessKind::Antigravity => Arc::new(Antigravity(settings)),
            HarnessKind::Claude => Arc::new(ClaudeCode(settings)),
            HarnessKind::Codex => Arc::new(Codex(settings)),
        }
    }

    fn ui(&self) -> UiRouter {
        linewright_web::router
    }

    fn webhook_receiver(&self) -> Arc<dyn linewright_core::webhook::Receiver> {
        Arc::new(linewright_github::webhook::GitHubWebhooks)
    }
}

fn main() -> ExitCode {
    cli::main(COMMIT, &Real)
}
