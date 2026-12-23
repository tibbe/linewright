//! The tools that show the work: each returns what its screen shows, as the
//! model its page renders.

use std::num::NonZeroUsize;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use linewright_core::access::{Permit, Read};
use linewright_core::config;
use linewright_core::dashboard::Window;
use linewright_core::domain::{Number, Timestamp};
use linewright_core::runs::{self, Run, RunId};
use linewright_core::transcript::lines::Verbosity;
use linewright_shell::actions::{
    self, Action, BoardScreen, DashboardScreen, EntryScreen, ItemScreen, Missing, RunHeading,
    ServerScreen, SessionScreen,
};
use linewright_shell::api::Unexplained;

use super::{Context, Tool, refused};
use crate::mcp::page::{Earlier, Latest, Paging, missing};

/// See the board.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct GetBoard {
    /// The login of the person to narrow the board to.
    person: Option<String>,
}

impl Tool for GetBoard {
    const ACTION: Action = Action::GetBoard;
    type Level = Read;
    type Output = BoardScreen;

    async fn run(
        self,
        permit: &Permit<Read>,
        context: &Context<'_>,
    ) -> Result<BoardScreen, String> {
        let person = self.person.as_deref().and_then(actions::chosen_person);
        Ok(actions::get_board(permit, context.sources, person.as_ref()).await)
    }
}

/// See the dashboard.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct GetDashboard {
    /// The window of UTC days ending today: the last 7 (`7d`, the
    /// default), 30 (`30d`) or 90 (`90d`).
    window: Option<Window>,
}

impl Tool for GetDashboard {
    const ACTION: Action = Action::GetDashboard;
    type Level = Read;
    type Output = DashboardScreen;

    async fn run(
        self,
        permit: &Permit<Read>,
        context: &Context<'_>,
    ) -> Result<DashboardScreen, String> {
        actions::get_dashboard(permit, context.sources, self.window.unwrap_or_default())
            .await
            .map_err(|e| format!("{e:#}"))
    }
}

/// See an item.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct GetItem {
    /// The issue's or pull request's number.
    number: u64,
}

impl Tool for GetItem {
    const ACTION: Action = Action::GetItem;
    type Level = Read;
    type Output = ItemScreen;

