use linewright_core::domain::Number;
use linewright_core::engine::{Hold, Holder, Why};
use linewright_core::repo_files::FileError;
use linewright_core::runs::RunId;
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
        record_cancelled(&pages, n, 1, &format!("2026-10-01T{:02}:00:00Z", n - 1)).await;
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
            "1m",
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

    record_cancelled(&pages, 1, closed.0, "2026-10-01T11:00:00Z").await;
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
            "1m",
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

/// The item page leaves out the files of the repository's that Linewright
/// cannot use: the shell's notice and Server show them.
#[test_log::test(tokio::test)]
async fn the_item_page_leaves_out_the_files_of_the_repositorys_linewright_cannot_use() {
    let pages = with_the_thing(linewright_core::status::View {
        unusable: vec![FileError {
            path: ".linewright/automations/weekly.md".into(),
            error: "not one of Linewright's files".into(),
        }],
        ..view()
    })
    .await;

    let html = pages.page("/items/1").await;

    assert_eq!(item_stats(&html), [stat("Status", "Left alone", None)]);
    assert!(select(&html, "#item dl").is_empty(), "{}", html.html());
    assert!(
        !text(select(&html, "#item")[0]).contains("weekly.md"),
        "{}",
        html.html()
    );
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

/// A stat as the item page shows it: its label, its value and its
/// description.
type StatShown = (String, String, Option<String>);

fn stat(label: &str, value: &str, description: Option<&str>) -> StatShown {
    (
        label.to_string(),
        value.to_string(),
        description.map(str::to_string),
    )
}

/// The item page's stats, in a daisyUI `stats`, each its `stat-title`, its
/// `stat-value` in `text-xl` and `font-semibold`, and its `stat-desc` in
/// `text-sm`, where it has one.
fn item_stats(html: &Html) -> Vec<StatShown> {
    select(html, "#item .stats > .stat")
        .into_iter()
        .map(|stat| {
            let value = select_in(stat, ".stat-value")[0];
            assert!(has_classes(value, &["text-xl", "font-semibold"]));
            let description = select_in(stat, ".stat-desc").first().map(|description| {
                assert!(has_classes(*description, &["text-sm"]));
                text(*description)
            });
            (
                text(select_in(stat, ".stat-title")[0]),
                text(value),
                description,
            )
        })
        .collect()
}

/// The stat labelled `label` on `html`.
fn the_stat<'a>(html: &'a Html, label: &str) -> ElementRef<'a> {
    select(html, "#item .stats > .stat")
        .into_iter()
        .find(|stat| text(select_in(*stat, ".stat-title")[0]) == label)
        .unwrap_or_else(|| panic!("no stat {label}: {}", html.html()))
}

/// The status that the Status stat shows by a status text, if it shows one.
fn status_stat_shown(html: &Html) -> Option<StatusShown> {
    let status = the_stat(html, "Status");
    select_in(select_in(status, ".stat-value")[0], ".status-text")
        .first()
        .map(|status_text| status_shown(*status_text))
}

/// Status of an item with a status that heads no lane: a status text of its
/// card's card status, or the status alone where its card shows none, with
/// its card's line under it. Filed by names the run that filed it, linking to
/// it, and Parent the issue it is a sub-issue of, linking to its Item.
#[test_log::test(tokio::test)]
async fn the_status_of_an_item_on_a_card_is_its_status_with_its_cards_line() {
    let pages = with_work(None).await;

    let bill = pages.page("/items/2").await;
    let send = pages.page("/items/3").await;
    let export = pages.page("/items/4").await;

    let stats = item_stats(&bill);
    assert_eq!(
        (&stats[0].0[..], &stats[0].1[..]),
        ("Status", "Working"),
        "{stats:?}"
    );
    assert!(
        stats[0]
            .2
            .as_deref()
            .is_some_and(|line| line.starts_with("implement · 12m")),
        "{stats:?}"
    );
    assert_eq!(
        stats[1..],
        [stat("Parent", "#1", None), stat("Filed by", "Run 1", None)]
    );
    assert_eq!(
        status_stat_shown(&bill),
        Some(StatusShown {
            tone: "info".into(),
            reads_as: "in flight".into()
        })
    );
    let parent = the_stat(&bill, "Parent");
    assert_eq!(
        select_in(parent, "svg[data-icon=issue-opened]").len(),
        1,
        "{}",
        parent.html()
    );
    let parent_link = select_in(parent, "a[href='/items/1']");
    assert_eq!(parent_link.len(), 1, "{}", parent.html());
    assert!(has_classes(parent_link[0], &["link", "link-hover"]));
    let filed_by = select_in(the_stat(&bill, "Filed by"), "a[href='/runs/1']");
    assert_eq!(filed_by.len(), 1);
    assert!(has_classes(filed_by[0], &["link", "link-hover"]));

    let failed = &item_stats(&send)[0];
    assert_eq!((&failed.0[..], &failed.1[..]), ("Status", "Needs a person"));
    assert!(
        failed
            .2
            .as_deref()
            .is_some_and(|line| line.starts_with("run failed · ")),
        "{failed:?}"
    );
    assert_eq!(
        status_stat_shown(&send),
        Some(StatusShown {
            tone: "error".into(),
            reads_as: "failed".into()
        })
    );

    let done = &item_stats(&export)[0];
    assert_eq!((&done.0[..], &done.1[..]), ("Status", "Done"));
    assert!(
        done.2
            .as_deref()
            .is_some_and(|line| line.starts_with("closed as completed · 2026-10-01 12:0")),
        "{done:?}"
    );
    assert_eq!(status_stat_shown(&export), None);
    assert_no_status_by_colour_alone(&bill);
}

