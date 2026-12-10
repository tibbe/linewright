use chrono::NaiveDate;
use serde_json::json;

use super::*;
use crate::testing::at;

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

/// Each bucket as its first and last day.
fn buckets(figures: &CostByStage) -> Vec<(String, String)> {
    figures
        .buckets()
        .iter()
        .map(|bucket| (bucket.first().to_string(), bucket.last().to_string()))
        .collect()
}

/// Each series in stack order as its name and its cost in each bucket.
fn series(figures: &CostByStage) -> Vec<(String, Vec<String>)> {
    figures
        .series()
        .iter()
        .map(|series| {
            (
                series.name().to_string(),
                series.costs().iter().map(Money::to_string).collect(),
            )
        })
        .collect()
}

/// The names of the series in stack order.
fn names(figures: &CostByStage) -> Vec<String> {
    figures
        .series()
        .iter()
        .map(|series| series.name().to_string())
        .collect()
}

fn owned(costs: &[&str]) -> Vec<String> {
    costs.iter().map(ToString::to_string).collect()
}

#[test_log::test]
fn a_window_reads_its_value_and_no_other() {
    assert_eq!(Window::parse("7d"), Some(Window::Last7Days));
    assert_eq!(Window::parse("30d"), Some(Window::Last30Days));
    assert_eq!(Window::parse("90d"), Some(Window::Last90Days));
    for refused in ["", "7", "14d", "7D", " 7d", "all"] {
        assert_eq!(Window::parse(refused), None, "{refused:?}");
    }
    assert_eq!(Window::default(), Window::Last7Days);
    assert_eq!(
        [Window::Last7Days, Window::Last30Days, Window::Last90Days].map(Window::value),
        ["7d", "30d", "90d"]
    );
    assert_eq!(
        [Window::Last7Days, Window::Last30Days, Window::Last90Days].map(Window::label),
        ["Last 7 days", "Last 30 days", "Last 90 days"]
    );
}

#[test_log::test]
fn a_window_serializes_as_its_value() {
    assert_eq!(json!(Window::Last30Days), json!("30d"));
    assert_eq!(
        serde_json::from_value::<Window>(json!("90d")).unwrap(),
        Window::Last90Days
    );
    assert!(serde_json::from_value::<Window>(json!("14d")).is_err());
}

#[test_log::test]
fn a_window_ends_with_today_inclusive() {
    assert_eq!(Window::Last7Days.first_day(today()), day("2026-12-04"));
    assert_eq!(Window::Last30Days.first_day(today()), day("2026-11-11"));
    assert_eq!(Window::Last90Days.first_day(today()), day("2026-09-12"));
}

#[test_log::test]
fn the_last_7_days_have_a_bucket_for_each_utc_day() {
    let figures = cost_by_stage(Window::Last7Days, today(), []);

    assert_eq!(
        buckets(&figures),
        [
            "2026-12-04",
            "2026-12-05",
            "2026-12-06",
            "2026-12-07",
            "2026-12-08",
            "2026-12-09",
            "2026-12-10"
        ]
        .map(|day| (day.to_string(), day.to_string()))
    );
}

#[test_log::test]
fn the_last_30_days_have_a_bucket_for_each_utc_day() {
    let figures = cost_by_stage(Window::Last30Days, today(), []);

    let buckets = buckets(&figures);
    assert_eq!(buckets.len(), 30);
    assert_eq!(buckets[0], ("2026-11-11".into(), "2026-11-11".into()));
    assert_eq!(buckets[20], ("2026-12-01".into(), "2026-12-01".into()));
    assert_eq!(buckets[29], ("2026-12-10".into(), "2026-12-10".into()));
}

