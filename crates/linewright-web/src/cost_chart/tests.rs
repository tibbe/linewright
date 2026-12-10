use chrono::NaiveDate;

use linewright_core::cost::Usd;
use linewright_core::dashboard::{CostRecord, RecordCost, Source, Window, cost_by_stage};
use linewright_core::testing::at;

use super::*;
use TickShown::{Always, Compact, Expanded};

/// A Thursday.
fn today() -> NaiveDate {
    day("2026-12-10")
}

fn day(day: &str) -> NaiveDate {
    day.parse().unwrap()
}

fn stage(name: &str, started_at: &str, dollars: f64) -> CostRecord {
    CostRecord {
        started_at: at(started_at),
        source: Source::Stage(name.to_string()),
        cost: RecordCost::Recorded(Usd::new(dollars).unwrap()),
    }
}

fn benchmark(started_at: &str, dollars: f64) -> CostRecord {
    CostRecord {
        started_at: at(started_at),
        source: Source::Benchmarks,
        cost: RecordCost::Recorded(Usd::new(dollars).unwrap()),
    }
}

/// The chart of `records` over `window`, ending with `today`, drawn on
/// `today`.
fn drawn_on(today: NaiveDate, window: Window, records: Vec<CostRecord>) -> Drawn {
    match chart(&cost_by_stage(window, today, records), today) {
        CostChart::Drawn(drawn) => drawn,
        CostChart::Empty => panic!("the chart is empty"),
    }
}

fn drawn(window: Window, records: Vec<CostRecord>) -> Drawn {
    drawn_on(today(), window, records)
}

/// Each bucket's popover's date.
fn dates(drawn: &Drawn) -> Vec<&str> {
    drawn
        .buckets
        .iter()
        .map(|bucket| bucket.popover.date.as_str())
        .collect()
}

#[test_log::test]
fn a_days_bucket_reads_as_its_day() {
    let drawn = drawn(
        Window::Last7Days,
        vec![stage("implement", "2026-12-09T10:00:00Z", 1.0)],
    );

    assert_eq!(
        dates(&drawn),
        [
            "Dec 4", "Dec 5", "Dec 6", "Dec 7", "Dec 8", "Dec 9", "Dec 10"
        ]
    );
}

#[test_log::test]
fn a_weeks_bucket_reads_as_its_range_within_a_month_or_across_months_and_an_edge_day_as_its_day() {
    let drawn = drawn(
        Window::Last90Days,
        vec![stage("implement", "2026-12-09T10:00:00Z", 1.0)],
    );

    assert_eq!(
        dates(&drawn),
        [
            "Sep 12–13",
            "Sep 14–20",
            "Sep 21–27",
            "Sep 28–Oct 4",
            "Oct 5–11",
            "Oct 12–18",
            "Oct 19–25",
            "Oct 26–Nov 1",
            "Nov 2–8",
            "Nov 9–15",
            "Nov 16–22",
            "Nov 23–29",
            "Nov 30–Dec 6",
            "Dec 7–10",
        ]
    );
}

#[test_log::test]
fn a_date_of_another_year_than_todays_carries_its_year() {
    let drawn = drawn_on(
        day("2027-01-02"),
        Window::Last7Days,
        vec![stage("implement", "2027-01-01T10:00:00Z", 1.0)],
    );
    assert_eq!(
        dates(&drawn),
        [
            "Dec 27, 2026",
            "Dec 28, 2026",
            "Dec 29, 2026",
            "Dec 30, 2026",
            "Dec 31, 2026",
            "Jan 1",
            "Jan 2"
        ]
    );

    let weeks = drawn_on(
        day("2027-01-06"),
        Window::Last90Days,
        vec![stage("implement", "2027-01-05T10:00:00Z", 1.0)],
    );
    assert_eq!(
        dates(&weeks)[11..],
        [
            "Dec 21, 2026–Dec 27, 2026",
            "Dec 28, 2026–Jan 3, 2027",
            "Jan 4–6"
        ]
    );
    assert_eq!(dates(&weeks)[0], "Oct 9, 2026–Oct 11, 2026");
    assert_eq!(dates(&weeks)[3], "Oct 26, 2026–Nov 1, 2026");
}

