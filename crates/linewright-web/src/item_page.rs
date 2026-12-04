//! The item page: #N's heading, its facts as stats, what Linewright waits
//! for, the items it relates to and its runs.

use askama::Template;
use askama_web::WebTemplate;
use axum::extract::Path;
use axum::response::{IntoResponse, Response};

use linewright_core::actions::{
    self, ItemFactsScreen, RelatedScreen, StatusStat, StatusValue, WaitRow, Waited,
};
use linewright_core::api::{Sources, Unexplained};
use linewright_core::domain::{ItemKind, Number};
use linewright_core::phrase::Status;
use linewright_core::runs::RunId;

use super::caller::Reader;
use super::cards::{self, line_html};
use super::facts::{Fact, Piece, RelatedItem};
use super::html::{self, Html};
use super::icons;
use super::icons::CardIcon;
use super::item_parts::{ItemNumberLink, OneLineItem, TextItem, Weight};
use super::names::Naming;
use super::runs_table::{RunsRegion, RunsShown};
use super::shell::{self, Frame, Heading, Navigation, Place};
use super::stats::Stat;
use super::{ErrorPage, Page, events, nothing_there, render};

/// #N's facts, ready for the page: its stats, what Linewright waits for,
/// and the facts that list the items it relates to.
struct ItemShown {
    stats: Vec<Stat>,
    waits: Vec<WaitShown>,
    facts: Vec<Fact>,
}

/// A row of Waiting for: the thing, and until what.
struct WaitShown {
    thing: Html,
    until: Html,
}

impl ItemShown {
    fn of(facts: &ItemFactsScreen, naming: &Naming) -> ItemShown {
        ItemShown {
            stats: stats(facts, naming),
            waits: facts
                .waiting_for
                .iter()
                .map(|row| WaitShown::of(row, naming))
                .collect(),
            facts: shown_facts(facts, naming.repo()),
        }
    }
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
            Waited::Named { name } => html::escape(name.words()),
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

/// The facts that list the items #N relates to, each while it lists one.
fn shown_facts(facts: &ItemFactsScreen, repo: &str) -> Vec<Fact> {
    let fact = |label, items: &[RelatedScreen]| {
        (!items.is_empty()).then(|| Fact {
            label,
            lines: vec![vec![Piece::Items(
                items.iter().map(|item| related(item, repo)).collect(),
            )]],
        })
    };
    [
        facts
            .sub_issues
            .as_ref()
            .and_then(|sub_issues| fact("Sub-issues", &sub_issues.items)),
        fact("Pull requests", &facts.pull_requests),
        fact("Closes", &facts.closes),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// An item a fact lists: its icon, its card status, if its card shows one,
/// its title and its number, with the rest of its lane's head after them for
/// an issue that heads a lane; or its number alone where its title is not
/// known.
fn related(item: &RelatedScreen, repo: &str) -> RelatedItem {
    match item {
        RelatedScreen::Item {
            number,
            title,
            pull_request,
            card_status,
        } => match title {
            Some(title) => RelatedItem::Read {
                kind: ItemKind::of(*pull_request),
                status: card_status.map(cards::status),
                number: *number,
                title: title.clone(),
                repo: repo.to_owned(),
                rest: None,
            },
            None => RelatedItem::Unread {
                number: *number,
                repo: repo.to_owned(),
            },
        },
        RelatedScreen::LaneHead(lane) => RelatedItem::Read {
            kind: ItemKind::of(lane.pull_request),
            status: None,
            number: lane.number,
            title: lane.title.clone(),
            repo: repo.to_owned(),
            rest: cards::lane_rest(lane),
        },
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

/// Item `number`'s page, under `heading`.
fn page(number: Number, heading: Heading, navigation: Navigation) -> Page {
    Page::new(Place::Alone(heading), item_events_path(number), navigation).filling_the_viewport()
}

pub(super) async fn item_page(
    Reader { permit, sources }: Reader,
    Path(number): Path<Number>,
    navigation: Navigation,
) -> Response {
    let frame = Frame::of(&permit, &sources).await;
    match actions::get_item(&permit, &sources, number).await {
        Ok(item) => {
            let naming = naming(&sources);
            ItemPage {
                page: page(number, heading(&item.facts, naming.repo()), navigation),
                item: ItemShown::of(&item.facts, &naming),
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
        page: page(number, Heading::named(number.to_string()), navigation),
        frame,
        region: "item",
        error: e.to_string(),
    };
    (e.status(), page).into_response()
}

/// The item page's regions: the shell's, the item and its runs. The item is
/// read from GitHub once, as the stream opens; each update takes its facts
/// from the board as it is then, and the item's runs as they are then.
pub(super) async fn item_events(
    Reader { permit, sources }: Reader,
    watch: super::caller::Watch,
    Path(number): Path<Number>,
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
                    let shown = ItemShown::of(&facts, &naming);
                    let page = page(number, heading(&facts, naming.repo()), navigation);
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
