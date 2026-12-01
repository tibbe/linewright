//! The action that shows an item, and what it shows: the model that the page
//! renders and the tool returns.

use schemars::JsonSchema;
use serde::Serialize;

use crate::access::{Permit, Read};
use crate::api::{self, Sources, Unexplained};
use crate::board::{self, CardStatus, Column, ItemFacts, ItemSeen, Related, StatusFact, SubIssues};
use crate::domain::{Number, Timestamp};
use crate::phrase::Phrase;
use crate::repo_files::FileError;
use crate::runs::{self, Run, RunId};

use super::board::LaneHeadScreen;

/// How many of an item's runs its screen lists, the latest.
const RUNS_SHOWN: usize = 10;

/// An item as its screen shows it: its facts, and its runs.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct ItemScreen {
    #[serde(flatten)]
    pub facts: ItemFactsScreen,
    #[serde(flatten)]
    pub runs: ItemRuns,
}

/// An item's heading and facts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct ItemFactsScreen {
    pub number: Number,
    pub title: String,
    pub pull_request: bool,
    /// When `serve` last read it.
    pub last_read: Timestamp,
    pub status: StatusScreen,
    /// Each thing Linewright waits for before it acts on it next.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waiting_for: Vec<Phrase>,
    /// The issue that it is a sub-issue of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_issue: Option<RelatedScreen>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_issues: Option<SubIssuesScreen>,
    /// The run that filed it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filed_by: Option<RunId>,
    /// The open or merged pull requests that close it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pull_requests: Vec<RelatedScreen>,
    /// The issues that it closes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub closes: Vec<RelatedScreen>,
    /// The files of the repository's Linewright cannot use, by path.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unusable_files: Vec<FileError>,
}

/// Where an item stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "form", rename_all = "kebab-case")]
pub enum StatusScreen {
    /// An item with a status that heads no lane, with its card's line and
    /// card status.
    Card {
        status: Column,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<Phrase>,
        #[serde(skip_serializing_if = "Option::is_none")]
        card_status: Option<CardStatus>,
        /// For an item in Done, whether it shows as done, rather than as
        /// cancelled.
        #[serde(skip_serializing_if = "Option::is_none")]
        done: Option<bool>,
    },
    /// An issue that heads a lane: its status, `None` where it has none.
    LaneHead {
        status: Option<Column>,
        no_required_label: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        finished: Option<Timestamp>,
    },
    /// An item without a status, which Linewright leaves alone.
    LeftAlone { no_required_label: bool },
}

/// An issue's sub-issues, with how many are closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct SubIssuesScreen {
    pub closed: usize,
    pub total: usize,
    pub items: Vec<RelatedScreen>,
}

/// An item that a fact lists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RelatedScreen {
    /// An item, its title `None` where Linewright has not read it, with the
    /// card status that its card shows, if any.
    Item {
        number: Number,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        pull_request: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        card_status: Option<CardStatus>,
    },
    /// An issue that heads a lane.
    LaneHead(LaneHeadScreen),
}

impl RelatedScreen {
    fn of(related: &Related) -> RelatedScreen {
        match related {
            Related::Item {
                number,
                title,
                pull_request,
                status,
            } => RelatedScreen::Item {
                number: *number,
                title: title.clone(),
                pull_request: *pull_request,
                card_status: *status,
            },
            Related::LaneHead(heading) => RelatedScreen::LaneHead(LaneHeadScreen::of(heading)),
        }
    }
}

/// An item's latest runs, newest first, as `runs N` lists them, with how
/// many earlier ones were left out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, JsonSchema)]
pub struct ItemRuns {
    pub runs: Vec<Run>,
    pub left_out: usize,
}

/// An item as `serve` read it from GitHub, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemRead {
    pub seen: ItemSeen,
    pub at: Timestamp,
}