/// From Saturday 2026-09-12 to Thursday 2026-12-10: the first week is clipped
/// to its weekend and the last to Monday to Thursday.
#[test_log::test]
fn the_last_90_days_have_a_bucket_for_each_iso_week_clipped_to_the_window() {
    let figures = cost_by_stage(Window::Last90Days, today(), []);

    assert_eq!(
        buckets(&figures),
        [
            ("2026-09-12", "2026-09-13"),
            ("2026-09-14", "2026-09-20"),
            ("2026-09-21", "2026-09-27"),
            ("2026-09-28", "2026-10-04"),
            ("2026-10-05", "2026-10-11"),
            ("2026-10-12", "2026-10-18"),
            ("2026-10-19", "2026-10-25"),
            ("2026-10-26", "2026-11-01"),
            ("2026-11-02", "2026-11-08"),
            ("2026-11-09", "2026-11-15"),
            ("2026-11-16", "2026-11-22"),
            ("2026-11-23", "2026-11-29"),
            ("2026-11-30", "2026-12-06"),
            ("2026-12-07", "2026-12-10"),
        ]
        .map(|(first, last)| (first.to_string(), last.to_string()))
    );
}

/// The first and last buckets of the last 90 days, from the first day and
/// today given.
fn edge_buckets(today: &str) -> [(String, String); 2] {
    let all = buckets(&cost_by_stage(Window::Last90Days, day(today), []));
    [all[0].clone(), all[all.len() - 1].clone()]
}

/// An edge week of the last 90 days can be clipped to one day, or be whole.
#[test_log::test]
fn an_edge_week_of_the_last_90_days_can_be_one_day_or_whole() {
    let pair = |first: &str, last: &str| (first.to_string(), last.to_string());

    assert_eq!(
        edge_buckets("2026-12-11"),
        [
            pair("2026-09-13", "2026-09-13"),
            pair("2026-12-07", "2026-12-11")
        ]
    );
    assert_eq!(
        edge_buckets("2026-12-12"),
        [
            pair("2026-09-14", "2026-09-20"),
            pair("2026-12-07", "2026-12-12")
        ]
    );
    assert_eq!(
        edge_buckets("2026-12-13"),
        [
            pair("2026-09-15", "2026-09-20"),
            pair("2026-12-07", "2026-12-13")
        ]
    );
    assert_eq!(
        edge_buckets("2026-12-14"),
        [
            pair("2026-09-16", "2026-09-20"),
            pair("2026-12-14", "2026-12-14")
        ]
    );
}

/// A record falls in the bucket of the UTC day it started, whatever its
/// time of day, and a record before the window's first day or after today
/// counts nowhere.
#[test_log::test]
fn each_record_falls_in_the_bucket_of_the_utc_day_it_started() {
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        [
            stage("implement", "2026-12-04T00:00:00Z", 1.0),
            stage("implement", "2026-12-06T23:59:59.999Z", 2.0),
            stage("implement", "2026-12-07T00:00:00Z", 4.0),
            stage("implement", "2026-12-10T23:59:59Z", 8.0),
            stage("implement", "2026-12-03T23:59:59.999Z", 16.0),
            stage("implement", "2026-12-11T00:00:00Z", 32.0),
        ],
    );

    assert_eq!(
        series(&figures),
        [(
            "implement".to_string(),
            owned(&[
                "$1.00", "$0.00", "$2.00", "$4.00", "$0.00", "$0.00", "$8.00"
            ])
        )]
    );
    assert_eq!(figures.total().to_string(), "$15.00");
}

#[test_log::test]
fn each_record_of_the_last_90_days_falls_in_its_week() {
    let figures = cost_by_stage(
        Window::Last90Days,
        today(),
        [
            stage("review", "2026-09-11T23:00:00Z", 100.0),
            stage("review", "2026-09-12T01:00:00Z", 1.0),
            stage("review", "2026-09-13T23:00:00Z", 2.0),
            stage("review", "2026-09-14T00:00:00Z", 4.0),
            stage("review", "2026-12-06T12:00:00Z", 8.0),
            stage("review", "2026-12-07T12:00:00Z", 16.0),
            stage("review", "2026-12-10T12:00:00Z", 32.0),
        ],
    );

    let mut costs = vec!["$0.00"; 14];
    costs[0] = "$3.00";
    costs[1] = "$4.00";
    costs[12] = "$8.00";
    costs[13] = "$48.00";
    assert_eq!(series(&figures), [("review".to_string(), owned(&costs))]);
    assert_eq!(figures.total().to_string(), "$63.00");
}

