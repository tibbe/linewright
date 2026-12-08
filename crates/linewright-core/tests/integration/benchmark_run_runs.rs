//! Benchmark runs run under `serve`, through the system: a task that
//! Linewright cannot run ends its trial without a score.

use linewright_core::benchmarks::{BenchmarkRunState, NoScore, TrialEnd, TrialState};
use linewright_core::testing::benchmark_runs::*;
use linewright_core::testing::*;

/// A benchmark run launched while the repository has no pipeline ends with
/// each trial refused: no score, with the reason.
#[test_log::test(tokio::test)]
async fn a_trial_on_a_pipeline_linewright_cannot_use_ends_refused() {
    let (world, work_dir) = with_benchmark(1).await;
    let repo = work_dir.path().join(REPO);
    let (benchmark_runs, id) = launch(&repo, vec![], 1).await;

    let serving = serve(world.factory);
    let record = rests(&benchmark_runs, &serving, id, |record| {
        matches!(record.state, BenchmarkRunState::Ended { .. })
    })
    .await;
    serving.stop().await;

    assert_eq!(record.trials.len(), 2, "{:#?}", record.trials);
    for trial in record.trials.values() {
        let TrialState::Ended(TrialEnd::Unscored(no_score @ NoScore::Refused { .. })) = trial
        else {
            panic!("expected a refused trial, got {trial:?}");
        };
        assert_eq!(
            no_score.reason(),
            "No score. Linewright cannot run the task: Linewright cannot use the trial's \
             pipeline: pipeline.yaml: the file is not there"
        );
    }
    assert_eq!(world.harness.scorer_prompts().len(), 0);
}

/// A benchmark run kept with no files of the repository's, as an earlier
/// release left one launched before `serve`'s first poll, keeps them as its
/// first trial starts, and its trials run on them.
#[test_log::test(tokio::test)]
async fn a_benchmark_run_kept_with_no_files_keeps_the_repositorys_files_as_its_trials_start() {
    let (world, work_dir) = with_benchmark(1).await;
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
        linewright_core::benchmarks::BenchmarkRuns::new(runs_in(&repo).await.database().clone());
    let id = benchmark_runs
        .launch(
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
    assert!(benchmark_runs.pipeline(id).unwrap().is_none());

    let serving = serve(world.factory);
    let record = rests(&benchmark_runs, &serving, id, |record| {
        matches!(record.state, BenchmarkRunState::Ended { .. })
    })
    .await;
    serving.stop().await;

    let kept = benchmark_runs.pipeline(id).unwrap().unwrap();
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