    async fn run(self, permit: &Permit<Read>, context: &Context<'_>) -> Result<ItemScreen, String> {
        match actions::get_item(permit, context.sources, Number(self.number)).await {
            Ok(item) => Ok(item),
            Err(Unexplained::NoSuchItem(number)) => Err(Missing::Item(number).to_string()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// See the runs, newest first, narrowed by the filters of Runs. It holds the
/// fields of [`Paging`] rather than flattening it, since serde reads no unknown
/// field of a struct that flattens another as refused
/// (<https://serde.rs/container-attrs.html#deny_unknown_fields>).
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct ListRuns {
    /// The issue or pull request whose runs to list.
    item: Option<u64>,
    /// Keeps the runs that went through this stage.
    stage: Option<String>,
    /// Keeps the runs that started at or after a time
    /// (2026-10-14T12:00:00Z), a date (2026-10-14) or a duration ago (2h).
    since: Option<String>,
    /// How many to give at most: 100 without it.
    limit: Option<NonZeroUsize>,
    /// The `after` of the list that gave the ones before: gives those after
    /// it.
    after: Option<String>,
}

/// The runs, as [`ListRuns`] gives them: a page of them, by the names
/// `runs --json` gives them.
#[derive(Serialize, JsonSchema)]
pub(super) struct RunsPage {
    runs: Vec<Run>,
    #[serde(skip_serializing_if = "Option::is_none")]
    left_out: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<String>,
}

impl Tool for ListRuns {
    const ACTION: Action = Action::ListRuns;
    type Level = Read;
    type Output = RunsPage;

    async fn run(self, permit: &Permit<Read>, context: &Context<'_>) -> Result<RunsPage, String> {
        let now = context.sources.clock.now();
        let since = self
            .since
            .as_deref()
            .map(|since| config::parse_since(since.trim()).map_err(|e| refused("since", &e)))
            .transpose()?;
        let query = runs::Query {
            item: self.item.map(Number),
            stage: self.stage,
            since: since.map(|since| since.at(now)),
            limit: None,
        };
        let listed = actions::list_runs(permit, context.sources, &query, now)
            .await
            .map_err(|e| format!("{e:#}"))?;
        let after = match &self.after {
            Some(after) => {
                let after = run_after(permit, context, after).await?;
                Some(newest_first(after.started_at, after.id))
            }
            None => None,
        };
        let paging = Paging {
            limit: self.limit,
            after: self.after,
        };
        let page = paging.page_in_order(
            listed.runs,
            |run| run.id.to_string(),
            |run, _| {
                after
                    .as_ref()
                    .is_some_and(|after| newest_first(run.started_at, run.id) < *after)
            },
        );
        Ok(RunsPage {
            runs: page.items,
            left_out: page.left_out,
            after: page.after,
        })
    }
}

/// The run `after` names, whether or not the list still holds it, or else
/// the refusal of an `after` that is no run ID or names no run.
async fn run_after(
    permit: &Permit<Read>,
    context: &Context<'_>,
    after: &str,
) -> Result<RunHeading, String> {
    let id: RunId = after.parse()?;
    actions::run_heading(permit, context.sources, &id)
        .await
        .map_err(|e| format!("{e:#}"))?
        .ok_or_else(|| missing(after))
}

/// Where the run `id`, started at `started_at`, is in a list of runs,
/// newest first: after each run whose place is greater.
fn newest_first(started_at: Timestamp, id: RunId) -> (Timestamp, RunId) {
    (started_at, id)
}

/// See a run: its heading, its sessions and the latest entries of its
/// transcripts.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::mcp) struct GetRun {
    /// The run's ID, such as `1234`.
    run_id: String,
    /// Whether to give the transcripts in full, as the verbose switch does.
    #[serde(default)]
    verbose: bool,
    /// How many of the latest entries to give at most: 100 without it.
    limit: Option<NonZeroUsize>,
    /// The `before` of the call that gave the entries after: gives those
    /// before them.
    before: Option<String>,
}

/// A run, as [`GetRun`] gives it: its heading, its sessions, and the
/// latest of its entries, with how many earlier ones it left out and the
/// `before` that gives those.
#[derive(Serialize, JsonSchema)]
pub(super) struct RunPage {
    #[serde(flatten)]
    heading: RunHeading,
    sessions: Vec<SessionScreen>,
    #[serde(flatten)]
    latest: Latest<EntryScreen>,
}

impl Tool for GetRun {
    const ACTION: Action = Action::GetRun;
    type Level = Read;
    type Output = RunPage;

    async fn run(self, permit: &Permit<Read>, context: &Context<'_>) -> Result<RunPage, String> {
        let missing = || Missing::Run(self.run_id.clone()).to_string();
        let id: RunId = self.run_id.parse()?;
        let verbosity = Verbosity::of(self.verbose);
        let run = actions::get_run(permit, context.sources, &id, verbosity)
            .await
            .map_err(|e| format!("{e:#}"))?
            .ok_or_else(missing)?;
        let earlier = Earlier {
            limit: self.limit,
            before: self.before,
        };
        Ok(RunPage {
            heading: run.heading,
            sessions: run.sessions,
            latest: earlier.latest(run.entries, |entry| entry.id.clone())?,
        })
    }
}

/// See Linewright itself.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[expect(
    clippy::empty_structs_with_brackets,
    reason = "serde reads a unit struct from null, and a tool's arguments are an object"
)]
pub(in crate::mcp) struct GetServer {}

impl Tool for GetServer {
    const ACTION: Action = Action::GetServer;
    type Level = Read;
    type Output = ServerScreen;

    async fn run(
        self,
        permit: &Permit<Read>,
        context: &Context<'_>,
    ) -> Result<ServerScreen, String> {
        Ok(actions::get_server(permit, context.sources).await)
    }
}