#[test_log::test]
fn benchmark_sessions_are_their_own_series() {
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        [
            stage("implement", "2026-12-09T10:00:00Z", 1.0),
            benchmark("2026-12-09T11:00:00Z", 2.5),
            benchmark("2026-12-10T11:00:00Z", 0.5),
        ],
    );

    assert_eq!(
        series(&figures),
        [
            (
                "Benchmarks".to_string(),
                owned(&[
                    "$0.00", "$0.00", "$0.00", "$0.00", "$0.00", "$2.50", "$0.50"
                ])
            ),
            (
                "implement".to_string(),
                owned(&[
                    "$0.00", "$0.00", "$0.00", "$0.00", "$0.00", "$1.00", "$0.00"
                ])
            ),
        ]
    );
}

/// An ended record without a cost counts as without one, an in-flight one
/// does not, and neither adds to a bucket or makes its series show.
#[test_log::test]
fn ended_records_without_a_cost_are_counted_and_in_flight_ones_are_not() {
    let without = |source: Source, started_at: &str, cost: RecordCost| CostRecord {
        started_at: at(started_at),
        source,
        cost,
    };
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        [
            stage("implement", "2026-12-09T10:00:00Z", 1.25),
            without(
                Source::Stage("implement".into()),
                "2026-12-09T11:00:00Z",
                RecordCost::Missing,
            ),
            without(
                Source::Stage("review".into()),
                "2026-12-10T11:00:00Z",
                RecordCost::Missing,
            ),
            without(
                Source::Benchmarks,
                "2026-12-08T11:00:00Z",
                RecordCost::Missing,
            ),
            without(
                Source::Stage("triage".into()),
                "2026-12-10T12:00:00Z",
                RecordCost::Pending,
            ),
            without(
                Source::Stage("review".into()),
                "2026-12-01T11:00:00Z",
                RecordCost::Missing,
            ),
        ],
    );

    assert_eq!(figures.without_cost(), 3);
    assert_eq!(
        series(&figures),
        [(
            "implement".to_string(),
            owned(&[
                "$0.00", "$0.00", "$0.00", "$0.00", "$0.00", "$1.25", "$0.00"
            ])
        )]
    );
    assert_eq!(figures.total().to_string(), "$1.25");
}

#[test_log::test]
fn a_series_whose_cost_in_the_window_is_zero_is_left_out() {
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        [
            stage("implement", "2026-12-09T10:00:00Z", 1.0),
            stage("triage", "2026-12-09T10:00:00Z", 0.0),
            benchmark("2026-12-09T10:00:00Z", 0.0),
            stage("review", "2026-12-01T10:00:00Z", 5.0),
        ],
    );

    assert_eq!(names(&figures), ["implement"]);
}

#[test_log::test]
fn with_nothing_costing_the_window_has_no_series_and_zero_buckets_remain() {
    let figures = cost_by_stage(
        Window::Last30Days,
        today(),
        [CostRecord {
            started_at: at("2026-12-09T10:00:00Z"),
            source: Source::Stage("implement".into()),
            cost: RecordCost::Missing,
        }],
    );

    assert_eq!(figures.series(), []);
    assert_eq!(figures.buckets().len(), 30);
    assert_eq!(figures.total().to_string(), "$0.00");
    assert_eq!(figures.without_cost(), 1);
    assert_eq!(figures.window(), Window::Last30Days);
}

