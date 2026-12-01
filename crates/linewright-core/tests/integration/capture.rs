use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use linewright_core::domain::Number;
use linewright_core::git::{self, CommitId};
use linewright_core::name::Name;
use linewright_core::store::{API_VERSION, Store};
use linewright_core::task::{
    self, BenchmarkChoice, CaptureError, Criteria, Refusal, Target, TaskPart,
};
use linewright_core::testing::captures::*;
use linewright_core::testing::*;
use rstest::rstest;
use serde_json::{Value, json};

const SECRET: &str = "s3cr3t-of-the-maintainer";

/// The target of the benchmark [`IMPLEMENTS`]: the stage `implement`.
fn implement() -> Target {
    Target::Stage("implement".parse().unwrap())
}

/// A new benchmark `name` of `target`.
fn new_benchmark(name: &str, target: Target) -> BenchmarkChoice {
    BenchmarkChoice::New {
        name: benchmark(name),
        target,
    }
}

/// The lines `git` writes with `args` in the repository at `dir`, failing
/// the test when it fails.
async fn git_lines(dir: &Path, args: &[&str]) -> Vec<String> {
    git::git(dir, args)
        .await
        .unwrap_or_else(|e| panic!("git {args:?}: {e:#}"))
        .lines()
        .map(str::to_string)
        .collect()
}

/// The head of `branch` in `world`'s store.
async fn head(world: &World, branch: &str) -> CommitId {
    let rev = format!("refs/heads/{branch}");
    let lines = git_lines(&world.store.repository(), &["rev-parse", &rev]).await;
    CommitId::from(lines[0].as_str())
}

/// The names of the entries in `dir`, none when it does not exist.
fn entries(dir: &Path) -> BTreeSet<String> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeSet::new(),
        Err(e) => panic!("reading {}: {e}", dir.display()),
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&read(path)).unwrap()
}

/// Leaves the store's repository holding one commit, made afresh on
/// `main`, and no other.
async fn forget_every_commit(world: &World) {
    let repository = world.store.repository();
    let git = async |args: &[&str]| git_lines(&repository, args).await;
    for name in git(&["for-each-ref", "--format=%(refname)"]).await {
        git(&["update-ref", "-d", &name]).await;
    }
    let empty_tree = git(&["mktree"]).await;
    let fresh = git(&[
        "-c",
        "user.name=Maintainer",
        "-c",
        "user.email=maintainer@example.com",
        "commit-tree",
        "-m",
        "Afresh",
        &empty_tree[0],
    ])
    .await;
    git(&["update-ref", "refs/heads/main", &fresh[0]]).await;
    git(&["reflog", "expire", "--expire=now", "--all"]).await;
    git(&["gc", "--quiet", "--prune=now"]).await;
}

/// The ticket "Gadgets", ready for an agent and designed.
fn open_designed_gadgets(world: &World) -> Number {
    world.store.open_issue(
        "maintainer",
        "Gadgets",
        "Add gadgets.",
        &["ready-for-agent", "linewright:designed"],
    )
}

/// A ticket whose branch holds earlier work, ready for an implement run that
/// records the head of the default branch and of the ticket's branch: the
/// ticket, that run's ID and those heads.
async fn ready_on_a_branch(world: &World) -> (Number, String, BTreeMap<String, CommitId>) {
    let ticket = open_designed_gadgets(world);
    let branch = world.issue(ticket).branch();
    world
        .store
        .commit(
            LINEWRIGHT,
            &branch,
            &[("src/partial.txt", "half\n")],
            "Start",
        )
        .await
        .unwrap();
    let heads = BTreeMap::from([
        ("main".to_string(), head(world, "main").await),
        (branch.clone(), head(world, &branch).await),
    ]);
    (ticket, "1".to_owned(), heads)
}

/// The implement run [`ready_on_a_branch`] readies, written through the back
/// door with the input it recorded: the ticket and the run's ID.
async fn implemented_on_a_branch(world: &World) -> (Number, String) {
    let (ticket, run, heads) = ready_on_a_branch(world).await;
    Store::assign(&*world.store, ticket).await.unwrap();
    let branches: Vec<&str> = heads.keys().map(String::as_str).collect();
    world
        .run_recorded(1, ticket, "implement", &[ticket], &branches)
        .await;
    (ticket, run)
}

