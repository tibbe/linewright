use linewright_core::repo_files::FileError;
use serde_json::json;

use super::*;

/// The pages, their store holding #1, "Do the thing", which waits on the
/// maintainer.
async fn with_the_thing(view: linewright_core::status::View) -> Pages {
    let pages = Pages::of(view).await;
    pages.store.open_issue(
        "maintainer",
        "Do the thing",
        "Please.",
        &["ready-for-human"],
    );
    pages
}

#[test_log::test(tokio::test)]
async fn the_item_pages_heading_is_its_item_name_and_when_serve_last_read_it() {
    let pages = with_the_thing(view()).await;

    let html = pages.page("/items/1").await;

    assert_eq!(
        select(&html, "#heading h1")
            .into_iter()
            .map(text)
            .collect::<Vec<_>>(),
        ["Do the thing #1"]
    );
    let h1 = select(&html, "#heading h1")[0];
    assert_eq!(
        links_in(h1),
        [
            ("Do the thing".to_string(), "/items/1".to_string()),
            (
                "#1".to_string(),
                "https://github.com/owner/widgets/issues/1".to_string()
            ),
        ]
    );
    assert!(
        select_in(h1, "[data-tip-cut], .truncate").is_empty(),
        "{}",
        h1.html()
    );
    let as_of = select(&html, "#heading .line");
    assert_eq!(as_of.len(), 1, "{}", html.html());
    let read_at = select_in(as_of[0], "time")[0].attr("datetime").unwrap();
    let read_at: linewright_core::domain::Timestamp = read_at.parse().unwrap();
    assert_eq!(
        text(as_of[0]),
        format!("as of {}", read_at.format("%Y-%m-%d %H:%M:%S UTC"))
    );
    assert!(
        read_at.to_rfc3339().starts_with("2026-10-01T12:00:"),
        "{read_at}"
    );
    assert_in_secondary_text(&html, "#heading .line");
}

#[test_log::test(tokio::test)]
async fn the_item_page_of_no_item_is_no_such_thing() {
    let pages = with_the_thing(view()).await;

    let (status, body) = pages.get("/items/99").await;

    super::shell::assert_not_found(status, &body, "/items/99");
}

#[test_log::test(tokio::test)]
async fn the_item_page_shows_the_latest_ten_runs_and_links_to_all_of_them_on_the_runs_page() {
    let pages = with_the_thing(view()).await;
    for n in 1..=12 {
        record_unended(&pages, n, 1, &format!("2026-10-01T{:02}:00:00Z", n - 1)).await;
    }

    let html = pages.page("/items/1").await;

    let shown = runs_shown(&html);
    assert_eq!(shown.len(), 11, "{shown:?}");
    assert_eq!(
        shown[0],
        [
            "cancelled",
            "12",
            "triage",
            "2026-10-01 11:00:00 UTC",
            "",
            "View"
        ]
    );
    assert_eq!(shown[9][1], "3");
    assert_eq!(shown[10], ["left out: 2 earlier runs; show them all"]);
    let last = select(&html, "#runs tbody tr:last-child > td");
    assert_eq!(last[0].attr("colspan"), Some("6"));
    let more = select(&html, "#runs tbody tr:last-child a");
    assert_eq!(more[0].attr("href"), Some("/runs?item=1"));
    let all = runs_shown(&pages.page("/runs?item=1").await);
    assert_eq!(all.len(), 12, "{all:?}");
    let tables = classes(&html, "#runs .scroll-box > table");
    assert!(
        tables[0].contains(&"table") && tables[0].contains(&"table-pin-rows"),
        "{tables:?}"
    );
    assert_eq!(table_cards(&html), [named_card("Runs", &[])]);
    assert_eq!(
        views(&html, "#runs")[0],
        (
            "View".to_string(),
            "View run 12".to_string(),
            "/runs/12".to_string()
        )
    );
    assert_eq!(
        select(&html, "#item ~ .table-card #runs .scroll-box").len(),
        1
    );
    let start = "start";
    let row = vec![start, start, start, start, "end", start];
    let mut aligned = vec![row; 11];
    aligned.push(vec!["none"]);
    assert_eq!(alignments(&html, "#runs"), aligned);
}

