use serde_json::json;

use super::*;

/// A run on the fake clock's day, 2026-10-01: `implement` cost $1.50 that
/// day, `review` $0.50 the day before, and a `design` visit on 2026-09-29
/// ended without a cost.
async fn with_costs(pages: &Pages) {
    pages
        .record(&json!({
            "id": 1, "item": 1, "started_at": "2026-09-29T09:00:00Z",
            "ended_at": "2026-10-01T10:00:00Z", "sessions": [],
            "stages": [
                {"stage": "design", "outcome": "done",
                    "started_at": "2026-09-29T09:00:00Z", "ended_at": "2026-09-29T10:00:00Z"},
                {"stage": "review", "outcome": "done", "cost": {"opus": {"usd": 0.5}},
                    "started_at": "2026-09-30T09:00:00Z", "ended_at": "2026-09-30T10:00:00Z"},
                {"stage": "implement", "outcome": "done", "cost": {"opus": {"usd": 1.5}},
                    "started_at": "2026-10-01T09:00:00Z", "ended_at": "2026-10-01T10:00:00Z"},
            ],
        }))
        .await;
}

/// The window selector's buttons, each as its label, its accessible name,
/// where it leads, the stream it opens and whether it is the active one.
fn windows(html: &Html) -> Vec<(String, String, String, String, bool)> {
    select(html, "#cost-by-stage .join a")
        .into_iter()
        .map(|a| {
            (
                text(a),
                a.attr("aria-label").unwrap().to_string(),
                a.attr("href").unwrap().to_string(),
                a.attr("data-stream").unwrap().to_string(),
                has_classes(a, &["join-item", "btn", "btn-sm", "btn-active"]),
            )
        })
        .collect()
}

/// The window selector of a page whose active window is `active`.
fn windows_with(active: &str) -> Vec<(String, String, String, String, bool)> {
    [
        ("7d", "Last 7 days"),
        ("30d", "Last 30 days"),
        ("90d", "Last 90 days"),
    ]
    .into_iter()
    .map(|(value, name)| {
        (
            value.to_string(),
            name.to_string(),
            format!("/dashboard?window={value}"),
            format!("/events/dashboard?window={value}"),
            value == active,
        )
    })
    .collect()
}

