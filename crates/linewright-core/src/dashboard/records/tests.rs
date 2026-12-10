use std::num::NonZeroU32;

use super::*;
use crate::testing::{
    KeptBenchmarkRun, at, back_door, keep_benchmark, keep_benchmark_run, keep_task, runs_in, trial,
    work_dir_keeping,
};

fn record(started_at: &str, source: Source, cost: RecordCost) -> CostRecord {
    CostRecord {
        started_at: at(started_at),
        source,
        cost,
    }
}

fn usd(dollars: f64) -> RecordCost {
    RecordCost::Recorded(Usd::new(dollars).unwrap())
}

fn build() -> Source {
    Source::Stage("build".into())
}

/// A done run whose group `build`, started before 2026-12-04, holds an
/// agent stage and a group holding another, beside a wait; then two visits
/// to `review` that ended without a dollar cost. A working run is in its
/// first visit, to `triage`.
const RUNS: [&str; 2] = [
    r#"{
        "id": 1, "started_at": "2026-12-03T22:00:00Z", "ended_at": "2026-12-05T12:00:00Z",
        "item": 7, "sessions": [],
        "stages": [
            {"stage": "triage", "outcome": "done", "cost": {"opus": {"usd": 9.0}},
                "started_at": "2026-12-03T22:00:00Z", "ended_at": "2026-12-03T22:30:00Z"},
            {"stage": "build", "outcome": "done",
                "started_at": "2026-12-03T23:30:00Z", "ended_at": "2026-12-05T09:00:00Z",
                "stages": [
                    {"stage": "implement", "outcome": "done", "cost": {"opus": {"usd": 1.5}},
                        "started_at": "2026-12-04T01:00:00Z",
                        "ended_at": "2026-12-04T01:30:00Z"},
                    {"stage": "checks", "outcome": "done",
                        "started_at": "2026-12-04T02:00:00Z",
                        "ended_at": "2026-12-04T03:00:00Z",
                        "stages": [
                            {"stage": "lint", "outcome": "done",
                                "cost": {"opus": {"usd": 0.2}, "haiku": {"usd": 0.05}},
                                "started_at": "2026-12-04T02:00:00Z",
                                "ended_at": "2026-12-04T03:00:00Z"}
                        ]},
                    {"stage": "merge", "wait": true, "outcome": "done",
                        "started_at": "2026-12-04T03:00:00Z",
                        "ended_at": "2026-12-05T09:00:00Z"}
                ]},
            {"stage": "review", "outcome": "done",
                "started_at": "2026-12-05T10:00:00Z", "ended_at": "2026-12-05T10:30:00Z"},
            {"stage": "review", "outcome": "done",
                "cost": {"opus": {"tokens":
                    {"input": 1, "output": 2, "cache_write": 3, "cache_read": 4}}},
                "started_at": "2026-12-05T11:00:00Z", "ended_at": "2026-12-05T11:30:00Z"}
        ]
    }"#,
    r#"{
        "id": 2, "started_at": "2026-12-06T09:00:00Z", "outcome": "working",
        "item": 8, "sessions": [],
        "stages": [{"stage": "triage", "started_at": "2026-12-06T09:00:00Z"}]
    }"#,
];

/// Keeps a scored trial of a benchmark run launched at 2026-12-09 09:00,
/// whose scorer cost $0.05, with the sessions of its run: one that cost
/// $0.30, one without a cost, and one that started before 2026-12-04.
async fn keep_a_scored_trial(work_dir: &std::path::Path) {
    let benchmark = keep_benchmark(work_dir, "gadgets", "implement").await;
    let task = keep_task(work_dir, "gadgets", "one", 1, "Works.").await;
    keep_benchmark_run(
        work_dir,
        &KeptBenchmarkRun {
            id: 1,
            benchmark,
            launched_at: "2026-12-09T09:00:00Z",
            repetitions: NonZeroU32::new(1).unwrap(),
            tasks: &[task],
            configurations: &[],
        },
    )
    .await;
    trial(
        work_dir,
        1,
        (1, 0, 0),
        "state = 'scored', outcome = 'done', stages = '[]', money = 1.3, seconds = 90, \
         correctness = 'pass', leak = 0, scorer_money = 0.05",
    )
    .await;
    let pool = back_door(work_dir).await;
    for (seq, started_at, money) in [
        (1, "2026-12-09T09:05:00Z", Some(0.3)),
        (2, "2026-12-09T09:20:00Z", None),
        (3, "2026-12-01T09:20:00Z", Some(1.0)),
    ] {
        sqlx::query(
            "INSERT INTO trial_sessions (benchmark_run, repetition, task_seq, configuration_seq,
                 of, seq, started_at, money)
             VALUES (1, 1, 0, 0, 'run', ?, ?, ?)",
        )
        .bind(seq)
        .bind(time_text(at(started_at)))
        .bind(money)
        .execute(&pool)
        .await
        .unwrap();
    }
    pool.close().await;
}

/// Each agent visit that started since the time, by the stage of its
/// outermost visit even where that started before, and each benchmark
/// session; a visit without a dollar cost is missing one once it ended.
#[test_log::test(tokio::test)]
async fn the_records_are_the_agent_visits_by_outermost_stage_and_the_benchmark_sessions() {
    let (_dir, work_dir) = work_dir_keeping(&RUNS, &[]).await;
    let dir = work_dir.resolve();
    keep_a_scored_trial(&dir).await;
    let runs = runs_in(&dir).await;

    let mut records = cost_records(runs.database(), at("2026-12-04T00:00:00Z"))
        .await
        .unwrap();

    records.sort_by_key(|record| record.started_at);
    assert_eq!(
        records,
        [
            record("2026-12-04T01:00:00Z", build(), usd(1.5)),
            record("2026-12-04T02:00:00Z", build(), usd(0.25)),
            record(
                "2026-12-05T10:00:00Z",
                Source::Stage("review".into()),
                RecordCost::Missing
            ),
            record(
                "2026-12-05T11:00:00Z",
                Source::Stage("review".into()),
                RecordCost::Missing
            ),
            record(
                "2026-12-06T09:00:00Z",
                Source::Stage("triage".into()),
                RecordCost::Pending
            ),
            record("2026-12-09T09:00:00Z", Source::Benchmarks, usd(0.05)),
            record("2026-12-09T09:05:00Z", Source::Benchmarks, usd(0.3)),
            record(
                "2026-12-09T09:20:00Z",
                Source::Benchmarks,
                RecordCost::Missing
            ),
        ]
    );
}