/// An issue that heads a lane without a status is left alone, and Sub-issues
/// says how many of its sub-issues are closed; an issue with no sub-issues
/// shows no Sub-issues, and one with no parent no Parent.
#[test_log::test(tokio::test)]
async fn an_issue_heading_a_lane_shows_how_many_of_its_sub_issues_are_closed() {
    let pages = with_work(None).await;

    let invoices = pages.page("/items/1").await;

    assert_eq!(
        item_stats(&invoices),
        [
            stat("Status", "Left alone", None),
            stat("Sub-issues", "0 of 2 closed", None),
        ]
    );
}

/// An issue that heads a finished lane shows its status alone, and says that
/// its lane finished, after "no required label" where it lacks the label.
#[test_log::test(tokio::test)]
async fn an_issue_heading_a_finished_lane_says_when_it_finished() {
    for (require_label, description) in [
        (None, "finished 2026-10-01 12:0"),
        (
            Some("linewright"),
            "no required label · finished 2026-10-01 12:0",
        ),
    ] {
        let pages = with_a_finished_lane(require_label).await;

        let html = pages.page("/items/1").await;

        let stats = item_stats(&html);
        assert_eq!(
            (&stats[0].0[..], &stats[0].1[..]),
            ("Status", "Done"),
            "{stats:?}"
        );
        assert!(
            stats[0]
                .2
                .as_deref()
                .is_some_and(|line| line.starts_with(description)),
            "{require_label:?}: {stats:?}"
        );
        assert_eq!(stats[1..], [stat("Sub-issues", "1 of 1 closed", None)]);
        assert_eq!(status_stat_shown(&html), None);
    }
}

/// #1, "Invoices", closed, heading its sub-issue #2, "Bill a customer",
/// closed, each done by a run.
async fn with_a_finished_lane(require_label: Option<&str>) -> Pages {
    let pages = Pages::of(view()).await;
    let store = &pages.store;
    let invoices = store.open_issue("maintainer", "Invoices", "", &[]);
    let bill = store.open_issue(LINEWRIGHT, "Bill a customer", "", &[]);
    store.add_sub_issue_as(LINEWRIGHT, invoices, bill).unwrap();
    store.close_issue_as_completed(bill).unwrap();
    store.close_issue_as_completed(invoices).unwrap();
    let runs = &pages.sources.runs;
    for number in [invoices, bill] {
        let run =
            linewright_core::testing::runs::begun(runs, Some(number.0), "2026-10-01T11:00:00Z")
                .await;
        runs.done(run, at("2026-10-01T11:10:00Z")).await.unwrap();
    }
    publish_items(&pages, &[invoices, bill], require_label, vec![], vec![]).await;
    pages
}

/// Publishes a view whose work holds `numbers` as the store has them, with
/// `require_label`, the events `waiting` and the holds `holds`.
async fn publish_items(
    pages: &Pages,
    numbers: &[linewright_core::domain::Number],
    require_label: Option<&str>,
    waiting: Vec<linewright_core::board::Waiting>,
    holds: Vec<Hold>,
) {
    let mut items = std::collections::BTreeMap::new();
    for number in numbers {
        let read = linewright_core::store::Store::any_item(&*pages.store, *number)
            .await
            .unwrap()
            .unwrap();
        items.insert(*number, linewright_core::board::ItemSeen::of(&read));
    }
    pages.publish(linewright_core::status::View {
        work: linewright_core::board::Work {
            items,
            require_label: require_label.map(str::to_string),
            waiting,
            holds,
            ..work()
        },
        ..view()
    });
}