/// Stack order from bottom to top runs from the highest total to the lowest,
/// ties alphabetically.
#[test_log::test]
fn series_stack_from_the_highest_total_to_the_lowest() {
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        [
            stage("triage", "2026-12-09T10:00:00Z", 1.0),
            stage("implement", "2026-12-08T10:00:00Z", 3.0),
            stage("implement", "2026-12-09T10:00:00Z", 2.0),
            stage("review", "2026-12-09T10:00:00Z", 2.0),
            stage("plan", "2026-12-10T10:00:00Z", 2.0),
            benchmark("2026-12-10T10:00:00Z", 4.0),
        ],
    );

    assert_eq!(
        names(&figures),
        ["implement", "Benchmarks", "plan", "review", "triage"]
    );
}

#[test_log::test]
fn benchmarks_tied_with_a_stage_sorts_alphabetically_by_name() {
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        [
            stage("implement", "2026-12-09T10:00:00Z", 2.0),
            stage("apply", "2026-12-09T10:00:00Z", 2.0),
            stage("deploy", "2026-12-09T10:00:00Z", 2.0),
            benchmark("2026-12-10T10:00:00Z", 2.0),
        ],
    );

    assert_eq!(
        names(&figures),
        ["apply", "Benchmarks", "deploy", "implement"]
    );
}

#[test_log::test]
fn seven_stages_with_cost_all_show_without_other() {
    let stages = ["a", "b", "c", "d", "e", "f", "g"];
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        stages.map(|name| stage(name, "2026-12-09T10:00:00Z", 1.0)),
    );

    assert_eq!(names(&figures), stages);
}

/// Of nine stages, the seven with the most cost show, ties alphabetically,
/// and the other two combine into Other, on top.
#[test_log::test]
fn past_seven_stages_the_ones_with_least_cost_combine_into_other() {
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        [
            stage("a", "2026-12-09T10:00:00Z", 1.0),
            stage("b", "2026-12-09T10:00:00Z", 9.0),
            stage("c", "2026-12-09T10:00:00Z", 8.0),
            stage("d", "2026-12-09T10:00:00Z", 7.0),
            stage("e", "2026-12-09T10:00:00Z", 6.0),
            stage("f", "2026-12-09T10:00:00Z", 5.0),
            stage("g", "2026-12-09T10:00:00Z", 4.0),
            stage("h", "2026-12-10T10:00:00Z", 1.0),
            stage("i", "2026-12-08T10:00:00Z", 1.5),
        ],
    );

    assert_eq!(
        names(&figures),
        ["b", "c", "d", "e", "f", "g", "i", "Other"]
    );
    assert_eq!(
        series(&figures).last().unwrap().1,
        owned(&[
            "$0.00", "$0.00", "$0.00", "$0.00", "$0.00", "$1.00", "$1.00"
        ])
    );
    assert_eq!(figures.total().to_string(), "$42.50");
}

/// Benchmarks keeps a named slot even with the least cost, so six stages show
/// beside it.
#[test_log::test]
fn benchmarks_keeps_a_named_slot_past_seven_series() {
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        [
            stage("a", "2026-12-09T10:00:00Z", 9.0),
            stage("b", "2026-12-09T10:00:00Z", 8.0),
            stage("c", "2026-12-09T10:00:00Z", 7.0),
            stage("d", "2026-12-09T10:00:00Z", 6.0),
            stage("e", "2026-12-09T10:00:00Z", 5.0),
            stage("f", "2026-12-09T10:00:00Z", 4.0),
            stage("g", "2026-12-09T10:00:00Z", 3.0),
            benchmark("2026-12-09T10:00:00Z", 0.01),
        ],
    );

    assert_eq!(
        names(&figures),
        ["a", "b", "c", "d", "e", "f", "Benchmarks", "Other"]
    );
    assert_eq!(
        series(&figures).last().unwrap().1,
        owned(&[
            "$0.00", "$0.00", "$0.00", "$0.00", "$0.00", "$3.00", "$0.00"
        ])
    );
}