/// Each bucket's popover, its date, its total and its rows, as a reader
/// reads them.
fn popovers(html: &Html) -> Vec<String> {
    select(html, "#cost-by-stage [data-bucket] .popover")
        .into_iter()
        .map(|popover| {
            select_in(popover, "*")
                .into_iter()
                .filter(|element| element.children().all(|child| child.value().is_text()))
                .map(text)
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

#[test_log::test(tokio::test)]
async fn the_dashboard_shows_cost_by_stage_over_the_last_7_days() {
    let pages = Pages::of(a_ticket()).await;
    with_costs(&pages).await;

    let html = pages.page("/dashboard").await;

    let card = select(&html, "main > section#cost-by-stage");
    assert_eq!(card.len(), 1);
    assert!(has_classes(
        card[0],
        &["card", "bg-base-200", "shadow-xs", "gap-4"]
    ));
    let header = select(&html, "#cost-by-stage > .card-body");
    assert!(has_classes(
        header[0],
        &[
            "pb-0",
            "flex",
            "flex-col",
            "gap-2",
            "lg:flex-row",
            "lg:items-center"
        ]
    ));
    assert_eq!(
        text(select(&html, "#cost-by-stage h2.card-title")[0]),
        "Cost by stage"
    );
    assert_eq!(
        select(&html, "#cost-by-stage h2.card-title > svg")[0].attr("data-icon"),
        Some("banknotes")
    );
    let total = select(&html, "#cost-by-stage .cost-total")[0];
    assert_eq!(text(total), "$2.00");
    assert!(has_classes(
        total,
        &["text-xl", "font-semibold", "tabular-nums"]
    ));
    assert_eq!(
        text(select(&html, "#cost-by-stage .without-cost")[0]),
        "1 without a cost"
    );
    assert_in_secondary_text(&html, "#cost-by-stage .without-cost");
    assert_eq!(windows(&html), windows_with("7d"));
    assert_eq!(
        select(&html, "#cost-by-stage .legend li")
            .into_iter()
            .map(text)
            .collect::<Vec<_>>(),
        ["implement", "review"]
    );
    assert_eq!(
        select(&html, "#cost-by-stage .legend li > .status")
            .into_iter()
            .map(|dot| classes_starting_with(dot, &["bg-"]))
            .collect::<Vec<_>>(),
        [["bg-primary"], ["bg-secondary"]]
    );
    let plot = select(&html, "#cost-by-stage svg[role=img]");
    assert_eq!(plot.len(), 1);
    assert_eq!(
        plot[0].attr("aria-label"),
        Some("Cost by stage, last 7 days: $2.00")
    );
    assert_eq!(
        popovers(&html),
        [
            "Sep 25 $0.00",
            "Sep 26 $0.00",
            "Sep 27 $0.00",
            "Sep 28 $0.00",
            "Sep 29 $0.00",
            "Sep 30 $0.50 review $0.50 100%",
            "Oct 1 $1.50 implement $1.50 100%",
        ]
    );
    assert_eq!(
        select(&html, "#cost-by-stage .dollar-ticks text")
            .into_iter()
            .map(text)
            .collect::<Vec<_>>(),
        ["$0", "$1", "$2"]
    );
    assert_eq!(
        select(&html, "#cost-by-stage .date-ticks text")
            .into_iter()
            .map(text)
            .collect::<Vec<_>>(),
        [
            "Sep 25", "Sep 26", "Sep 27", "Sep 28", "Sep 29", "Sep 30", "Oct 1"
        ]
    );
    assert_eq!(
        select(&html, "#cost-by-stage .date-ticks text.hidden.lg\\:inline")
            .into_iter()
            .map(text)
            .collect::<Vec<_>>(),
        ["Sep 26", "Sep 28", "Sep 30"],
        "the ticks only an expanded plot has room for"
    );
    assert!(
        select(&html, "main [style]").is_empty(),
        "the page's Content-Security-Policy refuses inline styles"
    );
}

#[test_log::test(tokio::test)]
async fn the_address_chooses_the_window_and_an_unknown_one_is_the_last_7_days() {
    let pages = Pages::of(a_ticket()).await;
    with_costs(&pages).await;

    for (address, active, buckets, first) in [
        ("/dashboard?window=30d", "30d", 30, "Sep 2 $0.00"),
        ("/dashboard?window=90d", "90d", 14, "Jul 4–5 $0.00"),
        ("/dashboard?window=14d&page=%zz", "7d", 7, "Sep 25 $0.00"),
        ("/dashboard?window=30d&window=90d", "30d", 30, "Sep 2 $0.00"),
    ] {
        let html = pages.page(address).await;

        assert_eq!(windows(&html), windows_with(active), "{address}");
        let popovers = popovers(&html);
        assert_eq!(popovers.len(), buckets, "{address}");
        assert_eq!(popovers[0], first, "{address}");
        assert_eq!(
            events_path(&html),
            Some(format!("/events/dashboard?window={active}").as_str()),
            "{address}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn with_no_cost_in_the_window_the_card_says_no_cost_data_alone() {
    let pages = Pages::of(a_ticket()).await;

    let html = pages.page("/dashboard").await;

    assert_eq!(
        text(select(&html, "#cost-by-stage .cost-total")[0]),
        "$0.00"
    );
    assert_eq!(select(&html, "#cost-by-stage .without-cost").len(), 0);
    assert_eq!(windows(&html), windows_with("7d"));
    assert_eq!(select(&html, "#cost-by-stage .legend").len(), 0);
    assert_eq!(select(&html, "#cost-by-stage svg[role=img]").len(), 0);
    assert_eq!(select(&html, "#cost-by-stage [data-bucket]").len(), 0);
    assert_eq!(select(&html, "#cost-by-stage text").len(), 0);
    assert_eq!(
        text(select(&html, "#cost-by-stage .no-cost")[0]),
        "No cost data"
    );
    assert_in_secondary_text(&html, "#cost-by-stage .no-cost");
}

#[test_log::test(tokio::test)]
async fn the_dashboards_stream_keeps_its_windows_card_up() {
    let pages = Pages::of(a_ticket()).await;
    with_costs(&pages).await;

    let mut events = stream(&pages, "/events/dashboard?window=30d").await;
    let first = events.recv().await.unwrap();
    let regions = regions(&first);
    let card = region_of(&regions, "cost-by-stage");
    assert_eq!(windows(card), windows_with("30d"));
    assert_eq!(popovers(card).len(), 30);
    assert_eq!(text(select(card, ".cost-total")[0]), "$2.00");

    pages
        .record(&json!({
            "id": 2, "item": 1, "started_at": "2026-10-01T11:00:00Z",
            "ended_at": "2026-10-01T11:30:00Z", "sessions": [],
            "stages": [
                {"stage": "implement", "outcome": "done", "cost": {"opus": {"usd": 3.0}},
                    "started_at": "2026-10-01T11:00:00Z", "ended_at": "2026-10-01T11:30:00Z"},
            ],
        }))
        .await;
    let next = events.recv().await.unwrap();
    let next_regions = super::regions(&next);
    let next_card = region_of(&next_regions, "cost-by-stage");
    assert_eq!(text(select(next_card, ".cost-total")[0]), "$5.00");
}
