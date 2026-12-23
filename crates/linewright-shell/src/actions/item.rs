//! The action that shows an item, and what it shows: the model that the page
//! renders and the tool returns.

use std::collections::BTreeMap;

use futures_util::StreamExt as _;
use schemars::JsonSchema;
use serde::Serialize;

use crate::access::{Permit, Read};
use crate::api::{self, Sources, Unexplained};
use crate::runs::{self, Run, RunId};
use linewright_core::board::{
    self, CardStatus, Column, ItemFacts, ItemSeen, Placed, Related, StatusFact, SubIssues, WaitFor,
};
use linewright_core::domain::{Number, Timestamp};
use linewright_core::engine::Hold;
use linewright_core::harness::HarnessKind;
use linewright_core::phrase::Phrase;
use linewright_core::store::Store;

/// How many of an item's runs its screen lists, the latest.
const RUNS_SHOWN: usize = 10;

/// How many of the items an item relates to are read from GitHub at once.
const READS_AT_ONCE: usize = 4;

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
    pub status: StatusStat,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_issues: Option<SubIssuesScreen>,
    /// The issue that it is a sub-issue of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_issue: Option<Number>,
    /// The run that filed it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filed_by: Option<RunId>,
    /// Each thing Linewright waits for before it acts on it next.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waiting_for: Vec<WaitRow>,
    /// The open or merged pull requests that close it, in number order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pull_requests: Vec<RelatedScreen>,
    /// The issues that it closes, in number order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub closes: Vec<RelatedScreen>,
}

/// An item's Status, as its Item shows it: the value, and the description,
/// where it has one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct StatusStat {
    #[serde(flatten)]
    pub value: StatusValue,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<Phrase>,
}

/// The value of an item's Status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "form", rename_all = "kebab-case")]
pub enum StatusValue {
    /// Its status, with the card status that its card shows, if any. An issue
    /// that heads a lane shows none.
    Status {
        status: Column,
        #[serde(skip_serializing_if = "Option::is_none")]
        card_status: Option<CardStatus>,
    },
    /// No status: Linewright leaves it alone.
    LeftAlone,
}

impl StatusStat {
    /// The Status of an item that stands as `fact` says.
    pub fn of(fact: &StatusFact) -> StatusStat {
        let value = match fact {
            StatusFact::Card(Placed { column, card }) => StatusValue::Status {
                status: *column,
                card_status: card.status(),
            },
            StatusFact::LaneHead {
                own: Some(Placed { column, .. }),
                ..
            } => StatusValue::Status {
                status: *column,
                card_status: None,
            },
            StatusFact::LaneHead { own: None, .. } | StatusFact::LeftAlone { .. } => {
                StatusValue::LeftAlone
            }
        };
        StatusStat {
            value,
            description: board::status_description(fact),
        }
    }
}

/// A row of Waiting for: the thing waited for, and until what.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct WaitRow {
    pub thing: Waited,
    pub until: Phrase,
}

/// A thing an item waits for, as the first cell of its row names it, in the
/// order of the rows: the run, the blocking issues by number, then the
/// things by name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Waited {
    /// The run that holds it.
    Run {
        run_id: RunId,
    },
    /// An open issue that blocks it, its title `None` where Linewright has
    /// not read it.
    Issue {
        number: Number,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Named {
        name: Named,
    },
}

/// A thing an item waits for that is named by its words alone: the holds,
/// ranked as they are, then a place among the working runs. It serializes
/// as its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Named {
    Drain,
    UsageLimit(HarnessKind),
    DailyCost,
    Environment,
    Files,
    Place,
}

impl Named {
    pub fn words(self) -> String {
        match self {
            Named::Drain => "The drain".into(),
            Named::UsageLimit(harness) => format!("The {harness} usage limit"),
            Named::DailyCost => "The daily cost limit".into(),
            Named::Environment => "The environment".into(),
            Named::Files => "The repository's files".into(),
            Named::Place => "A place among the working runs".into(),
        }
    }
}

impl Serialize for Named {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.words())
    }
}

impl JsonSchema for Named {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Named".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        String::json_schema(generator)
    }
}

impl WaitRow {
    /// The rows of `waits`, one for each thing, in the order of [`Waited`].
    /// A blocker is titled as Linewright read it in `read`.
    pub fn rows(waits: &[WaitFor], read: &BTreeMap<Number, ItemSeen>) -> Vec<WaitRow> {
        let mut rows: Vec<WaitRow> = waits.iter().flat_map(|wait| rows_of(wait, read)).collect();
        rows.sort_by(|a, b| a.thing.cmp(&b.thing));
        rows.dedup_by(|a, b| a.thing == b.thing);
        rows
    }
}

/// The rows of `wait`, a blocker titled as Linewright read it in `read`.
fn rows_of(wait: &WaitFor, read: &BTreeMap<Number, ItemSeen>) -> Vec<WaitRow> {
    let named = |name| Waited::Named { name };
    match wait {
        WaitFor::Run(run_id) => vec![WaitRow {
            thing: Waited::Run { run_id: *run_id },
            until: "the run ends".into(),
        }],
        WaitFor::Blocked(blockers) => blockers
            .iter()
            .map(|number| WaitRow {
                thing: Waited::Issue {
                    number: *number,
                    title: read.get(number).map(|item| item.title().to_string()),
                },
                until: "the issue is closed".into(),
            })
            .collect(),
        WaitFor::Hold(hold) => {
            let (name, until) = match hold {
                Hold::Drain => (Named::Drain, board::ends(*hold)),
                Hold::UsageLimit {
                    harness,
                    resets_at: Some(at),
                } => (Named::UsageLimit(*harness), Phrase::default().time(*at)),
                Hold::UsageLimit {
                    harness,
                    resets_at: None,
                } => (Named::UsageLimit(*harness), board::ends(*hold)),
                Hold::DailyCost { until } => (Named::DailyCost, Phrase::default().time(*until)),
                Hold::Environment => (Named::Environment, board::ends(*hold)),
                Hold::Files => (Named::Files, board::ends(*hold)),
            };
            vec![WaitRow {
                thing: named(name),
                until,
            }]
        }
        WaitFor::Queued => vec![WaitRow {
            thing: named(Named::Place),
            until: Phrase::from("fewer than ")
                .code("max-runs")
                .text(" runs work"),
        }],
    }
}

