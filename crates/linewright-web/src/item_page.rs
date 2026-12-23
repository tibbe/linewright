//! The item page: #N's heading, its facts as stats, what Linewright waits
//! for, the items it relates to and its runs.

use askama::Template;
use askama_web::WebTemplate;
use axum::extract::{Path, Query};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use linewright_core::domain::{ItemKind, Number};
use linewright_core::phrase::Status;
use linewright_core::runs::RunId;
use linewright_shell::actions::{
    self, ItemFactsScreen, RelatedScreen, StatusStat, StatusValue, WaitRow, Waited,
};
use linewright_shell::api::{Sources, Unexplained};

use super::caller::Reader;
use super::cards::{self, line_html};
use super::html::{self, Html};
use super::icons;
use super::icons::CardIcon;
use super::item_parts::{ItemNumberLink, OneLineItem, TextItem, Weight};
use super::names::Naming;
use super::pages::{PageHref, Pages, PagesShown, Requested};
use super::runs_table::{RunsRegion, RunsShown};
use super::shell::{self, Frame, Heading, Navigation, Place};
use super::stats::Stat;
use super::table::View;
use super::{ErrorPage, Page, events, nothing_there, render, with_filters};

/// #N's facts, ready for the page: its stats, what Linewright waits for,
/// and the tables of the items it relates to that have rows.
struct ItemShown {
    stats: Vec<Stat>,
    waits: Vec<WaitShown>,
    related: Vec<RelatedShown>,
}

/// A row of Waiting for: the thing, and until what.
struct WaitShown {
    thing: Html,
    until: Html,
}

impl ItemShown {
    /// #N's `facts`, each related table on the page `paging` asks for.
    fn of(facts: &ItemFactsScreen, naming: &Naming, paging: Paging) -> ItemShown {
        ItemShown {
            stats: stats(facts, naming),
            waits: facts
                .waiting_for
                .iter()
                .map(|row| WaitShown::of(row, naming))
                .collect(),
            related: RelatedTable::ALL
                .into_iter()
                .filter_map(|table| RelatedShown::of(table, facts, naming, paging))
                .collect(),
        }
    }
}

/// A table of the items #N relates to.
#[derive(Clone, Copy)]
enum RelatedTable {
    SubIssues,
    PullRequests,
    Closes,
}

impl RelatedTable {
    /// The tables, in the order the page shows them.
    const ALL: [RelatedTable; 3] = [
        RelatedTable::SubIssues,
        RelatedTable::PullRequests,
        RelatedTable::Closes,
    ];

    fn name(self) -> &'static str {
        match self {
            RelatedTable::SubIssues => "Sub-issues",
            RelatedTable::PullRequests => "Pull requests",
            RelatedTable::Closes => "Closes",
        }
    }

    fn icon(self) -> CardIcon {
        CardIcon::Item(self.kind())
    }

    /// The kind of the items in its rows.
    fn kind(self) -> ItemKind {
        match self {
            RelatedTable::SubIssues | RelatedTable::Closes => ItemKind::Issue,
            RelatedTable::PullRequests => ItemKind::PullRequest,
        }
    }

    /// The head of its first column, the item's.
    fn head(self) -> &'static str {
        match self {
            RelatedTable::SubIssues => "Sub-issue",
            RelatedTable::PullRequests => "Pull request",
            RelatedTable::Closes => "Issue",
        }
    }

    /// What its rows are, in the plural, as its pages count them.
    fn noun(self) -> &'static str {
        match self {
            RelatedTable::SubIssues => "sub-issues",
            RelatedTable::PullRequests => "pull requests",
            RelatedTable::Closes => "issues",
        }
    }

    /// Its rows' items, in the order of its rows.
    fn items(self, facts: &ItemFactsScreen) -> &[RelatedScreen] {
        match self {
            RelatedTable::SubIssues => facts
                .sub_issues
                .as_ref()
                .map_or(&[], |sub_issues| &sub_issues.items),
            RelatedTable::PullRequests => &facts.pull_requests,
            RelatedTable::Closes => &facts.closes,
        }
    }
}

/// The page of each related table that the item page's address asks for.
#[derive(Clone, Copy, Default, Deserialize)]
pub(super) struct Paging {
    #[serde(rename = "sub-issues-page", default)]
    sub_issues: Requested,
    #[serde(rename = "pull-requests-page", default)]
    pull_requests: Requested,
    #[serde(rename = "closes-page", default)]
    closes: Requested,
}

impl Paging {
    /// The page of `table` asked for.
    fn of(self, table: RelatedTable) -> Requested {
        match table {
            RelatedTable::SubIssues => self.sub_issues,
            RelatedTable::PullRequests => self.pull_requests,
            RelatedTable::Closes => self.closes,
        }
    }

    /// These pages, with `table` on `page`.
    fn with(self, table: RelatedTable, page: Requested) -> Paging {
        match table {
            RelatedTable::SubIssues => Paging {
                sub_issues: page,
                ..self
            },
            RelatedTable::PullRequests => Paging {
                pull_requests: page,
                ..self
            },
            RelatedTable::Closes => Paging {
                closes: page,
                ..self
            },
        }
    }