/// An item that no run held or filed, and that no event waits on, is left
/// alone, and says so of the required label it lacks.
#[test_log::test(tokio::test)]
async fn the_item_page_leaves_an_item_without_a_run_alone_naming_the_required_label() {
    let pages = with_work(Some("linewright")).await;
    pages
        .store
        .open_issue("maintainer", "Unrelated", "", &["ready-for-human"]);
    let with_the_label = with_the_thing(view()).await;

    let html = pages.page("/items/5").await;
    let labelled = with_the_label.page("/items/1").await;

    assert_eq!(
        item_stats(&html),
        [stat("Status", "Left alone", Some("no required label"))]
    );
    assert_eq!(item_stats(&labelled), [stat("Status", "Left alone", None)]);
    assert_eq!(status_stat_shown(&html), None);
}

/// The rows of Waiting for, each its cells, the first a row header.
fn waits_shown(html: &Html) -> Vec<[String; 2]> {
    select(html, "#waiting-for tbody tr")
        .into_iter()
        .map(|row| {
            let thing = select_in(row, ":scope > th");
            let until = select_in(row, ":scope > td");
            assert_eq!((thing.len(), until.len()), (1, 1), "{}", row.html());
            [text(thing[0]), text(until[0])]
        })
        .collect()
}

/// #1, "Do the thing", with what waits on it: the run that holds it, the
/// issues that block it, #2 "Fix the build" read and #3 not, the holds in
/// force, and a place among the working runs.
pub(super) async fn with_waits(usage_limit: Hold) -> Pages {
    let pages = with_the_thing(view()).await;
    let read = pages
        .store
        .open_issue("maintainer", "Fix the build", "", &[]);
    let waits = |why| linewright_core::board::Waiting {
        item: Some(linewright_core::domain::Number(1)),
        at: at("2026-10-01T11:30:00Z"),
        why,
    };
    let number = linewright_core::domain::Number;
    publish_items(
        &pages,
        &[number(1), read],
        None,
        vec![
            waits(Why::Queued),
            waits(Why::Blocked(vec![number(3), read])),
            waits(Why::Held(Holder::Run(RunId::new(7).unwrap()))),
            waits(Why::Hold(Hold::Environment)),
        ],
        vec![Hold::Drain, usage_limit, Hold::Files],
    )
    .await;
    pages
}

/// Waiting for is a table, named with `pause-circle`, of a row for each
/// thing Linewright waits for, in the order of the waits, each blocking issue
/// a row of its own, by its item name, and a run "Run" and its ID, linking to
/// its Run.
#[test_log::test(tokio::test)]
async fn waiting_for_is_a_table_of_a_row_for_each_thing_in_the_order_of_the_waits() {
    let pages = with_waits(Hold::UsageLimit {
        resets_at: Some(at("2026-10-01T13:00:00Z")),
    })
    .await;

    let html = pages.page("/items/1").await;

    let row = |thing: &str, until: &str| [thing.to_string(), until.to_string()];
    assert_eq!(
        waits_shown(&html),
        [
            row("Run 7", "the run ends or comes to a wait"),
            row("Fix the build #2", "the issue is closed"),
            row("#3", "the issue is closed"),
            row("The drain", "`serve` restarts"),
            row("The usage limit", "2026-10-01 13:00:00 UTC"),
            row("The environment", "the environment is built"),
            row(
                "The repository's files",
                "the default branch has files that Linewright can use"
            ),
            row(
                "A place among the working runs",
                "fewer than `max-runs` runs work"
            ),
        ]
    );
    let table = select(&html, "#item .table-card")[0];
    let title = select_in(table, ".card-title")[0];
    assert_eq!(text(title), "Waiting for");
    assert_eq!(
        select_in(title, "svg[data-icon=pause-circle]").len(),
        1,
        "{}",
        title.html()
    );
    assert_eq!(
        select_in(table, "thead th")
            .into_iter()
            .map(text)
            .collect::<Vec<_>>(),
        ["Waiting for", "Until"]
    );
    let run = select(&html, "#waiting-for a[href='/runs/7']");
    assert_eq!(run.len(), 1);
    assert!(has_classes(run[0], &["link", "link-hover"]));
    assert_eq!(
        select(&html, "#waiting-for a[href='/items/2']").len(),
        1,
        "the title of a blocker links to its Item"
    );
}

