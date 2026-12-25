use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use linewright_core::clock::{Clock, RunningFrom};
use linewright_core::domain::{MergeMethod, Number, PullState, Timestamp, label};
use linewright_core::git::CommitId;
use linewright_core::store::changes::{Happened, ItemRead};
use linewright_core::store::{NewIssue, NewPull, Store};
use linewright_core::task::{Merge, TaskItemKind, TaskPart, TaskPull, TaskPullState};
use linewright_core::testing::*;
use linewright_shell::store::local::LocalStore;
use linewright_shell::task::Task;
use linewright_shell::testing::*;

/// A design run on a ticket, a sub-issue of its
/// tracking issue, given its parent, a spec change merged and an open issue
/// besides, written as the task a capture of it leaves.
struct DesignTask {
    world: World,
    dir: PathBuf,
    ticket: Number,
    tracking: Number,
    spec_change: Number,
    gap: Number,
}

async fn design_task() -> DesignTask {
    let world = World::new(crate::WRAPPER).await;
    let store = &world.store;
    let spec_change = store
        .open_pull_as(
            "maintainer",
            "gadgets-spec",
            "Spec gadgets",
            "",
            &[("docs/spec.md", "# Spec\n\nGadgets exist.\n")],
        )
        .await;
    let spec_change = ok(spec_change, "opening the spec change");
    let tip = head(store, "gadgets-spec").await;
    ok(
        store.merge(spec_change, &tip, MergeMethod::Merge).await,
        "merging the spec change",
    );
    let tracking = store.open_issue("maintainer", "Gadgets", "Add gadgets.", &[]);
    let ticket = store.open_issue(
        "factory",
        "Store gadgets",
        "Keep them.",
        &["ready-for-agent"],
    );
    ok(
        store.add_sub_issue(tracking, ticket).await,
        "linking the ticket",
    );
    let gap = store
        .create_issue(NewIssue {
            title: "Should gadgets expire?".into(),
            body: "The spec does not say.".into(),
            labels: vec!["ready-for-human".into()],
        })
        .await;
    let gap = ok(gap, "filing the gap");
    let commented = world
        .store
        .comment_as("maintainer", ticket, "Written before.");
    ok(commented, "commenting");
    let unlabeled = world
        .store
        .remove_label(ticket, "linewright:designed")
        .await;
    ok(unlabeled, "unlabeling");
    ok(world.store.assign(ticket).await, "claiming");
    let dir = world.dir.path().join("task");
    keep_task_dir(
        &dir,
        &world.store,
        ("1", "design"),
        world.clock.now(),
        &[ticket, tracking, spec_change, gap],
        &["main"],
        "The design cuts the work in two.\n",
    )
    .await;
    DesignTask {
        world,
        dir,
        ticket,
        tracking,
        spec_change,
        gap,
    }
}

async fn open(dir: &Path) -> Task {
    Task::open(dir)
        .await
        .unwrap_or_else(|refusal| panic!("opening the case: {refusal}"))
}

/// A store seeded from `task` under `root`, on the clock running from the
/// task's start.
async fn seeded(root: &Path, task: &Task) -> LocalStore {
    LocalStore::from_task(
        &root.join("store"),
        &root.join("repository.git"),
        task,
        Arc::new(RunningFrom::new(Arc::new(FakeClock::new()), task.start())),
    )
    .await
    .unwrap_or_else(|e| panic!("seeding the store: {e:#}"))
}

fn numbers(task: &Task) -> BTreeSet<Number> {
    task.items().iter().map(|item| item.number).collect()
}