#[test_log::test(tokio::test)]
async fn an_implement_run_is_captured_with_its_items_its_heads_and_its_criteria() {
    let world = World::new().await;
    let (ticket, run, heads) = ready_on_a_branch(&world).await;
    Store::assign(&*world.store, ticket).await.unwrap();
    let branches: Vec<&str> = heads.keys().map(String::as_str).collect();
    world
        .run_recorded(1, ticket, "implement", &[ticket], &branches)
        .await;
    let started_at = runs(&world)
        .await
        .read_run(id(&run))
        .await
        .unwrap()
        .started_at;

    let kept = capture(&world, &run, "gadgets-1", "A good result adds gadgets.\n")
        .await
        .unwrap();

    let dir = kept.dir;
    assert_eq!(
        (kept.id.to_string(), &dir),
        ("1".to_string(), &tasks(&world).join("1"))
    );
    assert_eq!(
        entries(&dir),
        BTreeSet::from(
            [
                "task.json",
                "items.json",
                "event.json",
                "properties.json",
                "repository.git",
                "criteria.md"
            ]
            .map(String::from)
        )
    );
    assert_eq!(
        read_json(&dir.join("task.json")),
        json!({
            "target": { "stage": "implement" },
            "item": ticket.0,
            "start": started_at,
            "run": 1,
            "api_version": API_VERSION,
        })
    );
    let items = read_json(&dir.join("items.json"));
    let [item] = items.as_array().unwrap().as_slice() else {
        panic!("not the ticket alone: {items:#}");
    };
    assert_eq!(item["number"], ticket.0);
    assert_eq!(
        item["resources"][format!("issues/{}", ticket.0)]["title"],
        world.issue(ticket).title
    );
    let input = runs(&world)
        .await
        .read_input(id(&run))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        read_json(&dir.join("properties.json")),
        serde_json::to_value(input.properties.unwrap()).unwrap()
    );
    assert_eq!(
        read_json(&dir.join("properties.json"))["resources"]["account"]["login"],
        LINEWRIGHT
    );
    assert_eq!(
        read(&dir.join("criteria.md")),
        "A good result adds gadgets.\n"
    );
    let refs = git_lines(
        &dir.join("repository.git"),
        &["for-each-ref", "--format=%(refname) %(objectname)"],
    )
    .await;
    assert_eq!(
        refs,
        heads
            .iter()
            .map(|(branch, head)| format!("refs/heads/{branch} {head}"))
            .collect::<Vec<_>>()
    );
}

#[test_log::test(tokio::test)]
async fn a_task_reads_with_its_benchmark_and_what_its_directory_gives_and_once_removed_by_its_name()
{
    let world = World::new().await;
    let (ticket, run) = implemented_on_a_branch(&world).await;
    let started_at = runs(&world)
        .await
        .read_run(id(&run))
        .await
        .unwrap()
        .started_at;
    let kept = capture(&world, &run, "gadgets", "Adds gadgets.\n")
        .await
        .unwrap();
    let benchmarks = benchmarks(&world).await;

    let shown = benchmarks.task(kept.id).await.unwrap().unwrap();

    assert_eq!(
        (
            shown.name.as_str(),
            shown.benchmark.name.as_str(),
            shown.run.to_string(),
            shown.criteria.unwrap().as_str()
        ),
        ("gadgets", IMPLEMENTS, run, "Adds gadgets.\n")
    );
    let facts = shown.facts.unwrap();
    assert_eq!(
        (facts.target, facts.item, facts.start),
        (
            implement(),
            Some((ticket, world.issue(ticket).title)),
            started_at
        )
    );
    assert_eq!(benchmarks.removed_task(kept.id).await.unwrap(), None);
    benchmarks
        .remove_task(kept.benchmark.id, kept.id)
        .await
        .unwrap();
    assert_eq!(benchmarks.task(kept.id).await.unwrap(), None);
    assert_eq!(
        benchmarks
            .removed_task(kept.id)
            .await
            .unwrap()
            .map(|removed| removed.name.to_string()),
        Some("gadgets".into())
    );
}

#[test_log::test(tokio::test)]
async fn the_criteria_are_kept_as_given_even_with_a_secret() {
    let world = World::new().await;
    let run = implemented(&world).await;
    let criteria = format!("It never shows {SECRET}.\n");

    let kept = capture(&world, &run, "gadgets", &criteria).await.unwrap();

    assert_eq!(read(&kept.dir.join("criteria.md")), criteria);
}

