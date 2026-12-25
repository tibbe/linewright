//! Benchmark runs run under `serve`, through the system: a task that
//! Linewright cannot run ends its trial without a score.

use linewright_core::benchmarks::{BenchmarkRunState, NoScore, TrialEnd, TrialState};
use linewright_core::testing::*;
use linewright_db::testing::*;
use linewright_shell::testing::benchmark_runs::*;

/// A benchmark run kept with no files of the repository's, as an earlier
/// release left one launched before `serve`'s first poll, keeps them as its
/// first trial starts, and its trials run on them.
#[test_log::test(tokio::test)]
async fn a_benchmark_run_kept_with_no_files_keeps_the_repositorys_files_as_its_trials_start() {
    let (world, work_dir) = with_benchmark(crate::WRAPPER, 1).await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[(".linewright/pipeline.yaml", "on: [\n")],
            "Add a pipeline",
        )
        .await
        .unwrap();
    let repo = work_dir.path().join(REPO);
    let benchmark_runs =
        linewright_db::benchmarks::BenchmarkRuns::new(runs_in(&repo).await.database().clone());
    let id = linewright_shell::benchmarks::launch(
        &benchmark_runs,
        "1".parse().unwrap(),
        vec![],
        &linewright_core::pipeline::FilesRead::new([]),
        std::num::NonZeroU32::MIN,
        at("2026-11-17T12:00:00Z"),
    )
    .await
    .unwrap()
    .id;
    std::fs::remove_dir_all(benchmark_runs.dir(id).join(".kept/pipeline")).unwrap();
    assert!(
        linewright_shell::benchmarks::pipeline(&benchmark_runs, id)
            .unwrap()
            .is_none()
    );

    let serving = serve(world.factory);
    let record = rests(&benchmark_runs, &serving, id, |record| {
        matches!(record.state, BenchmarkRunState::Ended { .. })
    })
    .await;
    serving.stop().await;

    let kept = linewright_shell::benchmarks::pipeline(&benchmark_runs, id)
        .unwrap()
        .unwrap();
    assert_eq!(kept.get("pipeline.yaml"), Some(&b"on: [\n"[..]));
    for trial in record.trials.values() {
        let TrialState::Ended(TrialEnd::Unscored(NoScore::Refused { why, .. })) = trial else {
            panic!("expected a refused trial, got {trial:?}");
        };
        assert!(
            why.starts_with("Linewright cannot use the trial's pipeline: pipeline.yaml: "),
            "{why}"
        );
    }
}
