use std::num::NonZeroU32;
use std::path::Path;
use std::time::Duration;

use serde_json::json;

use crate::benchmarks::{BenchmarkRunId, BenchmarkRunRecord, BenchmarkRuns, Benchmarks};
use crate::factory::Factory;
use crate::name::Name;
use crate::pipeline::FilesRead;
use crate::runs::RunId;
use crate::task::{self, BenchmarkChoice, Criteria, Target};
use crate::testing::{Answer, REPO, Serving, World, at, runs_in};
use crate::trial::Configuration;
use crate::webhook::Pending;

/// A scorer's result: a pass, and no leak.
pub fn passes() -> Answer {
    json!({
        "outcome": "judged",
        "correctness": {"reasoning": "It triaged the issue.", "verdict": "pass"},
        "leak": {"reasoning": "I read every transcript.", "found": false, "calls": []},
    })
    .into()
}

/// A world whose factory runs `max_trials` trials and scorers at once,
/// its work directory `REPO`'s in the directory given with it, holding the
/// triage benchmark `triage`, 1, of the tasks `export`, 1, and `import`, 2,
/// captured from the triage runs of two issues, recorded through the back
/// door, then closed. Each scorer passes.
pub async fn with_benchmark(max_trials: usize) -> (World, tempfile::TempDir) {
    let work_dir = tempfile::tempdir().unwrap();
    let repo = work_dir.path().join(REPO);
    let world = World::with(|config| {
        config.work_dir.clone_from(&repo);
        config.max_trials = max_trials;
    })
    .await;
    world.harness.on_scorer(|_| Ok(passes()));
    let issues = [("export", "Export fails"), ("import", "Import fails")].map(|(task, title)| {
        let issue = world
            .store
            .open_issue("reporter", title, "It crashes.", &["needs-triage"]);
        (task, issue)
    });
    for (id, (_, issue)) in (1..).zip(issues) {
        world
            .run_recorded(id, issue, "triage", &[issue], &["main"])
            .await;
    }
    let runs = runs_in(&repo).await;
    let benchmarks = Benchmarks::new(runs.database().clone());
    let mut choice = BenchmarkChoice::New {
        name: "triage".parse().unwrap(),
        target: Target::Stage("triage".parse().unwrap()),
    };
    for (id, (task, issue)) in (1..).zip(issues) {
        let run = RunId::new(id).unwrap();
        let name: Name = task.parse().unwrap();
        let capturable = task::capturable(&runs, &benchmarks, &run, &name, &choice)
            .await
            .unwrap_or_else(|e| panic!("capturing {run}: {e}"));
        let criteria = Criteria::parse("It triages the issue.\n").unwrap();
        let kept = task::capture(&*world.store, capturable, &criteria, &benchmarks)
            .await
            .unwrap_or_else(|e| panic!("capturing {run}: {e}"));
        choice = BenchmarkChoice::Existing(kept.benchmark.id);
        world.store.close_issue_as_completed(issue).unwrap();
    }
    (world, work_dir)
}

/// Launches a benchmark run on the benchmark `triage`, 1, of the database in
/// `repo`, under `as-is` and `configurations`, `repetitions` times.
pub async fn launch(
    repo: &Path,
    configurations: Vec<(Name, Configuration)>,
    repetitions: u32,
) -> (BenchmarkRuns, BenchmarkRunId) {
    let benchmark_runs = BenchmarkRuns::new(runs_in(repo).await.database().clone());
    let launched = benchmark_runs
        .launch(
            "1".parse().unwrap(),
            configurations,
            &FilesRead::new([]),
            NonZeroU32::new(repetitions).unwrap(),
            at("2026-11-17T12:00:00Z"),
        )
        .await
        .unwrap_or_else(|e| panic!("launching: {e:#}"));
    (benchmark_runs, launched.id)
}

/// Waits up to a minute for the benchmark run `id` to come to rest as `done`
/// says, and gives it.
#[expect(clippy::disallowed_methods, reason = "waits on the real clock")]
pub async fn rests(
    benchmark_runs: &BenchmarkRuns,
    id: BenchmarkRunId,
    done: impl Fn(&BenchmarkRunRecord) -> bool,
) -> BenchmarkRunRecord {
    let waited = tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let record = benchmark_runs
                .show(id)
                .await
                .unwrap_or_else(|e| panic!("reading benchmark run {id}: {e:#}"))
                .unwrap_or_else(|| panic!("no benchmark run {id}"));
            if done(&record) {
                return record;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    waited
        .await
        .unwrap_or_else(|_| panic!("benchmark run {id} did not come to rest within a minute"))
}

pub fn serve(factory: Box<Factory>) -> Serving {
    Serving::start(factory, Duration::from_hours(1), Pending::default())
}