/// Six stages and Benchmarks fill the seven slots with no Other.
#[test_log::test]
fn six_stages_and_benchmarks_show_without_other() {
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        ["a", "b", "c", "d", "e", "f"]
            .map(|name| stage(name, "2026-12-09T10:00:00Z", 1.0))
            .into_iter()
            .chain([benchmark("2026-12-09T10:00:00Z", 1.0)]),
    );

    assert_eq!(
        names(&figures),
        ["a", "b", "Benchmarks", "c", "d", "e", "f"]
    );
}

/// Each cost is kept to the micro-dollar and the total is the exact sum of
/// them, rounded to the cent only to show it: three costs of $0.004 are
/// $0.012, which shows as $0.01, not three times $0.00.
#[test_log::test]
fn the_total_is_the_exact_sum_rounded_to_the_cent_once() {
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        [
            stage("implement", "2026-12-09T10:00:00Z", 0.004),
            stage("review", "2026-12-09T10:00:00Z", 0.004),
            benchmark("2026-12-10T10:00:00Z", 0.004),
            stage("triage", "2026-12-10T10:00:00Z", 0.1),
            stage("triage", "2026-12-10T11:00:00Z", 0.2),
        ],
    );

    assert_eq!(json!(figures.total()), json!(0.312));
    assert_eq!(figures.total().to_string(), "$0.31");
}

#[test_log::test]
fn money_shows_in_dollars_to_the_nearest_cent() {
    let shown = |dollars: f64| Money::from(Usd::new(dollars).unwrap()).to_string();

    assert_eq!(shown(42.18), "$42.18");
    assert_eq!(shown(0.0), "$0.00");
    assert_eq!(shown(0.004_999), "$0.00");
    assert_eq!(shown(0.005), "$0.01");
    assert_eq!(shown(1234.5), "$1234.50");
    assert_eq!(shown(9.999), "$10.00");
}

/// Money is rounded once, to the nearest micro-dollar.
#[test_log::test]
fn money_keeps_whole_micro_dollars() {
    let money = |dollars: f64| Money::from(Usd::new(dollars).unwrap());

    assert_eq!(money(0.000_000_4), money(0.0));
    assert_eq!(money(0.000_000_6), money(0.000_001));
    assert_eq!(json!(money(1.234_567_89)), json!(1.234_568));
}

#[test_log::test]
fn the_figures_serialize_with_money_in_dollars() {
    let figures = cost_by_stage(
        Window::Last7Days,
        today(),
        [
            stage("implement", "2026-12-09T10:00:00Z", 1.5),
            benchmark("2026-12-10T10:00:00Z", 0.25),
            CostRecord {
                started_at: at("2026-12-10T10:00:00Z"),
                source: Source::Benchmarks,
                cost: RecordCost::Missing,
            },
        ],
    );

    let zeros_then =
        |yesterday: f64, today: f64| json!([0.0, 0.0, 0.0, 0.0, 0.0, yesterday, today]);
    assert_eq!(
        json!(figures),
        json!({
            "window": "7d",
            "total": 1.75,
            "without_cost": 1,
            "buckets": [
                { "first": "2026-12-04", "last": "2026-12-04" },
                { "first": "2026-12-05", "last": "2026-12-05" },
                { "first": "2026-12-06", "last": "2026-12-06" },
                { "first": "2026-12-07", "last": "2026-12-07" },
                { "first": "2026-12-08", "last": "2026-12-08" },
                { "first": "2026-12-09", "last": "2026-12-09" },
                { "first": "2026-12-10", "last": "2026-12-10" },
            ],
            "series": [
                { "name": "implement", "costs": zeros_then(1.5, 0.0) },
                { "name": "Benchmarks", "costs": zeros_then(0.0, 0.25) },
            ],
        })
    );
}
