use std::num::NonZeroU32;
use std::path::Path;
use std::time::Duration;

use serde_json::json;

use super::{Serving, World, Wrapper, runs_in};
use crate::factory::Factory;
use crate::runs::RunId;
use crate::task::{self, BenchmarkChoice, Criteria, Target};
use crate::trial::Configuration;
use crate::webhook::Pending;
use linewright_core::name::Name;
use linewright_core::pipeline::FilesRead;
use linewright_core::testing::{Answer, REPO, at};
use linewright_db::benchmarks::{BenchmarkRunId, BenchmarkRunRecord, BenchmarkRuns, Benchmarks};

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
/// door, then closed. Each scorer passes. Its bash commands run inside
/// `wrapper`.
pub async fn with_benchmark(wrapper: Wrapper, max_trials: usize) -> (World, tempfile::TempDir) {
    let work_dir = tempfile::tempdir().unwrap();
    let repo = work_dir.path().join(REPO);
    let world = World::with(wrapper, |config| {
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
    let launched = crate::benchmarks::launch(
        &benchmark_runs,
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

/// Waits for the benchmark run `id` to come to rest as `done` says, looking
/// again each time `serving` publishes what it served, and gives it.
pub async fn rests(
    benchmark_runs: &BenchmarkRuns,
    serving: &Serving,
    id: BenchmarkRunId,
    done: impl Fn(&BenchmarkRunRecord) -> bool,
) -> BenchmarkRunRecord {
    let mut served = serving.served.clone();
    loop {
        served.borrow_and_update();
        let record = benchmark_runs
            .show(id)
            .await
            .unwrap_or_else(|e| panic!("reading benchmark run {id}: {e:#}"))
            .unwrap_or_else(|| panic!("no benchmark run {id}"));
        if done(&record) {
            return record;
        }
        served.changed().await.expect("serve goes on");
    }
}

pub fn serve(factory: Box<Factory>) -> Serving {
    Serving::start(factory, Duration::from_hours(1), Pending::default())
}