#[test_log::test(tokio::test)]
async fn a_run_id_that_names_no_run_is_refused() {
    let world = World::new().await;

    let refused = capture(&world, "7", "seven", "Gadgets.\n").await;

    assert!(
        matches!(refused, Err(CaptureError::NoSuchRun(_))),
        "{refused:?}"
    );
    assert_eq!(refused.unwrap_err().to_string(), "there is no run 7");
}

#[test_log::test(tokio::test)]
async fn a_run_that_did_not_go_through_the_benchmarks_stage_is_refused() {
    let world = World::new().await;
    hourly_run_kept(&world.work_dir).await;

    let refused = capture(&world, "1", "hourly", "Gadgets.\n").await;

    assert!(
        matches!(refused, Err(CaptureError::OtherStage { .. })),
        "{refused:?}"
    );
    assert_eq!(
        refused.unwrap_err().to_string(),
        "the run 1 did not go through implement, and implements holds tasks of implement"
    );
    assert_eq!(entries(&tasks(&world)), BTreeSet::new());
}

#[test_log::test(tokio::test)]
async fn a_run_that_recorded_no_input_is_refused() {
    let world = World::new().await;
    let ticket = open_designed_gadgets(&world);
    let run = "1".to_owned();
    keep_record(
        &world.work_dir,
        &serde_json::from_str(&item_run_record(
            1,
            ticket.0,
            "implement",
            Some("done"),
            &json!([format!(
                "sessions/issue-{}/20261014T120001Z-implement",
                ticket.0
            )]),
        ))
        .unwrap(),
    )
    .await;

    let refused = capture(&world, &run, "gadgets", "Gadgets.\n").await;

    assert!(
        matches!(refused, Err(CaptureError::NoInput(_))),
        "{refused:?}"
    );
    assert_eq!(
        refused.unwrap_err().to_string(),
        format!("the run {run} recorded no input, so it cannot be captured")
    );
    assert_eq!(entries(&tasks(&world)), BTreeSet::new());
}

#[test_log::test(tokio::test)]
async fn a_run_recorded_without_its_properties_is_refused_naming_them() {
    let world = World::new().await;
    let run = implemented(&world).await;
    record_as_before_the_properties(&world.work_dir).await;

    let refused = capture(&world, &run, "gadgets", "Gadgets.\n").await;

    assert!(
        matches!(refused, Err(CaptureError::Lacks { .. })),
        "{refused:?}"
    );
    assert_eq!(
        refused.unwrap_err().to_string(),
        format!("the run {run}'s record lacks the properties, so it cannot be captured")
    );
    assert_eq!(entries(&tasks(&world)), BTreeSet::new());
}

#[test_log::test(tokio::test)]
async fn a_name_another_task_of_the_benchmark_has_is_refused_and_the_task_kept() {
    let world = World::new().await;
    let run = implemented(&world).await;
    let kept = capture(&world, &run, "gadgets", "First.\n").await.unwrap();

    let refused = capture(&world, &run, "gadgets", "Second.\n").await;

    assert!(
        matches!(refused, Err(CaptureError::Taken { .. })),
        "{refused:?}"
    );
    assert_eq!(
        refused.unwrap_err().to_string(),
        "a task named gadgets already exists in implements"
    );
    assert_eq!(read(&kept.dir.join("criteria.md")), "First.\n");
    assert_eq!(entries(&tasks(&world)), BTreeSet::from(["1".to_string()]));
}

#[test_log::test(tokio::test)]
async fn tasks_are_named_in_plain_words_and_names_of_other_letter_case_are_two() {
    let world = World::new().await;
    let run = implemented(&world).await;
    capture(
        &world,
        &run,
        "Design an HTTP <cache>, für Bilder",
        "First.\n",
    )
    .await
    .unwrap();
    capture(
        &world,
        &run,
        "design an HTTP <cache>, für Bilder",
        "Second.\n",
    )
    .await
    .unwrap();

    let refused = capture(
        &world,
        &run,
        "Design an HTTP <cache>, für Bilder",
        "Third.\n",
    )
    .await;

    assert_eq!(
        refused.unwrap_err().to_string(),
        "a task named Design an HTTP <cache>, für Bilder already exists in implements"
    );
    assert_eq!(
        tasks_of(&world, IMPLEMENTS).await,
        Some(vec![
            (
                "Design an HTTP <cache>, für Bilder".into(),
                run.clone(),
                "First.\n".into()
            ),
            (
                "design an HTTP <cache>, für Bilder".into(),
                run,
                "Second.\n".into()
            ),
        ])
    );
}