/// A grid line as its label and how far down the plot it is.
type Grid<'a> = (&'a str, f64);

/// Each grid line of `drawn`.
fn grid(drawn: &Drawn) -> Vec<Grid<'_>> {
    drawn
        .grid
        .iter()
        .map(|tick| (tick.label.as_str(), tick.y))
        .collect()
}

#[test_log::test]
fn the_dollar_scale_runs_in_whole_dollar_steps_to_a_ceiling_at_or_above_the_largest_bucket() {
    let cases: [(&[f64], &[Grid]); 5] = [
        (
            &[3.2],
            &[
                ("$0", 100.0),
                ("$1", 75.0),
                ("$2", 50.0),
                ("$3", 25.0),
                ("$4", 0.0),
            ],
        ),
        (&[0.3], &[("$0", 100.0), ("$1", 0.0)]),
        (&[1.0], &[("$0", 100.0), ("$1", 0.0)]),
        (
            &[30.0, 12.18],
            &[
                ("$0", 100.0),
                ("$20", 2.0 / 3.0 * 100.0),
                ("$40", 1.0 / 3.0 * 100.0),
                ("$60", 0.0),
            ],
        ),
        (
            &[1500.0, 900.0],
            &[
                ("$0", 100.0),
                ("$1,000", 2.0 / 3.0 * 100.0),
                ("$2,000", 1.0 / 3.0 * 100.0),
                ("$3,000", 0.0),
            ],
        ),
    ];

    for (costs, expected) in cases {
        let records = costs
            .iter()
            .map(|&dollars| stage("implement", "2026-12-09T10:00:00Z", dollars))
            .collect();

        let drawn = drawn(Window::Last7Days, records);

        let grid = grid(&drawn);
        assert_eq!(grid.len(), expected.len(), "{costs:?}: {grid:?}");
        for ((label, y), (expected_label, expected_y)) in grid.iter().zip(expected) {
            assert_eq!(label, expected_label, "{costs:?}");
            assert!((y - expected_y).abs() < 1e-9, "{costs:?}: {label} at {y}");
        }
    }
}

#[test_log::test]
fn nothing_in_the_window_with_cost_draws_no_chart() {
    let today = today();
    let cost = cost_by_stage(
        Window::Last7Days,
        today,
        vec![
            stage("implement", "2026-12-09T10:00:00Z", 0.0),
            stage("implement", "2026-11-01T10:00:00Z", 4.0),
        ],
    );

    assert!(matches!(chart(&cost, today), CostChart::Empty));
}

/// Each date tick as its label and the widths it shows at.
fn date_ticks(drawn: &Drawn) -> Vec<(&str, TickShown)> {
    drawn
        .dates
        .iter()
        .map(|tick| (tick.label.as_str(), tick.shown))
        .collect()
}

#[test_log::test]
fn date_ticks_are_thinned_back_from_today_more_on_a_compact_plot_than_on_an_expanded_one() {
    let record = || vec![stage("implement", "2026-12-09T10:00:00Z", 1.0)];

    let week = drawn(Window::Last7Days, record());
    assert_eq!(
        date_ticks(&week),
        [
            ("Dec 4", Always),
            ("Dec 5", Expanded),
            ("Dec 6", Always),
            ("Dec 7", Expanded),
            ("Dec 8", Always),
            ("Dec 9", Expanded),
            ("Dec 10", Always),
        ]
    );

    let month = drawn(Window::Last30Days, record());
    assert_eq!(
        shown_at(&month, Compact),
        ["Nov 12", "Nov 19", "Nov 26", "Dec 3", "Dec 10"]
    );
    assert_eq!(
        shown_at(&month, Expanded),
        [
            "Nov 13", "Nov 16", "Nov 19", "Nov 22", "Nov 25", "Nov 28", "Dec 1", "Dec 4", "Dec 7",
            "Dec 10"
        ]
    );

    let quarter = drawn(Window::Last90Days, record());
    assert_eq!(
        shown_at(&quarter, Compact),
        ["Sep 14", "Oct 12", "Nov 9", "Dec 7"]
    );
    assert_eq!(
        shown_at(&quarter, Expanded),
        [
            "Sep 14", "Sep 28", "Oct 12", "Oct 26", "Nov 9", "Nov 23", "Dec 7"
        ]
    );
}

