//! The tools that resume and discard a failed run.

use schemars::JsonSchema;
use serde::Deserialize;

use linewright_core::access::{Act, Permit, Read};
use linewright_core::runs::RunId;
use linewright_shell::actions::{self, Action, Missing, RunHeading};
use linewright_shell::api::FailedRunAct;

use super::{Context, Tool};

/// Has `serve` do `act` with the failed run `given`, as `permit` allows:
/// the run as it then stands.
async fn acted(
    permit: &Permit<Act>,
    context: &Context<'_>,
    given: &str,
    act: FailedRunAct,
) -> Result<RunHeading, String> {
    let id: RunId = given.parse()?;
    actions::act_on_failed_run(permit, context.sources, id, act)
        .await
        .map_err(|e| format!("{e:#}"))?;
    let reading: Permit<Read> = permit.clone().into();
    actions::run_heading(&reading, context.sources, &id)
        .await
        .map_err(|e| format!("{e:#}"))?
        .ok_or_else(|| Missing::Run(id.to_string()).to_string())
}

/// Resume a failed run: it goes on from the stage where it failed, in its
/// clone and its worker's session.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct ResumeRun {
    /// The run's ID, such as `1234`.
    run_id: String,
}

impl Tool for ResumeRun {
    const ACTION: Action = Action::ResumeRun;
    type Level = Act;
    type Output = RunHeading;

    fn changing(&self) -> String {
        format!("run {}", self.run_id)
    }

    async fn run(self, permit: &Permit<Act>, context: &Context<'_>) -> Result<RunHeading, String> {
        acted(permit, context, &self.run_id, FailedRunAct::Resume).await
    }
}

/// Discard a failed run: its clone, with its unpushed work, is removed, and
/// it cannot be resumed.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct DiscardRun {
    /// The run's ID, such as `1234`.
    run_id: String,
}

impl Tool for DiscardRun {
    const ACTION: Action = Action::DiscardRun;
    type Level = Act;
    type Output = RunHeading;

    fn changing(&self) -> String {
        format!("run {}", self.run_id)
    }

    async fn run(self, permit: &Permit<Act>, context: &Context<'_>) -> Result<RunHeading, String> {
        acted(permit, context, &self.run_id, FailedRunAct::Discard).await
    }
}
