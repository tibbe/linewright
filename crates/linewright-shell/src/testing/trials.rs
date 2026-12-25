use std::path::{Path, PathBuf};

use super::records::runs_in;
use super::world::{World, Wrapper};
use crate::task::{self, BenchmarkChoice, Criteria, Target, Task};
use linewright_core::domain::Number;
use linewright_core::name::Name;
use linewright_core::testing::copy_dir;
use linewright_db::benchmarks::Benchmarks;

/// A triage run on an issue, recorded in `world` through the back door,
/// captured as a task: the issue and the task's directory.
pub async fn triage_task(world: &mut World) -> (Number, PathBuf) {
    let issue =
        world
            .store
            .open_issue("reporter", "Export fails", "It crashes.", &["needs-triage"]);
    world
        .run_recorded(1, issue, "triage", &[issue], &["main"])
        .await;
    let task = task(world, "1").await;
    (issue, task)
}

/// The run `run` of `world`, captured as a task: the task's directory.
pub async fn task(world: &World, run: &str) -> PathBuf {
    let work = world.dir.path().join("work");
    let id = run.parse().unwrap_or_else(|e| panic!("the run {run}: {e}"));
    let runs = runs_in(&work).await;
    let benchmarks = Benchmarks::new(runs.database().clone());
    let name = Name::parse(run).unwrap_or_else(|e| panic!("naming {run}: {e}"));
    let benchmark = BenchmarkChoice::New {
        name: name.clone(),
        target: Target::Stage("triage".parse().unwrap()),
    };
    let capturable = task::capturable(&runs, &benchmarks, &id, &name, &benchmark)
        .await
        .unwrap_or_else(|e| panic!("capturing {run}: {e}"));
    let criteria =
        Criteria::parse("It triages the issue.\n").unwrap_or_else(|| panic!("blank criteria"));
    task::capture(&*world.store, capturable, &criteria, &benchmarks)
        .await
        .unwrap_or_else(|e| panic!("capturing {run}: {e}"))
        .dir
}

/// A triage task of a new world, kept in `under/case`, and the output of a
/// trial of it whose run ended `outcome`, written in `under/out` as a
/// trial leaves it: the ID of the task's run and the outcome. The world
/// runs its bash commands inside `wrapper`.
pub async fn triage_output(wrapper: Wrapper, under: &Path, outcome: &str) -> (PathBuf, PathBuf) {
    let mut world = World::new(wrapper).await;
    let (_, captured) = triage_task(&mut world).await;
    let task = under.join("case");
    copy_dir(&captured, &task);
    let run = Task::open(&task)
        .await
        .unwrap_or_else(|e| panic!("opening the case: {e}"))
        .run()
        .to_string();
    let out = under.join("out");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("task"), format!("{run}\n")).unwrap();
    std::fs::write(out.join("outcome"), format!("{outcome}\n")).unwrap();
    (task, out)
}