/// The labels of the date ticks of `drawn` that show at the widths `at`.
fn shown_at(drawn: &Drawn, at: TickShown) -> Vec<&str> {
    date_ticks(drawn)
        .into_iter()
        .filter(|&(_, shown)| shown == at || shown == TickShown::Always)
        .map(|(label, _)| label)
        .collect()
}

/// The total of the popover of the bucket of `day`, and each of its rows
/// as its name, cost and share.
fn rows<'a>(drawn: &'a Drawn, day: &str) -> (&'a str, Vec<(&'a str, &'a str, &'a str)>) {
    let bucket = drawn
        .buckets
        .iter()
        .find(|bucket| bucket.popover.date == day)
        .unwrap();
    (
        bucket.popover.total.as_str(),
        bucket
            .popover
            .rows
            .iter()
            .map(|row| (row.name.as_str(), row.cost.as_str(), row.share.as_str()))
            .collect(),
    )
}

#[test_log::test]
fn a_popover_lists_the_series_with_cost_in_its_bucket_highest_first_then_by_name_with_whole_percent_shares()
 {
    let drawn = drawn(
        Window::Last7Days,
        vec![
            stage("implement", "2026-12-09T10:00:00Z", 4.2),
            stage("review", "2026-12-09T11:00:00Z", 2.0),
            benchmark("2026-12-09T12:00:00Z", 2.0),
            stage("design", "2026-12-09T13:00:00Z", 1.8),
            stage("design", "2026-12-08T13:00:00Z", 7.0),
            stage("triage", "2026-12-08T13:00:00Z", 0.0),
        ],
    );

    assert_eq!(
        rows(&drawn, "Dec 9"),
        (
            "$10.00",
            vec![
                ("implement", "$4.20", "42%"),
                ("Benchmarks", "$2.00", "20%"),
                ("review", "$2.00", "20%"),
                ("design", "$1.80", "18%"),
            ]
        )
    );
    assert_eq!(
        rows(&drawn, "Dec 8"),
        ("$7.00", vec![("design", "$7.00", "100%")])
    );
    assert_eq!(rows(&drawn, "Dec 10"), ("$0.00", vec![]));
}

#[test_log::test]
fn a_share_rounds_to_the_nearest_whole_percent() {
    let drawn = drawn(
        Window::Last7Days,
        vec![
            stage("implement", "2026-12-09T10:00:00Z", 2.0),
            stage("review", "2026-12-09T11:00:00Z", 1.0),
        ],
    );

    assert_eq!(
        rows(&drawn, "Dec 9").1,
        [("implement", "$2.00", "67%"), ("review", "$1.00", "33%")]
    );
}