#[test_log::test(tokio::test)]
async fn two_benchmarks_each_hold_a_task_of_one_name() {
    let world = World::new().await;
    let run = implemented(&world).await;
    capture(&world, &run, "gadgets", "Adds gadgets.\n")
        .await
        .unwrap();
    let fast = made(&world, "fast").await;

    let kept = capture_into(
        &world,
        &run,
        "gadgets",
        "Adds gadgets fast.\n",
        BenchmarkChoice::Existing(fast),
    )
    .await
    .unwrap();

    assert_eq!(kept.id.to_string(), "2");
    assert_eq!(
        tasks_of(&world, "fast").await,
        Some(vec![(
            "gadgets".into(),
            run.clone(),
            "Adds gadgets fast.\n".into()
        )])
    );
    assert_eq!(
        tasks_of(&world, IMPLEMENTS).await,
        Some(vec![("gadgets".into(), run, "Adds gadgets.\n".into())])
    );
}

#[test_log::test(tokio::test)]
async fn a_removed_tasks_name_is_captured_again_in_its_benchmark_with_a_new_id() {
    let world = World::new().await;
    let run = implemented(&world).await;
    let first = capture(&world, &run, "gadgets", "First.\n").await.unwrap();
    benchmarks(&world)
        .await
        .remove_task(first.benchmark.id, first.id)
        .await
        .unwrap();

    let again = capture(&world, &run, "gadgets", "Again.\n").await.unwrap();

    assert_eq!(
        (first.id.to_string(), again.id.to_string()),
        ("1".into(), "2".into())
    );
    assert_eq!(
        tasks_of(&world, IMPLEMENTS).await,
        Some(vec![("gadgets".into(), run, "Again.\n".into())])
    );
    assert_eq!(entries(&tasks(&world)), BTreeSet::from(["2".to_string()]));
}

#[test_log::test(tokio::test)]
async fn of_two_captures_under_one_name_one_wins_and_the_other_is_refused() {
    let world = World::new().await;
    let run = implemented(&world).await;
    let first = capture(&world, &run, "gadgets", "First.\n");
    let second = capture(&world, &run, "gadgets", "Second.\n");

    let (first, second) = tokio::join!(first, second);

    let (won, refused, criteria) = match (first, second) {
        (Ok(won), refused) => (won, refused, "First.\n"),
        (refused, Ok(won)) => (won, refused, "Second.\n"),
        (first, second) => panic!("neither won: {first:?}, {second:?}"),
    };
    assert!(
        matches!(refused, Err(CaptureError::Taken { .. })),
        "{refused:?}"
    );
    assert_eq!(read(&won.dir.join("criteria.md")), criteria);
    assert_eq!(
        tasks_of(&world, IMPLEMENTS).await.map(|tasks| tasks.len()),
        Some(1)
    );
}

#[test_log::test(tokio::test)]
async fn a_capture_whose_commit_the_store_lacks_fails_and_leaves_nothing() {
    let world = World::new().await;
    let (_, run) = implemented_on_a_branch(&world).await;
    forget_every_commit(&world).await;

    let failed = capture(&world, &run, "gadgets", "Lost.\n").await;

    assert!(matches!(failed, Err(CaptureError::Failed(_))), "{failed:?}");
    assert_eq!(entries(&tasks(&world)), BTreeSet::new());
}

/// The tasks of the benchmark `name` of `world`, each as its name, its run and
/// its criteria; `None` when there is no such benchmark.
async fn tasks_of(world: &World, name: &str) -> Option<Vec<(String, String, String)>> {
    let name: Name = name.parse().unwrap();
    let benchmarks = benchmarks(world).await;
    let found = benchmarks
        .named(&name)
        .await
        .unwrap_or_else(|e| panic!("finding the benchmark: {e:#}"))?;
    let shown = benchmarks
        .show(found.id)
        .await
        .unwrap_or_else(|e| panic!("showing the benchmark: {e:#}"))?;
    Some(
        shown
            .tasks
            .into_iter()
            .map(|task| {
                let criteria = task
                    .criteria
                    .map_or_else(|refused| refused.why(), |c| c.as_str().into());
                (task.name.to_string(), task.run.to_string(), criteria)
            })
            .collect(),
    )
}

#[test_log::test(tokio::test)]
async fn a_capture_keeps_the_task_in_its_benchmark() {
    let world = World::new().await;
    let run = implemented(&world).await;

    capture(&world, &run, "gadgets", "Gadgets.\n")
        .await
        .unwrap();

    assert_eq!(
        tasks_of(&world, IMPLEMENTS).await,
        Some(vec![("gadgets".into(), run, "Gadgets.\n".into())])
    );
}