#[test_log::test(tokio::test)]
async fn the_store_seeded_from_a_task_gives_back_what_the_task_holds() {
    let DesignTask { world, dir, .. } = design_task().await;
    let task = open(&dir).await;
    let store = seeded(world.dir.path(), &task).await;

    let again = world.dir.path().join("again");
    std::fs::create_dir(&again).unwrap();
    for file in ["task.json", "event.json", "criteria.md"] {
        std::fs::copy(dir.join(file), again.join(file)).unwrap();
    }
    let items = store.record_items(&numbers(&task)).await.unwrap();
    std::fs::write(
        again.join("items.json"),
        serde_json::to_vec(&items).unwrap(),
    )
    .unwrap();
    let properties = store.record_properties().await.unwrap();
    std::fs::write(
        again.join("properties.json"),
        serde_json::to_vec(&properties).unwrap(),
    )
    .unwrap();
    store
        .fetch_commits(&again.join("repository.git"), task.heads())
        .await
        .unwrap();
    let reopened = open(&again).await;

    assert_eq!(reopened.items(), task.items());
    assert_eq!(reopened.properties(), task.properties());
    assert_eq!(reopened.heads(), task.heads());
    assert_eq!(
        (reopened.target(), reopened.item(), reopened.start()),
        (task.target(), task.item(), task.start())
    );
}

/// A task holds no issue's status, so a seeded open issue has the status
/// GitHub gives a new one.
#[test_log::test(tokio::test)]
async fn an_open_issue_seeded_from_a_task_has_the_status_backlog() {
    let DesignTask {
        world, dir, ticket, ..
    } = design_task().await;
    let task = open(&dir).await;
    let store = seeded(world.dir.path(), &task).await;

    let details = store.issue_details(ticket).await.unwrap();

    assert_eq!(details.status.as_deref(), Some("Backlog"));
}

#[test_log::test(tokio::test)]
async fn the_seeded_store_holds_the_tasks_items_linked_as_in_the_task() {
    let DesignTask {
        world,
        dir,
        ticket,
        tracking,
        spec_change,
        gap,
    } = design_task().await;
    let task = open(&dir).await;
    let store = seeded(world.dir.path(), &task).await;

    let ticket_read = store.item(ticket).await.unwrap();
    let gap_read = store.item(gap).await.unwrap();
    let spec_change_read = store.item(spec_change).await.unwrap();

    let Some(ItemRead::Issue(issue)) = ticket_read else {
        panic!("the store holds no issue {ticket}: {ticket_read:?}");
    };
    assert_eq!(issue.json.parent, Some(tracking), "the ticket's parent");
    assert!(gap_read.is_some(), "the store holds #{gap}");
    let Some(ItemRead::Pull(pull)) = spec_change_read else {
        panic!("the store holds no pull request {spec_change}: {spec_change_read:?}");
    };
    assert!(pull.merged.is_some(), "{spec_change} is not merged");
    let diff = store
        .diff(spec_change, &["docs/spec.md".to_string()])
        .await
        .unwrap();
    assert!(diff.contains("+Gadgets exist."), "{diff}");
}

#[test_log::test(tokio::test)]
async fn the_seeded_store_numbers_the_next_issue_and_pull_request_above_the_tasks_items() {
    let DesignTask { world, dir, .. } = design_task().await;
    let task = open(&dir).await;
    let store = seeded(world.dir.path(), &task).await;
    let highest = numbers(&task).last().copied().unwrap();

    let issue = store
        .create_issue(NewIssue {
            title: "Gadgets expire".into(),
            body: String::new(),
            labels: vec![],
        })
        .await
        .unwrap();
    store
        .commit("factory", "gadgets", &[("src/expiry.rs", "")], "Expire")
        .await
        .unwrap();
    let pull = store
        .open_pull(NewPull {
            head: "gadgets".into(),
            title: "Expire gadgets".into(),
            body: String::new(),
        })
        .await
        .unwrap();

    assert_eq!(
        (issue, pull),
        (Number(highest.0 + 1), Number(highest.0 + 2))
    );
}

#[test_log::test(tokio::test)]
async fn each_of_linewrights_labels_is_present_in_the_seeded_store() {
    let DesignTask { world, dir, .. } = design_task().await;
    let task = open(&dir).await;

    let store = seeded(world.dir.path(), &task).await;

    for label in label::ALL {
        assert!(
            store.label_exists(label.name).await.unwrap(),
            "{}",
            label.name
        );
    }
}

/// A copy of the task in `dir`, at `to`.
fn copy_task(dir: &Path, to: &Path) {
    let status = std::process::Command::new("cp")
        .args(["-R"])
        .arg(dir)
        .arg(to)
        .status()
        .unwrap();
    assert!(status.success(), "copying {}", dir.display());
}

