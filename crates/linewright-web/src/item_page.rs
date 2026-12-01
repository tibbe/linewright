//! The item page: #N's heading, its facts in the board's terms and its runs.

use askama::Template;
use askama_web::WebTemplate;
use axum::extract::Path;
use axum::response::{IntoResponse, Response};

use linewright_core::actions::{self, ItemFactsScreen, RelatedScreen, StatusScreen};
use linewright_core::api::{Sources, Unexplained};
use linewright_core::domain::{ItemKind, Number};
use linewright_core::phrase::{Phrase, Status};
use linewright_core::status;

use super::caller::Reader;
use super::cards::{self, line_html};
use super::facts::{Fact, Piece, RelatedItem};
use super::html::{self, Html};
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

/// `facts`, each while it is shown, with the items its phrases name as
/// `naming` names them.
fn shown_facts(facts: &ItemFactsScreen, naming: &Naming) -> Vec<Fact> {
    let repo = naming.repo();
    let text = |phrase: &Phrase| Piece::Text(html::phrase(phrase, naming));
    let fact = |label, lines: Vec<Vec<Piece>>| (!lines.is_empty()).then_some(Fact { label, lines });
    let items = |items: &[RelatedScreen]| {
        if items.is_empty() {
            return vec![];
        }
        vec![vec![Piece::Items(
            items.iter().map(|item| related(item, repo)).collect(),
        )]]
    };
    let sub_issues = facts.sub_issues.as_ref().map(|sub_issues| {
        let closed = format!("{} of {} closed", sub_issues.closed, sub_issues.total);
        let mut lines = vec![vec![text(&closed.into())]];
        lines.extend(items(&sub_issues.items));
        lines
    });
    let filed_by = facts.filed_by.map(|run| {
        vec![vec![Piece::Markup(html::built(format!(
            r#"<a class="link link-hover" href="{}">Run {run}</a>"#,
            super::run_path(run)
        )))]]
    });
    let unusable_files = facts
        .unusable_files
        .iter()
        .map(|file| vec![Piece::Text(html::phrase(&status::file_error(file), naming))])
        .collect();
    [
        Some(Fact {
            label: "Status",
            lines: vec![status_line(&facts.status, naming)],
        }),
        fact(
            "Waiting for",
            facts
                .waiting_for
                .iter()
                .map(|wait| vec![text(wait)])
                .collect(),
        ),
        fact("Parent issue", items(facts.parent_issue.as_slice())),
        fact("Sub-issues", sub_issues.unwrap_or_default()),
        fact("Filed by", filed_by.unwrap_or_default()),
        fact("Pull requests", items(&facts.pull_requests)),
        fact("Closes", items(&facts.closes)),
        fact("Repository files Linewright cannot use", unusable_files),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The line that says where an item stands.
fn status_line(fact: &StatusScreen, naming: &Naming) -> Vec<Piece> {
    let left_alone = |no_required_label: bool| {
        let mut words = vec![(html::escape("Left alone"), None)];
        if no_required_label {
            words.push((html::escape("no required label"), None));
        }
        words
    };
    let words: Vec<(Html, Option<Status>)> = match fact {
        StatusScreen::Card {
            status,
            line,
            card_status,
            ..
        } => std::iter::once((html::escape(status.name()), None))
            .chain(line.as_ref().map(|line| {
                (
                    line_html(line, naming.repo()),
                    card_status.map(cards::status),
                )
            }))
            .collect(),
        StatusScreen::LaneHead {
            status,
            no_required_label,
            finished,
        } => {
            let mut words = match status {
                Some(status) => vec![(html::escape(status.name()), None)],
                None => left_alone(*no_required_label),
            };
            words.extend(finished.map(|at| {
                (
                    html::phrase(&Phrase::from("finished ").time(at), naming),
                    None,
                )
            }));
            words
        }
        StatusScreen::LeftAlone { no_required_label } => left_alone(*no_required_label),
    };
    let mut pieces = vec![];
    for (line, shown) in words {
        if !pieces.is_empty() {
            pieces.push(Piece::Text(html::escape(" · ")));
        }
        pieces.push(match shown {
            Some(status) => Piece::Status {
                status,
                words: line,
            },
            None => Piece::Text(line),
        });
    }
    pieces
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
