use serde_json::json;

use super::*;

/// #1 and #2, each triaged in a run of its own, #2's the later.
pub(super) async fn two_issues_triaged() -> Pages {
    let pages = Pages::of(view()).await;
    for (item, started, ended) in [
        (1, "2026-10-01T12:00:00Z", "2026-10-01T12:01:00Z"),
        (2, "2026-10-01T12:05:00Z", "2026-10-01T12:07:30Z"),
    ] {
        pages
            .record(&json!({
                "item": item,
                "stage": "triage",
                "id": item,
                "started_at": started,
                "ended_at": ended,
                "outcome": "done",
                "sessions": [],
            }))
            .await;
    }
    pages
}

#[test_log::test(tokio::test)]
async fn the_runs_page_shows_the_runs_as_a_table_narrowed_by_its_filters() {
    let pages = two_issues_triaged().await;

    let html = pages
        .page("/runs?item=&stage=triage&since=2026-10-01")
        .await;

    assert_eq!(
        runs_heads(&html),
        ["Outcome", "Run", "Item", "Stage", "Started", "Duration", ""]
    );
    assert_eq!(
        runs_shown(&html),
        [
            [
                "done",
                "2",
                "#2",
                "triage",
                "2026-10-01 12:05:00 UTC",
                "2m 30s",
                "View"
            ],
            [
                "done",
                "1",
                "#1",
                "triage",
                "2026-10-01 12:00:00 UTC",
                "1m",
                "View"
            ],
        ]
    );
    let links: Vec<Vec<(String, String)>> = select(&html, "#runs tbody tr")
        .into_iter()
        .map(links_in)
        .collect();
    let row = |n: u64| {
        vec![
            (
                format!("#{n}"),
                format!("https://github.com/{REPO}/issues/{n}"),
            ),
            ("View".to_string(), format!("/runs/{n}")),
        ]
    };
    assert_eq!(links, [row(2), row(1)]);
    assert_eq!(
        views(&html, "#runs"),
        [
            (
                "View".to_string(),
                "View run 2".to_string(),
                "/runs/2".to_string()
            ),
            ("View".into(), "View run 1".into(), "/runs/1".into()),
        ]
    );
    assert_eq!(
        filters(&html),
        [
            ("item", String::new()),
            ("stage", "triage".to_string()),
            ("since", "2026-10-01".to_string()),
        ]
    );
    assert_eq!(
        select(&html, "form[data-filters]")[0].attr("data-filters"),
        Some("/events/runs")
    );
    assert_no_status_by_colour_alone(&html);
}

#[test_log::test(tokio::test)]
async fn the_runs_pages_filters_are_labelled_unset_and_unbuttoned_with_a_stage_reading_all_stages()
{
    let pages = two_issues_triaged().await;

    let html = pages.page("/runs").await;

    assert_eq!(
        filters(&html),
        [
            ("item", String::new()),
            ("stage", String::new()),
            ("since", String::new()),
        ]
    );
    let labels: Vec<String> = select(&html, "form[data-filters] label > .label")
        .into_iter()
        .map(text)
        .collect();
    assert_eq!(labels, ["Item", "Stage", "Since"]);
    let looks: Vec<&str> = classes(&html, "form[data-filters] > label")
        .into_iter()
        .filter_map(|classes| {
            ["input", "select"]
                .into_iter()
                .find(|look| classes.contains(look))
        })
        .collect();
    assert_eq!(looks, ["input", "select", "input"]);
    let stages = select(&html, "form[data-filters] select option");
    assert_eq!(text(stages[0]), "All stages");
    assert_eq!(stages[0].attr("value"), Some(""));
    assert_eq!(select(&html, "form[data-filters] button").len(), 0);
    let runs_links: Vec<&str> = select(&html, ".drawer-side nav a")
        .into_iter()
        .filter_map(|a| a.attr("href"))
        .filter(|href| href.starts_with("/runs"))
        .collect();
    assert_eq!(runs_links, ["/runs"]);
}

