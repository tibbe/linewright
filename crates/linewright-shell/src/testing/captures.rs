use std::path::{Path, PathBuf};

use crate::runs::{RunId, Runs};
use crate::task::{self, BenchmarkChoice, CaptureError, Criteria, Target};
use crate::testing::{World, keep_record, runs_in};
use linewright_core::domain::Number;
use linewright_core::name::Name;
use linewright_core::store::Store;
use linewright_db::benchmarks::{BenchmarkId, Benchmarks, KeptTask, MakeError};

pub async fn runs(world: &World) -> Runs {
    runs_in(&world.work_dir).await
}

pub fn tasks(world: &World) -> PathBuf {
    world.work_dir.join("tasks")
}

pub fn id(id: &str) -> RunId {
    id.parse().unwrap()
}

/// The benchmark of implement tasks the tests capture into.
pub const IMPLEMENTS: &str = "implements";

pub async fn benchmarks(world: &World) -> Benchmarks {
    Benchmarks::new(runs(world).await.database().clone())
}

/// The ID of the benchmark `name` of `world` of implement tasks, made if
/// missing, also by another capture at once.
pub async fn made(world: &World, name: &str) -> BenchmarkId {
    let name = benchmark(name);
    let benchmarks = benchmarks(world).await;
    if let Some(found) = benchmarks
        .named(&name)
        .await
        .unwrap_or_else(|e| panic!("finding the benchmark: {e:#}"))
    {
        return found.id;
    }
    let implement = Target::Stage("implement".parse().unwrap());
    match benchmarks.make(&name, &implement).await {
        Ok(made) => made.id,
        Err(MakeError::Taken(_)) => {
            benchmarks
                .named(&name)
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| panic!("finding the benchmark made"))
                .id
        }
        Err(e) => panic!("making the benchmark: {e:#}"),
    }
}

/// Captures run `run` of `world` as the task `named`, with `criteria`, into
/// the benchmark [`IMPLEMENTS`], made if missing.
pub async fn capture(
    world: &World,
    run: &str,
    named: &str,
    criteria: &str,
) -> Result<KeptTask, CaptureError> {
    let implements = made(world, IMPLEMENTS).await;
    capture_into(
        world,
        run,
        named,
        criteria,
        BenchmarkChoice::Existing(implements),
    )
    .await
}

/// Captures run `run` of `world` as the task `named`, with `criteria`, into
/// the benchmark `benchmark`.
pub async fn capture_into(
    world: &World,
    run: &str,
    named: &str,
    criteria: &str,
    benchmark: BenchmarkChoice,
) -> Result<KeptTask, CaptureError> {
    let named: Name = named.parse().unwrap();
    let criteria = Criteria::parse(criteria).unwrap();
    let run = id(run);
    let benchmarks = benchmarks(world).await;
    let capturable =
        task::capturable(&runs(world).await, &benchmarks, &run, &named, &benchmark).await?;
    task::capture(&*world.store, capturable, &criteria, &benchmarks).await
}

/// The ticket "Gadgets", assigned to Linewright as an implement stage left
/// it before its run recorded its input: the ticket,
/// the ID of its implement run, 1, and the branches that run was given,
/// the default branch and the ticket's.
pub async fn gadgets_claimed(world: &World) -> (Number, String, [String; 2]) {
    let ticket = world.store.open_issue(
        "maintainer",
        "Gadgets",
        "Add gadgets.",
        &["ready-for-agent", "linewright:designed"],
    );
    Store::assign(&*world.store, ticket)
        .await
        .unwrap_or_else(|e| panic!("claiming the ticket: {e:#}"));
    (
        ticket,
        "1".to_owned(),
        ["main".into(), world.issue(ticket).branch()],
    )
}

/// An implement run on the ticket "Gadgets", which it claimed, ended with
/// the input it recorded, written through the back door, and its ID.
pub async fn implemented(world: &World) -> String {
    let (ticket, run, [main, branch]) = gadgets_claimed(world).await;
    world
        .run_recorded(1, ticket, "implement", &[ticket], &[&main, &branch])
        .await;
    run
}

pub fn benchmark(name: &str) -> Name {
    name.parse().unwrap()
}

/// Keeps the run 1, of triage on #1 alone, ended done, in the database of
/// `work_dir`.
pub async fn triage_run_kept(work_dir: &Path) {
    let record = super::item_run_record(1, 1, "triage", Some("done"), &serde_json::json!([]));
    keep_record(
        work_dir,
        &serde_json::from_str(&record).unwrap_or_else(|e| panic!("the record: {e}")),
    )
    .await;
}