#[test_log::test(tokio::test)]
async fn a_capture_into_a_benchmark_of_a_stage_the_run_did_not_go_through_is_refused() {
    let world = World::new().await;
    let run = implemented(&world).await;
    let designs = benchmarks(&world)
        .await
        .make(
            &benchmark("designs"),
            &Target::Stage("design".parse().unwrap()),
        )
        .await
        .unwrap();

    let refused = capture_into(
        &world,
        &run,
        "gadgets",
        "Gadgets.\n",
        BenchmarkChoice::Existing(designs.id),
    )
    .await;

    assert!(
        matches!(refused, Err(CaptureError::OtherStage { .. })),
        "{refused:?}"
    );
    assert_eq!(
        refused.unwrap_err().to_string(),
        format!("the run {run} did not go through design, and designs holds tasks of design")
    );
    assert_eq!(entries(&tasks(&world)), BTreeSet::new());
    assert_eq!(tasks_of(&world, "designs").await, Some(vec![]));
}

#[test_log::test(tokio::test)]
async fn a_capture_into_a_benchmark_that_does_not_exist_is_refused() {
    let world = World::new().await;
    let run = implemented(&world).await;

    let refused = capture_into(
        &world,
        &run,
        "gadgets",
        "Gadgets.\n",
        BenchmarkChoice::Existing("9".parse().unwrap()),
    )
    .await;

    assert!(
        matches!(refused, Err(CaptureError::NoSuchBenchmark(_))),
        "{refused:?}"
    );
    assert_eq!(refused.unwrap_err().to_string(), "there is no benchmark 9");
    assert_eq!(entries(&tasks(&world)), BTreeSet::new());
}

#[test_log::test(tokio::test)]
async fn a_capture_into_a_new_benchmark_makes_it_of_its_target() {
    let world = World::new().await;
    let run = implemented(&world).await;

    capture_into(
        &world,
        &run,
        "gadgets",
        "Gadgets.\n",
        new_benchmark("fresh", implement()),
    )
    .await
    .unwrap();

    let found = benchmarks(&world)
        .await
        .named(&benchmark("fresh"))
        .await
        .unwrap();
    assert_eq!(found.map(|benchmark| benchmark.target), Some(implement()));
    assert_eq!(
        tasks_of(&world, "fresh").await,
        Some(vec![("gadgets".into(), run, "Gadgets.\n".into())])
    );
}

#[test_log::test(tokio::test)]
async fn a_new_benchmark_a_benchmark_already_has_the_name_of_is_refused() {
    let world = World::new().await;
    let run = implemented(&world).await;
    capture(&world, &run, "first", "Gadgets.\n").await.unwrap();

    let refused = capture_into(
        &world,
        &run,
        "second",
        "Gadgets.\n",
        new_benchmark(IMPLEMENTS, implement()),
    )
    .await;

    assert!(
        matches!(refused, Err(CaptureError::BenchmarkTaken(_))),
        "{refused:?}"
    );
    assert_eq!(
        refused.unwrap_err().to_string(),
        "a benchmark is already named implements"
    );
    assert_eq!(entries(&tasks(&world)), BTreeSet::from(["1".to_string()]));
}

#[test_log::test(tokio::test)]
async fn a_failed_capture_into_a_new_benchmark_leaves_no_benchmark() {
    let world = World::new().await;
    let (_, run) = implemented_on_a_branch(&world).await;
    forget_every_commit(&world).await;

    let failed = capture_into(
        &world,
        &run,
        "gadgets",
        "Lost.\n",
        new_benchmark("fresh", implement()),
    )
    .await;

    assert!(matches!(failed, Err(CaptureError::Failed(_))), "{failed:?}");
    assert_eq!(tasks_of(&world, "fresh").await, None);
}

#[test_log::test(tokio::test)]
async fn a_run_captured_into_two_benchmarks_gives_two_tasks() {
    let world = World::new().await;
    let run = implemented(&world).await;
    capture(&world, &run, "gadgets", "Adds gadgets.\n")
        .await
        .unwrap();

    capture_into(
        &world,
        &run,
        "gadgets-fast",
        "Adds gadgets fast.\n",
        new_benchmark("fast", Target::Pipeline),
    )
    .await
    .unwrap();

    assert_eq!(
        tasks_of(&world, IMPLEMENTS).await,
        Some(vec![(
            "gadgets".into(),
            run.clone(),
            "Adds gadgets.\n".into()
        )])
    );
    assert_eq!(
        tasks_of(&world, "fast").await,
        Some(vec![(
            "gadgets-fast".into(),
            run,
            "Adds gadgets fast.\n".into()
        )])
    );
}

