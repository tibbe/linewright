//! Benchmark runs run under `serve`, through the system: no task holds an
//! event yet, so Linewright refuses each.

use linewright_core::benchmarks::{BenchmarkRunState, NoScore, TrialEnd, TrialState};
use linewright_core::testing::benchmark_runs::*;
use linewright_core::testing::*;

/// A benchmark run of the tasks an earlier release captured ends with each
/// trial refused, as no task holds an event: no score, with the reason.
#[test_log::test(tokio::test)]
async fn a_trial_of_an_earlier_task_ends_refused_as_it_has_no_event() {
    let (world, work_dir) = with_benchmark(1).await;
    let repo = work_dir.path().join(REPO);
    let (benchmark_runs, id) = launch(&repo, vec![], 1).await;

    let serving = serve(world.factory);
    let record = rests(&benchmark_runs, id, |record| {
        matches!(record.state, BenchmarkRunState::Ended { at: Some(_) })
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
            "No score. Linewright cannot run the task: it has no event"
        );
    }
    assert_eq!(world.harness.scorer_prompts().len(), 0);
}