/// #`number` as `serve` reads it from GitHub now.
pub async fn read_item(
    _: &Permit<Read>,
    sources: &Sources,
    number: Number,
) -> Result<ItemRead, Unexplained> {
    let served = sources.served.borrow().clone();
    let served = served.ok_or(Unexplained::NotPolledYet)?;
    match served.store().any_item(number).await {
        Ok(Some(read)) => Ok(ItemRead {
            seen: ItemSeen::of(&read),
            at: sources.clock.now(),
        }),
        Ok(None) => Err(Unexplained::NoSuchItem(number)),
        Err(e) => Err(Unexplained::Unread(e.context(format!("reading {number}")))),
    }
}

/// #`number` as its screen shows it, as `serve` reads it from GitHub now.
pub async fn get_item(
    permit: &Permit<Read>,
    sources: &Sources,
    number: Number,
) -> Result<ItemScreen, Unexplained> {
    let read = read_item(permit, sources, number).await?;
    Ok(ItemScreen {
        facts: item_facts(permit, sources, &read).await,
        runs: item_runs(permit, sources, number).await,
    })
}

/// The facts of `read` as the board stands now: with `serve`'s view and the
/// run record, and with `read` in place of what `serve` last read of it,
/// where `serve`'s read is not newer. Without a view, the facts of an item
/// that Linewright knows nothing more of.
pub async fn item_facts(_: &Permit<Read>, sources: &Sources, read: &ItemRead) -> ItemFactsScreen {
    let Some(view) = api::view(sources) else {
        return ItemFactsScreen::of(&read.seen, read.at, &ItemFacts::alone(), vec![]);
    };
    let runs = sources.runs.read_or_none().await;
    let seen = match view.work.items.get(&read.seen.number()) {
        Some(served) if served.updated_at() > read.seen.updated_at() => served,
        Some(_) | None => &read.seen,
    };
    let facts = board::item_facts(&view.work, &runs, seen, sources.clock.now());
    ItemFactsScreen::of(seen, read.at, &facts, view.unusable)
}

impl ItemFactsScreen {
    fn of(
        seen: &ItemSeen,
        last_read: Timestamp,
        facts: &ItemFacts,
        unusable_files: Vec<FileError>,
    ) -> ItemFactsScreen {
        let status = match &facts.status {
            StatusFact::Card { column, card } => StatusScreen::Card {
                status: *column,
                line: board::card_line(card),
                card_status: card.status(),
                done: card.done(),
            },
            StatusFact::LaneHead {
                column,
                no_required_label,
                finished,
            } => StatusScreen::LaneHead {
                status: *column,
                no_required_label: *no_required_label,
                finished: *finished,
            },
            StatusFact::LeftAlone { no_required_label } => StatusScreen::LeftAlone {
                no_required_label: *no_required_label,
            },
        };
        let related = |items: &[Related]| items.iter().map(RelatedScreen::of).collect();
        ItemFactsScreen {
            number: seen.number(),
            title: seen.title().to_string(),
            pull_request: seen.is_pull(),
            last_read,
            status,
            waiting_for: facts
                .waiting_for
                .iter()
                .map(board::waiting_for_line)
                .collect(),
            parent_issue: facts.parent.as_ref().map(RelatedScreen::of),
            sub_issues: facts
                .sub_issues
                .as_ref()
                .map(|SubIssues { closed, items }| SubIssuesScreen {
                    closed: *closed,
                    total: items.len(),
                    items: related(items),
                }),
            filed_by: facts.filed_by,
            pull_requests: related(&facts.pull_requests),
            closes: related(&facts.closes),
            unusable_files,
        }
    }
}

/// #`number`'s latest runs, from their records.
pub async fn item_runs(_: &Permit<Read>, sources: &Sources, number: Number) -> ItemRuns {
    let query = runs::Query {
        item: Some(number),
        limit: Some(RUNS_SHOWN),
        ..runs::Query::default()
    };
    runs::list(&sources.runs, &query, sources.clock.now())
        .await
        .map(|listing| ItemRuns {
            runs: listing.runs,
            left_out: listing.left_out,
        })
        .unwrap_or_default()
}