#[test_log::test(tokio::test)]
async fn the_runs_page_leaves_the_item_and_stage_of_a_run_without_them_empty() {
    let pages = Pages::of(view()).await.holding("Do it");
    pages
        .record(&json!({
            "id": 1,
            "started_at": "2026-10-01T13:05:00Z",
            "ended_at": "2026-10-01T13:05:40Z",
            "outcome": "done",
            "sessions": [],
        }))
        .await;

    let html = pages.page("/runs").await;

    assert_eq!(
        runs_shown(&html),
        [[
            "done",
            "1",
            "",
            "",
            "2026-10-01 13:05:00 UTC",
            "40s",
            "View"
        ]]
    );
    let items: Vec<&str> = select(&html, "#runs tbody td:nth-child(3) a")
        .into_iter()
        .filter_map(|a| a.attr("href"))
        .collect();
    assert_eq!(items, Vec::<&str>::new());
}

#[test_log::test(tokio::test)]
async fn the_runs_page_leaves_the_duration_of_a_run_that_ended_at_no_known_time_empty() {
    let pages = Pages::of(a_ticket()).await;
    record_unended(&pages, 1, 1, "2026-10-01T11:00:00Z").await;

    let html = pages.page("/runs").await;

    let shown = runs_shown(&html);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(
        shown[0],
        [
            "cancelled",
            "1",
            "#1",
            "triage",
            "2026-10-01 11:00:00 UTC",
            "",
            "View"
        ]
    );
    assert_no_status_by_colour_alone(&html);
}

#[test_log::test(tokio::test)]
async fn the_runs_page_names_an_item_linewright_does_not_hold_by_its_number_alone() {
    let pages = Pages::of(a_ticket()).await;
    record_unended(&pages, 9, 9, "2026-10-01T11:00:00Z").await;

    let html = pages.page("/runs").await;

    let shown = runs_shown(&html);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(shown[0][2], "#9", "{shown:?}");
    let links: Vec<&str> = select(&html, "#runs tbody td:nth-child(3) a")
        .into_iter()
        .filter_map(|a| a.attr("href"))
        .collect();
    assert_eq!(links, [format!("https://github.com/{REPO}/issues/9")]);
}