/// An issue's sub-issues, in GitHub's order, with how many are closed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct SubIssuesScreen {
    pub closed: usize,
    pub total: usize,
    pub items: Vec<RelatedScreen>,
}

/// An item that the Item lists among the items it relates to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum RelatedScreen {
    /// An item that Linewright read, with its Status as its own Item shows
    /// it.
    Read {
        number: Number,
        title: String,
        status: StatusStat,
    },
    /// An item that Linewright has not read: named by its number alone, with
    /// no Status.
    Unread { number: Number },
}

impl RelatedScreen {
    fn of(related: &Related) -> RelatedScreen {
        match related {
            Related::Read {
                number,
                title,
                status,
            } => RelatedScreen::Read {
                number: *number,
                title: title.clone(),
                status: StatusStat::of(status),
            },
            Related::Unread(number) => RelatedScreen::Unread { number: *number },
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

/// An item as `serve` read it from GitHub, and when, with the items it
/// relates to that were read with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemRead {
    pub seen: ItemSeen,
    /// The items it relates to that `serve` held no copy of, as read with it,
    /// each that could be read.
    pub related: Vec<ItemSeen>,
    pub at: Timestamp,
}

/// #`number` as `serve` reads it from GitHub now, then, a few at a time, the
/// items it relates to that `serve` holds no copy of.
pub async fn read_item(
    _: &Permit<Read>,
    sources: &Sources,
    number: Number,
) -> Result<ItemRead, Unexplained> {
    let served = sources.served.borrow().clone();
    let served = served.ok_or(Unexplained::NotPolledYet)?;
    let seen = match served.store().any_item(number).await {
        Ok(Some(read)) => ItemSeen::of(&read),
        Ok(None) => return Err(Unexplained::NoSuchItem(number)),
        Err(e) => return Err(Unexplained::Unread(e.context(format!("reading {number}")))),
    };
    let held = &served.view().work.items;
    let unheld: Vec<Number> = board::related_numbers(&seen)
        .into_iter()
        .filter(|related| !held.contains_key(related))
        .collect();
    let related = read_related(served.store(), unheld).await;
    Ok(ItemRead {
        seen,
        related,
        at: sources.clock.now(),
    })
}

/// Each of `numbers` that `store` reads, a few at a time, leaving out one that
/// it finds no item for or fails to read.
async fn read_related(store: &dyn Store, numbers: Vec<Number>) -> Vec<ItemSeen> {
    futures_util::stream::iter(numbers)
        .map(|number| async move {
            match store.any_item(number).await {
                Ok(read) => read.map(|read| ItemSeen::of(&read)),
                Err(e) => {
                    tracing::warn!("reading {number}, which an item relates to: {e:#}");
                    None
                }
            }
        })
        .buffer_unordered(READS_AT_ONCE)
        .filter_map(std::future::ready)
        .collect()
        .await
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
/// run record, and with `read`, and the items read with it, each in place of
/// what `serve` last read of it, where `serve`'s read is not newer. Without a
/// view, the facts of an item that Linewright knows nothing more of.
pub async fn item_facts(_: &Permit<Read>, sources: &Sources, read: &ItemRead) -> ItemFactsScreen {
    let Some(view) = api::view(sources) else {
        return ItemFactsScreen::of(&read.seen, read.at, &ItemFacts::alone(), &BTreeMap::new());
    };
    let runs = sources.runs.read_or_none().await;
    let held = &view.work.items;
    let seen = newer(held, &read.seen);
    let also_read: Vec<ItemSeen> = read
        .related
        .iter()
        .map(|item| newer(held, item).clone())
        .collect();
    let facts = board::item_facts(&view.work, &runs, seen, &also_read, sources.clock.now());
    ItemFactsScreen::of(seen, read.at, &facts, &view.work.items)
}

/// The newer of what `serve` holds of `read`'s item in `held` and `read`.
fn newer<'a>(held: &'a BTreeMap<Number, ItemSeen>, read: &'a ItemSeen) -> &'a ItemSeen {
    ItemSeen::newer(held.get(&read.number()), read)
}

impl ItemFactsScreen {
    /// The facts of `seen`, read at `last_read`, from `facts`, with the items
    /// they name as Linewright read them in `read`.
    fn of(
        seen: &ItemSeen,
        last_read: Timestamp,
        facts: &ItemFacts,
        read: &BTreeMap<Number, ItemSeen>,
    ) -> ItemFactsScreen {
        let related = |items: &[Related]| items.iter().map(RelatedScreen::of).collect();
        ItemFactsScreen {
            number: seen.number(),
            title: seen.title().to_string(),
            pull_request: seen.is_pull(),
            last_read,
            status: StatusStat::of(&facts.status),
            sub_issues: facts
                .sub_issues
                .as_ref()
                .map(|SubIssues { closed, items }| SubIssuesScreen {
                    closed: *closed,
                    total: items.len(),
                    items: related(items),
                }),
            parent_issue: facts.parent,
            filed_by: facts.filed_by,
            waiting_for: WaitRow::rows(&facts.waiting_for, read),
            pull_requests: related(&facts.pull_requests),
            closes: related(&facts.closes),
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