#[test_log::test]
fn named_series_take_the_palette_in_stack_order_and_other_its_own_colour() {
    let records = [
        ("a", 9.0),
        ("b", 8.0),
        ("c", 7.0),
        ("d", 6.0),
        ("e", 5.0),
        ("f", 4.0),
        ("g", 3.0),
        ("h", 2.0),
        ("i", 1.0),
    ]
    .into_iter()
    .map(|(name, dollars)| stage(name, "2026-12-09T10:00:00Z", dollars))
    .collect();

    let drawn = drawn(Window::Last7Days, records);

    let legend: Vec<(&str, SeriesColor)> = drawn
        .legend
        .iter()
        .map(|entry| (entry.name.as_str(), entry.color))
        .collect();
    assert_eq!(
        legend,
        [
            ("a", SeriesColor::Primary),
            ("b", SeriesColor::Secondary),
            ("c", SeriesColor::Amber),
            ("d", SeriesColor::Rose),
            ("e", SeriesColor::Sky),
            ("f", SeriesColor::Violet),
            ("g", SeriesColor::Emerald),
            ("Other", SeriesColor::Other),
        ]
    );
    let classes: Vec<(&str, &str)> = [SeriesColor::Primary, SeriesColor::Amber, SeriesColor::Other]
        .into_iter()
        .map(|color| (color.text(), color.background()))
        .collect();
    assert_eq!(
        classes,
        [
            ("text-primary", "bg-primary"),
            ("text-amber-500", "bg-amber-500"),
            ("text-base-content/40", "bg-base-content/40"),
        ]
    );
    let bands: Vec<SeriesColor> = drawn.bands.iter().map(|band| band.color).collect();
    assert_eq!(
        bands,
        legend.iter().map(|&(_, color)| color).collect::<Vec<_>>()
    );
    assert_eq!(
        rows(&drawn, "Dec 9").1.last(),
        Some(&("Other", "$3.00", "7%"))
    );
}

#[test_log::test]
fn the_bands_stack_each_series_on_those_under_it_across_the_plot() {
    let drawn = drawn(
        Window::Last7Days,
        vec![
            stage("implement", "2026-12-10T10:00:00Z", 2.0),
            stage("implement", "2026-12-04T10:00:00Z", 1.0),
            stage("design", "2026-12-10T10:00:00Z", 1.0),
        ],
    );

    let paths: Vec<(&str, &str)> = drawn
        .bands
        .iter()
        .map(|band| (band.edge.as_str(), band.area.as_str()))
        .collect();
    assert_eq!(
        paths,
        [
            (
                "M0.00,66.67L16.67,100.00L33.33,100.00L50.00,100.00L66.67,100.00L83.33,100.00L100.00,33.33",
                "M0.00,66.67L16.67,100.00L33.33,100.00L50.00,100.00L66.67,100.00L83.33,100.00L100.00,33.33\
                 L100.00,100.00L83.33,100.00L66.67,100.00L50.00,100.00L33.33,100.00L16.67,100.00L0.00,100.00Z",
            ),
            (
                "M0.00,66.67L16.67,100.00L33.33,100.00L50.00,100.00L66.67,100.00L83.33,100.00L100.00,0.00",
                "M0.00,66.67L16.67,100.00L33.33,100.00L50.00,100.00L66.67,100.00L83.33,100.00L100.00,0.00\
                 L100.00,33.33L83.33,100.00L66.67,100.00L50.00,100.00L33.33,100.00L16.67,100.00L0.00,66.67Z",
            ),
        ]
    );
}

#[test_log::test]
fn each_bucket_picks_the_plot_halfway_to_its_neighbours_and_opens_its_popover_towards_the_middle() {
    let drawn = drawn(
        Window::Last7Days,
        vec![stage("implement", "2026-12-10T10:00:00Z", 2.0)],
    );

    let buckets: Vec<(String, String, String, Side)> = drawn
        .buckets
        .iter()
        .map(|bucket| {
            (
                format!("{:.2}", bucket.left),
                format!("{:.2}", bucket.width),
                format!("{:.2}", bucket.x),
                bucket.side,
            )
        })
        .collect();
    let row = |left: &str, width: &str, x: &str, side| {
        (left.to_string(), width.to_string(), x.to_string(), side)
    };
    assert_eq!(
        buckets,
        [
            row("0.00", "8.33", "0.00", Side::Right),
            row("8.33", "16.67", "16.67", Side::Right),
            row("25.00", "16.67", "33.33", Side::Right),
            row("41.67", "16.67", "50.00", Side::Right),
            row("58.33", "16.67", "66.67", Side::Left),
            row("75.00", "16.67", "83.33", Side::Left),
            row("91.67", "8.33", "100.00", Side::Left),
        ]
    );
}