#[test_log::test(tokio::test)]
async fn the_runs_page_with_no_runs_to_list_says_so_in_place_of_the_table() {
    let pages = Pages::of(a_ticket()).await;

    let html = pages.page("/runs").await;

    assert_eq!(text(select(&html, "#runs")[0]), "No runs");
    assert_eq!(
        select(&html, "#runs table"),
        [] as [scraper::ElementRef<'_>; 0]
    );
}

#[test_log::test(tokio::test)]
async fn the_runs_page_narrowed_to_an_item_without_runs_says_so_in_place_of_the_table() {
    let pages = Pages::of(a_ticket()).await;

    let (status, body) = pages.get("/runs?item=5").await;

    assert_eq!(status, 200);
    let html = Html::parse_document(&body);
    assert_eq!(text(select(&html, "#runs")[0]), "No runs");
    let events_path = events_path(&html).unwrap().to_string();
    assert_eq!(events_path, "/events/runs?item=5");
    let mut events = stream(&pages, &events_path).await;
    let first = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();
    let runs = regions(&first)
        .into_iter()
        .find(|(id, _)| id == "runs")
        .map(|(_, runs)| runs)
        .unwrap();
    assert_eq!(text(select(&runs, "#runs")[0]), "No runs");
}

#[test_log::test(tokio::test)]
async fn the_runs_page_says_why_a_narrowing_does_not_read() {
    let pages = Pages::of(a_ticket()).await;

    let (status, body) = pages.get("/runs?item=abc").await;

    assert_eq!(status, 400);
    let html = Html::parse_document(&body);
    assert_eq!(
        text(select(&html, "#runs")[0]),
        "\"abc\" is not an issue or pull request number"
    );
}

#[test_log::test(tokio::test)]
async fn the_runs_page_refuses_a_stage_that_is_not_a_stages_name_with_its_problem() {
    let pages = two_issues_triaged().await;

    let mut said = vec![];
    for stage in [
        "Bad_Name",
        "end",
        "a-name-much-longer-than-thirty-two-characters",
    ] {
        let (status, body) = pages.get(&format!("/runs?stage={stage}")).await;
        let html = Html::parse_document(&body);
        said.push((status, text(select(&html, "#runs")[0])));
    }

    assert_eq!(
        said,
        [
            (
                400,
                "\"Bad_Name\" is not lowercase letters and digits in groups joined by a single `-`"
                    .to_string()
            ),
            (400, "\"end\" is not a stage's name".to_string()),
            (
                400,
                "\"a-name-much-longer-than-thirty-two-characters\" is longer than 32 characters"
                    .to_string()
            ),
        ]
    );
}

#[test_log::test(tokio::test)]
async fn the_runs_table_is_in_a_card_showing_no_name_with_the_filters_in_a_row_and_durations_aligned_right()
 {
    let pages = two_issues_triaged().await;

    let html = pages.page("/runs").await;

    assert_eq!(
        table_cards(&html),
        [unnamed_card(&[], &["item", "stage", "since"])]
    );
    assert_eq!(select(&html, ".table-card #runs table").len(), 1);
    let start = "start";
    let row = [start, start, start, start, start, "end", start];
    assert_eq!(alignments(&html, "#runs"), [row, row, row]);
}

#[test_log::test(tokio::test)]
async fn the_runs_table_pins_its_heads_in_a_box_scrolling_both_ways() {
    let pages = two_issues_triaged().await;

    let html = pages.page("/runs").await;

    let tables = classes(&html, "#runs .scroll-box > table");
    assert_eq!(tables.len(), 1, "{tables:?}");
    assert!(
        tables[0].contains(&"table") && tables[0].contains(&"table-pin-rows"),
        "{tables:?}"
    );
    assert_eq!(select(&html, "[title]").len(), 0);
}

/// Failed shows as failed, which is `error`.
#[test_log::test(tokio::test)]
async fn the_runs_and_item_pages_show_a_failed_runs_outcome_in_error() {
    let pages = Pages::of(view()).await.holding("Export fails");
    pages
        .record(&json!({
            "item": 1,
            "stage": "implement",
            "id": 1,
            "started_at": "2026-10-01T11:00:00Z",
            "ended_at": "2026-10-01T11:10:00Z", "outcome": "failed",
            "sessions": [],
        }))
        .await;

    for page in ["/runs", "/items/1"] {
        let html = pages.page(page).await;

        assert!(has_run(&runs_shown(&html), "failed", "1"), "{page}");
        let badges: Vec<String> = select(&html, "#runs .tone.badge-error")
            .into_iter()
            .map(text)
            .collect();
        assert_eq!(badges, ["failed"], "{page}");
        assert_no_status_by_colour_alone(&html);
    }
}

/// #1, triaged in `count` runs, the `n`th started `n` minutes after noon.
async fn triaged_in_runs(count: u32) -> Pages {
    let pages = Pages::of(view()).await;
    for n in 1..=count {
        pages
            .record(&json!({
                "item": 1,
                "stage": "triage",
                "id": n,
                "started_at": format!("2026-10-01T12:{n:02}:00Z"),
                "ended_at": format!("2026-10-01T12:{n:02}:30Z"),
                "outcome": "done",
                "sessions": [],
            }))
            .await;
    }
    pages
}

/// The run IDs of the table of runs on `html`, in order.
fn run_ids(html: &Html) -> Vec<String> {
    runs_shown(html)
        .into_iter()
        .map(|row| row[1].clone())
        .collect()
}

#[test_log::test(tokio::test)]
async fn the_runs_page_shows_its_runs_25_at_a_time_with_the_pages_under_the_table() {
    let pages = triaged_in_runs(30).await;

    let first = pages.page("/runs").await;
    let second = pages.page("/runs?stage=triage&page=2").await;

    let newest: Vec<String> = (6..=30).rev().map(|n| n.to_string()).collect();
    assert_eq!(run_ids(&first), newest);
    assert_eq!(
        pages_nav(&first, "#runs"),
        Some(PagesNav {
            label: "Pages of runs".into(),
            showing: "Showing 1–25 of 30 runs".into(),
            items: vec![
                no_link("Previous"),
                page_link("1*", "/runs", "/events/runs"),
                page_link("2", "/runs?page=2", "/events/runs?page=2"),
                page_link("Next", "/runs?page=2", "/events/runs?page=2"),
            ],
        })
    );
    assert_eq!(run_ids(&second), ["5", "4", "3", "2", "1"]);
    assert_eq!(
        pages_nav(&second, "#runs").unwrap().items,
        [
            page_link(
                "Previous",
                "/runs?stage=triage",
                "/events/runs?stage=triage"
            ),
            page_link("1", "/runs?stage=triage", "/events/runs?stage=triage"),
            page_link(
                "2*",
                "/runs?stage=triage&page=2",
                "/events/runs?stage=triage&page=2"
            ),
            no_link("Next"),
        ]
    );
    assert_eq!(
        events_path(&second),
        Some("/events/runs?stage=triage&page=2")
    );
    assert_eq!(
        select(&second, "form[data-filters]")[0].attr("data-filters"),
        Some("/events/runs")
    );
}

#[test_log::test(tokio::test)]
async fn the_runs_pages_stream_keeps_the_readers_page_number_as_runs_come() {
    let pages = triaged_in_runs(26).await;
    let mut events = stream(&pages, "/events/runs?page=2").await;
    let first = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run_ids(region_of(&regions(&first), "runs")), ["1"]);

    pages
        .record(&json!({
            "item": 1,
            "stage": "triage",
            "id": 27,
            "started_at": "2026-10-01T12:40:00Z",
            "ended_at": "2026-10-01T12:40:30Z", "outcome": "done",
            "sessions": [],
        }))
        .await;
    let runs = loop {
        let event = tokio::time::timeout(Duration::from_secs(10), events.recv())
            .await
            .unwrap()
            .unwrap();
        if let Some((_, runs)) = regions(&event).into_iter().find(|(id, _)| id == "runs") {
            break runs;
        }
    };

    assert_eq!(run_ids(&runs), ["2", "1"]);
    assert_eq!(
        pages_nav(&runs, "#runs").unwrap().showing,
        "Showing 26–27 of 27 runs"
    );
}

