use super::*;

/// The column heads, left to right.
fn columns(html: &Html) -> Vec<String> {
    select(html, "#board .column")
        .into_iter()
        .map(text)
        .collect()
}

/// The Person `select`'s options, each its value and its text, and
/// ` (chosen)` where it is chosen.
fn person_select(html: &Html) -> Vec<String> {
    let selects = select(html, "form[data-filters] select[name=person]");
    assert_eq!(selects.len(), 1, "one Person select");
    select(html, "form[data-filters] select[name=person] option")
        .into_iter()
        .map(|option| {
            let chosen = if option.attr("selected").is_some() {
                " (chosen)"
            } else {
                ""
            };
            format!(
                "{}: {}{chosen}",
                option.attr("value").unwrap_or_default(),
                text(option)
            )
        })
        .collect()
}

/// The board's columns are the five statuses, and it has no cards yet: no
/// lane, and none needing a person in its title.
#[test_log::test(tokio::test)]
async fn the_board_shows_the_five_status_columns_and_no_cards() {
    let pages = Pages::of(view()).await;

    let html = pages.page("/").await;

    assert_eq!(
        columns(&html),
        ["Needs a person", "Ready", "Working", "In review", "Done"]
    );
    assert_eq!(select(&html, "#board .lane").len(), 0);
    assert_eq!(select(&html, "#board li").len(), 0);
    assert_eq!(text(select(&html, "title")[0]), "(0) Board · Linewright");
}

#[test_log::test(tokio::test)]
async fn the_boards_stream_sends_the_frame_the_tab_title_and_the_board() {
    let pages = Pages::of(view()).await;
    let mut events = stream(&pages, "/events/").await;

    let first = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();

    let first = regions(&first);
    let ids: Vec<&str> = first.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "holds", "title", "crumbs", "heading", "buttons", "board", "people"
        ]
    );
    assert_eq!(
        columns(region_of(&first, "board")),
        ["Needs a person", "Ready", "Working", "In review", "Done"]
    );
}

/// Whoever is chosen is listed, though no card matches them.
#[test_log::test(tokio::test)]
async fn a_chosen_person_is_listed_and_chosen() {
    let pages = Pages::of(view()).await;

    let html = pages.page("/?person=carol").await;

    assert_eq!(
        person_select(&html),
        [": All people", "carol: carol (chosen)"]
    );
    let people: Vec<&str> = select(&html, "datalist#people option")
        .into_iter()
        .filter_map(|option| option.attr("value"))
        .collect();
    assert_eq!(people, ["carol"]);
    assert_eq!(events_path(&html), Some("/events/?person=carol"));
}

#[test_log::test(tokio::test)]
async fn the_board_with_no_person_or_a_blank_one_lists_no_one() {
    let pages = Pages::of(view()).await;

    for path in ["/", "/?person=", "/?person=%20"] {
        let html = pages.page(path).await;

        assert_eq!(person_select(&html), [": All people"], "{path}");
        assert_eq!(events_path(&html), Some("/events/"), "{path}");
    }
}

/// The column heads are a row in `bg-base-100`, `h-8` tall, each name in
/// `font-semibold`.
#[test_log::test(tokio::test)]
async fn the_column_heads_are_a_row_in_the_page_colour_with_each_name_in_semibold() {
    let pages = Pages::of(view()).await;

    let html = pages.page("/").await;

    let rows = select(&html, "#board .board > :first-child");
    assert_eq!(rows.len(), 1, "{}", html.html());
    assert!(
        has_classes(rows[0], &["bg-base-100", "h-8"]),
        "{}",
        rows[0].html()
    );
    let names = select_in(rows[0], ".column");
    assert_eq!(names.len(), 5);
    for name in names {
        assert!(has_classes(name, &["font-semibold"]), "{}", name.html());
    }
}

/// The text of each lane's head, in the board's order.
fn lane_heads(html: &Html) -> Vec<String> {
    select(html, "#board .lane-head")
        .into_iter()
        .map(text)
        .collect()
}

/// Each card in the lane `lane`, as its column, its number and its line.
fn lane_cards(html: &Html, lane: &str) -> Vec<(String, String)> {
    select(html, &format!("#{lane} ul.cell"))
        .into_iter()
        .flat_map(|cell| {
            let column = cell.attr("aria-label").unwrap_or_default().to_string();
            select_in(cell, "li")
                .into_iter()
                .map(move |card| (column.clone(), text(card)))
        })
        .collect()
}

/// Sub-issues with cards make a lane headed by their parent, with how many
/// of them are closed, and a lane whose cards are all done is folded away
/// under the finished lanes, saying when it finished.
#[test_log::test(tokio::test)]
async fn the_board_shows_a_lane_of_sub_issues_and_folds_a_finished_lane() {
    let pages = with_work(None).await;

    let html = pages.page("/").await;

    let heads = lane_heads(&html);
    assert_eq!(heads[0], "Invoices #1 — 0/2 sub-issues closed");
    assert!(
        heads[1].starts_with("Export fails #4 — finished 2026-10-01 12:0"),
        "{heads:?}"
    );
    assert_eq!(heads.len(), 2);
    let cards = lane_cards(&html, "lane-1");
    assert_eq!(
        cards[0],
        (
            "Needs a person".to_string(),
            "Send an invoice #3 run failed · 2026-10-01 11:30:00 UTC".to_string()
        )
    );
    assert_eq!(cards[1].0, "Working");
    assert!(
        cards[1].1.starts_with("Bill a customer #2 implement · 12m"),
        "{cards:?}"
    );
    assert_eq!(cards.len(), 2);
    assert_eq!(
        text(select(&html, "#finished > summary")[0]),
        "1 finished lane"
    );
    assert_eq!(select(&html, "#finished details#lane-4").len(), 1);
    let done = select(&html, "#lane-4 li");
    assert!(has_classes(done[0], &["opacity-60"]), "{}", done[0].html());
    assert_eq!(text(select(&html, "title")[0]), "(1) Board · Linewright");
}

/// Person lists whoever a card matches: a sub-issue that a run filed counts
/// as opened by the one who opened its parent; and narrowing keeps the
/// lanes with a card that matches, and the count of the whole board.
#[test_log::test(tokio::test)]
async fn the_person_filter_lists_and_narrows_to_whoever_a_card_matches() {
    let pages = with_work(None).await;

    let all = pages.page("/").await;
    let alices = pages.page("/?person=alice").await;

    assert_eq!(
        person_select(&all),
        [": All people", "alice: alice", "maintainer: maintainer"]
    );
    assert_eq!(lane_heads(&alices).len(), 1);
    assert_eq!(select(&alices, "#lane-4").len(), 1);
    assert_eq!(text(select(&alices, "title")[0]), "(1) Board · Linewright");
}
