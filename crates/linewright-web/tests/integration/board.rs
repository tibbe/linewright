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