/// The Item column names a read item by its title, then its number, `gap-1`
/// apart, and one that Linewright has not read by its number alone, in
/// secondary text.
#[test_log::test(tokio::test)]
async fn the_item_column_is_a_number_alone_in_secondary_text() {
    let pages = Pages::of(a_ticket()).await;
    record_unended(&pages, 1, 1, "2026-10-01T10:00:00Z").await;
    record_unended(&pages, 9, 9, "2026-10-01T11:00:00Z").await;

    let html = pages.page("/runs").await;

    let cells = select(&html, "#runs tbody td:nth-child(3) > div");
    assert_eq!(cells.len(), 2, "{}", html.html());
    for cell in cells {
        assert_eq!(parts(cell), ["number"], "{}", cell.html());
    }
    assert_in_secondary_text(&html, "#runs tbody td:nth-child(3) > div > a");
    assert_no_words_loose_in_a_flex(&html, "#runs tbody");
}

/// Stage lists the stages that runs went through, in the order of their
/// names, and keeps the runs that went through the stage chosen, not only
/// those last at it.
#[test_log::test(tokio::test)]
async fn the_stage_filter_lists_the_stages_runs_went_through_and_keeps_the_runs_through_one() {
    let pages = Pages::of(view()).await;
    for (id, stages) in [(1, &["triage"][..]), (2, &["design", "implement"])] {
        let stages: Vec<serde_json::Value> = stages
            .iter()
            .map(|stage| {
                json!({
                    "stage": stage,
                    "outcome": "done",
                    "ended_at": format!("2026-10-01T12:0{id}:30Z"),
                })
            })
            .collect();
        pages
            .record(&json!({
                "id": id,
                "item": id,
                "started_at": format!("2026-10-01T12:0{id}:00Z"),
                "ended_at": format!("2026-10-01T12:0{id}:30Z"),
                "stages": stages,
                "sessions": [],
            }))
            .await;
    }

    let html = pages.page("/runs?stage=design").await;

    let options: Vec<String> = select(&html, "form[data-filters] select option")
        .into_iter()
        .map(text)
        .collect();
    assert_eq!(options, ["All stages", "design", "implement", "triage"]);
    assert_eq!(
        select(&html, "form[data-filters] select option[selected]")
            .into_iter()
            .map(text)
            .collect::<Vec<_>>(),
        ["design"]
    );
    assert_eq!(run_ids(&html), ["2"]);
    assert_eq!(runs_shown(&html)[0][3], "implement");
}
