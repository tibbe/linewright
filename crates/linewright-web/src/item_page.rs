//! The item page: #N's heading, Linewright's own facts and its runs.

use askama::Template;
use askama_web::WebTemplate;
use axum::extract::Path;
use axum::response::{IntoResponse, Response};

use linewright_core::actions::{self, ItemFactsScreen};
use linewright_core::api::{Sources, Unexplained};
use linewright_core::domain::{ItemKind, Number};
use linewright_core::status;

use super::caller::Reader;
use super::facts::{Fact, Piece};
use super::html;
use super::icons::CardIcon;
use super::item_parts::{TextItem, Weight};
use super::names::Naming;
use super::runs_table::{RunsRegion, RunsShown};
use super::shell::{self, Frame, Heading, Navigation, Place};
use super::{ErrorPage, Page, events, nothing_there, render};

/// #N's facts, ready for the page.
struct ItemShown {
    facts: Vec<Fact>,
}

impl ItemShown {
    fn of(facts: &ItemFactsScreen, naming: &Naming) -> ItemShown {
        ItemShown {
            facts: shown_facts(facts, naming),
        }
    }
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

/// Linewright's own facts, each while it is shown: the files of the
/// repository's it cannot use.
fn shown_facts(facts: &ItemFactsScreen, naming: &Naming) -> Vec<Fact> {
    let lines: Vec<Vec<Piece>> = facts
        .unusable_files
        .iter()
        .map(|file| vec![Piece::Text(html::phrase(&status::file_error(file), naming))])
        .collect();
    (!lines.is_empty())
        .then_some(Fact {
            label: "Repository files Linewright cannot use",
            lines,
        })
        .into_iter()
        .collect()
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
/// read from GitHub once, as the stream opens; each update takes
/// Linewright's own facts and the item's runs as they are then.
pub(super) async fn item_events(
    Reader { permit, sources }: Reader,
    watch: super::caller::Watch,
    Path(number): Path<Number>,
    navigation: Navigation,
) -> Response {
    let read = actions::get_item(&permit, &sources, number)
        .await
        .ok()
        .map(|item| item.facts);
    let regions = move || {
        let (permit, sources, read) = (permit.clone(), sources.clone(), read.clone());
        async move {
            let frame = Frame::of(&permit, &sources).await;
            let naming = naming(&sources);
            let mut regions = vec![];
            match read {
                Some(facts) => {
                    let facts = ItemFactsScreen {
                        unusable_files: actions::unusable_files(&permit, &sources),
                        ..facts
                    };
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
