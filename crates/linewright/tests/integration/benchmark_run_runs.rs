//! Benchmark runs run under `serve`, through the system: their trials.

use linewright_core::benchmarks::{BenchmarkRunState, NoScore, TrialEnd, TrialState};
use linewright_core::testing::*;
use linewright_shell::testing::benchmark_runs::*;
use linewright_shell::trial::Configuration;

use crate::programs::*;

#[test_log::test(tokio::test)]
async fn serve_ends_every_trial_on_a_pipeline_linewright_cannot_use_with_no_score_and_the_cli_shows_why()
 {
    let (world, work_dir) = with_benchmark(crate::WRAPPER, 2).await;
    let repo = work_dir.path().join(REPO);
    let short = tempfile::tempdir().unwrap();
    std::fs::write(short.path().join("config.yaml"), "model: claude/haiku\n").unwrap();
    let configuration = Configuration::read(short.path()).unwrap();
    let (benchmark_runs, id) =
        launch(&repo, vec![("short".parse().unwrap(), configuration)], 2).await;

    let serving = serve(world.factory);
    let record = rests(&benchmark_runs, &serving, id, |record| {
        matches!(record.state, BenchmarkRunState::Ended { .. })
    })
    .await;
    serving.stop().await;

    assert!(
        record.trials.values().all(|trial| matches!(
            trial,
            TrialState::Ended(TrialEnd::Unscored(NoScore::Refused { why, .. }))
                if why == "Linewright cannot use the trial's pipeline: pipeline.yaml: the file is not there"
        )),
        "{:#?}",
        record.trials
    );
    assert!(!repo.join("benchmark-runs/1/2/2/2/outcome").exists());
    let shown = lw_in(work_dir.path(), &["benchmark-run", "show", "1"]).await;
    assert_eq!(shown.code, Some(0), "{}", shown.stderr);
    for line in [
        "state: ended\n",
        "trials ended: 8 of 8\n",
        "configuration 1 (as-is):\n  pass rate: none\n",
        "configuration 2 (short):\n  pass rate: none\n",
        "trial 2 of import under short (2/2/2): no score. Linewright cannot run the task: \
         Linewright cannot use the trial's pipeline: pipeline.yaml: the file is not there",
    ] {
        assert!(
            shown.stdout.contains(line),
            "{line:?} in:\n{}",
            shown.stdout
        );
    }
}
