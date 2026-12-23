//! The actions that show the runs and Linewright itself: Runs, Run and
//! Server.

use anyhow::Result;
use schemars::JsonSchema;
use serde::Serialize;

use crate::access::{Permit, Read};
use crate::api::{self, Sources};
use crate::environment::shown::BuildShown;
use crate::logs::KeptRuns;
use crate::runs::{self, ListError, Listing};
use linewright_core::domain::Timestamp;
use linewright_core::status::Linewright;

/// The runs `query` asks for, as of `now`: none for an item without runs.
pub async fn list_runs(
    _: &Permit<Read>,
    sources: &Sources,
    query: &runs::Query,
    now: Timestamp,
) -> Result<Listing> {
    match runs::answer(Some(&sources.runs), query, now).await {
        Ok(listing) => Ok(listing),
        Err(ListError::NoRuns(_)) => Ok(Listing {
            runs: vec![],
            left_out: 0,
        }),
        Err(ListError::Other(e)) => Err(e),
    }
}

/// The names of the stages that runs went through, in the order of the
/// names.
pub async fn run_stages(_: &Permit<Read>, sources: &Sources) -> Result<Vec<String>> {
    sources.runs.stages().await
}

/// Where the transcripts of `serve`'s runs are read from.
pub fn run_transcripts(_: &Permit<Read>, sources: &Sources) -> KeptRuns {
    KeptRuns::Database(sources.runs.clone())
}

/// Linewright itself as Server shows it, with the names `status` and
/// `environment` give the same facts.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct ServerScreen {
    /// The facts about Linewright that `status` shows.
    pub linewright: Linewright,
    /// The environment's builds, as `environment` shows them.
    pub builds: Vec<BuildShown>,
}

/// What every screen's frame shows of Linewright, from one read of
/// `serve`'s view and the environment.
pub struct Overview {
    pub server: ServerScreen,
}

/// Linewright itself as Server shows it now.
pub async fn get_server(permit: &Permit<Read>, sources: &Sources) -> ServerScreen {
    overview(permit, sources).await.server
}

/// What every screen's frame shows of Linewright now.
pub async fn overview(_: &Permit<Read>, sources: &Sources) -> Overview {
    let view = api::view(sources);
    let (environment, builds) = api::environment_or_none(sources)
        .await
        .and_then(|answer| answer.environment)
        .map_or((None, Vec::new()), |environment| {
            (Some(environment.shown), environment.builds)
        });
    let working_runs = sources.runs.working().await.unwrap_or_else(|e| {
        tracing::warn!(error = format!("{e:#}"), "counting the working runs failed");
        0
    });
    let linewright = api::linewright_of(sources, view.as_ref(), environment, working_runs).await;
    Overview {
        server: ServerScreen { linewright, builds },
    }
}