    /// `path` with these pages as its query.
    fn path(self, path: &str) -> String {
        with_filters(
            path,
            &[
                ("sub-issues-page", &self.sub_issues.field()),
                ("pull-requests-page", &self.pull_requests.field()),
                ("closes-page", &self.closes.field()),
            ],
        )
    }
}

/// A table of related items, with a page of its rows, and its pages where it
/// has more rows than one shows.
struct RelatedShown {
    table: RelatedTable,
    rows: Vec<RelatedRow>,
    pages: Option<PagesShown>,
}

/// A row of a table of related items: the item, its Status and its Detail,
/// each empty where Linewright has not read it, and its "View".
struct RelatedRow {
    item: Html,
    status: Html,
    detail: Html,
    view: View,
}

impl RelatedShown {
    /// `table` of #N's `facts`, on the page `paging` asks for, while it has
    /// rows.
    fn of(
        table: RelatedTable,
        facts: &ItemFactsScreen,
        naming: &Naming,
        paging: Paging,
    ) -> Option<RelatedShown> {
        let items = table.items(facts);
        let pages = Pages::of(items.len(), paging.of(table));
        (!items.is_empty()).then(|| RelatedShown {
            table,
            rows: items[pages.range()]
                .iter()
                .map(|item| RelatedRow::of(table, item, naming))
                .collect(),
            pages: pages.shown(table.noun(), |page| {
                PageHref::at(paging.with(table, page).path(&item_path(facts.number)))
            }),
        })
    }
}

impl RelatedRow {
    /// The row of `related` in `table`.
    fn of(table: RelatedTable, related: &RelatedScreen, naming: &Naming) -> RelatedRow {
        let repo = naming.repo();
        let (number, item, status, detail) = match related {
            RelatedScreen::Read {
                number,
                title,
                status,
            } => {
                let (value, description) = status_shown(status, naming);
                (
                    *number,
                    html::rendered(&OneLineItem::of(*number, title, repo, Weight::Normal)),
                    value,
                    description.unwrap_or_default(),
                )
            }
            RelatedScreen::Unread { number } => (
                *number,
                html::rendered(&ItemNumberLink::alone_as(*number, repo, Weight::Normal)),
                Html::default(),
                Html::default(),
            ),
        };
        RelatedRow {
            item,
            status,
            detail,
            view: View {
                href: item_path(number),
                name: format!("{} {}", kind_word(table.kind()), number.0),
            },
        }
    }
}

/// An item of `kind`, as a row's name calls it.
fn kind_word(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Issue => "issue",
        ItemKind::PullRequest => "pull request",
    }
}

/// The path of item `number`'s page.
fn item_path(number: Number) -> String {
    format!("/items/{}", number.0)
}

impl WaitShown {
    fn of(row: &WaitRow, naming: &Naming) -> WaitShown {
        let repo = naming.repo();
        let thing = match &row.thing {
            Waited::Run { run_id } => run_link(*run_id),
            Waited::Issue {
                number,
                title: Some(title),
            } => html::rendered(&OneLineItem::of(*number, title, repo, Weight::Normal)),
            Waited::Issue {
                number,
                title: None,
            } => html::rendered(&ItemNumberLink::alone_as(*number, repo, Weight::Normal)),
            Waited::Named { name } => html::escape(&name.words()),
        };
        WaitShown {
            thing,
            until: html::phrase(&row.until, naming),
        }
    }
}

/// "Run" and `run`'s ID, a link to its page.
fn run_link(run: RunId) -> Html {
    html::built(format!(
        r#"<a class="link link-hover" href="{}">Run {run}</a>"#,
        super::run_path(run)
    ))
}

/// The value and the description of a status, as its stat shows them: a
/// status text of the card status where there is one, or else the status's
/// name alone, or "Left alone"; and the description, in the words of a
/// card's line.
fn status_shown(stat: &StatusStat, naming: &Naming) -> (Html, Option<Html>) {
    let value = match &stat.value {
        StatusValue::Status {
            status,
            card_status: Some(card_status),
        } => html::rendered(&StatusText {
            status: cards::status(*card_status),
            words: html::escape(status.name()),
        }),
        StatusValue::Status {
            status,
            card_status: None,
        } => html::escape(status.name()),
        StatusValue::LeftAlone => html::escape("Left alone"),
    };
    let description = stat
        .description
        .as_ref()
        .map(|description| line_html(description, naming.repo()));
    (value, description)
}

/// A status text: its status's icon, in its colour, then its words.
#[derive(Template)]
#[template(
    source = r#"{%- import "macros.html" as ui -%}{% call ui::status_text(status, words) %}{% endcall %}"#,
    ext = "html"
)]
struct StatusText {
    status: Status,
    words: Html,
}