/// The usage limit with no reset time waits until no session waits for it;
/// an item that waits for nothing has no Waiting for.
#[test_log::test(tokio::test)]
async fn the_usage_limit_without_a_reset_time_waits_until_no_session_waits_for_it() {
    let pages = with_waits(Hold::UsageLimit { resets_at: None }).await;
    let waiting_for_nothing = with_the_thing(view()).await;

    let html = pages.page("/items/1").await;
    let nothing = waiting_for_nothing.page("/items/1").await;

    assert!(waits_shown(&html).contains(&[
        "The usage limit".to_string(),
        "no session waits for the usage limit".to_string()
    ]));
    assert_eq!(select(&nothing, "#waiting-for"), [] as [ElementRef<'_>; 0]);
    assert_eq!(
        select(&nothing, "#item .table-card"),
        [] as [ElementRef<'_>; 0]
    );
}

/// A table of related items as the item page shows it: its name, the icon
/// before it, its heads, and each row: the item, its Status and its Detail,
/// with where its "View" leads.
#[derive(Debug, PartialEq, Eq)]
struct RelatedShown {
    name: String,
    icon: String,
    heads: Vec<String>,
    rows: Vec<RelatedRow>,
}

#[derive(Debug, PartialEq, Eq)]
struct RelatedRow {
    item: String,
    status: String,
    detail: String,
    view: String,
}

/// A row of a table of related items, from its cells' text.
fn related_row(item: &str, status: &str, detail: &str, view: &str) -> RelatedRow {
    RelatedRow {
        item: item.into(),
        status: status.into(),
        detail: detail.into(),
        view: view.into(),
    }
}

/// The tables of related items on `html`, in order.
fn related_shown(html: &Html) -> Vec<RelatedShown> {
    select(html, "#item .table-card")
        .into_iter()
        .filter(|card| !select_in(*card, "table.related-items").is_empty())
        .map(|card| {
            let title = select_in(card, ".card-title")[0];
            RelatedShown {
                name: text(title),
                icon: select_in(title, "svg[data-icon]")[0]
                    .value()
                    .attr("data-icon")
                    .unwrap()
                    .to_string(),
                heads: select_in(card, "thead th").into_iter().map(text).collect(),
                rows: select_in(card, "tbody tr")
                    .into_iter()
                    .map(|row| {
                        let item = select_in(row, ":scope > th");
                        let cells = select_in(row, ":scope > td");
                        assert_eq!((item.len(), cells.len()), (1, 3), "{}", row.html());
                        for cell in item.iter().chain(&cells) {
                            assert!(has_classes(*cell, &["text-left"]), "{}", cell.html());
                        }
                        let view = select_in(cells[2], "a.row-view");
                        assert_eq!(view.len(), 1, "{}", row.html());
                        assert_eq!(text(view[0]), "View");
                        RelatedRow {
                            item: text(item[0]),
                            status: text(cells[0]),
                            detail: text(cells[1]),
                            view: view[0].value().attr("href").unwrap().to_string(),
                        }
                    })
                    .collect(),
            }
        })
        .collect()
}

/// The Status and the Detail that a row shows of `number` are the Status stat
/// of its own Item: its value, drawn alike, and its description.
async fn assert_status_is_its_own_items(pages: &Pages, of: &Html, number: u64) {
    let own = pages.page(&format!("/items/{number}")).await;
    let row = select(of, "#item table.related-items tbody tr")
        .into_iter()
        .find(|row| {
            select_in(*row, "a.row-view")[0].value().attr("href")
                == Some(&format!("/items/{number}"))
        })
        .unwrap_or_else(|| panic!("no row of #{number}: {}", of.html()));
    let cells = select_in(row, ":scope > td");
    let stat = the_stat(&own, "Status");
    let value = select_in(stat, ".stat-value")[0];
    let description = select_in(stat, ".stat-desc");
    assert_eq!(
        untimed(&cells[0].inner_html()),
        untimed(&value.inner_html()),
        "#{number}'s Status"
    );
    assert_eq!(
        untimed(&cells[1].inner_html()),
        untimed(
            &description
                .first()
                .map(ElementRef::inner_html)
                .unwrap_or_default()
        ),
        "#{number}'s Detail"
    );
}

/// `html` without the words of its `time`s, which say how long ago their
/// `data-since` was as the page was drawn, so that two pages drawn moments
/// apart compare alike.
fn untimed(html: &str) -> String {
    let mut untimed = String::new();
    let mut rest = html.trim();
    while let Some(start) = rest.find("<time") {
        let open = start + rest[start..].find('>').unwrap() + 1;
        let close = open + rest[open..].find("</time>").unwrap();
        untimed.push_str(&rest[..open]);
        rest = &rest[close..];
    }
    untimed.push_str(rest);
    untimed
}

/// An issue's sub-issues are a table, in GitHub's order, of each one's item
/// name, its Status and its Detail, which are the Status stat of its own
/// Item, and a "View" to that Item; an issue no pull request closes has no
/// Pull requests, and one with no sub-issues no Sub-issues.
#[test_log::test(tokio::test)]
async fn the_sub_issues_are_a_table_of_each_ones_status_as_its_own_item_shows_it() {
    let pages = with_work(None).await;

    let invoices = pages.page("/items/1").await;
    let bill = pages.page("/items/2").await;

    let shown = related_shown(&invoices);
    assert_eq!(shown.len(), 1, "{shown:?}");
    let sub_issues = &shown[0];
    assert_eq!(
        (&sub_issues.name[..], &sub_issues.icon[..]),
        ("Sub-issues", "issue-opened")
    );
    assert_eq!(sub_issues.heads, ["Sub-issue", "Status", "Detail", ""]);
    let rows: Vec<_> = sub_issues
        .rows
        .iter()
        .map(|row| (&row.item[..], &row.status[..], &row.view[..]))
        .collect();
    assert_eq!(
        rows,
        [
            ("Bill a customer #2", "Working", "/items/2"),
            ("Send an invoice #3", "Needs a person", "/items/3"),
        ]
    );
    assert!(
        sub_issues.rows[0].detail.starts_with("implement · 12m"),
        "{shown:?}"
    );
    for number in [2, 3] {
        assert_status_is_its_own_items(&pages, &invoices, number).await;
    }
    assert_eq!(related_shown(&bill), []);
}

/// #1, "Invoices", heading its sub-issues #2 and #3, with Linewright's pull
/// request #5, "Bill by mail", closing #1 and #2, which a run works on; as
/// [`with_work`] has them, the pull request held by `serve` too.
pub(super) async fn with_a_pull_request() -> Pages {
    let pages = with_work(None).await;
    pages
        .store
        .commit(
            "maintainer",
            "main",
            &[("README.md", "Invoices\n")],
            "Start",
        )
        .await
        .unwrap();
    pages
        .store
        .commit(
            LINEWRIGHT,
            "bill-by-mail",
            &[("src/bill.rs", "// by mail\n")],
            "Bill by mail",
        )
        .await
        .unwrap();
    let pull =
        pages
            .store
            .open_linewrights_pull("bill-by-mail", "Bill by mail", "Closes #2\n\nCloses #1");
    let run = linewright_core::testing::runs::begun(
        &pages.sources.runs,
        Some(pull.0),
        "2026-10-01T11:50:00Z",
    )
    .await;
    pages
        .sources
        .runs
        .at(
            run,
            "review",
            std::num::NonZeroU32::MIN,
            at("2026-10-01T11:50:00Z"),
        )
        .await
        .unwrap();
    publish_items(
        &pages,
        &[Number(1), Number(2), Number(3), Number(4), pull],
        None,
        vec![],
        vec![],
    )
    .await;
    pages
}

/// The pull requests that close an issue are a table, and so are the issues a
/// pull request closes, in number order, each one's Status that of its own
/// Item, an issue that heads a lane's included.
#[test_log::test(tokio::test)]
async fn the_pull_requests_and_the_closed_issues_are_tables_in_number_order() {
    let pages = with_a_pull_request().await;

    let bill = pages.page("/items/2").await;
    let pull = pages.page("/items/5").await;

    let shown = related_shown(&bill);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert_eq!(
        (&shown[0].name[..], &shown[0].icon[..], &shown[0].heads[..]),
        (
            "Pull requests",
            "git-pull-request",
            &["Pull request", "Status", "Detail", ""].map(str::to_string)[..]
        )
    );
    assert_eq!(
        shown[0]
            .rows
            .iter()
            .map(|row| (&row.item[..], &row.view[..]))
            .collect::<Vec<_>>(),
        [("Bill by mail #5", "/items/5")]
    );
    assert_status_is_its_own_items(&pages, &bill, 5).await;
    assert_eq!(
        select(&bill, "a.row-view[aria-label='View pull request 5']").len(),
        1,
        "a row's View is named by its item's kind and number"
    );
    assert_eq!(
        select(&pull, "a.row-view[aria-label='View issue 2']").len(),
        1,
        "{}",
        pull.html()
    );

    let closes = related_shown(&pull);
    assert_eq!(closes.len(), 1, "{closes:?}");
    assert_eq!(
        (
            &closes[0].name[..],
            &closes[0].icon[..],
            &closes[0].heads[..]
        ),
        (
            "Closes",
            "issue-opened",
            &["Issue", "Status", "Detail", ""].map(str::to_string)[..]
        )
    );
    assert_eq!(
        closes[0]
            .rows
            .iter()
            .map(|row| &row.item[..])
            .collect::<Vec<_>>(),
        ["Invoices #1", "Bill a customer #2"]
    );
    for number in [1, 2] {
        assert_status_is_its_own_items(&pages, &pull, number).await;
    }
}

/// A sub-issue that `serve` holds no copy of is read with the issue, so its
/// row has its title, and the Status and Detail of its own Item.
#[test_log::test(tokio::test)]
async fn a_sub_issue_serve_has_not_read_is_read_with_the_issue() {
    let pages = with_work(Some("linewright")).await;
    let unread = pages
        .store
        .open_issue("alice", "Someone else's work", "", &[]);
    pages
        .store
        .add_sub_issue_as("alice", Number(1), unread)
        .unwrap();

    let html = pages.page("/items/1").await;

    assert_eq!(
        related_shown(&html)[0].rows[2],
        related_row(
            "Someone else's work #5",
            "Left alone",
            "no required label",
            "/items/5"
        )
    );
    assert_status_is_its_own_items(&pages, &html, 5).await;
}

/// The item page's stream sends the item's related tables, with a sub-issue
/// that `serve` holds no copy of read as the stream opens.
#[test_log::test(tokio::test)]
async fn the_item_pages_stream_sends_the_related_items_read_with_it() {
    let pages = with_work(None).await;
    let unread = pages
        .store
        .open_issue("alice", "Someone else's work", "", &[]);
    pages
        .store
        .add_sub_issue_as("alice", Number(1), unread)
        .unwrap();
    let mut events = stream(&pages, "/events/items/1").await;

    let first = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();

    let item = regions(&first)
        .into_iter()
        .find(|(id, _)| id == "item")
        .map(|(_, html)| html)
        .expect("the item's region");
    assert_eq!(
        related_shown(&item)[0].rows[2],
        related_row("Someone else's work #5", "Left alone", "", "/items/5")
    );
}

/// A related table with more than 25 rows shows them 25 at a time, its page
/// in the address and in its stream's, which keeps the other tables' pages.
#[test_log::test(tokio::test)]
async fn a_related_table_of_more_than_25_rows_shows_them_25_at_a_time() {
    let pages = Pages::of(view()).await;
    let store = &pages.store;
    let parent = store.open_issue("maintainer", "Many things", "", &[]);
    for n in 1..=26 {
        let sub_issue = store.open_issue("maintainer", &format!("Thing {n}"), "", &[]);
        store
            .add_sub_issue_as("maintainer", parent, sub_issue)
            .unwrap();
    }

    let first = pages.page("/items/1").await;
    let second = pages.page("/items/1?sub-issues-page=2").await;
    let mut events = stream(&pages, "/events/items/1?sub-issues-page=2").await;
    let streamed = tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();

    let items = |html: &Html| {
        related_shown(html)[0]
            .rows
            .iter()
            .map(|row| row.item.clone())
            .collect::<Vec<_>>()
    };
    let first_items = items(&first);
    assert_eq!(first_items.len(), 25);
    assert_eq!(first_items[0], "Thing 1 #2");
    assert_eq!(items(&second), ["Thing 26 #27"]);
    let nav = pages_nav(&first, "#item").expect("pages under the sub-issues");
    assert_eq!(
        (&nav.label[..], &nav.showing[..]),
        ("Pages of sub-issues", "Showing 1–25 of 26 sub-issues")
    );
    assert_eq!(
        nav.items.last(),
        Some(&page_link(
            "Next",
            "/items/1?sub-issues-page=2",
            "/events/items/1?sub-issues-page=2"
        ))
    );
    let item = regions(&streamed)
        .into_iter()
        .find(|(id, _)| id == "item")
        .map(|(_, html)| html)
        .expect("the item's region");
    assert_eq!(items(&item), ["Thing 26 #27"]);
}