#[test_log::test(tokio::test)]
async fn the_item_page_of_an_item_with_no_runs_says_so() {
    let pages = with_the_thing(view()).await;

    let html = pages.page("/items/1").await;

    assert_eq!(text(select(&html, "#runs")[0]), "No runs");
    assert_eq!(
        select(&html, "#runs table"),
        [] as [scraper::ElementRef<'_>; 0]
    );
}

#[test_log::test(tokio::test)]
async fn the_item_pages_stream_sends_the_runs_of_an_item_linewright_leaves_as_they_change() {
    let pages = Pages::of(view()).await;
    let closed = pages
        .store
        .open_issue("maintainer", "Old idea", "Maybe.", &["ready-for-agent"]);
    pages.store.close_issue_as_completed(closed).unwrap();
    let mut events = stream(&pages, &format!("/events/items/{}", closed.0)).await;
    let first = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();
    let none = regions(&first)
        .into_iter()
        .find(|(id, _)| id == "runs")
        .map(|(_, html)| text(select(&html, "#runs")[0]));
    assert_eq!(none.as_deref(), Some("No runs"));

    record_unended(&pages, 1, closed.0, "2026-10-01T11:00:00Z").await;
    let changed = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();

    let runs = regions(&changed)
        .into_iter()
        .find(|(id, _)| id == "runs")
        .map(|(_, html)| runs_shown(&html))
        .expect("the runs' region");
    assert_eq!(
        runs,
        [[
            "cancelled",
            "1",
            "triage",
            "2026-10-01 11:00:00 UTC",
            "",
            "View"
        ]]
    );
}

/// The heading's `card-title` holds, after its icon, #N's title, then a space,
/// then its number in `font-normal`, the two as one text that wraps between
/// words.
#[test_log::test(tokio::test)]
async fn the_item_pages_heading_holds_its_icon_then_its_title_and_number_as_one_text() {
    let pages = with_the_thing(view()).await;

    let html = pages.page("/items/1").await;

    let h1 = select(&html, "#heading h1.card-title")[0];
    assert_eq!(parts(h1), ["icon issue-opened", "span."], "{}", h1.html());
    assert_title_then_number_as_one_text(h1);
    let number = select_in(h1, "a[href^='https://github.com/']")[0];
    assert!(
        has_classes(number, &["font-normal", "text-base-content/60"]),
        "{}",
        number.html()
    );
    assert_no_words_loose_in_a_flex(&html, "#item, #heading");
}

/// The item page shows, after an item's status, the files of the
/// repository's that Linewright cannot use.
#[test_log::test(tokio::test)]
async fn the_item_page_shows_the_files_of_the_repositorys_linewright_cannot_use() {
    let error = "not one of Linewright's files";
    let pages = with_the_thing(linewright_core::status::View {
        unusable: vec![FileError {
            path: ".linewright/automations/weekly.md".into(),
            error: error.into(),
        }],
        ..view()
    })
    .await;

    let with_one = pages.page("/items/1").await;
    pages.publish(view());
    let with_none = pages.page("/items/1").await;

    let left_alone = ("Status".to_string(), "Left alone".to_string());
    assert_eq!(
        item_facts(&with_one),
        [
            left_alone.clone(),
            (
                "Repository files Linewright cannot use".to_string(),
                format!("`.linewright/automations/weekly.md`: {error}")
            )
        ]
    );
    assert_eq!(item_facts(&with_none), [left_alone]);
}

/// An earlier run of the item lists as it ended, linking to its page.
#[test_log::test(tokio::test)]
async fn the_item_page_lists_an_earlier_run_as_it_ended() {
    let pages = with_the_thing(view()).await;
    pages
        .record(&json!({
            "item": 1,
            "stage": "triage",
            "id": 1,
            "started_at": "2026-10-01T12:00:00Z",
            "ended_at": "2026-10-01T12:01:00Z", "outcome": "done",
            "sessions": [],
        }))
        .await;

    let html = pages.page("/items/1").await;

    assert_eq!(
        runs_shown(&html),
        [[
            "done",
            "1",
            "triage",
            "2026-10-01 12:00:00 UTC",
            "1m",
            "View"
        ]]
    );
    assert_no_status_by_colour_alone(&html);
}

/// The Status fact in each of its forms, Parent issue and Sub-issues, and
/// Filed by naming the run that filed the item, linking to it.
#[test_log::test(tokio::test)]
async fn the_item_page_shows_the_status_forms_related_items_and_the_run_that_filed_it() {
    let pages = with_work(None).await;

    let bill = pages.page("/items/2").await;
    let invoices = pages.page("/items/1").await;
    let export = pages.page("/items/4").await;

    let facts = item_facts(&bill);
    assert!(
        facts[0].1.starts_with("Working · implement · 12m"),
        "{facts:?}"
    );
    assert_eq!(
        facts[1..],
        [
            (
                "Parent issue".to_string(),
                "Invoices #1 — 0/2 sub-issues closed".to_string()
            ),
            ("Filed by".to_string(), "Run 1".to_string()),
        ]
    );
    let filed_by = select(&bill, "#item a[href='/runs/1']");
    assert_eq!(filed_by.len(), 1);
    assert!(has_classes(filed_by[0], &["link", "link-hover"]));
    assert_eq!(
        item_facts(&invoices),
        [
            ("Status".to_string(), "Left alone".to_string()),
            (
                "Sub-issues".to_string(),
                "0 of 2 closedBill a customer #2Send an invoice #3".to_string()
            ),
        ]
    );
    let ended = &item_facts(&export)[0];
    assert!(
        ended
            .1
            .starts_with("Done · closed as completed · 2026-10-01 12:0"),
        "{ended:?}"
    );
}

/// An item that no run held or filed, and that no event waits on, is left
/// alone, and says so of the required label it lacks.
#[test_log::test(tokio::test)]
async fn the_item_page_leaves_an_item_without_a_run_alone_naming_the_required_label() {
    let pages = with_work(Some("linewright")).await;
    pages
        .store
        .open_issue("maintainer", "Unrelated", "", &["ready-for-human"]);

    let html = pages.page("/items/5").await;

    assert_eq!(
        item_facts(&html),
        [(
            "Status".to_string(),
            "Left alone · no required label".to_string()
        )]
    );
}
