//! What a run was given, as GitHub gave it then: at its start, and as each
//! of its agent stages started.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::domain::{Number, Timestamp};
use crate::git::CommitId;
use crate::store::{API_VERSION, RecordedItem, RecordedProperties, Resource, Store};

/// A run's input, as recorded at its start or at the start of one of its
/// agent stages.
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
    /// What started the run, as its JSON; `None` in a record that lacks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<Value>,
    /// For an agent stage that went on in a session of its worker, where
    /// that session's record stood as the stage started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionUpTo>,
}

/// A worker's session as it stood when a later stage of it started: the
/// first `bytes` of the harness's transcript that its record keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionUpTo {
    pub worker: String,
    pub bytes: u64,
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

/// Reads from `store` what `wanted` names, as it stands at `start`, for a
/// run that `event` started.
pub async fn record(
    store: &dyn Store,
    wanted: &Wanted,
    start: Timestamp,
    event: Value,
) -> Result<Input> {
    let items = store.record_items(&wanted.items).await?;
    let heads = store.heads(&wanted.branches).await?;
    let properties = store.record_properties().await?;
    Ok(Input {
        api_version: API_VERSION.to_string(),
        start,
        items: cut_comments_at(items, start),
        heads,
        properties: Some(properties),
        event: Some(event),
        session: None,
    })
}