/// #N's stats, each while it is shown: Status, Sub-issues, Parent and Filed
/// by.
fn stats(facts: &ItemFactsScreen, naming: &Naming) -> Vec<Stat> {
    let (value, description) = status_shown(&facts.status, naming);
    let status = Stat {
        label: "Status",
        value,
        description,
    };
    let sub_issues = facts.sub_issues.as_ref().map(|sub_issues| Stat {
        label: "Sub-issues",
        value: html::escape(&format!(
            "{} of {} closed",
            sub_issues.closed, sub_issues.total
        )),
        description: None,
    });
    let parent = facts.parent_issue.map(|parent| Stat {
        label: "Parent",
        value: html::built(format!(
            r#"<span class="inline-flex items-center gap-1">{}<a class="link link-hover" href="/items/{}">#{}</a></span>"#,
            icons::item_kind_svg(&ItemKind::Issue),
            parent.0,
            parent.0,
        )),
        description: None,
    });
    let filed_by = facts.filed_by.map(|run| Stat {
        label: "Filed by",
        value: run_link(run),
        description: None,
    });
    std::iter::once(status)
        .chain(sub_issues)
        .chain(parent)
        .chain(filed_by)
        .collect()
}

/// #N's heading: a card with the icon of an issue or a pull request, its
/// name, and under it when `serve` last read it.
fn heading(facts: &ItemFactsScreen, repo: &str) -> Heading {
    Heading {
        title: format!("{} {}", facts.title, facts.number),
        name: html::rendered(&TextItem::of(
            facts.number,
            &facts.title,
            repo,
            Weight::Normal,
        )),
        icon: Some(CardIcon::Item(ItemKind::of(facts.pull_request))),
        state: None,
        line: Some(html::escape("as of ").then(&html::time(facts.last_read))),
    }
}

#[derive(Template, WebTemplate)]
#[template(path = "item.html")]
struct ItemPage {
    page: Page,
    frame: Frame,
    item: ItemShown,
    runs: RunsShown,
}

#[derive(Template)]
#[template(path = "item.html", block = "item")]
struct ItemRegion<'a> {
    item: &'a ItemShown,
}

/// The path of item `number`'s page's stream.
fn item_events_path(number: Number) -> String {
    format!("/events/items/{}", number.0)
}

/// Item `number`'s page, under `heading`, its stream's on the pages `paging`
/// asks for.
fn page(number: Number, heading: Heading, navigation: Navigation, paging: Paging) -> Page {
    Page::new(
        Place::Alone(heading),
        paging.path(&item_events_path(number)),
        navigation,
    )
    .filling_the_viewport()
}

pub(super) async fn item_page(
    Reader { permit, sources }: Reader,
    Path(number): Path<Number>,
    Query(paging): Query<Paging>,
    navigation: Navigation,
) -> Response {
    let frame = Frame::of(&permit, &sources).await;
    match actions::get_item(&permit, &sources, number).await {
        Ok(item) => {
            let naming = naming(&sources);
            ItemPage {
                page: page(
                    number,
                    heading(&item.facts, naming.repo()),
                    navigation,
                    paging,
                ),
                item: ItemShown::of(&item.facts, &naming, paging),
                runs: RunsShown::of_item(&item.runs, number, &naming),
                frame,
            }
            .into_response()
        }
        Err(e) => error_page(number, frame, &e, navigation),
    }
}

/// How the item page names items.
fn naming(sources: &Sources) -> Naming<'_> {
    Naming::Titled {
        repo: &sources.work_dir.repo,
    }
}

fn error_page(number: Number, frame: Frame, e: &Unexplained, navigation: Navigation) -> Response {
    if let Unexplained::NoSuchItem(_) = e {
        return nothing_there(item_events_path(number), navigation, frame, "item");
    }
    let page = ErrorPage {
        page: page(
            number,
            Heading::named(number.to_string()),
            navigation,
            Paging::default(),
        ),
        frame,
        region: "item",
        error: e.to_string(),
    };
    (e.status(), page).into_response()
}

/// The item page's regions: the shell's, the item, each related table on the
/// page `paging` asks for, and its runs. The item is read from GitHub once, as
/// the stream opens; each update takes its facts
/// from the board as it is then, and the item's runs as they are then.
pub(super) async fn item_events(
    Reader { permit, sources }: Reader,
    watch: super::caller::Watch,
    Path(number): Path<Number>,
    Query(paging): Query<Paging>,
    navigation: Navigation,
) -> Response {
    let read = actions::read_item(&permit, &sources, number).await.ok();
    let regions = move || {
        let (permit, sources, read) = (permit.clone(), sources.clone(), read.clone());
        async move {
            let frame = Frame::of(&permit, &sources).await;
            let naming = naming(&sources);
            let mut regions = vec![];
            match read {
                Some(read) => {
                    let facts = actions::item_facts(&permit, &sources, &read).await;
                    let shown = ItemShown::of(&facts, &naming, paging);
                    let page = page(number, heading(&facts, naming.repo()), navigation, paging);
                    regions.extend(shell::regions(&frame, &page));
                    regions.push(("item", render(&ItemRegion { item: &shown })));
                }
                None => regions.push(shell::holds(&frame)),
            }
            let runs = actions::item_runs(&permit, &sources, number).await;
            let runs = RunsShown::of_item(&runs, number, &naming);
            regions.push(("runs", render(&RunsRegion { runs: &runs })));
            regions
        }
    };
    events(regions, watch)
}
