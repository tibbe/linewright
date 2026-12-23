//! The actions that resume and discard a failed run, which `serve` takes.

use crate::access::{Act, Holder, Permit};
use crate::api::{FailedRunAct, Sources};
use crate::factory::NotDone;
use linewright_core::runs::RunId;

use super::{Ended, Ending, logged};

/// Has `serve` do `act` with the failed run `id`: resume it or discard it.
///
/// # Errors
///
/// As `serve` refuses it, or fails to.
pub async fn act_on_failed_run(
    permit: &Permit<Act, impl Holder>,
    sources: &Sources,
    id: RunId,
    act: FailedRunAct,
) -> Result<(), NotDone> {
    let done = sources.failed_runs.ask(id, act).await;
    logged(
        permit.holder(),
        act.action(),
        &format!("run {id}"),
        Ended::of(&done),
    );
    done
}

impl Ending for NotDone {
    fn failure(&self) -> Option<&anyhow::Error> {
        match self {
            NotDone::Error(e) => Some(e),
            NotDone::NoSuchRun(_)
            | NotDone::NotFailed(_)
            | NotDone::Discarded(_)
            | NotDone::Held { .. }
            | NotDone::Exiting => None,
        }
    }
}