/// The capture of `run` of `world` as the task `gadgets` of the benchmark
/// [`IMPLEMENTS`], checked and not yet written.
async fn gadgets_capturable(world: &World, run: &str) -> task::Capturable {
    let (run, gadgets) = (id(run), "gadgets".parse().unwrap());
    let implements = made(world, IMPLEMENTS).await;
    task::capturable(
        &runs(world).await,
        &benchmarks(world).await,
        &run,
        &gadgets,
        &BenchmarkChoice::Existing(implements),
    )
    .await
    .unwrap_or_else(|e| panic!("checking the capture: {e}"))
}

#[test_log::test(tokio::test)]
async fn a_capture_passes_over_an_id_a_directory_in_the_tasks_is_named_as() {
    let world = World::new().await;
    let run = implemented(&world).await;
    let capturable = gadgets_capturable(&world, &run).await;
    let before = tasks(&world).join("1");
    std::fs::create_dir_all(&before).unwrap();
    std::fs::write(before.join("criteria.md"), "Captured before benchmarks.\n").unwrap();

    let kept = task::capture(
        &*world.store,
        capturable,
        &Criteria::parse("Gadgets.\n").unwrap(),
        &benchmarks(&world).await,
    )
    .await
    .unwrap();

    assert_eq!(kept.id.to_string(), "2");
    assert_eq!(
        read(&before.join("criteria.md")),
        "Captured before benchmarks.\n"
    );
    assert_eq!(
        tasks_of(&world, IMPLEMENTS).await,
        Some(vec![("gadgets".into(), run, "Gadgets.\n".into())])
    );
}

#[test_log::test(tokio::test)]
async fn a_capture_whose_row_is_refused_writes_no_directory() {
    let world = World::new().await;
    let run = implemented(&world).await;
    let capturable = gadgets_capturable(&world, &run).await;
    keep_task_row(&world.work_dir, IMPLEMENTS, "gadgets", "9").await;

    let refused = task::capture(
        &*world.store,
        capturable,
        &Criteria::parse("Gadgets.\n").unwrap(),
        &benchmarks(&world).await,
    )
    .await;

    assert!(
        matches!(refused, Err(CaptureError::Taken { .. })),
        "{refused:?}"
    );
    assert_eq!(entries(&tasks(&world)), BTreeSet::new());
}

/// `lw capture` exits as the monitoring commands do, 4 for no such run and 1
/// for any other error; and Benchmarks and benchmark runs on the command line:
/// a benchmark that does not exist is as a run that does not exist. Of the
/// others, a refusal is one of Capturing's "Refusals on a screen", and a
/// failure one of "All or nothing", such as GitHub failing.
#[rstest]
#[case::no_such_run(CaptureError::NoSuchRun(id("7")), Refusal::NoSuch)]
#[case::no_such_benchmark(CaptureError::NoSuchBenchmark("9".parse().unwrap()), Refusal::NoSuch)]
#[case::no_input(CaptureError::NoInput(id("7")), Refusal::Refused)]
#[case::lacking_a_part(
    CaptureError::Lacks {
        run: id("7"),
        part: TaskPart::Properties,
    },
    Refusal::Refused
)]
#[case::a_task_name_taken(
    CaptureError::Taken {
        task: "gadgets".parse().unwrap(),
        benchmark: benchmark(IMPLEMENTS),
    },
    Refusal::Refused
)]
#[case::a_benchmark_name_taken(
    CaptureError::BenchmarkTaken(benchmark(IMPLEMENTS)),
    Refusal::Refused
)]
#[case::another_stage(
    CaptureError::OtherStage {
        run: id("7"),
        stage: "design".parse().unwrap(),
        benchmark: benchmark("designs"),
    },
    Refusal::Refused
)]
#[case::a_failure(CaptureError::Failed(anyhow::anyhow!("GitHub is down")), Refusal::Failed)]
#[test_log::test]
fn no_such_run_or_benchmark_is_no_such_and_any_other_error_a_refusal_or_failure(
    #[case] error: CaptureError,
    #[case] refusal: Refusal,
) {
    assert_eq!(error.refusal(), refusal);
}
