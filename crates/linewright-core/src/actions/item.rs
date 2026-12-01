//! The action that shows an item, and what it shows: the model that the page
//! renders and the tool returns.

use schemars::JsonSchema;
use serde::Serialize;

use crate::access::{Permit, Read};
use crate::api::{self, Sources, Unexplained};
use crate::domain::{Number, Timestamp};
use crate::repo_files::FileError;
use crate::runs::{self, Run};

/// How many of an item's runs its screen lists, the latest.
const RUNS_SHOWN: usize = 10;

/// An item as its screen shows it: its facts, and its runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ItemScreen {
    #[serde(flatten)]
    pub facts: ItemFactsScreen,
    #[serde(flatten)]
    pub runs: ItemRuns,
}

/// An item's heading and facts: what `serve` read of it, and Linewright's
/// own facts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ItemFactsScreen {
    pub number: Number,
    pub title: String,
    pub pull_request: bool,
    /// When `serve` last read it.
    pub last_read: Timestamp,
    /// The files of the repository's Linewright cannot use, by path.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unusable_files: Vec<FileError>,
}

/// An item's latest runs, newest first, as `runs N` lists them, with how
/// many earlier ones were left out.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ItemRuns {
    pub runs: Vec<Run>,
    pub left_out: usize,
}

/// The files of the repository's Linewright cannot use, as `serve` last
/// read them, by path: none before its first poll.
pub fn unusable_files(_: &Permit<Read>, sources: &Sources) -> Vec<FileError> {
    api::view(sources)
        .map(|view| view.unusable)
        .unwrap_or_default()
}

/// #`number` as its screen shows it, as `serve` reads it from GitHub now.
pub async fn get_item(
    permit: &Permit<Read>,
    sources: &Sources,
    number: Number,
) -> Result<ItemScreen, Unexplained> {
    let explanation = api::item_answer(sources, number).await?;
    Ok(ItemScreen {
        facts: ItemFactsScreen {
            number: explanation.number,
            title: explanation.title,
            pull_request: explanation.pull_request,
            last_read: explanation.last_read,
            unusable_files: explanation.unusable_files,
        },
        runs: item_runs(permit, sources, number).await,
    })
}

/// #`number`'s latest runs, from their records, whether or not Linewright
/// manages it.
pub async fn item_runs(_: &Permit<Read>, sources: &Sources, number: Number) -> ItemRuns {
    let query = runs::Query {
        item: Some(number),
        limit: Some(RUNS_SHOWN),
        ..runs::Query::default()
    };
    runs::list(
        api::recorded_or_none(sources).await,
        &query,
        sources.clock.now(),
    )
    .map(|listing| ItemRuns {
        runs: listing.runs,
        left_out: listing.left_out,
    })
    .unwrap_or_default()
}
