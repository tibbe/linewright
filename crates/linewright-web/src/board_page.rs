//! The board: the items of Linewright's work as cards, in a column per
//! status. It has no cards yet.

use askama::Template;
use askama_web::WebTemplate;
use axum::extract::Query;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use linewright_core::actions::{self, BoardScreen};
use linewright_core::board::Column;
use linewright_core::domain::Login;

use super::caller::Reader;
use super::shell::{self, Area, Frame, Navigation, Place};
use super::{Page, events, render, with_filters};

/// The Person filter as the page's address carries it, an empty or blank one
/// leaving the board unnarrowed.
#[derive(Deserialize)]
pub(super) struct FilterQuery {
    #[serde(default)]
    person: String,
}

impl FilterQuery {
    /// The person the board is narrowed to, if any.
    fn person(&self) -> Option<Login> {
        actions::chosen_person(&self.person)
    }
}

/// The board, ready for the page: its columns' names, left to right.
struct BoardShown {
    columns: Vec<&'static str>,
}

impl BoardShown {
    fn of(board: &BoardScreen) -> BoardShown {
        BoardShown {
            columns: board.columns.iter().copied().map(Column::name).collect(),
        }
    }
}

#[derive(Template, WebTemplate)]
#[template(path = "board.html")]
struct BoardPage {
    page: Page,
    frame: Frame,
    board: BoardShown,
    people: Vec<Login>,
    /// The Person filter's options: each person's login and whether they
    /// are chosen.
    person_options: Vec<(String, bool)>,
}

#[derive(Template)]
#[template(path = "board.html", block = "board")]
struct BoardRegion<'a> {
    board: &'a BoardShown,
}

/// The people Person is chosen from: the stream's `people` region.
#[derive(Template)]
#[template(path = "board.html", block = "people")]
struct PeopleRegion<'a> {
    people: &'a [Login],
}

/// The board's page, its stream's narrowed to `person`, if set, and its
/// title counting `needing_a_person`.
fn page(person: Option<&Login>, needing_a_person: usize, navigation: Navigation) -> Page {
    Page::new(
        Place::Navigation(Area::Board),
        events_path(person),
        navigation,
    )
    .needing_a_person(needing_a_person)
    .filling_the_viewport()
}

/// The Person filter's options: each of `people`'s logins and whether it is
/// `person`.
fn person_options(people: &[Login], person: Option<&Login>) -> Vec<(String, bool)> {
    people
        .iter()
        .map(|login| (login.0.clone(), person == Some(login)))
        .collect()
}

/// The board's stream, narrowed to `person`, if set.
fn events_path(person: Option<&Login>) -> String {
    let person = person.map_or("", |person| &person.0);
    with_filters("/events/", &[("person", person)])
}

pub(super) async fn board_page(
    Reader { permit, sources }: Reader,
    Query(filters): Query<FilterQuery>,
    navigation: Navigation,
) -> Response {
    let person = filters.person();
    let board = actions::get_board(&permit, &sources, person.as_ref());
    let person_options = person_options(&board.people, person.as_ref());
    BoardPage {
        page: page(person.as_ref(), board.needing_a_person, navigation),
        frame: Frame::of(&permit, &sources).await,
        board: BoardShown::of(&board),
        people: board.people,
        person_options,
    }
    .into_response()
}

/// The board's regions: the shell's, the board narrowed
/// to its person, if set, and the people Person is chosen from.
pub(super) async fn board_events(
    Reader { permit, sources }: Reader,
    watch: super::caller::Watch,
    Query(filters): Query<FilterQuery>,
    navigation: Navigation,
) -> Response {
    let person = filters.person();
    let regions = move || {
        let (permit, sources) = (permit.clone(), sources.clone());
        let person = person.clone();
        async move {
            let frame = Frame::of(&permit, &sources).await;
            let board = actions::get_board(&permit, &sources, person.as_ref());
            let mut regions = shell::regions(
                &frame,
                &page(person.as_ref(), board.needing_a_person, navigation),
            );
            regions.push((
                "board",
                render(&BoardRegion {
                    board: &BoardShown::of(&board),
                }),
            ));
            regions.push((
                "people",
                render(&PeopleRegion {
                    people: &board.people,
                }),
            ));
            regions
        }
    };
    events(regions, watch)
}
