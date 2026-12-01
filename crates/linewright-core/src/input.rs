//! What a run was given as it started, as GitHub gave it then.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::{Number, Timestamp};
use crate::git::CommitId;
use crate::store::{API_VERSION, RecordedItem, RecordedProperties, Resource, Store};

/// A run's input, as recorded at its start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Input {
    /// The `X-GitHub-Api-Version` the items and properties were read with.
    pub api_version: String,
    pub start: Timestamp,
    /// Each with only the comments written at or before `start`.
    pub items: Vec<RecordedItem>,
    /// Each branch the run was given that existed at the start, with its
    /// head.
    pub heads: BTreeMap<String, CommitId>,
    /// `None` in a record that lacks them.
    #[serde(default)]
    pub properties: Option<RecordedProperties>,
}

/// The items and branches a run is given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub items: BTreeSet<Number>,
    /// The default branch, then the run's own branch, if it has one.
    pub branches: Vec<String>,
}

/// `items`, each with only the comments GitHub says were created at or
/// before `start`.
pub fn cut_comments_at(items: Vec<RecordedItem>, start: Timestamp) -> Vec<RecordedItem> {
    items
        .into_iter()
        .map(|mut item| {
            let comments = Resource::Comments.path(item.number);
            if let Some(Value::Array(listed)) = item.resources.get_mut(&comments) {
                listed.retain(|comment| {
                    comment["created_at"]
                        .as_str()
                        .and_then(|at| at.parse::<Timestamp>().ok())
                        .is_some_and(|at| at <= start)
                });
            }
            item
        })
        .collect()
}

/// Reads from `store` what `wanted` names, as it stands at `start`.
pub async fn record(store: &dyn Store, wanted: &Wanted, start: Timestamp) -> Result<Input> {
    let items = store.record_items(&wanted.items).await?;
    let heads = store.heads(&wanted.branches).await?;
    let properties = store.record_properties().await?;
    Ok(Input {
        api_version: API_VERSION.to_string(),
        start,
        items: cut_comments_at(items, start),
        heads,
        properties: Some(properties),
    })
}