/// Sets the field `name` of the task's `task.json` to `value`.
fn set_in_task_file(dir: &Path, name: &str, value: serde_json::Value) {
    let path = dir.join("task.json");
    let mut file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    file[name] = value;
    std::fs::write(&path, file.to_string()).unwrap();
}

/// What spoils a copy of a task, given its directory.
type Spoil = Box<dyn Fn(&Path)>;

#[test_log::test(tokio::test)]
async fn a_task_lacking_a_part_or_holding_one_that_does_not_read_is_refused_naming_the_part() {
    let DesignTask { world, dir, .. } = design_task().await;
    let remove = |file: &'static str| {
        Box::new(move |task_dir: &Path| {
            let path = task_dir.join(file);
            if path.is_dir() {
                std::fs::remove_dir_all(path).unwrap();
            } else {
                std::fs::remove_file(path).unwrap();
            }
        }) as Spoil
    };
    let write = |file: &'static str, contents: &'static [u8]| {
        Box::new(move |task_dir: &Path| {
            let path = task_dir.join(file);
            if path.is_dir() {
                std::fs::remove_dir_all(&path).unwrap();
            }
            std::fs::write(path, contents).unwrap();
        }) as Spoil
    };
    let set = |name: &'static str, value: serde_json::Value| {
        Box::new(move |task_dir: &Path| set_in_task_file(task_dir, name, value.clone())) as Spoil
    };
    let empty_repository = Box::new(|task_dir: &Path| {
        let path = task_dir.join("repository.git");
        std::fs::remove_dir_all(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
    }) as Spoil;
    let forgotten_history = Box::new(|task_dir: &Path| {
        let repository = task_dir.join("repository.git");
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .arg(format!("--git-dir={}", repository.display()))
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_string()
        };
        let tree = git(&["mktree"]);
        let fresh = git(&[
            "-c",
            "user.name=Maintainer",
            "-c",
            "user.email=maintainer@example.com",
            "commit-tree",
            "-m",
            "Afresh",
            &tree,
        ]);
        git(&["update-ref", "refs/heads/main", &fresh]);
        git(&["reflog", "expire", "--expire=now", "--all"]);
        git(&["gc", "--quiet", "--prune=now"]);
    }) as Spoil;
    let tasks: Vec<(&str, Spoil, TaskPart)> = vec![
        (
            "a repository without the spec change's merge",
            forgotten_history,
            TaskPart::Repository,
        ),
        ("no task.json", remove("task.json"), TaskPart::Target),
        ("no event.json", remove("event.json"), TaskPart::Event),
        ("no items.json", remove("items.json"), TaskPart::Items),
        (
            "no properties.json",
            remove("properties.json"),
            TaskPart::Properties,
        ),
        (
            "no repository.git",
            remove("repository.git"),
            TaskPart::Repository,
        ),
        (
            "task.json not JSON",
            write("task.json", b"{"),
            TaskPart::Target,
        ),
        (
            "a target that is no stage's name",
            set("target", serde_json::json!({"stage": "Not a name"})),
            TaskPart::Target,
        ),
        (
            "an item not a number",
            set("item", serde_json::json!("one")),
            TaskPart::Item,
        ),
        (
            "a start not a time",
            set("start", serde_json::json!("soon")),
            TaskPart::Start,
        ),
        (
            "a run not an ID",
            set("run", serde_json::json!("")),
            TaskPart::Run,
        ),
        (
            "an item not among the items",
            set("item", serde_json::json!(999)),
            TaskPart::Items,
        ),
        (
            "items.json not JSON",
            write("items.json", b"["),
            TaskPart::Items,
        ),
        (
            "an item without its resources",
            write("items.json", br#"[{"number": 1, "resources": {}}]"#),
            TaskPart::Items,
        ),
        (
            "properties.json without the properties",
            write("properties.json", br#"{"resources": {}}"#),
            TaskPart::Properties,
        ),
        (
            "repository.git not a repository",
            empty_repository,
            TaskPart::Repository,
        ),
        ("no criteria.md", remove("criteria.md"), TaskPart::Criteria),
        (
            "criteria.md only white space",
            write("criteria.md", b" \n\t\n"),
            TaskPart::Criteria,
        ),
        (
            "criteria.md not text",
            write("criteria.md", b"\xff\xfe"),
            TaskPart::Criteria,
        ),
    ];
    for (n, (what, spoil, part)) in tasks.into_iter().enumerate() {
        let copy = world.dir.path().join(format!("spoiled-{n}"));
        copy_task(&dir, &copy);
        spoil(&copy);

        let refusal = Task::open(&copy).await.err();

        assert_eq!(refusal.map(|r| r.part()), Some(part), "{what}");
    }
}

#[test_log::test(tokio::test)]
async fn a_task_opens_with_its_criteria() {
    let DesignTask {
        world: _world, dir, ..
    } = design_task().await;

    let task = open(&dir).await;

    assert_eq!(
        task.criteria().as_str(),
        "The design cuts the work in two.\n"
    );
}

/// `result`'s value, failing the test for `what` otherwise.
fn ok<T, E: std::fmt::Debug>(result: Result<T, E>, what: &str) -> T {
    result.unwrap_or_else(|e| panic!("{what}: {e:?}"))
}

/// The head of `branch` in `store`.
async fn head(store: &LocalStore, branch: &str) -> CommitId {
    let heads = ok(store.heads(&[branch.to_string()]).await, branch);
    heads[branch].clone()
}

/// [`design_task`]'s, with a pull request of two commits then merged by
/// rebase, captured into a task of its own: the task's directory, the pull
/// request, and what its merge did as Linewright reads it.
async fn task_with_a_rebased_pull() -> (DesignTask, PathBuf, Number, Merge) {
    let design = design_task().await;
    let store = &design.world.store;
    let pull = ok(
        store
            .open_pull_as(
                "maintainer",
                "expiry",
                "Expire gadgets",
                "",
                &[("docs/spec.md", "# Spec\n\nGadgets exist.\nThey expire.\n")],
            )
            .await,
        "opening the pull request",
    );
    let said_when = store
        .commit(
            "maintainer",
            "expiry",
            &[("docs/expiry.md", "# Expiry\n")],
            "Say when",
        )
        .await;
    ok(said_when, "committing to the pull request");
    let before = head(store, "main").await;
    let tip = head(store, "expiry").await;
    let merged = store.merge(pull, &tip, MergeMethod::Rebase).await;
    ok(merged, "merging");
    let after = head(store, "main").await;
    let mut numbers = numbers(&open(&design.dir).await);
    numbers.insert(pull);
    let dir = design.world.dir.path().join("with-the-pull");
    let items = ok(store.record_items(&numbers).await, "recording");
    let written = std::fs::create_dir(&dir)
        .and_then(|()| std::fs::copy(design.dir.join("task.json"), dir.join("task.json")))
        .and_then(|_| std::fs::copy(design.dir.join("event.json"), dir.join("event.json")))
        .and_then(|_| std::fs::copy(design.dir.join("criteria.md"), dir.join("criteria.md")))
        .and_then(|_| {
            std::fs::copy(
                design.dir.join("properties.json"),
                dir.join("properties.json"),
            )
        })
        .and_then(|_| std::fs::write(dir.join("items.json"), serde_json::to_vec(&items)?));
    ok(written, "writing the case");
    let heads = [("main".to_string(), after.clone())].into();
    let fetched = store
        .fetch_commits(&dir.join("repository.git"), &heads)
        .await;
    ok(fetched, "fetching the commits");
    let merge = Merge {
        before,
        after,
        commits: 2,
        files: vec!["docs/expiry.md".into(), "docs/spec.md".into()],
    };
    (design, dir, pull, merge)
}

/// The merge `task` holds for its pull request `pull`.
fn merge_in(task: &Task, pull: Number) -> &Merge {
    let item = task
        .items()
        .iter()
        .find(|item| item.number == pull)
        .unwrap();
    match &item.kind {
        TaskItemKind::Pull(TaskPull {
            state: TaskPullState::Merged { merge, .. },
            ..
        }) => merge,
        kind @ (TaskItemKind::Issue(_) | TaskItemKind::Pull(_)) => {
            panic!("#{} is not merged: {kind:?}", pull.0)
        }
    }
}

#[test_log::test(tokio::test)]
async fn a_pull_request_rebased_onto_the_default_branch_merged_each_of_its_commits() {
    let (design, dir, pull, merge) = task_with_a_rebased_pull().await;

    let task = open(&dir).await;

    assert_eq!(merge_in(&task, pull), &merge);
    let store = seeded(design.world.dir.path(), &task).await;
    let diff = store.diff(pull, &merge.files).await.unwrap();
    assert!(
        diff.contains("+They expire.") && diff.contains("+# Expiry"),
        "{diff}"
    );
}

#[test_log::test(tokio::test)]
async fn a_task_opens_from_a_relative_path() {
    let DesignTask { world, dir, .. } = design_task().await;
    let here = std::env::current_dir().unwrap();
    let up = "../".repeat(here.components().count() - 1);
    let relative = Path::new(&up).join(dir.strip_prefix("/").unwrap());

    let task = open(&relative).await;

    let store = seeded(world.dir.path(), &task).await;
    assert!(store.label_exists(label::READY_FOR_AGENT).await.unwrap());
}

/// A task that Linewright cannot run is refused with the reason that its
/// trial shows.
#[test_log::test(tokio::test)]
async fn a_task_that_cannot_be_opened_is_refused_in_the_words_of_its_trials_reason() {
    let DesignTask { world, dir, .. } = design_task().await;
    let spoiled = |n: usize, spoil: &dyn Fn(&Path)| {
        let copy = world.dir.path().join(format!("worded-{n}"));
        copy_task(&dir, &copy);
        spoil(&copy);
        copy
    };
    let no_event = spoiled(0, &|task| {
        std::fs::remove_file(task.join("event.json")).unwrap();
    });
    let unreadable_event = spoiled(1, &|task| {
        std::fs::write(task.join("event.json"), "{").unwrap();
    });
    let other_item = spoiled(2, &|task| {
        set_in_task_file(task, "item", serde_json::json!(999));
    });
    let no_main = spoiled(3, &|task| {
        let output = std::process::Command::new("git")
            .arg(format!(
                "--git-dir={}",
                task.join("repository.git").display()
            ))
            .args(["update-ref", "-d", "refs/heads/main"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    });

    let reason = async |task: &Path| Task::open(task).await.unwrap_err().to_string();

    assert_eq!(reason(&no_event).await, "it has no event");
    assert!(
        reason(&unreadable_event)
            .await
            .starts_with("its event cannot be read: event.json: "),
        "{}",
        reason(&unreadable_event).await
    );
    assert_eq!(
        reason(&other_item).await,
        "its items lack the task's item 999"
    );
    assert_eq!(
        reason(&no_main).await,
        "its repository lacks the default branch main"
    );
}

#[test_log::test(tokio::test)]
async fn a_pull_request_closed_in_a_task_reads_with_its_close_from_the_seeded_store() {
    let world = World::new(crate::WRAPPER).await;
    let pr = world
        .store
        .open_pull_as(
            "maintainer",
            "abandoned",
            "Abandon gadgets",
            "",
            &[("gadgets.txt", "gadgets\n")],
        )
        .await;
    let pr = ok(pr, "opening the pull request");
    ok(world.store.close_pull_as(pr), "closing it");
    let PullState::Closed { at: closed_at } = world.store.pull_read(pr).await.state else {
        panic!("{pr} is not closed");
    };
    let dir = world.dir.path().join("task");
    keep_task_dir(
        &dir,
        &world.store,
        ("1", "design"),
        world.clock.now(),
        &[pr],
        &["main"],
        "Nothing.\n",
    )
    .await;
    let task = open(&dir).await;

    let store = seeded(world.dir.path(), &task).await;

    let Some(ItemRead::Pull(pull)) = ok(store.item(pr).await, "reading it") else {
        panic!("{pr} is not read as a pull request");
    };
    let closes: Vec<Timestamp> = pull
        .timeline
        .iter()
        .filter_map(|happened| {
            if let Happened::Closed { at, .. } = happened {
                Some(*at)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(closes, [closed_at]);
}
