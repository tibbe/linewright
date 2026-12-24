use super::*;

use std::process::Stdio;

use tokio::io::{AsyncBufReadExt as _, BufReader};

use crate::access::oauth::store::{AuthorizationRequests, Authorizations, Tokens};
use crate::access::sign_ins::{After, SignIns};
use crate::benchmarks::{BenchmarkRunState, TrialEnd, TrialState};
use crate::runs::{OutcomeName, RunId};
use crate::testing::runs::operator_env;
use linewright_core::access::Provider;
use linewright_core::access::oauth::{ClientId, Grant, Server, TokenRequest};
use linewright_core::access::people::PersonId;
use linewright_core::access::tokens::hashed;
use linewright_core::domain::Number;
use linewright_core::host::PublicUrl;
use serde_json::json;
use tokio::process::{Child, Command};

/// The bytes of a database file's header that give its write and read
/// versions: 2 for WAL, 1 for a rollback journal.
/// <https://www.sqlite.org/fileformat2.html#the_database_header>
fn header_versions(db: &Path) -> [u8; 2] {
    let bytes = std::fs::read(db).unwrap();
    [bytes[18], bytes[19]]
}

#[test_log::test(tokio::test)]
async fn opening_makes_the_database_in_wal_mode() {
    let work_dir = tempfile::tempdir().unwrap();

    let _db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    assert_eq!(
        header_versions(&work_dir.path().join("linewright.db")),
        [2, 2]
    );
}

#[test_log::test(tokio::test)]
async fn opening_an_existing_database_makes_nothing_where_there_is_none() {
    let work_dir = tempfile::tempdir().unwrap();

    let db = Database::open_existing(work_dir.path()).await.unwrap();

    assert!(db.is_none());
    assert_eq!(std::fs::read_dir(work_dir.path()).unwrap().count(), 0);
}

const NOTES: Migration = Migration::Sql("CREATE TABLE notes (text TEXT NOT NULL) STRICT");

/// The schema of a release before the one that adds a table of notes.
static RELEASES_ONLY: &[Migration] = &[RELEASES_TABLE];

/// The schema of a release after that one, which adds a table of notes.
static WITH_NOTES: &[Migration] = &[RELEASES_TABLE, NOTES];

static FAILING_AFTER_NOTES: &[Migration] = &[
    RELEASES_TABLE,
    NOTES,
    Migration::Sql(
        "INSERT INTO notes (text) VALUES ('half done');
        INSERT INTO missing (text) VALUES ('fails')",
    ),
];

#[test_log::test(tokio::test)]
async fn a_failing_migration_leaves_the_database_as_it_was() {
    let work_dir = tempfile::tempdir().unwrap();
    drop(
        Database::open_in(
            work_dir.path(),
            RELEASES_ONLY,
            Absent::Make,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap(),
    );

    let failed = Database::open_in(
        work_dir.path(),
        FAILING_AFTER_NOTES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;

    assert!(
        matches!(failed, Err(OpenError::Failed(_))),
        "{:?}",
        failed.map(|_| ())
    );
    let db = Database::open_in(
        work_dir.path(),
        WITH_NOTES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    let notes: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(notes, 0);
}

#[test_log::test(tokio::test)]
async fn a_database_that_fails_to_be_made_is_not_left_behind() {
    let work_dir = tempfile::tempdir().unwrap();

    let failed = Database::open_in(
        work_dir.path(),
        FAILING_AFTER_NOTES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;

    assert!(failed.is_err(), "{:?}", failed.map(|_| ()));
    let db = Database::open_existing(work_dir.path()).await.unwrap();
    assert!(db.is_none());
}

#[test_log::test(tokio::test)]
async fn a_database_a_newer_release_made_is_refused_naming_that_release() {
    let work_dir = tempfile::tempdir().unwrap();
    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();
    sqlx::raw_sql("PRAGMA user_version = 99; INSERT INTO releases VALUES (99, '9.9.9')")
        .execute(db.pool())
        .await
        .unwrap();
    drop(db);

    let refused = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests()).await;

    let Err(e @ OpenError::Newer { version: 99, .. }) = refused else {
        panic!("{:?}", refused.map(|_| ()));
    };
    let message = e.to_string();
    assert!(message.contains("9.9.9"), "{message}");
    assert!(message.contains("restore a backup"), "{message}");
}

#[test_log::test(tokio::test)]
async fn opening_a_database_an_earlier_release_made_changes_nothing_and_names_that_release() {
    let work_dir = tempfile::tempdir().unwrap();
    let earlier = Database::open_in(
        work_dir.path(),
        RELEASES_ONLY,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE releases SET release = '0.1.0'")
        .execute(earlier.pool())
        .await
        .unwrap();
    earlier.pool().close().await;
    drop(earlier);
    let files_before = files_under(work_dir.path());

    let refused = Database::open_existing(work_dir.path()).await;

    let Err(e @ OpenError::Older { .. }) = refused else {
        panic!("{:?}", refused.map(|_| ()));
    };
    assert_eq!(
        e.to_string(),
        "The database is from Linewright 0.1.0. Start `lw serve` once to upgrade it."
    );
    assert_eq!(files_under(work_dir.path()), files_before);
    let db = Database::open_in(
        work_dir.path(),
        RELEASES_ONLY,
        Absent::Leave,
        Upgrade::Refuse,
    )
    .await
    .unwrap();
    let version: u32 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(version, 1);
}

#[test_log::test(tokio::test)]
async fn opening_a_database_file_with_no_schema_gives_none_and_makes_no_schema() {
    let work_dir = tempfile::tempdir().unwrap();
    std::fs::write(work_dir.path().join("linewright.db"), "").unwrap();

    let db = Database::open_existing(work_dir.path()).await.unwrap();

    assert!(db.is_none());
    let pool = crate::testing::back_door(work_dir.path()).await;
    let tables: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(tables, 0);
}

#[test_log::test(tokio::test)]
async fn a_database_an_earlier_release_made_opens_once_upgraded() {
    let work_dir = tempfile::tempdir().unwrap();
    drop(
        Database::open_in(
            work_dir.path(),
            RELEASES_ONLY,
            Absent::Make,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap(),
    );

    drop(
        Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );

    let db = Database::open_existing(work_dir.path()).await.unwrap();
    assert!(db.is_some());
}

/// The variable that tells this test binary, started again, which work
/// directory [`another_process_holds_the_database`] opens.
const HOLD_DIR: &str = "LINEWRIGHT_TEST_HOLD_DIR";

/// The variable that tells [`another_process_holds_the_database`] whether to
/// stay in a read transaction.
const HOLD_READING: &str = "LINEWRIGHT_TEST_HOLD_READING";

/// What [`another_process_holds_the_database`] prints once it holds it.
const HOLDING: &str = "holding the database";

/// Starts this test binary again as another process that opens the work
/// directory's database with [`WITH_NOTES`], in a read transaction when
/// `reading`, and holds it until it is killed. It returns once the process
/// holds the database.
async fn another_process(work_dir: &Path, reading: bool) -> Child {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "database::tests::another_process_holds_the_database",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(HOLD_DIR, work_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    if reading {
        command.env(HOLD_READING, "1");
    }
    let mut child = command.spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    while let Some(line) = lines.next_line().await.unwrap() {
        if line.contains(HOLDING) {
            tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
            return child;
        }
    }
    panic!(
        "the other process exited before it held the database: {:?}",
        child.wait().await
    );
}

#[test_log::test(tokio::test)]
#[ignore = "another test starts it, as another process"]
async fn another_process_holds_the_database() {
    let work_dir = std::env::var_os(HOLD_DIR).expect("started by another test, with HOLD_DIR set");
    let db = Database::open_in(
        Path::new(&work_dir),
        WITH_NOTES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    let mut tx = db.pool().begin().await.unwrap();
    if std::env::var_os(HOLD_READING).is_some() {
        let _: i64 = sqlx::query_scalar("SELECT count(*) FROM notes")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    }
    println!("{HOLDING}");
    tokio::io::AsyncReadExt::read_to_end(&mut tokio::io::stdin(), &mut Vec::new())
        .await
        .unwrap();
}

#[test_log::test(tokio::test)]
async fn another_process_reads_while_a_handle_writes() {
    let work_dir = tempfile::tempdir().unwrap();
    let _reader = another_process(work_dir.path(), true).await;
    let db = Database::open_in(
        work_dir.path(),
        WITH_NOTES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    let written = sqlx::query("INSERT INTO notes (text) VALUES ('written')")
        .execute(db.pool())
        .await;

    assert!(written.is_ok(), "{written:?}");
}

/// The schema of a release after the one [`another_process`] runs.
static NEWER_THAN_NOTES: &[Migration] = &[
    RELEASES_TABLE,
    NOTES,
    Migration::Sql("CREATE TABLE tags (name TEXT NOT NULL) STRICT"),
];

#[test_log::test(tokio::test)]
async fn a_migration_is_refused_while_another_process_has_the_database_open() {
    let work_dir = tempfile::tempdir().unwrap();
    let _other = another_process(work_dir.path(), false).await;

    let refused = Database::open_in(
        work_dir.path(),
        NEWER_THAN_NOTES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;

    let Err(e @ OpenError::OthersOpen) = refused else {
        panic!("{:?}", refused.map(|_| ()));
    };
    assert!(
        e.to_string()
            .contains("another Linewright process has the database open"),
        "{e}"
    );
}

#[test_log::test(tokio::test)]
async fn a_process_killed_with_sigkill_leaves_no_lock() {
    let work_dir = tempfile::tempdir().unwrap();
    let mut other = another_process(work_dir.path(), false).await;

    other.kill().await.unwrap();

    let db = Database::open_in(
        work_dir.path(),
        NEWER_THAN_NOTES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;
    assert!(db.is_ok(), "{:?}", db.map(|_| ()));
}

#[test_log::test(tokio::test)]
async fn a_handle_opens_a_current_schema_while_another_process_has_it_open() {
    let work_dir = tempfile::tempdir().unwrap();
    let _other = another_process(work_dir.path(), false).await;

    let db = Database::open_in(
        work_dir.path(),
        WITH_NOTES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;

    assert!(db.is_ok(), "{:?}", db.map(|_| ()));
}

#[test_log::test]
fn a_local_directory_is_on_no_network_filesystem() {
    let dir = tempfile::tempdir().unwrap();

    assert_eq!(network_filesystem(dir.path()), None);
}

#[test_log::test(tokio::test)]
async fn a_new_database_keeps_none_of_the_records_linewright_0_22_0_kept_in_files_and_leaves_them()
{
    let work_dir = tempfile::tempdir().unwrap();
    let files = [
        (
            "pull-requests.json",
            r#"{"12": {"commented": "2026-10-01T10:00:00Z"}}"#,
        ),
        (
            "automation-runs.json",
            r#"{"hourly": "2026-10-01T11:00:00Z"}"#,
        ),
        (
            "environment/state.json",
            r#"{"id": 3, "commit": "abc123", "at": "2026-10-01T10:00:00Z", "fingerprint": "f1f1"}"#,
        ),
        (
            "runs/items/1/triage-1.json",
            r#"{"item": 1, "stage": "triage", "n": 1, "started_at": "2026-10-14T12:00:00Z",
                "end": {"at": "2026-10-14T12:01:00Z", "ending": "done"}, "sessions": []}"#,
        ),
    ];
    for (path, text) in files {
        let path = work_dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    std::fs::create_dir_all(work_dir.path().join("environment/builds/3/repo")).unwrap();

    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let named = crate::environment::named(&db, "environment").await.unwrap();
    assert_eq!(
        (
            named.map(|built| built.id),
            crate::runs::Runs::new(db.clone())
                .read()
                .await
                .unwrap()
                .len(),
        ),
        (None, 0)
    );
    for (path, text) in files {
        assert_eq!(
            std::fs::read_to_string(work_dir.path().join(path)).unwrap(),
            text
        );
    }
}

/// The schema before ends of benchmark runs and the order of tasks were kept.
static BEFORE_ENDS_AND_ORDER: &[Migration] = MIGRATIONS.split_at(7).0;

#[test_log::test(tokio::test)]
async fn a_database_from_before_ends_and_order_were_kept_opens_with_ends_unknown_and_tasks_in_order()
 {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_ENDS_AND_ORDER,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO suites (name, stage) VALUES ('board', 'design'), ('rows', 'design');
         INSERT INTO cases (name, suite, run) VALUES ('lanes', 'board', '4/design-1'),
             ('stacks', 'rows', '5/design-1'), ('columns', 'board', '3/design-1');
         INSERT INTO experiments (id, suite, launched_at, repetitions, state)
             VALUES (1, 'board', '2026-11-17T12:00:00Z', 1, 'ended'),
                 (2, 'board', '2026-11-17T13:00:00Z', 1, 'open')",
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);

    let db = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    let tasks: Vec<String> =
        sqlx::query_scalar("SELECT name FROM tasks WHERE benchmark = 1 ORDER BY seq")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(tasks, ["lanes", "columns"]);
    let states: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT state, ended_at FROM benchmark_runs ORDER BY id")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(
        states,
        [("ended".to_owned(), None), ("open".to_owned(), None)]
    );
}

/// The schema of Linewright 0.24.0, which kept benchmarks as suites, tasks as
/// cases and benchmark runs as experiments.
static BEFORE_BENCHMARK_NAMES: &[Migration] = MIGRATIONS.split_at(9).0;

/// The files of a work directory that Linewright 0.24.0 left: the task
/// `lanes`, and benchmark run 1's copy of it, the output of its first trial
/// with its score and its scorer's record, the output of a trial left as its
/// scorer ran, and an environment of its trials.
const FILES_OF_0_24_0: [(&str, &str); 10] = [
    ("cases/lanes/case.json", r#"{"stage": "design"}"#),
    ("cases/lanes/criteria.md", "Lanes for each stage.\n"),
    (
        "experiments/1/.kept/cases/lanes/case.json",
        r#"{"stage": "design"}"#,
    ),
    (
        "experiments/1/.kept/configurations/short/config.toml",
        "model = \"short\"\n",
    ),
    ("experiments/1/as-is/lanes/1/case", "4/design-1\n"),
    (
        "experiments/1/as-is/lanes/1/judgement.json",
        r#"{"session": {"record": "judge/20261117T120000Z-judge"}}"#,
    ),
    (
        "experiments/1/as-is/lanes/1/judge/20261117T120000Z-judge/transcript.jsonl",
        "{}\n",
    ),
    ("experiments/1/short/lanes/3/case", "4/design-1\n"),
    (
        "experiments/1/short/lanes/3/judge/20261117T130000Z-judge/transcript.jsonl",
        "{}\n",
    ),
    ("replays/environments/abc123-f1f1/held", ""),
];

/// Writes [`FILES_OF_0_24_0`] into `work_dir`.
fn write_files_of_0_24_0(work_dir: &Path) {
    for (path, text) in FILES_OF_0_24_0 {
        let path = work_dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

/// The paths of the files under `dir`, relative to it, in order.
fn files_under(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, under: &Path, files: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, under, files);
            } else {
                files.push(path.strip_prefix(under).unwrap().display().to_string());
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, dir, &mut files);
    files.retain(|file| !file.starts_with("linewright.db"));
    files.sort();
    files
}

/// The files of [`FILES_OF_0_24_0`] at the paths this release keeps them,
/// with the task `lanes` as 1 and the configuration `short` as 2.
const FILES_UNDER_BENCHMARK_NAMES: [(&str, &str); 10] = [
    (
        "benchmark-runs/1/.kept/configurations/2/config.toml",
        "model = \"short\"\n",
    ),
    (
        "benchmark-runs/1/.kept/tasks/1/task.json",
        r#"{"stage": "design"}"#,
    ),
    (
        "benchmark-runs/1/1/1/1/judge/20261117T120000Z-judge/transcript.jsonl",
        "{}\n",
    ),
    (
        "benchmark-runs/1/1/1/1/score.json",
        r#"{"session": {"record": "judge/20261117T120000Z-judge"}}"#,
    ),
    ("benchmark-runs/1/1/1/1/task", "4/design-1\n"),
    (
        "benchmark-runs/1/2/1/3/scorer/20261117T130000Z-judge/transcript.jsonl",
        "{}\n",
    ),
    ("benchmark-runs/1/2/1/3/task", "4/design-1\n"),
    ("tasks/1/criteria.md", "Lanes for each stage.\n"),
    ("tasks/1/task.json", r#"{"stage": "design"}"#),
    ("trials/environments/abc123-f1f1/held", ""),
];

fn assert_files_under_benchmark_names(work_dir: &Path) {
    assert_eq!(
        files_under(work_dir),
        FILES_UNDER_BENCHMARK_NAMES.map(|(path, _)| path)
    );
    for (path, text) in FILES_UNDER_BENCHMARK_NAMES {
        assert_eq!(
            std::fs::read_to_string(work_dir.join(path)).unwrap(),
            text,
            "{path}"
        );
    }
}

/// Each task of `benchmark` in `db`, in its order, by its ID, its name and
/// its run, as its row keeps them.
async fn task_rows(db: &Database, benchmark: i64) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT CAST(id AS TEXT), name, CAST(run AS TEXT) FROM tasks WHERE benchmark = ?
            ORDER BY seq",
    )
    .bind(benchmark)
    .fetch_all(db.pool())
    .await
    .unwrap()
}

/// Each task of the benchmark run `id` in `db`, in its order, by its ID and
/// its name, also once removed, as its rows keep them.
async fn run_task_rows(db: &Database, id: i64) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT CAST(benchmark_run_tasks.task AS TEXT),
                COALESCE(tasks.name, removed_tasks.name)
            FROM benchmark_run_tasks
            LEFT JOIN tasks ON tasks.id = benchmark_run_tasks.task
            LEFT JOIN removed_tasks ON removed_tasks.id = benchmark_run_tasks.task
            WHERE benchmark_run = ? ORDER BY benchmark_run_tasks.seq",
    )
    .bind(id)
    .fetch_all(db.pool())
    .await
    .unwrap()
}

/// A trial's row: its state, its run's
/// outcome, money and seconds, its correctness and leak, and why it has no
/// score.
type TrialRow = (
    String,
    Option<String>,
    Option<f64>,
    Option<f64>,
    Option<String>,
    Option<bool>,
    Option<String>,
);

/// Each trial of the benchmark run `id` in `db`, in the order of its
/// repetition, its task and its configuration, as its row keeps it.
async fn trial_rows(db: &Database, id: i64) -> Vec<TrialRow> {
    sqlx::query_as(
        "SELECT state, outcome, money, seconds, correctness, leak, unscored FROM trials
            WHERE benchmark_run = ? ORDER BY repetition, task_seq, configuration_seq",
    )
    .bind(id)
    .fetch_all(db.pool())
    .await
    .unwrap()
}

#[test_log::test(tokio::test)]
async fn a_work_directory_of_0_24_0_opens_with_its_suites_cases_and_experiments_as_benchmarks_tasks_and_benchmark_runs()
 {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_BENCHMARK_NAMES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO suites (name, stage) VALUES ('board', 'design'), ('rows', 'triage');
         INSERT INTO cases (name, suite, run, seq) VALUES ('lanes', 'board', '4/design-1', 1),
             ('columns', 'board', '3/design-1', 2), ('stacks', 'rows', '5/triage-1', 1);
         INSERT INTO experiments (id, suite, launched_at, repetitions, state, ended_at)
             VALUES (1, 'board', '2026-11-17T12:00:00Z', 8, 'open', NULL),
                 (2, 'board', '2026-11-17T13:00:00Z', 1, 'ended', '2026-11-17T14:00:00Z');
         INSERT INTO experiment_cases (experiment, seq, name)
             VALUES (1, 0, 'lanes'), (2, 0, 'columns');
         INSERT INTO experiment_configurations (experiment, seq, name)
             VALUES (1, 0, 'as-is'), (1, 1, 'short'), (2, 0, 'as-is');
         INSERT INTO trials (experiment, repetition, case_seq, configuration_seq, state,
                 outcome, money, seconds, correctness, leak, judge_money, unjudged, reason)
             VALUES (1, 1, 0, 0, 'judged', 'done', 1.5, 60.0, 'pass', 0, 0.25, NULL, NULL),
                 (1, 1, 0, 1, 'judged', 'handed-back', NULL, 30.0, 'fail', 1, NULL, NULL, NULL),
                 (1, 2, 0, 0, 'unjudged', 'failed', 0.5, 10.0, NULL, NULL, NULL, 'outcome', NULL),
                 (1, 2, 0, 1, 'unjudged', 'done', 0.75, 20.0, NULL, NULL, 0.125, 'judge',
                     'it gave up'),
                 (1, 3, 0, 0, 'unjudged', NULL, NULL, NULL, NULL, NULL, NULL, 'cancelled', NULL),
                 (1, 3, 0, 1, 'judging', 'done', 2.0, 40.0, NULL, NULL, NULL, NULL, NULL),
                 (1, 4, 0, 0, 'replayed', 'handed-back', 1.0, 50.0, NULL, NULL, NULL, NULL, NULL),
                 (1, 4, 0, 1, 'replaying', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL),
                 (1, 5, 0, 0, 'pending', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);
         INSERT INTO environments (dir) VALUES ('replays/environments/abc123-f1f1'),
             ('environment');",
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);
    write_files_of_0_24_0(work_dir.path());

    let db = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    let benchmarks = crate::benchmarks::Benchmarks::new(db.clone());
    let listed: Vec<(String, usize)> = benchmarks
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|listed| (listed.benchmark.name.to_string(), listed.tasks))
        .collect();
    assert_eq!(listed, [("board".into(), 2), ("rows".into(), 1)]);
    let tasks: Vec<(String, String)> = task_rows(&db, 1)
        .await
        .into_iter()
        .map(|(_, name, run)| (name, run))
        .collect();
    assert_eq!(
        tasks,
        [
            ("lanes".into(), "4/design-1".into()),
            ("columns".into(), "3/design-1".into())
        ]
    );
    let benchmark_runs: Vec<(i64, i64, String, Option<String>)> =
        sqlx::query_as("SELECT id, benchmark, state, ended_at FROM benchmark_runs ORDER BY id")
            .fetch_all(db.pool())
            .await
            .unwrap();
    assert_eq!(
        benchmark_runs,
        [
            (1, 1, "open".into(), None),
            (2, 1, "ended".into(), Some("2026-11-17T14:00:00Z".into()))
        ]
    );
    let configurations: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM benchmark_run_configurations WHERE benchmark_run = 1 ORDER BY seq",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(configurations, ["as-is", "short"]);
    let some = |text: &str| Some(text.to_owned());
    assert_eq!(
        trial_rows(&db, 1).await,
        [
            (
                "scored".into(),
                some("done"),
                Some(1.5),
                Some(60.0),
                some("pass"),
                Some(false),
                None
            ),
            (
                "scored".into(),
                some("handed-back"),
                None,
                Some(30.0),
                some("fail"),
                Some(true),
                None
            ),
            (
                "unscored".into(),
                some("failed"),
                Some(0.5),
                Some(10.0),
                None,
                None,
                some("outcome")
            ),
            (
                "unscored".into(),
                some("done"),
                Some(0.75),
                Some(20.0),
                None,
                None,
                some("scorer")
            ),
            (
                "unscored".into(),
                None,
                None,
                None,
                None,
                None,
                some("cancelled")
            ),
            (
                "scoring".into(),
                some("done"),
                Some(2.0),
                Some(40.0),
                None,
                None,
                None
            ),
            (
                "ran".into(),
                some("handed-back"),
                Some(1.0),
                Some(50.0),
                None,
                None,
                None
            ),
            ("running".into(), None, None, None, None, None, None),
            ("pending".into(), None, None, None, None, None, None),
        ]
    );
    let environments: Vec<String> = sqlx::query_scalar("SELECT dir FROM environments ORDER BY dir")
        .fetch_all(db.pool())
        .await
        .unwrap();
    assert_eq!(
        environments,
        ["environment", "trials/environments/abc123-f1f1"]
    );
    assert_files_under_benchmark_names(work_dir.path());
}

#[test_log::test(tokio::test)]
async fn a_move_of_the_work_directory_that_fails_leaves_the_schema_as_it_was_and_the_next_open_finishes_it()
 {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_BENCHMARK_NAMES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO suites (name, stage) VALUES ('board', 'design');
         INSERT INTO cases (name, suite, run, seq) VALUES ('lanes', 'board', '4/design-1', 1);
         INSERT INTO experiments (id, suite, launched_at, repetitions, state, ended_at)
             VALUES (1, 'board', '2026-11-17T12:00:00Z', 3, 'ended', '2026-11-17T14:00:00Z');
         INSERT INTO experiment_cases (experiment, seq, name) VALUES (1, 0, 'lanes');
         INSERT INTO experiment_configurations (experiment, seq, name)
             VALUES (1, 0, 'as-is'), (1, 1, 'short');",
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);
    write_files_of_0_24_0(work_dir.path());
    let in_the_way = work_dir.path().join("experiments/1/.kept/tasks");
    std::fs::write(&in_the_way, "").unwrap();

    let failed = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;

    let Err(OpenError::Failed(e)) = failed else {
        panic!("{:?}", failed.map(|_| ()));
    };
    let message = format!("{e:#}");
    assert!(
        message.contains(".kept/cases and ") && message.contains(".kept/tasks exist"),
        "{message}"
    );
    let unchanged = Database::open_in(
        work_dir.path(),
        BEFORE_BENCHMARK_NAMES,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    let suites: Vec<String> = sqlx::query_scalar("SELECT name FROM suites")
        .fetch_all(unchanged.pool())
        .await
        .unwrap();
    assert_eq!(suites, ["board"]);
    drop(unchanged);
    std::fs::remove_file(work_dir.path().join("benchmark-runs/1/.kept/tasks")).unwrap();
    let db = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    let benchmarks: Vec<String> = crate::benchmarks::Benchmarks::new(db)
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|listed| listed.benchmark.name.to_string())
        .collect();
    assert_eq!(benchmarks, ["board"]);
    assert_files_under_benchmark_names(work_dir.path());
}

/// The schema of the release before benchmarks and tasks had IDs.
static BEFORE_IDS: &[Migration] = MIGRATIONS.split_at(12).0;

/// Opens a database in `work_dir` with the schema [`BEFORE_IDS`] makes, and
/// keeps `rows` in it.
async fn before_ids(work_dir: &Path, rows: &'static str) {
    let before = Database::open_in(
        work_dir,
        BEFORE_IDS,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap_or_else(|e| panic!("opening the database: {e:#}"));
    sqlx::raw_sql(rows)
        .execute(before.pool())
        .await
        .unwrap_or_else(|e| panic!("keeping the rows: {e}"));
}

/// The rows of a work directory before IDs: the benchmarks `board` and
/// `rows`; the tasks `lanes`, `stacks` and `columns`, captured in that order;
/// and benchmark run 1 on `board`, launched on `lanes` and on `gone`, a task
/// since removed, under `as-is` and `short`.
const ROWS_BEFORE_IDS: &str = "INSERT INTO benchmarks (name, stage)
        VALUES ('board', 'design'), ('rows', 'triage');
    INSERT INTO tasks (name, benchmark, run, seq) VALUES ('lanes', 'board', '4/design-1', 1),
        ('stacks', 'rows', '5/triage-1', 1), ('columns', 'board', '3/design-1', 2);
    INSERT INTO benchmark_runs (id, benchmark, launched_at, repetitions, state, ended_at)
        VALUES (1, 'board', '2026-11-17T12:00:00Z', 1, 'ended', '2026-11-17T14:00:00Z');
    INSERT INTO benchmark_run_tasks (benchmark_run, seq, name) VALUES (1, 0, 'lanes'), (1, 1, 'gone');
    INSERT INTO benchmark_run_configurations (benchmark_run, seq, name)
        VALUES (1, 0, 'as-is'), (1, 1, 'short');
    INSERT INTO trials (benchmark_run, repetition, task_seq, configuration_seq, state,
            outcome, money, seconds, correctness, leak, scorer_money, unscored, reason)
        VALUES (1, 1, 0, 0, 'scored', 'done', 1.5, 60.0, 'pass', 0, 0.25, NULL, NULL),
            (1, 1, 0, 1, 'unscored', 'failed', 0.5, 10.0, NULL, NULL, NULL, 'outcome', NULL),
            (1, 1, 1, 0, 'unscored', NULL, NULL, NULL, NULL, NULL, NULL, 'cancelled', NULL),
            (1, 1, 1, 1, 'unscored', NULL, NULL, NULL, NULL, NULL, NULL, 'cancelled', NULL);";

/// The files of the work directory of [`ROWS_BEFORE_IDS`], each holding its
/// own path.
const FILES_BEFORE_IDS: [&str; 10] = [
    "tasks/lanes/criteria.md",
    "tasks/stacks/criteria.md",
    "tasks/columns/criteria.md",
    "benchmark-runs/1/.kept/tasks/lanes/criteria.md",
    "benchmark-runs/1/.kept/tasks/gone/criteria.md",
    "benchmark-runs/1/.kept/configurations/short/config.toml",
    "benchmark-runs/1/as-is/lanes/1/task",
    "benchmark-runs/1/short/lanes/1/task",
    "benchmark-runs/1/as-is/gone/1/task",
    "trials/environments/abc123-f1f1/held",
];

/// Writes each of `paths` under `work_dir`, holding its path.
fn write_own_paths(work_dir: &Path, paths: &[&str]) {
    for path in paths {
        let file = work_dir.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, path).unwrap();
    }
}

/// The files under `work_dir`, each with what it holds.
fn files_with_text(work_dir: &Path) -> Vec<(String, String)> {
    files_under(work_dir)
        .into_iter()
        .map(|file| {
            let text = std::fs::read_to_string(work_dir.join(&file)).unwrap();
            (file, text)
        })
        .collect()
}

/// What [`FILES_BEFORE_IDS`] are at once each is at its ID's path, with what
/// they held.
fn files_by_ids() -> Vec<(String, String)> {
    let mut files: Vec<(String, String)> = [
        ("tasks/1/criteria.md", "tasks/lanes/criteria.md"),
        ("tasks/2/criteria.md", "tasks/stacks/criteria.md"),
        ("tasks/3/criteria.md", "tasks/columns/criteria.md"),
        (
            "benchmark-runs/1/.kept/tasks/1/criteria.md",
            "benchmark-runs/1/.kept/tasks/lanes/criteria.md",
        ),
        (
            "benchmark-runs/1/.kept/tasks/4/criteria.md",
            "benchmark-runs/1/.kept/tasks/gone/criteria.md",
        ),
        (
            "benchmark-runs/1/.kept/configurations/2/config.toml",
            "benchmark-runs/1/.kept/configurations/short/config.toml",
        ),
        (
            "benchmark-runs/1/1/1/1/task",
            "benchmark-runs/1/as-is/lanes/1/task",
        ),
        (
            "benchmark-runs/1/2/1/1/task",
            "benchmark-runs/1/short/lanes/1/task",
        ),
        (
            "benchmark-runs/1/1/4/1/task",
            "benchmark-runs/1/as-is/gone/1/task",
        ),
        (
            "trials/environments/abc123-f1f1/held",
            "trials/environments/abc123-f1f1/held",
        ),
    ]
    .into_iter()
    .map(|(path, text)| (path.to_string(), text.to_string()))
    .collect();
    files.sort();
    files
}

#[test_log::test(tokio::test)]
async fn a_work_directory_from_before_ids_opens_with_each_benchmark_task_copy_and_output_at_its_id()
{
    let work_dir = tempfile::tempdir().unwrap();
    before_ids(work_dir.path(), ROWS_BEFORE_IDS).await;
    write_own_paths(work_dir.path(), &FILES_BEFORE_IDS);

    let db = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    assert_eq!(files_with_text(work_dir.path()), files_by_ids());
    let benchmarks = crate::benchmarks::Benchmarks::new(db.clone());
    let listed: Vec<(String, String)> = benchmarks
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|listed| {
            (
                listed.benchmark.id.to_string(),
                listed.benchmark.name.to_string(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [("1".into(), "board".into()), ("2".into(), "rows".into())]
    );
    let tasks: Vec<(String, String, String)> = task_rows(&db, 1)
        .await
        .into_iter()
        .map(|(id, name, _)| {
            let criteria =
                std::fs::read_to_string(work_dir.path().join(format!("tasks/{id}/criteria.md")))
                    .unwrap();
            (id, name, criteria)
        })
        .collect();
    assert_eq!(
        tasks,
        [
            ("1".into(), "lanes".into(), "tasks/lanes/criteria.md".into()),
            (
                "3".into(),
                "columns".into(),
                "tasks/columns/criteria.md".into()
            )
        ]
    );
    assert_eq!(
        run_task_rows(&db, 1).await,
        [("1".into(), "lanes".into()), ("4".into(), "gone".into())]
    );
    let benchmark: i64 = sqlx::query_scalar("SELECT benchmark FROM benchmark_runs WHERE id = 1")
        .fetch_one(db.pool())
        .await
        .unwrap();
    let configurations: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM benchmark_run_configurations WHERE benchmark_run = 1 ORDER BY seq",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(
        (benchmark, configurations, trial_rows(&db, 1).await.len()),
        (1, vec!["as-is".to_owned(), "short".to_owned()], 4)
    );
    assert_eq!(
        benchmarks
            .removed_task("4".parse().unwrap())
            .await
            .unwrap()
            .map(|removed| removed.name.to_string()),
        Some("gone".into())
    );
}

#[test_log::test(tokio::test)]
async fn a_task_named_as_another_tasks_id_moves_to_its_own_id() {
    let work_dir = tempfile::tempdir().unwrap();
    before_ids(
        work_dir.path(),
        "INSERT INTO benchmarks (name, stage) VALUES ('board', 'design');
         INSERT INTO tasks (name, benchmark, run, seq) VALUES ('a', 'board', '1/design-1', 1),
             ('5', 'board', '2/design-1', 2), ('b', 'board', '3/design-1', 3),
             ('c', 'board', '4/design-1', 4), ('2', 'board', '5/design-1', 5);",
    )
    .await;
    write_own_paths(
        work_dir.path(),
        &[
            "tasks/a/criteria.md",
            "tasks/5/criteria.md",
            "tasks/b/criteria.md",
            "tasks/c/criteria.md",
            "tasks/2/criteria.md",
        ],
    );

    let _db = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    assert_eq!(
        files_with_text(work_dir.path()),
        [
            ("tasks/1/criteria.md", "tasks/a/criteria.md"),
            ("tasks/2/criteria.md", "tasks/5/criteria.md"),
            ("tasks/3/criteria.md", "tasks/b/criteria.md"),
            ("tasks/4/criteria.md", "tasks/c/criteria.md"),
            ("tasks/5/criteria.md", "tasks/2/criteria.md"),
        ]
        .map(|(path, text)| (path.to_string(), text.to_string()))
    );
}

#[test_log::test(tokio::test)]
async fn a_move_to_ids_that_fails_part_way_leaves_the_schema_as_it_was_and_the_next_open_finishes_it()
 {
    let work_dir = tempfile::tempdir().unwrap();
    before_ids(work_dir.path(), ROWS_BEFORE_IDS).await;
    write_own_paths(work_dir.path(), &FILES_BEFORE_IDS);
    let in_the_way = work_dir.path().join("benchmark-runs/1/2");
    std::fs::write(&in_the_way, "").unwrap();

    let failed = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;

    let Err(OpenError::Failed(e)) = failed else {
        panic!("{:?}", failed.map(|_| ()));
    };
    assert!(format!("{e:#}").contains("benchmark-runs/1/2"), "{e:#}");
    let unchanged = Database::open_in(
        work_dir.path(),
        BEFORE_IDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    let benchmarks: Vec<String> = sqlx::query_scalar("SELECT name FROM benchmarks")
        .fetch_all(unchanged.pool())
        .await
        .unwrap();
    assert_eq!(benchmarks, ["board", "rows"]);
    drop(unchanged);
    std::fs::remove_file(&in_the_way).unwrap();
    let db = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    assert_eq!(files_with_text(work_dir.path()), files_by_ids());
    let names: Vec<String> = run_task_rows(&db, 1)
        .await
        .into_iter()
        .map(|(_, name)| name)
        .collect();
    assert_eq!(names, ["lanes", "gone"]);
}

/// A later change of the schema that makes `tasks` again, as it is.
const TASKS_MADE_AGAIN: Migration = Migration::Sql(
    "CREATE TABLE tasks_again (
        id INTEGER PRIMARY KEY CHECK (id > 0),
        benchmark INTEGER NOT NULL REFERENCES benchmarks (id),
        name TEXT NOT NULL,
        run TEXT NOT NULL,
        seq INTEGER NOT NULL CHECK (seq > 0),
        UNIQUE (benchmark, seq),
        UNIQUE (benchmark, name)
    ) STRICT;
    INSERT INTO tasks_again SELECT * FROM tasks;
    DROP TABLE tasks;
    ALTER TABLE tasks_again RENAME TO tasks;",
);

/// Keeps a task named `name` captured from `run` in `benchmark`, built in
/// the work directory of `benchmarks`.
async fn kept_task(
    benchmarks: &crate::benchmarks::Benchmarks,
    benchmark: &linewright_core::benchmarks::Benchmark,
    name: &str,
) -> linewright_core::benchmarks::TaskId {
    std::fs::create_dir_all(benchmarks.tasks_dir()).unwrap();
    let built = tempfile::tempdir_in(benchmarks.tasks_dir()).unwrap();
    std::fs::write(built.path().join("criteria.md"), name).unwrap();
    let kept = benchmarks
        .keep_task(
            &linewright_core::benchmarks::ChosenBenchmark::Existing(benchmark.clone()),
            &name.parse().unwrap(),
            &RunId::new(4).unwrap(),
            built.path(),
        )
        .await
        .unwrap_or_else(|e| panic!("keeping the task: {e:#}"));
    let _moved = built.keep();
    kept.id
}

#[test_log::test(tokio::test)]
async fn a_tasks_id_is_never_given_again_after_its_removal_nor_after_tasks_is_made_again() {
    let work_dir = tempfile::tempdir().unwrap();
    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();
    let benchmarks = crate::benchmarks::Benchmarks::new(db);
    let board = benchmarks
        .make(
            &"board".parse().unwrap(),
            &linewright_core::task::Target::Stage("design".parse().unwrap()),
        )
        .await
        .unwrap();
    kept_task(&benchmarks, &board, "lanes").await;
    let columns = kept_task(&benchmarks, &board, "columns").await;
    benchmarks.remove_task(board.id, columns).await.unwrap();

    let after_removal = kept_task(&benchmarks, &board, "rows").await;
    drop(benchmarks);
    let made_again: &'static [Migration] = Box::leak(
        MIGRATIONS
            .iter()
            .copied()
            .chain([TASKS_MADE_AGAIN])
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let again = crate::benchmarks::Benchmarks::new(
        Database::open_in(
            work_dir.path(),
            made_again,
            Absent::Leave,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap(),
    );
    again.remove_task(board.id, after_removal).await.unwrap();
    let after_made_again = kept_task(&again, &board, "stacks").await;

    assert_eq!(
        [columns, after_removal, after_made_again].map(|id| id.to_string()),
        ["2", "3", "4"]
    );
}

#[test_log::test(tokio::test)]
async fn a_task_gets_no_id_that_names_a_directory_of_no_task() {
    let work_dir = tempfile::tempdir().unwrap();
    before_ids(
        work_dir.path(),
        "INSERT INTO benchmarks (name, stage) VALUES ('board', 'design');
         INSERT INTO tasks (name, benchmark, run, seq) VALUES ('lanes', 'board', '1/design-1', 1),
             ('columns', 'board', '2/design-1', 2);",
    )
    .await;
    write_own_paths(
        work_dir.path(),
        &[
            "tasks/1/criteria.md",
            "tasks/lanes/criteria.md",
            "tasks/columns/criteria.md",
        ],
    );

    let db = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    assert_eq!(
        files_with_text(work_dir.path()),
        [
            ("tasks/1/criteria.md", "tasks/1/criteria.md"),
            ("tasks/2/criteria.md", "tasks/lanes/criteria.md"),
            ("tasks/3/criteria.md", "tasks/columns/criteria.md"),
        ]
        .map(|(path, text)| (path.to_string(), text.to_string()))
    );
    let tasks: Vec<(String, String)> = task_rows(&db, 1)
        .await
        .into_iter()
        .map(|(id, name, _)| (id, name))
        .collect();
    assert_eq!(
        tasks,
        [("2".into(), "lanes".into()), ("3".into(), "columns".into())]
    );
}

#[test_log::test(tokio::test)]
async fn moves_left_part_way_are_not_carried_on_once_the_database_gives_others() {
    let work_dir = tempfile::tempdir().unwrap();
    before_ids(work_dir.path(), ROWS_BEFORE_IDS).await;
    write_own_paths(work_dir.path(), &FILES_BEFORE_IDS);
    let in_the_way = work_dir.path().join("benchmark-runs/1/2");
    std::fs::write(&in_the_way, "").unwrap();
    let failed = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests()).await;
    assert!(failed.is_err(), "{:?}", failed.map(|_| ()));
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_IDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql("DELETE FROM tasks WHERE name = 'stacks'")
        .execute(before.pool())
        .await
        .unwrap();
    drop(before);
    std::fs::remove_file(&in_the_way).unwrap();

    let refused = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests()).await;

    let Err(OpenError::Failed(e)) = refused else {
        panic!("{:?}", refused.map(|_| ()));
    };
    assert!(
        format!("{e:#}").contains("are not those the database gives now"),
        "{e:#}"
    );
    assert!(work_dir.path().join("benchmark-runs/1/1/1/1/task").exists());
}

/// The schema before an automation was named by its path.
static BEFORE_AUTOMATION_PATHS: &[Migration] = MIGRATIONS.split_at(16).0;

#[test_log::test(tokio::test)]
async fn a_database_from_before_automations_were_named_by_their_paths_opens_with_each_run_kept() {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_AUTOMATION_PATHS,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO automation_schedules (name, last_scheduled_run)
             VALUES ('weekly', '2026-11-16T06:00:00Z');
         INSERT INTO runs (kind, automation, n, started_by, started_at)
             VALUES ('automation', 'weekly', 3, 'hand', '2026-11-16T09:00:00Z');
         INSERT INTO runs (kind, item, stage, n, started_at)
             VALUES ('item', 7, 'triage', 1, '2026-11-16T10:00:00Z')",
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);

    let db = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM runs ORDER BY id")
        .fetch_all(db.pool())
        .await
        .unwrap();
    assert_eq!(ids, [1, 2]);
}

static BEFORE_WORKFLOW_RUN_TRIGGERS: &[Migration] = MIGRATIONS.split_at(17).0;

#[test_log::test(tokio::test)]
async fn a_database_from_before_workflow_run_triggers_opens_with_its_runs_sessions_and_inputs() {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_WORKFLOW_RUN_TRIGGERS,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO runs (id, kind, automation, n, started_by, started_at, ended_at, ending)
             VALUES (1, 'automation', 'weekly.md', 3, 'hand', '2026-11-16T09:00:00Z',
                 '2026-11-16T09:10:00Z', 'done');
         INSERT INTO runs (id, kind, item, stage, n, started_at)
             VALUES (2, 'item', 7, 'triage', 1, '2026-11-16T10:00:00Z');
         INSERT INTO sessions (run, seq, dir) VALUES (2, 0, 'sessions/issue-7/1');
         INSERT INTO run_inputs (run, input) VALUES (2, '{}')",
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);

    let db = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    let read: Vec<(i64, Option<i64>, i64)> = sqlx::query_as(
        "SELECT id, item, (SELECT count(*) FROM sessions WHERE run = runs.id) FROM runs
            ORDER BY id DESC",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(read, [(2, Some(7), 1), (1, None, 0)]);
    sqlx::query("DELETE FROM runs WHERE id = 2")
        .execute(db.pool())
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(left, 0, "a run's sessions go with it");
}

static BEFORE_CLEAN_NAMES: &[Migration] = MIGRATIONS.split_at(18).0;

#[test_log::test(tokio::test)]
async fn a_database_from_before_names_were_clean_opens_with_each_name_clean_or_named_by_its_kind_and_id()
 {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_CLEAN_NAMES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO benchmarks (id, name, stage) VALUES (1, 'board', 'design'),
            (2, ' board ', 'design'), (3, 'two' || char(10) || 'lines', 'triage'),
            (4, char(8203), 'triage'), (5, 'Benchmark 4', 'triage');
        INSERT INTO tasks (id, benchmark, name, run, seq) VALUES (1, 1, 'lanes', '4/design-1', 1),
            (2, 1, 'lanes  ', '5/design-1', 2), (3, 3, 'lanes  ', '6/triage-1', 1),
            (6, 1, 'sta' || char(173) || 'cks', '7/design-1', 3);
        INSERT INTO removed_tasks (id, benchmark, name) VALUES (4, 1, char(7)),
            (5, 1, 'gone' || char(9) || 'away');
        INSERT INTO benchmark_runs (id, benchmark, launched_at, repetitions, state)
            VALUES (1, 1, '2026-11-17T12:00:00Z', 1, 'open');
        INSERT INTO benchmark_run_tasks (benchmark_run, seq, task) VALUES (1, 0, 1), (1, 1, 4);
        INSERT INTO benchmark_run_configurations (benchmark_run, seq, name)
            VALUES (1, 0, 'as-is'), (1, 1, 'short' || char(9)), (1, 2, 'short'),
                (1, 3, char(57344)), (1, 4, ' as-is');",
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);

    let db = Database::open_in(
        work_dir.path(),
        &KEEPING_RECORDS,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    let benchmarks = crate::benchmarks::Benchmarks::new(db.clone());
    let mut listed: Vec<(String, String)> = benchmarks
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|listed| {
            (
                listed.benchmark.id.to_string(),
                listed.benchmark.name.to_string(),
            )
        })
        .collect();
    listed.sort();
    assert_eq!(
        listed,
        [
            ("1".into(), "board".into()),
            ("2".into(), "Benchmark 2".into()),
            ("3".into(), "two lines".into()),
            ("4".into(), "Benchmark 4 (2)".into()),
            ("5".into(), "Benchmark 4".into()),
        ]
    );
    let tasks_of = async |benchmark: i64| {
        task_rows(&db, benchmark)
            .await
            .into_iter()
            .map(|(id, name, _)| (id, name))
            .collect::<Vec<(String, String)>>()
    };
    assert_eq!(
        tasks_of(1).await,
        [
            ("1".into(), "lanes".into()),
            ("2".into(), "Task 2".into()),
            ("6".into(), "stacks".into())
        ]
    );
    assert_eq!(tasks_of(3).await, [("3".into(), "lanes".into())]);
    for (task, name) in [("4", "Task 4"), ("5", "gone away")] {
        assert_eq!(
            benchmarks
                .removed_task(task.parse().unwrap())
                .await
                .unwrap()
                .map(|removed| removed.name.to_string()),
            Some(name.into())
        );
    }
    let configurations: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM benchmark_run_configurations WHERE benchmark_run = 1 ORDER BY seq",
    )
    .fetch_all(db.pool())
    .await
    .unwrap();
    assert_eq!(
        configurations,
        [
            "as-is",
            "Configuration 2",
            "short",
            "Configuration 4",
            "Configuration 5"
        ]
    );
}

static BEFORE_SIGN_IN_PURPOSES: &[Migration] = MIGRATIONS.split_at(21).0;

#[test_log::test(tokio::test)]
async fn a_sign_in_begun_before_sign_ins_had_purposes_is_for_its_screen_or_the_request_of_its_consent()
 {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_SIGN_IN_PURPOSES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    let begun = [
        ("screen", "/runs"),
        ("consent", "/oauth/authorize?waiting=handle"),
        ("not consent", "/oauth/authorize?waiting=handle&more"),
    ];
    for (state, return_to) in begun {
        sqlx::query(
            "INSERT INTO pending_sign_ins
                 (state, browser, provider, verifier, nonce, return_to, expires_at)
                 VALUES (?, ?, 'github', 'verifier', 'nonce', ?, '2026-11-23T10:10:00Z')",
        )
        .bind(hashed(state))
        .bind(hashed("browser"))
        .bind(return_to)
        .execute(before.pool())
        .await
        .unwrap();
    }
    drop(before);

    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let sign_ins = SignIns::new(db);
    let mut taken = Vec::new();
    for (state, _) in begun {
        let pending = sign_ins
            .take(
                Provider::GitHub,
                state,
                Some("browser"),
                "2026-11-23T10:00:00Z".parse().unwrap(),
            )
            .await
            .unwrap()
            .expect("the sign-in begun before");
        taken.push(pending.after);
    }
    assert_eq!(
        taken,
        [
            After::Screen("/runs".into()),
            After::Authorization("handle".into()),
            After::Screen("/oauth/authorize?waiting=handle&more".into()),
        ]
    );
}

static BEFORE_USED_REFRESH_TOKENS: &[Migration] = MIGRATIONS.split_at(22).0;

/// Each refresh token a release before kept as previous or retired is a used
/// one, whose use ends its authorization, and a current one still works.
#[test_log::test(tokio::test)]
async fn a_database_from_before_refresh_tokens_were_current_or_used_opens_with_each_earlier_one_used()
 {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_USED_REFRESH_TOKENS,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO people (id, provider, subject, shown_as, role, state, signed_in_at)
            VALUES (1, 'google', 's', 'vera@example.com', 'viewer', 'enabled',
                '2026-11-20T12:00:00Z');
        INSERT INTO clients (id, registration, redirect_uris, registered_at)
            VALUES ('c-1', 'dynamic', '[\"http://127.0.0.1:5000/cb\"]', '2026-11-20T12:00:00Z');
        INSERT INTO authorizations (id, person, client, redirect_uri, resource, allowed_at, ends_at)
            VALUES (1, 1, 'c-1', 'http://127.0.0.1:5000/cb', 'https://lw.example.com/mcp',
                '2026-11-20T12:00:00Z', '2026-12-20T12:00:00Z'),
            (2, 1, 'c-1', 'http://127.0.0.1:5000/cb', 'https://lw.example.com/mcp',
                '2026-11-20T12:00:00Z', '2026-12-20T12:00:00Z'),
            (3, 1, 'c-1', 'http://127.0.0.1:5000/cb', 'https://lw.example.com/mcp',
                '2026-11-20T12:00:00Z', '2026-12-20T12:00:00Z');",
    )
    .execute(before.pool())
    .await
    .unwrap();
    for (token, authorization, state) in [
        ("previous", 1, "previous"),
        ("retired", 2, "retired"),
        ("current", 3, "current"),
    ] {
        sqlx::query("INSERT INTO refresh_tokens (hash, authorization, state) VALUES (?, ?, ?)")
            .bind(hashed(token))
            .bind(authorization)
            .bind(state)
            .execute(before.pool())
            .await
            .unwrap();
    }
    drop(before);

    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let server = Server::new(PublicUrl::parse("https://lw.example.com").unwrap());
    let now = parse_time("2026-11-21T12:00:00Z").unwrap();
    let tokens = Tokens::new(db.clone());
    let refresh = |token: &str| TokenRequest {
        grant: Grant::Refresh {
            token: token.into(),
        },
        client_id: ClientId::of("c-1".into()),
        resource: None,
    };
    let answer = async |token| tokens.answer(&refresh(token), &server, now).await.unwrap();

    assert_eq!(
        answer("previous").await.map_err(|e| e.error),
        Err("invalid_grant")
    );
    assert_eq!(
        answer("retired").await.map_err(|e| e.error),
        Err("invalid_grant")
    );
    assert!(answer("current").await.is_ok());
    let left: Vec<i64> = Authorizations::new(db)
        .list_of(PersonId::of_row(1), now)
        .await
        .unwrap()
        .iter()
        .map(|listed| listed.id.row())
        .collect();
    assert_eq!(left, [3], "the used ones' authorizations ended");
}

static BEFORE_ALLOWED_REQUESTS: &[Migration] = MIGRATIONS.split_at(24).0;

/// A request that waited for its person's sign-in before Consent came first is
/// asked again, and its handle signs no one in.
#[test_log::test(tokio::test)]
async fn a_request_signed_in_for_before_consent_came_first_is_asked_again() {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_ALLOWED_REQUESTS,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    for statement in [
        "INSERT INTO people (id, provider, subject, shown_as, role, state, signed_in_at)
            VALUES (1, 'google', '1', 'a@example.com', 'viewer', 'enabled', '2026-11-23T09:59:00Z')",
        "INSERT INTO clients (id, registration, name, redirect_uris, registered_at)
            VALUES ('agent', 'dynamic', 'My agent', '[\"http://127.0.0.1:5000/cb\"]',
                '2026-11-23T09:00:00Z')",
    ] {
        sqlx::query(statement).execute(before.pool()).await.unwrap();
    }
    sqlx::query(
        "INSERT INTO authorization_requests
            (hash, client, redirect_uri, challenge, state, person, signed_in_at, expires_at)
         VALUES (?, 'agent', 'http://127.0.0.1:5000/cb',
            'E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM', 's', 1, '2026-11-23T09:59:00Z',
            '2026-11-23T10:09:00Z')",
    )
    .bind(hashed("handle"))
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);

    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let requests = AuthorizationRequests::new(db);
    let now = "2026-11-23T10:00:00Z".parse().unwrap();
    let server = Server::new(PublicUrl::parse("https://linewright.example").unwrap());
    assert_eq!(
        requests
            .sign_in("handle", PersonId::of_row(1), &server, now)
            .await
            .unwrap(),
        None
    );
    let asked = requests.asked("handle", now).await.unwrap().expect("asked");
    assert_eq!(asked.client_name.as_deref(), Some("My agent"));
    assert!(requests.allow("handle", now).await.unwrap().is_some());
}

/// The migrations of this release, but with [`FIXED_STAGES_REMOVED`] in
/// place of the removal of the records of 0.27, and ending before the
/// removal of those of the builds after it, so that they keep the records
/// that they meet. The tests of the earlier changes open with these, to
/// check what each change makes of the records that it meets, as the upgrade
/// fails where one fails on them.
static KEEPING_RECORDS: std::sync::LazyLock<Vec<Migration>> = std::sync::LazyLock::new(|| {
    let mut migrations = MIGRATIONS.to_vec();
    migrations[SCHEMA_OF_0_27.len()] = Migration::Sql(FIXED_STAGES_REMOVED);
    migrations.truncate(BEFORE_UNRELEASED_RECORDS_REMOVED.len());
    migrations
});

/// The schema of 0.27.
static SCHEMA_OF_0_27: &[Migration] = MIGRATIONS.split_at(25).0;

/// A run of each ending 0.27 had, with sessions, and its benchmarks, tasks,
/// benchmark runs and trials, and rows in each table of its bookkeeping;
/// beside a person with a token and the environment, which are kept.
const ROWS_OF_0_27: &str = "
    INSERT INTO runs (id, kind, automation, n, started_by, started_at, ended_at, ending)
        VALUES (1, 'automation', 'weekly.md', 3, 'hand', '2026-11-16T09:00:00Z',
            '2026-11-16T09:10:00Z', 'done');
    INSERT INTO runs (id, kind, item, stage, n, started_at, ended_at, ending)
        VALUES (2, 'item', 7, 'triage', 1, '2026-11-16T10:00:00Z',
            '2026-11-16T10:10:00Z', 'handed-back');
    INSERT INTO runs (id, kind, item, stage, n, started_at, ended_at, ending)
        VALUES (3, 'item', 9, 'rework', 2, '2026-11-16T11:00:00Z',
            '2026-11-16T11:05:00Z', 'failed');
    INSERT INTO runs (id, kind, item, stage, n, started_at, ended_at, ending)
        VALUES (4, 'item', 8, 'design', 1, '2026-11-16T12:00:00Z',
            '2026-11-16T12:01:00Z', 'cancelled');
    INSERT INTO runs (id, kind, item, stage, n, started_at, ended_at, ending)
        VALUES (5, 'item', 10, 'implement', 1, '2026-11-16T13:00:00Z',
            '2026-11-16T13:01:00Z', 'usage-limit');
    INSERT INTO runs (id, kind, item, stage, n, started_at)
        VALUES (6, 'item', 11, 'design', 1, '2026-11-16T14:00:00Z');
    INSERT INTO runs (id, kind, automation, n, started_by, started_at, ended_at, ending)
        VALUES (7, 'automation', 'weekly.md', 4, 'schedule', '2026-11-16T15:00:00Z',
            '2026-11-16T15:10:00Z', 'failed');
    INSERT INTO runs (id, kind, item, stage, n, started_at, ended_at, ending)
        VALUES (8, 'item', 12, 'implement', 1, '2026-11-16T16:00:00Z',
            '2026-11-16T16:30:00Z', 'done');
    INSERT INTO sessions (run, seq, dir) VALUES (2, 0, 'sessions/issue-7/1');
    INSERT INTO sessions (run, seq, dir) VALUES (3, 0, 'sessions/issue-9/rework');
    INSERT INTO sessions (run, seq, dir) VALUES (8, 0, 'sessions/issue-12/1');
    INSERT INTO sessions (run, seq, dir) VALUES (8, 1, 'sessions/issue-12/2');
    INSERT INTO run_inputs (run, input) VALUES (2, '{}');
    INSERT INTO benchmarks (id, name, stage) VALUES (1, 'implements', 'implement');
    INSERT INTO benchmarks (id, name, stage) VALUES (2, 'designs', 'design');
    INSERT INTO tasks (id, name, benchmark, run, seq) VALUES (1, 'gadgets', 1, '12/implement-1', 1);
    INSERT INTO tasks (id, name, benchmark, run, seq) VALUES (2, 'widgets', 1, '7/triage-1', 2);
    INSERT INTO removed_tasks (id, benchmark, name) VALUES (3, 1, 'sprockets');
    UPDATE ids SET last = 2 WHERE of = 'benchmarks';
    UPDATE ids SET last = 3 WHERE of = 'tasks';
    INSERT INTO benchmark_runs (id, benchmark, launched_at, repetitions, state, ended_at)
        VALUES (1, 1, '2026-11-17T09:00:00Z', 1, 'ended', '2026-11-17T10:00:00Z');
    INSERT INTO benchmark_run_tasks (benchmark_run, seq, task) VALUES (1, 0, 1), (1, 1, 3);
    INSERT INTO benchmark_run_configurations (benchmark_run, seq, name) VALUES (1, 0, 'as-is');
    INSERT INTO trials (benchmark_run, repetition, task_seq, configuration_seq, state, outcome,
            money, seconds)
        VALUES (1, 1, 0, 0, 'ran', 'handed-back', 0.5, 60),
            (1, 1, 1, 0, 'ran', 'done', 0.25, 30);
    INSERT INTO kept (record) VALUES ('pull-records');
    INSERT INTO pull_records (pr, commented_at) VALUES (12, NULL), (13, '2026-11-16T06:00:00Z');
    INSERT INTO failed_merges (pr, seq, reason, at)
        VALUES (12, 0, 'conflicts', '2026-11-16T06:00:00Z');
    INSERT INTO automation_schedules (name, last_scheduled_run)
        VALUES ('weekly.md', '2026-11-16T06:00:00Z');
    INSERT INTO pushed_branches (name, recorded_at) VALUES ('7-gadgets', '2026-11-16T06:00:00Z');
    INSERT INTO adopted (record) VALUES ('pushed-branches');
    INSERT INTO workflow_attempts (run, attempt, workflow, run_created_at, completed_at,
            conclusion, branch, commit_sha, link)
        VALUES (40, 1, 'CI', '2026-11-16T06:00:00Z', '2026-11-16T06:10:00Z', 'success', 'main',
            'abc123', 'https://github.com/o/r/actions/runs/40');
    INSERT INTO automation_workflow_triggers (name, filters, since)
        VALUES ('weekly.md', '{}', '2026-11-16T06:00:00Z');
    INSERT INTO people (id, provider, subject, shown_as, role, state, signed_in_at)
        VALUES (1, 'github', '42', 'ada', 'manager', 'enabled', '2026-11-16T06:00:00Z');
    INSERT INTO browser_sessions (hash, person, expires_at)
        VALUES (X'01', 1, '2026-12-16T06:00:00Z');
    INSERT INTO clients (id, registration, redirect_uris, registered_at)
        VALUES ('client', 'dynamic', '[]', '2026-11-16T06:00:00Z');
    INSERT INTO authorizations (id, person, client, redirect_uri, resource, allowed_at, ends_at)
        VALUES (1, 1, 'client', 'http://127.0.0.1/back', 'https://lw.example/mcp',
            '2026-11-16T06:00:00Z', '2026-12-16T06:00:00Z');
    INSERT INTO access_tokens (hash, authorization, expires_at)
        VALUES (X'02', 1, '2026-11-16T07:00:00Z');
    INSERT INTO refresh_tokens (hash, authorization, state) VALUES (X'03', 1, 'current');
    INSERT INTO environments (dir, build, built_from, built_at, fingerprint, setup_command)
        VALUES ('environment', 1, 'abc123', '2026-11-16T06:00:00Z', 'f1f1', 1);";

/// The files of the records of [`ROWS_OF_0_27`] that go, under the work
/// directory.
const FILES_OF_0_27_REMOVED: [&str; 10] = [
    "benchmark-runs/1/.kept/configurations/1/config.toml",
    "benchmark-runs/1/.kept/tasks/1/task.json",
    "benchmark-runs/1/1/1/1/sessions/stage-implement/1/transcript.jsonl",
    "benchmark-runs/1/1/1/1/task",
    "sessions/issue-12/1/transcript.jsonl",
    "sessions/issue-7/1/attachments/shot.png",
    "sessions/issue-7/1/transcript.jsonl",
    "sessions/issue-9/rework/transcript.jsonl",
    "tasks/1/task.json",
    "tasks/2/criteria.md",
];

/// The files under the work directory that [`ROWS_OF_0_27`] keeps: the
/// environment, an environment of trials, a clone and a file of no record.
const FILES_OF_0_27_KEPT: [&str; 4] = [
    "clones/7-triage/README.md",
    "environment/builds/1/build.json",
    "notes.md",
    "trials/environments/abc123-f1f1/held",
];

/// A work directory of 0.27 with [`ROWS_OF_0_27`] and the files of
/// [`FILES_OF_0_27_REMOVED`] and [`FILES_OF_0_27_KEPT`].
async fn work_dir_of_0_27() -> tempfile::TempDir {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        SCHEMA_OF_0_27,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(ROWS_OF_0_27)
        .execute(before.pool())
        .await
        .unwrap();
    drop(before);
    write_own_paths(work_dir.path(), &FILES_OF_0_27_REMOVED);
    write_own_paths(work_dir.path(), &FILES_OF_0_27_KEPT);
    work_dir
}

/// What the upgrade logs for the records of [`ROWS_OF_0_27`] it removes.
const REMOVED_OF_0_27: [&str; 8] = [
    "the upgrade removed 8 runs, as this release cannot make them whole",
    "the upgrade removed 2 benchmarks, as this release cannot make them whole",
    "the upgrade removed 2 tasks, as this release cannot make them whole",
    "the upgrade removed 1 benchmark run, as this release cannot make them whole",
    "the upgrade removed 2 trials, as this release cannot make them whole",
    "the upgrade removed 9 rows of bookkeeping, as this release cannot make them whole",
    "the upgrade removed run 2 of #7, which waited",
    "the upgrade removed run 3 of #9, which had failed",
];

/// How many rows each of `tables` holds in `db`.
async fn rows_of(db: &Database, tables: &[&str]) -> Vec<(String, i64)> {
    let mut counts = Vec::new();
    for table in tables {
        let count: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
                .fetch_one(db.pool())
                .await
                .unwrap();
        counts.push(((*table).to_owned(), count));
    }
    counts
}

/// The tables of the runs, benchmarks, tasks, benchmark runs and trials
/// that the upgrade empties.
const REMOVED_TABLES: [&str; 16] = [
    "runs",
    "sessions",
    "run_inputs",
    "run_files",
    "run_stages",
    "run_outputs",
    "run_writes",
    "run_output_ends",
    "run_stage_inputs",
    "benchmarks",
    "tasks",
    "removed_tasks",
    "benchmark_runs",
    "benchmark_run_tasks",
    "benchmark_run_configurations",
    "trials",
];

/// The tables of the people, their access and the environment, which the
/// upgrade keeps.
const KEPT_TABLES: [&str; 7] = [
    "people",
    "browser_sessions",
    "clients",
    "authorizations",
    "access_tokens",
    "refresh_tokens",
    "environments",
];

/// Asserts that `db` keeps no run, benchmark, task, benchmark run or trial,
/// and one row of each of `kept`.
async fn assert_removed_and_kept(db: &Database, kept: &[&str]) {
    let removed = rows_of(db, &REMOVED_TABLES).await;
    assert!(removed.iter().all(|(_, count)| *count == 0), "{removed:?}");
    let kept = rows_of(db, kept).await;
    assert!(kept.iter().all(|(_, count)| *count == 1), "{kept:?}");
}

/// Asserts that the database in `work_dir` keeps no record of
/// [`ROWS_OF_0_27`] but its people, their access and the environment, and
/// that the work directory keeps only [`FILES_OF_0_27_KEPT`].
async fn assert_only_kept_of_0_27(work_dir: &Path, db: &Database) {
    assert_removed_and_kept(db, &KEPT_TABLES).await;
    assert_eq!(files_under(work_dir), FILES_OF_0_27_KEPT);
    for file in FILES_OF_0_27_KEPT {
        assert_eq!(std::fs::read_to_string(work_dir.join(file)).unwrap(), file);
    }
}

#[test_log::test(tokio::test)]
async fn a_database_of_0_27_opens_with_none_of_its_runs_benchmarks_or_bookkeeping_and_logs_them() {
    let work_dir = work_dir_of_0_27().await;
    let (log, _guard) = crate::testing::Log::capture();

    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    assert_only_kept_of_0_27(work_dir.path(), &db).await;
    let warnings = log.lines("WARN");
    assert!(just_these(&warnings, &REMOVED_OF_0_27), "{warnings:#?}");
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_schema WHERE type = 'table'")
            .fetch_all(db.pool())
            .await
            .unwrap();
    for gone in [
        "adopted",
        "automation_schedules",
        "automation_workflow_triggers",
        "failed_merges",
        "kept",
        "pull_records",
        "pushed_branches",
        "workflow_attempts",
    ] {
        assert!(
            !tables.iter().any(|table| table == gone),
            "{gone}: {tables:?}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn a_database_of_0_27_with_nothing_to_remove_logs_nothing() {
    let work_dir = tempfile::tempdir().unwrap();
    drop(
        Database::open_in(
            work_dir.path(),
            SCHEMA_OF_0_27,
            Absent::Make,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap(),
    );
    let (log, _guard) = crate::testing::Log::capture();

    let _db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    assert_eq!(log.lines("WARN"), Vec::<String>::new());
    assert_eq!(files_under(work_dir.path()), Vec::<String>::new());
}

/// The migrations of this release, and one that fails after them all.
static FAILING_AFTER_ALL: std::sync::LazyLock<Vec<Migration>> = std::sync::LazyLock::new(|| {
    let mut migrations = MIGRATIONS.to_vec();
    migrations.push(Migration::Sql(
        "INSERT INTO missing (text) VALUES ('fails')",
    ));
    migrations
});

#[test_log::test(tokio::test)]
async fn an_upgrade_from_0_27_that_fails_before_its_commit_removes_nothing_and_the_next_finishes_it()
 {
    let work_dir = work_dir_of_0_27().await;
    let (log, _guard) = crate::testing::Log::capture();

    let failed = Database::open_in(
        work_dir.path(),
        &FAILING_AFTER_ALL,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;

    assert!(failed.is_err(), "{:?}", failed.map(|_| ()));
    let unchanged = Database::open_in(
        work_dir.path(),
        SCHEMA_OF_0_27,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    let runs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM runs")
        .fetch_one(unchanged.pool())
        .await
        .unwrap();
    assert_eq!(runs, 8);
    drop(unchanged);
    let mut files: Vec<&str> = [FILES_OF_0_27_REMOVED.as_slice(), &FILES_OF_0_27_KEPT].concat();
    files.sort_unstable();
    let left: Vec<String> = files_under(work_dir.path())
        .into_iter()
        .filter(|file| !file.starts_with(".removing/"))
        .collect();
    assert_eq!(left, files);
    assert_eq!(log.lines("WARN"), Vec::<String>::new());

    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    assert_only_kept_of_0_27(work_dir.path(), &db).await;
    let warnings = log.lines("WARN");
    assert!(just_these(&warnings, &REMOVED_OF_0_27), "{warnings:#?}");
}

#[test_log::test(tokio::test)]
async fn an_upgrade_from_0_27_that_stops_after_its_commit_is_finished_by_the_next_open() {
    if running_as_root() {
        return;
    }
    let work_dir = work_dir_of_0_27().await;
    let unremovable = work_dir.path().join("tasks");
    lock_entries(&unremovable, true);
    let (log, _guard) = crate::testing::Log::capture();

    let failed = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests()).await;

    assert!(
        matches!(failed, Err(OpenError::Unremoved { .. })),
        "{:?}",
        failed.map(|_| ())
    );
    assert_eq!(log.lines("WARN"), Vec::<String>::new());
    for file in FILES_OF_0_27_KEPT {
        assert!(work_dir.path().join(file).exists(), "{file}");
    }
    lock_entries(&unremovable, false);

    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    assert_only_kept_of_0_27(work_dir.path(), &db).await;
    let warnings = log.lines("WARN");
    assert!(just_these(&warnings, &REMOVED_OF_0_27), "{warnings:#?}");
}

/// The schema of the build before the removal of unreleased records, at which Linewright's own
/// deployment keeps the records that unreleased builds made.
static BEFORE_UNRELEASED_RECORDS_REMOVED: &[Migration] = MIGRATIONS.split_at(43).0;

/// Runs of each outcome, with what their stages recorded and their
/// sessions, and a benchmark, a task, a benchmark run and a trial, as builds
/// since 0.27 kept them.
const ROWS_OF_UNRELEASED_BUILDS: &str = "
    INSERT INTO run_files (id, hash, files) VALUES (1, 'h1', '{}');
    INSERT INTO runs (id, started_at, event, entry, item, outcome, ended_at, files)
        VALUES (1, '2026-12-01T09:00:00Z', '{\"labeled\": 7}', 1, 7, 'done',
            '2026-12-01T09:10:00Z', 1);
    INSERT INTO runs (id, started_at, event, entry, item, pull, outcome, files)
        VALUES (2, '2026-12-01T10:00:00Z', '{\"labeled\": 7}', 1, 7, 8, 'waiting', 1);
    INSERT INTO runs (id, started_at, event, entry, item, outcome, ended_at, reason, files)
        VALUES (3, '2026-12-01T11:00:00Z', '{\"labeled\": 9}', 1, 9, 'failed',
            '2026-12-01T11:10:00Z', 'it broke', 1);
    INSERT INTO runs (id, started_at, event, entry, item, outcome, ended_at, files)
        VALUES (4, '2026-12-01T12:00:00Z', '{\"labeled\": 10}', 1, 10, 'cancelled',
            '2026-12-01T12:10:00Z', 1);
    INSERT INTO runs (id, started_at, event, entry, item, outcome, files)
        VALUES (5, '2026-12-01T13:00:00Z', '{\"labeled\": 11}', 1, 11, 'working', 1);
    INSERT INTO runs (id, started_at, event, entry, outcome, ended_at, reason, files)
        VALUES (6, '2026-12-01T14:00:00Z', '{\"schedule\": \"weekly\"}', 1, 'failed',
            '2026-12-01T14:10:00Z', 'it broke', 1);
    INSERT INTO run_inputs (run, input) VALUES (1, '{}');
    INSERT INTO run_stages (run, visit, stage, round, wait, outcome, started_at, ended_at)
        VALUES (1, 1, 'implement', 1, 0, 'done', '2026-12-01T09:00:01Z', '2026-12-01T09:10:00Z');
    INSERT INTO run_stage_inputs (run, visit, input) VALUES (1, 1, '{}');
    INSERT INTO run_outputs (run, visit, seq, kind, number) VALUES (1, 1, 0, 'pull-request', 8);
    INSERT INTO run_writes (run, visit, output, write, intent, begun_at)
        VALUES (1, 1, 0, 0, '{}', '2026-12-01T09:09:00Z');
    INSERT INTO run_output_ends (run, visit, output, end) VALUES (1, 1, 0, '{}');
    INSERT INTO sessions (run, seq, dir, worker)
        VALUES (1, 0, 'sessions/1/stage-implement/20261201T090001Z-stage-implement', 'builder');
    INSERT INTO sessions (run, seq, dir, worker)
        VALUES (3, 0, 'sessions/3/stage-design/20261201T110001Z-stage-design', 'designer');
    INSERT INTO benchmarks (id, name, stage) VALUES (1, 'exports', NULL);
    INSERT INTO tasks (id, name, benchmark, run, seq) VALUES (1, 'gadgets', 1, '1', 1);
    UPDATE ids SET last = 1;
    INSERT INTO benchmark_runs (id, benchmark, launched_at, repetitions, state)
        VALUES (1, 1, '2026-12-02T09:00:00Z', 1, 'open');
    INSERT INTO benchmark_run_tasks (benchmark_run, seq, task) VALUES (1, 0, 1);
    INSERT INTO benchmark_run_configurations (benchmark_run, seq, name) VALUES (1, 0, 'as-is');
    INSERT INTO trials (benchmark_run, repetition, task_seq, configuration_seq, state)
        VALUES (1, 1, 0, 0, 'pending');
    INSERT INTO people (id, provider, subject, shown_as, role, state, signed_in_at)
        VALUES (1, 'github', '42', 'ada', 'manager', 'enabled', '2026-11-16T06:00:00Z');
    INSERT INTO environments (dir, build, built_from, built_at, fingerprint, setup_command)
        VALUES ('environment', 1, 'abc123', '2026-11-16T06:00:00Z', 'f1f1', 1);";

#[test_log::test(tokio::test)]
async fn a_database_of_the_build_before_opens_with_none_of_its_runs_or_benchmarks_and_logs_them() {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_UNRELEASED_RECORDS_REMOVED,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(ROWS_OF_UNRELEASED_BUILDS)
        .execute(before.pool())
        .await
        .unwrap();
    drop(before);
    write_own_paths(
        work_dir.path(),
        &[
            "benchmark-runs/1/1/1/1/task",
            "environment/builds/1/build.json",
            "notes.md",
            "sessions/1/stage-implement/20261201T090001Z-stage-implement/transcript.jsonl",
            "sessions/3/stage-design/20261201T110001Z-stage-design/attachments/shot.png",
            "tasks/1/task.json",
        ],
    );
    let (log, _guard) = crate::testing::Log::capture();

    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    assert_removed_and_kept(&db, &["people", "environments"]).await;
    assert_eq!(
        files_under(work_dir.path()),
        ["environment/builds/1/build.json", "notes.md"]
    );
    let warnings = log.lines("WARN");
    assert!(
        just_these(
            &warnings,
            &[
                "the upgrade removed 6 runs, as this release cannot make them whole",
                "the upgrade removed 1 benchmark, as this release cannot make them whole",
                "the upgrade removed 1 task, as this release cannot make them whole",
                "the upgrade removed 1 benchmark run, as this release cannot make them whole",
                "the upgrade removed 1 trial, as this release cannot make them whole",
                "the upgrade removed run 2 of #7, which waited",
                "the upgrade removed run 3 of #9, which had failed",
            ]
        ),
        "{warnings:#?}"
    );
}

#[test_log::test(tokio::test)]
async fn a_database_with_two_runs_waiting_on_one_pull_request_opens_with_the_last_begun_waiting() {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_ONE_WAITING_RUN_PER_PULL,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    let mut begun = Vec::new();
    for (item, pull) in [(7, 8), (8, 8), (9, 10)] {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO runs (started_at, event, entry, item, item_at_start, pull, outcome)
                VALUES ('2026-11-16T10:00:00.000Z', '{}', 1, ?, 'open', ?, 'waiting')
                RETURNING id",
        )
        .bind(item)
        .bind(pull)
        .fetch_one(before.pool())
        .await
        .unwrap();
        begun.push(RunId::new(u64::try_from(id).unwrap()).unwrap());
    }
    drop(before);

    let db = Database::open_in(
        work_dir.path(),
        BEFORE_UNRELEASED_RECORDS_REMOVED,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    let mut outcomes: Vec<String> = Vec::new();
    for run in begun {
        let row = i64::try_from(run.get()).unwrap();
        outcomes.push(
            sqlx::query_scalar("SELECT outcome FROM runs WHERE id = ?")
                .bind(row)
                .fetch_one(db.pool())
                .await
                .unwrap(),
        );
    }
    assert_eq!(outcomes, ["cancelled", "waiting", "waiting"]);
}

/// The schema of the release before at most one run could wait on a pull
/// request.
static BEFORE_ONE_WAITING_RUN_PER_PULL: &[Migration] = MIGRATIONS.split_at(41).0;

/// The schema of the release before benchmarks had targets.
static BEFORE_BENCHMARK_TARGETS: &[Migration] = MIGRATIONS.split_at(31).0;

#[test_log::test(tokio::test)]
async fn an_earlier_benchmark_keeps_its_stage_as_its_target_beside_new_ones_of_the_whole_pipeline()
{
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_BENCHMARK_TARGETS,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO benchmarks (id, name, stage) VALUES (1, 'designs', 'design');
         UPDATE ids SET last = 1 WHERE of = 'benchmarks'",
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);

    let db = Database::open_in(
        work_dir.path(),
        BEFORE_UNRELEASED_RECORDS_REMOVED,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    let benchmarks = crate::benchmarks::Benchmarks::new(db);
    let whole = benchmarks
        .make(
            &"exports".parse().unwrap(),
            &linewright_core::task::Target::Pipeline,
        )
        .await
        .unwrap();

    let targets: Vec<(String, linewright_core::task::Target)> = benchmarks
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|listed| (listed.benchmark.name.to_string(), listed.benchmark.target))
        .collect();
    assert_eq!(
        targets,
        [
            (
                "designs".to_owned(),
                linewright_core::task::Target::Stage("design".parse().unwrap())
            ),
            (
                "exports".to_owned(),
                linewright_core::task::Target::Pipeline
            ),
        ]
    );
    assert_eq!(whole.id.to_string(), "2");
}

const PAGES: Migration = Migration::Sql(
    "CREATE TABLE pages (id INTEGER PRIMARY KEY, item INTEGER, ended TEXT NOT NULL) STRICT",
);

/// Removes every page, as runs: a page with an item that waited or had
/// failed is named, and each page's directory under `pages` goes.
const PAGES_REMOVED: Migration = Migration::Removes(remove_pages);

fn remove_pages(
    conn: &mut sqlx::SqliteConnection,
) -> BoxFuture<'_, anyhow::Result<removal::Removal>> {
    Box::pin(async move {
        let rows: Vec<(i64, Option<i64>, String)> =
            sqlx::query_as("DELETE FROM pages RETURNING id, item, ended")
                .fetch_all(&mut *conn)
                .await?;
        let mut removed = removal::Removal::default();
        removed.removed(removal::RecordKind::Run, rows.len() as u64);
        removed.removed(removal::RecordKind::Task, 0);
        if !rows.is_empty() {
            removed.removed(removal::RecordKind::Bookkeeping, 1);
        }
        for (id, item, ended) in rows {
            let ended = match ended.as_str() {
                "waited" => Some(removal::RemovedEnd::Waited),
                "failed" => Some(removal::RemovedEnd::Failed),
                _ => None,
            };
            if let (Some(item), Some(ended)) = (item, ended) {
                removed.run(removal::RemovedRun {
                    run: id.try_into()?,
                    item: Number(item.try_into()?),
                    ended,
                });
            }
            removed.path(removal::WorkDirPath::of(format!("pages/{id}"))?);
        }
        Ok(removed)
    })
}

static WITH_PAGES: &[Migration] = &[RELEASES_TABLE, PAGES];

static PAGES_GONE: &[Migration] = &[RELEASES_TABLE, PAGES, PAGES_REMOVED];

static FAILING_AFTER_PAGES_GONE: &[Migration] = &[
    RELEASES_TABLE,
    PAGES,
    PAGES_REMOVED,
    Migration::Sql("INSERT INTO missing (text) VALUES ('fails')"),
];

/// A work directory at [`WITH_PAGES`] with three pages, and a file of each
/// and of the notes, which no page owns.
async fn with_pages() -> tempfile::TempDir {
    let work_dir = tempfile::tempdir().unwrap();
    let db = Database::open_in(
        work_dir.path(),
        WITH_PAGES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO pages (id, item, ended) VALUES (1, 7, 'waited'), (2, 9, 'failed'),
             (3, NULL, 'failed'), (4, 8, 'done')",
    )
    .execute(db.pool())
    .await
    .unwrap();
    drop(db);
    write_own_paths(
        work_dir.path(),
        &[
            "pages/1/transcript.jsonl",
            "pages/2/transcript.jsonl",
            "pages/2/attachments/shot.png",
            "pages/3/transcript.jsonl",
            "pages/4/transcript.jsonl",
            "notes/1.md",
        ],
    );
    work_dir
}

/// What the upgrade logs for removing the pages of [`with_pages`].
const PAGES_REMOVED_WARNINGS: [&str; 4] = [
    "the upgrade removed 4 runs, as this release cannot make them whole",
    "the upgrade removed 1 row of bookkeeping, as this release cannot make them whole",
    "the upgrade removed run 1 of #7, which waited",
    "the upgrade removed run 2 of #9, which had failed",
];

/// Whether `lines` hold each of `messages` once, in order, and nothing else.
fn just_these(lines: &[String], messages: &[&str]) -> bool {
    lines.len() == messages.len()
        && lines
            .iter()
            .zip(messages)
            .all(|(line, message)| line.contains(message))
}

#[test_log::test(tokio::test)]
async fn a_removal_rolled_back_removes_no_file_and_is_made_again_by_the_next_change() {
    let work_dir = with_pages().await;
    let (log, _guard) = crate::testing::Log::capture();

    let failed = Database::open_in(
        work_dir.path(),
        FAILING_AFTER_PAGES_GONE,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;
    assert!(failed.is_err(), "{:?}", failed.map(|_| ()));
    drop(
        Database::open_in(
            work_dir.path(),
            WITH_PAGES,
            Absent::Leave,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap(),
    );

    assert_eq!(
        files_under(work_dir.path()),
        [
            ".removing/3/removal.json",
            "notes/1.md",
            "pages/1/transcript.jsonl",
            "pages/2/attachments/shot.png",
            "pages/2/transcript.jsonl",
            "pages/3/transcript.jsonl",
            "pages/4/transcript.jsonl",
        ]
    );
    assert_eq!(log.lines("WARN"), Vec::<String>::new());
    let _db = Database::open_in(
        work_dir.path(),
        PAGES_GONE,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    assert_eq!(files_under(work_dir.path()), ["notes/1.md"]);
    let warnings = log.lines("WARN");
    assert!(
        just_these(&warnings, &PAGES_REMOVED_WARNINGS),
        "{warnings:#?}"
    );
}

/// Whether the tests run as root, for whom no permission bits forbid
/// removing an entry.
fn running_as_root() -> bool {
    rustix::process::geteuid().is_root()
}

/// Makes the directory `dir`'s entries unremovable, or removable again.
fn lock_entries(dir: &Path, locked: bool) {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if locked { 0o500 } else { 0o700 };
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[test_log::test(tokio::test)]
async fn a_committed_removal_not_carried_out_is_carried_out_by_the_next_open() {
    if running_as_root() {
        return;
    }
    let work_dir = with_pages().await;
    let unremovable = work_dir.path().join("pages");
    lock_entries(&unremovable, true);
    let (log, _guard) = crate::testing::Log::capture();

    let failed = Database::open_in(
        work_dir.path(),
        PAGES_GONE,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;

    let Err(OpenError::Unremoved { path, .. }) = failed else {
        panic!("{:?}", failed.map(|_| ()));
    };
    assert_eq!(path, work_dir.path().join("pages/1"));
    assert_eq!(log.lines("WARN"), Vec::<String>::new());
    lock_entries(&unremovable, false);
    let _db = Database::open_in(
        work_dir.path(),
        PAGES_GONE,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    assert_eq!(files_under(work_dir.path()), ["notes/1.md"]);
    let warnings = log.lines("WARN");
    assert!(
        just_these(&warnings, &PAGES_REMOVED_WARNINGS),
        "{warnings:#?}"
    );
}

#[test_log::test(tokio::test)]
async fn a_committed_removal_not_carried_out_refuses_an_open_that_shares_the_lock() {
    if running_as_root() {
        return;
    }
    let work_dir = with_pages().await;
    let unremovable = work_dir.path().join("pages");
    lock_entries(&unremovable, true);
    let failed = Database::open_in(
        work_dir.path(),
        PAGES_GONE,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;
    assert!(failed.is_err(), "{:?}", failed.map(|_| ()));
    lock_entries(&unremovable, false);
    let other = Lock::open(work_dir.path().join(LOCK_FILE)).unwrap();
    other.shared().await.unwrap();

    let refused = Database::open_in(
        work_dir.path(),
        PAGES_GONE,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;

    assert!(
        matches!(refused, Err(OpenError::RemovalPending { .. })),
        "{:?}",
        refused.map(|_| ())
    );
    assert!(work_dir.path().join("pages/2/transcript.jsonl").exists());
}

#[test_log::test(tokio::test)]
async fn a_removal_rolled_back_is_not_carried_out_once_the_change_removes_nothing() {
    let work_dir = with_pages().await;
    let failed = Database::open_in(
        work_dir.path(),
        FAILING_AFTER_PAGES_GONE,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await;
    assert!(failed.is_err(), "{:?}", failed.map(|_| ()));
    let before = Database::open_in(
        work_dir.path(),
        WITH_PAGES,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql("DELETE FROM pages")
        .execute(before.pool())
        .await
        .unwrap();
    drop(before);
    let (log, _guard) = crate::testing::Log::capture();

    let _db = Database::open_in(
        work_dir.path(),
        PAGES_GONE,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    assert_eq!(
        files_under(work_dir.path()),
        [
            "notes/1.md",
            "pages/1/transcript.jsonl",
            "pages/2/attachments/shot.png",
            "pages/2/transcript.jsonl",
            "pages/3/transcript.jsonl",
            "pages/4/transcript.jsonl",
        ]
    );
    assert_eq!(log.lines("WARN"), Vec::<String>::new());
}

#[test_log::test(tokio::test)]
async fn a_removal_leaves_what_a_symbolic_link_above_its_paths_points_to() {
    let work_dir = with_pages().await;
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::rename(
        work_dir.path().join("pages"),
        elsewhere.path().join("pages"),
    )
    .unwrap();
    std::os::unix::fs::symlink(
        elsewhere.path().join("pages"),
        work_dir.path().join("pages"),
    )
    .unwrap();

    let _db = Database::open_in(
        work_dir.path(),
        PAGES_GONE,
        Absent::Leave,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();

    assert_eq!(files_under(elsewhere.path()).len(), 5);
}

/// The schema of the release before runs kept the operator's settings that
/// they started with.
static BEFORE_OPERATOR_ENVS: &[Migration] = MIGRATIONS.split_at(44).0;

/// What an upgrade by an operator whose `session-pass-env` passes
/// `CARGO_*`, and whose `session-env` sets `MODE` to `mode`, may use.
fn upgrade_settings(mode: &str) -> UpgradeSettings {
    UpgradeSettings {
        operator_env: operator_env(&["CARGO_*"], mode),
        ..UpgradeSettings::for_tests()
    }
}

#[test_log::test(tokio::test)]
async fn a_database_of_the_previous_release_opens_with_its_runs_kept_and_given_the_operators_settings_at_the_upgrade()
 {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_OPERATOR_ENVS,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    let files: i64 = sqlx::query_scalar(
        "INSERT INTO run_files (hash, files) VALUES ('h', '{\"pipeline.yaml\":\"on: []\\n\"}')
            RETURNING id",
    )
    .fetch_one(before.pool())
    .await
    .unwrap();
    let mut kept = Vec::new();
    for outcome in ["working", "failed"] {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO runs (started_at, event, entry, item, item_at_start, files, outcome,
                    ended_at, reason)
                VALUES ('2026-11-16T10:00:00.000Z', '{}', 1, 7, 'open', ?, ?,
                    CASE ? WHEN 'failed' THEN '2026-11-16T11:00:00.000Z' END,
                    CASE ? WHEN 'failed' THEN 'it timed out after 30m' END)
                RETURNING id",
        )
        .bind(files)
        .bind(outcome)
        .bind(outcome)
        .bind(outcome)
        .fetch_one(before.pool())
        .await
        .unwrap();
        kept.push(RunId::new(u64::try_from(id).unwrap()).unwrap());
    }
    drop(before);

    let runs = crate::runs::Runs::new(
        Database::upgrade(work_dir.path(), &upgrade_settings("then"))
            .await
            .unwrap(),
    );

    for run in kept {
        let goes_on = runs.as_it_goes_on(run).await.unwrap().unwrap();
        assert_eq!(
            goes_on.operator_env,
            operator_env(&["CARGO_*"], "then"),
            "{run}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn a_run_begun_keeps_the_operators_settings_it_began_with_once_for_every_run_begun_with_them()
{
    let work_dir = tempfile::tempdir().unwrap();
    let db = Database::upgrade(work_dir.path(), &upgrade_settings("now"))
        .await
        .unwrap();
    let runs = crate::runs::Runs::new(db.clone());
    let files = runs
        .keep_files(&std::collections::BTreeMap::from([(
            "pipeline.yaml".to_owned(),
            "on: []\n".to_owned(),
        )]))
        .await
        .unwrap();
    let mut begun = Vec::new();
    for mode in ["old", "old", "new"] {
        let run = runs
            .begin(&linewright_core::runs::Begin {
                entry_key: None,
                started_by: linewright_core::runs::StartedBy {
                    event: json!({}),
                    entry: std::num::NonZeroU32::MIN,
                },
                item: None,
                pull: None,
                branch: None,
                files,
                operator_env: operator_env(&["CARGO_*"], mode),
                at: "2026-11-16T10:00:00Z".parse().unwrap(),
            })
            .await
            .unwrap();
        begun.push((run, mode));
    }

    for (run, mode) in begun {
        let goes_on = runs.as_it_goes_on(run).await.unwrap().unwrap();
        assert_eq!(
            goes_on.operator_env,
            operator_env(&["CARGO_*"], mode),
            "{run}"
        );
    }
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM operator_envs")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(
        kept, 2,
        "kept once for the runs that began with the same, and not for an upgrade that gave no run them"
    );
}

/// The schema of the build that kept the operator's settings of a run
/// beside its row.
static BEFORE_OPERATOR_ENV_COLUMN: &[Migration] = MIGRATIONS.split_at(49).0;

/// Runs 3 and 4 in flight as the build before kept them: run 3 with the
/// operator's settings it started with, and run 4, which an earlier release
/// kept, with none.
const RUNS_BEFORE_OPERATOR_ENV_COLUMN: &str = "
    INSERT INTO run_files (id, hash, files) VALUES (1, 'h', '{\"pipeline.yaml\":\"on: []\\n\"}');
    INSERT INTO runs (id, started_at, event, entry, item, item_at_start, files, outcome)
        VALUES (3, '2026-12-01T09:00:00.000Z', '{}', 1, 7, 'open', 1, 'working'),
            (4, '2026-12-01T09:05:00.000Z', '{}', 1, 8, 'open', 1, 'working');
    INSERT INTO operator_envs (id, hash, env)
        VALUES (1, 'k', '{\"pass\":[\"CARGO_*\"],\"set\":{\"MODE\":\"then\"}}');
    INSERT INTO run_operator_envs (run, env) VALUES (3, 1);";

/// A work directory whose database has the runs of
/// [`RUNS_BEFORE_OPERATOR_ENV_COLUMN`], as the build before kept them.
async fn runs_before_operator_env_column() -> tempfile::TempDir {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_OPERATOR_ENV_COLUMN,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(RUNS_BEFORE_OPERATOR_ENV_COLUMN)
        .execute(before.pool())
        .await
        .unwrap();
    drop(before);
    work_dir
}

#[test_log::test(tokio::test)]
async fn a_run_in_flight_reads_the_operators_settings_as_the_build_before_kept_them() {
    let work_dir = runs_before_operator_env_column().await;

    let runs = crate::runs::Runs::new(
        Database::upgrade(work_dir.path(), &upgrade_settings("now"))
            .await
            .unwrap(),
    );

    let goes_on = runs
        .as_it_goes_on(RunId::new(3).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(goes_on.operator_env, operator_env(&["CARGO_*"], "then"));
    assert_eq!(
        serde_json::to_string(&goes_on.operator_env).unwrap(),
        r#"{"pass":["CARGO_*"],"set":{"MODE":"then"}}"#,
        "kept again as it was, so that it is kept once"
    );
}

#[test_log::test(tokio::test)]
async fn a_run_kept_without_the_operators_settings_is_given_them_as_they_are_at_the_upgrade() {
    let work_dir = runs_before_operator_env_column().await;

    let db = Database::upgrade(work_dir.path(), &upgrade_settings("now"))
        .await
        .unwrap();

    let runs = crate::runs::Runs::new(db.clone());
    let goes_on = runs
        .as_it_goes_on(RunId::new(4).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(goes_on.operator_env, operator_env(&["CARGO_*"], "now"));
    let side_tables: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_master WHERE name = 'run_operator_envs'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(side_tables, 0, "the settings are kept in the runs' rows");
}

#[test_log::test(tokio::test)]
async fn an_upgrade_by_serve_gives_a_run_kept_without_the_operators_settings_those_of_its_config() {
    let work_dir = runs_before_operator_env_column().await;
    let config_dir = tempfile::tempdir().unwrap();
    let file = config_dir.path().join("linewright.yaml");
    std::fs::write(
        &file,
        "session-pass-env: [CARGO_*]\nsession-env: {MODE: configured}\n",
    )
    .unwrap();
    let runs = crate::runs::Runs::new(
        Database::upgrade(
            work_dir.path(),
            &UpgradeSettings::new(operator_env(&["CARGO_*"], "configured"), || {
                Box::new(linewright_core::transcript::Records)
            }),
        )
        .await
        .unwrap(),
    );

    let goes_on = runs
        .as_it_goes_on(RunId::new(4).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        goes_on.operator_env,
        operator_env(&["CARGO_*"], "configured")
    );
}

#[test_log::test(tokio::test)]
async fn a_failing_upgrade_gives_no_run_the_operators_settings() {
    let work_dir = runs_before_operator_env_column().await;
    let failing: &'static [Migration] = Box::leak(
        MIGRATIONS
            .iter()
            .copied()
            .chain([Migration::Sql(
                "INSERT INTO missing (text) VALUES ('fails')",
            )])
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );

    let failed = Database::open_in(
        work_dir.path(),
        failing,
        Absent::Leave,
        Upgrade::With(&upgrade_settings("now")),
    )
    .await;

    assert!(failed.is_err(), "{:?}", failed.map(|_| ()));
    let db = Database::open_in(
        work_dir.path(),
        BEFORE_OPERATOR_ENV_COLUMN,
        Absent::Leave,
        Upgrade::Refuse,
    )
    .await
    .unwrap();
    let given: Vec<(i64, i64)> = sqlx::query_as("SELECT run, env FROM run_operator_envs")
        .fetch_all(db.pool())
        .await
        .unwrap();
    assert_eq!(given, [(3, 1)]);
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM operator_envs")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(
        kept, 1,
        "the operator's settings at the upgrade are not kept"
    );
}

#[test_log::test(tokio::test)]
async fn the_schema_refuses_a_run_without_the_operators_settings() {
    let work_dir = tempfile::tempdir().unwrap();
    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let refused = sqlx::raw_sql(
        "INSERT INTO run_files (id, hash, files) VALUES (1, 'h', '{}');
        INSERT INTO runs (id, started_at, event, entry, files, outcome)
            VALUES (3, '2026-12-01T09:00:00.000Z', '{}', 1, 1, 'working');",
    )
    .execute(db.pool())
    .await;

    let error = refused.unwrap_err().to_string();
    assert!(
        error.contains("NOT NULL constraint failed: runs.operator_env"),
        "{error}"
    );
}

/// The schema of the build before the record of runs was whole.
static BEFORE_WHOLE_RUNS: &[Migration] = MIGRATIONS.split_at(45).0;

/// A run done through an agent stage in one session, and one that waits,
/// as the build before kept them; and a run 6, removed, after them.
const RUNS_BEFORE_WHOLE: &str = "
    INSERT INTO run_files (id, hash, files) VALUES (1, 'h1', '{}');
    INSERT INTO runs (id, started_at, event, entry, item, item_at_start, outcome, ended_at, files)
        VALUES (4, '2026-12-01T09:00:00Z', '{\"event\": \"issue_labeled\"}', 1, 7, 'open', 'done',
            '2026-12-01T09:10:00Z', 1);
    INSERT INTO run_stages (run, visit, stage, round, wait, outcome, started_at, ended_at, session)
        VALUES (4, 1, 'implement', 1, 0, 'done', '2026-12-01T09:00:01Z', '2026-12-01T09:10:00Z', 0);
    INSERT INTO sessions (run, seq, dir, worker, harness, ran, cost, counted, goes_on)
        VALUES (4, 0, 'sessions/4/builder', 'builder', 'h-1',
            '{\"model\": \"claude-opus-5-5\", \"effort\": \"high\",
                \"layers\": {\"settings\": {}, \"briefs\": {}}}',
            '{\"seconds\": 60.0}', 60.0, 0);
    INSERT INTO runs (id, started_at, event, entry, item, item_at_start, pull, outcome, files)
        VALUES (5, '2026-12-01T10:00:00Z', '{\"event\": \"issue_labeled\"}', 1, 9,
            '2026-11-30T10:00:00Z', 10, 'waiting', 1);
    INSERT INTO run_stages (run, visit, stage, round, wait, wait_commit, started_at)
        VALUES (5, 1, 'review', 1, 1, 'abc123', '2026-12-01T10:00:01Z');
    INSERT INTO runs (id, started_at, event, entry, outcome, files)
        VALUES (6, '2026-12-01T11:00:00Z', '{\"event\": \"cron_fired\"}', 1, 'working', 1);
    DELETE FROM runs WHERE id = 6;";

#[test_log::test(tokio::test)]
async fn a_database_whose_runs_are_whole_opens_with_each_of_them_and_gives_no_run_id_again() {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_WHOLE_RUNS,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(RUNS_BEFORE_WHOLE)
        .execute(before.pool())
        .await
        .unwrap();
    drop(before);

    let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let runs = crate::runs::Runs::new(db.clone());
    let done = runs.get(RunId::new(4).unwrap()).await.unwrap().unwrap();
    assert_eq!(done.outcome(), linewright_core::runs::Outcome::Done);
    assert_eq!(done.sessions[0].worker, "builder");
    assert_eq!(done.sessions[0].ran.model, "claude/claude-opus-5-5");
    let waited = runs.get(RunId::new(5).unwrap()).await.unwrap().unwrap();
    assert_eq!(
        waited.outcome(),
        linewright_core::runs::Outcome::Cancelled,
        "a later upgrade cancels a run that waited"
    );
    let last: i64 = sqlx::query_scalar("SELECT seq FROM sqlite_sequence WHERE name = 'runs'")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(last, 6);
}

#[test_log::test(tokio::test)]
async fn a_run_that_lacks_what_this_release_keeps_of_it_fails_the_upgrade_and_is_left_as_it_was() {
    for (lacking, change) in [
        (
            "what started it",
            "UPDATE runs SET event = NULL, entry = NULL WHERE id = 4",
        ),
        (
            "its end",
            "UPDATE runs SET outcome = 'cancelled' WHERE id = 5",
        ),
        (
            "its item at its start",
            "UPDATE runs SET item_at_start = NULL WHERE id = 4",
        ),
        (
            "its wait's commit",
            "UPDATE run_stages SET wait_commit = NULL WHERE run = 5",
        ),
        ("its session's worker", "UPDATE sessions SET worker = NULL"),
        ("its session's cost", "UPDATE sessions SET cost = NULL"),
    ] {
        let work_dir = tempfile::tempdir().unwrap();
        let before = Database::open_in(
            work_dir.path(),
            BEFORE_WHOLE_RUNS,
            Absent::Make,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap();
        sqlx::raw_sql(RUNS_BEFORE_WHOLE)
            .execute(before.pool())
            .await
            .unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(change))
            .execute(before.pool())
            .await
            .unwrap();
        drop(before);

        let failed = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests()).await;

        assert!(
            matches!(failed, Err(OpenError::Failed(_))),
            "a run lacking {lacking}: {:?}",
            failed.map(|_| ())
        );
        let left = Database::open_in(
            work_dir.path(),
            BEFORE_WHOLE_RUNS,
            Absent::Leave,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap();
        let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM runs")
            .fetch_one(left.pool())
            .await
            .unwrap();
        assert_eq!(runs, 2, "a run lacking {lacking}");
    }
}

/// The schema of the release before a resumed run was kept resuming.
static BEFORE_RESUMES: &[Migration] = MIGRATIONS.split_at(46).0;

#[test_log::test(tokio::test)]
async fn a_database_from_before_resumes_were_kept_opens_with_its_failed_runs_kept_or_discarded_as_before()
 {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_RESUMES,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql("INSERT INTO run_files (id, hash, files) VALUES (1, 'h1', '{}');")
        .execute(before.pool())
        .await
        .unwrap();
    let mut failed = Vec::new();
    for discarded in [false, true] {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO runs (started_at, event, entry, item, item_at_start, files, outcome,
                    discarded, ended_at, reason)
                VALUES ('2026-11-16T10:00:00.000Z', '{\"event\": \"issue_labeled\"}', 1, 7,
                    'open', 1, 'failed', ?, '2026-11-16T11:00:00.000Z', 'it timed out')
                RETURNING id",
        )
        .bind(discarded)
        .fetch_one(before.pool())
        .await
        .unwrap();
        failed.push(RunId::new(u64::try_from(id).unwrap()).unwrap());
    }
    drop(before);

    let runs = crate::runs::Runs::new(
        Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );

    let mut then = Vec::new();
    for run in failed {
        let state = runs.get(run).await.unwrap().unwrap().state;
        let linewright_core::runs::State::Failed { then: after, .. } = state else {
            panic!("run {run} is failed: {state:?}");
        };
        then.push(after);
    }
    assert_eq!(
        then,
        [
            linewright_core::runs::AfterFailing::Kept,
            linewright_core::runs::AfterFailing::Discarded
        ]
    );
    assert_eq!(runs.resuming().await.unwrap(), []);
}

/// The schema of the build before the record of benchmarks was whole.
static BEFORE_WHOLE_BENCHMARKS: &[Migration] = MIGRATIONS.split_at(47).0;

/// A benchmark with a task captured from run 4, a benchmark run of it that
/// ended, whose one trial was scored, and one that is open, as the build
/// before kept them.
const BENCHMARKS_BEFORE_WHOLE: &str = "
    INSERT INTO benchmarks (id, name, stage) VALUES (1, 'implements', 'implement');
    UPDATE ids SET last = 1 WHERE of IN ('benchmarks', 'tasks');
    INSERT INTO tasks (id, benchmark, name, run, seq) VALUES (1, 1, 'gadgets', '4', 1);
    INSERT INTO benchmark_runs (id, benchmark, launched_at, repetitions, state, ended_at)
        VALUES (1, 1, '2026-12-02T09:00:00Z', 1, 'ended', '2026-12-02T10:00:00Z'),
            (2, 1, '2026-12-02T11:00:00Z', 1, 'open', NULL);
    INSERT INTO benchmark_run_tasks (benchmark_run, seq, task) VALUES (1, 0, 1), (2, 0, 1);
    INSERT INTO benchmark_run_configurations (benchmark_run, seq, name)
        VALUES (1, 0, 'as-is'), (2, 0, 'as-is');
    INSERT INTO trials (benchmark_run, repetition, task_seq, configuration_seq, state, outcome,
            money, seconds, correctness, leak, stages)
        VALUES (1, 1, 0, 0, 'scored', 'done', 0.5, 60.0, 'pass', 0,
            '[{\"stage\": \"implement\", \"money\": 0.5}]');
    INSERT INTO trials (benchmark_run, repetition, task_seq, configuration_seq, state)
        VALUES (2, 1, 0, 0, 'pending');";

/// The record of a trial's run that went through no stage, as its output
/// keeps it.
const TRIAL_RUN_THROUGH_NO_STAGE: &str = r#"{
    "id": 1, "started_at": "2026-12-02T09:00:00Z",
    "started_by": {"event": {}, "entry": 1}, "item": null, "pull": null,
    "outcome": "done", "discarded": false, "ended_at": "2026-12-02T09:01:00Z",
    "stages": [], "sessions": []
}"#;

/// Keeps [`TRIAL_RUN_THROUGH_NO_STAGE`] as the record of the run of the
/// trial whose output is `output`.
fn keep_trial_run_through_no_stage(output: &Path) {
    std::fs::create_dir_all(output.join("runs")).unwrap();
    std::fs::write(output.join("runs/1.json"), TRIAL_RUN_THROUGH_NO_STAGE).unwrap();
}

/// A database at [`BEFORE_WHOLE_BENCHMARKS`] in `work_dir`, keeping
/// [`BENCHMARKS_BEFORE_WHOLE`] changed by `change`, the output of its scored
/// trial holding its run and its score.
async fn benchmarks_before_whole(work_dir: &Path, change: &str) {
    let output = work_dir.join("benchmark-runs/1/1/1/1");
    keep_trial_run_through_no_stage(&output);
    std::fs::write(
        output.join("score.json"),
        json!({"session": {"record": "scorer/20261202T095000Z-scorer"}}).to_string(),
    )
    .unwrap();
    let before = Database::open_in(
        work_dir,
        BEFORE_WHOLE_BENCHMARKS,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(BENCHMARKS_BEFORE_WHOLE)
        .execute(before.pool())
        .await
        .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(change.to_owned()))
        .execute(before.pool())
        .await
        .unwrap();
}

/// The scored trial of [`BENCHMARKS_BEFORE_WHOLE`], its run's stages
/// `stages`.
fn scored_before_whole(stages: Vec<linewright_core::trial::StageSpent>) -> TrialState {
    TrialState::Ended(TrialEnd::Scored {
        run: linewright_core::benchmarks::TrialFigures {
            outcome: OutcomeName::Ended(linewright_core::runs::Ending::Done),
            money: linewright_core::cost::Usd::new(0.5),
            time: std::time::Duration::from_secs(60),
            stages,
            sessions: vec![],
        },
        score: linewright_core::benchmarks::ScoreFigures {
            correctness: linewright_core::results::Verdict::Pass,
            leak: false,
            scorer: linewright_core::trial::SessionSpent {
                started_at: "2026-12-02T09:50:00Z".parse().unwrap(),
                money: None,
            },
        },
    })
}

/// A trial of a benchmark of an agent stage keeps no cost by stage once
/// upgraded, as it has no stages of its target.
#[test_log::test(tokio::test)]
async fn a_database_from_before_benchmarks_were_whole_opens_with_each_task_benchmark_run_and_trial()
{
    for (stages, kept) in [
        ("", vec![]),
        (
            "UPDATE trials SET stages = NULL WHERE benchmark_run = 1",
            vec![],
        ),
    ] {
        let work_dir = tempfile::tempdir().unwrap();
        benchmarks_before_whole(work_dir.path(), stages).await;

        let db = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
            .await
            .unwrap();

        let benchmarks = crate::benchmarks::Benchmarks::new(db.clone());
        let shown = benchmarks
            .show_with("1".parse().unwrap(), |_| {
                Ok(linewright_core::task::Criteria::parse("Pass.").unwrap())
            })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(shown.tasks[0].run, RunId::new(4).unwrap());
        let benchmark_runs = crate::benchmarks::BenchmarkRuns::new(db);
        let ended = benchmark_runs
            .show("1".parse().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            ended.state,
            BenchmarkRunState::Ended {
                at: "2026-12-02T10:00:00Z".parse().unwrap()
            }
        );
        assert_eq!(
            ended.trials.values().cloned().collect::<Vec<_>>(),
            [scored_before_whole(kept)],
            "{stages}"
        );
        let open = benchmark_runs
            .show("2".parse().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(open.state, BenchmarkRunState::Open);
    }
}

#[test_log::test(tokio::test)]
async fn a_benchmark_record_that_lacks_what_this_release_keeps_fails_the_upgrade_and_is_left_as_it_was()
 {
    for (lacking, change) in [
        ("a task's run ID", "UPDATE tasks SET run = '4/implement-1'"),
        (
            "a benchmark run's end",
            "UPDATE benchmark_runs SET ended_at = NULL WHERE id = 1",
        ),
        (
            "a trial's outcome of a run",
            "UPDATE trials SET outcome = 'handed-back' WHERE benchmark_run = 1",
        ),
    ] {
        let work_dir = tempfile::tempdir().unwrap();
        benchmarks_before_whole(work_dir.path(), change).await;

        let failed = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests()).await;

        assert!(
            matches!(failed, Err(OpenError::Failed(_))),
            "lacking {lacking}: {:?}",
            failed.map(|_| ())
        );
        let left = Database::open_in(
            work_dir.path(),
            BEFORE_WHOLE_BENCHMARKS,
            Absent::Leave,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap();
        let trials: i64 = sqlx::query_scalar("SELECT count(*) FROM trials")
            .fetch_one(left.pool())
            .await
            .unwrap();
        assert_eq!(trials, 2, "lacking {lacking}");
    }
}

/// The schema of the builds that kept the heads of open pull requests as
/// marks.
static BEFORE_NO_HEAD_MARKS: &[Migration] = MIGRATIONS.split_at(48).0;

#[test_log::test(tokio::test)]
async fn a_work_directory_that_remembers_heads_of_pull_requests_loads_with_its_other_marks() {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        BEFORE_NO_HEAD_MARKS,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        r#"INSERT INTO observed (id, first_sight, cursor)
            VALUES (1, '2026-12-01T09:00:00.000Z', '2026-12-02T09:00:00.000Z');
        INSERT INTO observed_marks (mark, at) VALUES
            ('{"head":{"commit":"1111111111111111111111111111111111111111"}}',
                '2026-12-02T08:00:00.000Z'),
            ('{"push":{"id":"7","commit":"2222222222222222222222222222222222222222"}}',
                '2026-12-02T08:30:00.000Z'),
            ('{"suite":12}', '2026-12-02T08:45:00.000Z');"#,
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);

    let observed = crate::store::observed::ObservedRecord::new(
        Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    )
    .load()
    .await
    .unwrap();

    assert_eq!(
        observed.marks.keys().cloned().collect::<Vec<_>>(),
        [linewright_core::store::events::Mark::Suite(12)],
        "the push, by its ID, is forgotten too"
    );
}

/// The schema of 0.28.0, before runs kept their stage visits as a tree.
static OF_0_28: &[Migration] = MIGRATIONS.split_at(50).0;

/// A pipeline file of 0.28.0 whose loop `fix-checks` waits for checks and
/// has `fix-ci` fix them, then `ready` follows.
const LOOPED_0_28: &str = "workers:\n  builder: {}\non: []\nstages:\n  implement:\n    worker: builder\n    next:\n      done:\n        then: fix-checks\n  fix-checks:\n    loop: 2\n    start: checks\n    stages:\n      checks:\n        wait: checks\n        deadline: 6h\n        next:\n          passed:\n            then: end\n          failed:\n            then: fix-ci\n      fix-ci:\n        worker: builder\n        next:\n          done:\n            then: checks\n    then: ready\n  ready:\n    worker: builder\n    next:\n      done: {}\n";

/// Runs of 0.28.0 through [`LOOPED_0_28`]: run 1 done after the loop, in
/// two rounds, `fix-ci` having filed #9 with the input it recorded as it
/// started; run 2 waiting in the loop; run 3 failed in it; run 4 done as
/// the loop ended; and run 5, of a pipeline file that does not read.
fn runs_of_0_28() -> String {
    let files = serde_json::to_string(&serde_json::json!({ "pipeline.yaml": LOOPED_0_28 }))
        .unwrap()
        .replace('\'', "''");
    format!(
        "INSERT INTO run_files (id, hash, files) VALUES (1, 'h1', '{files}'),
            (2, 'h2', '{{\"pipeline.yaml\": \"stages: [\"}}');
        INSERT INTO operator_envs (id, hash, env) VALUES (1, 'k', '{{\"pass\": [], \"set\": {{}}}}');
        INSERT INTO runs (id, started_at, event, entry, item, item_at_start, pull, outcome,
                ended_at, reason, files, operator_env)
            VALUES (1, '2026-12-01T09:00:00Z', '{{}}', 1, 7, 'open', 10, 'done',
                    '2026-12-01T09:50:00Z', NULL, 1, 1),
                (2, '2026-12-01T10:00:00Z', '{{}}', 1, 8, 'open', 11, 'waiting', NULL, NULL, 1, 1),
                (3, '2026-12-01T11:00:00Z', '{{}}', 1, 9, 'open', 12, 'failed',
                    '2026-12-01T11:30:00Z', 'it timed out', 1, 1),
                (4, '2026-12-01T12:00:00Z', '{{}}', 1, 13, 'open', 14, 'done',
                    '2026-12-01T12:30:00Z', NULL, 1, 1),
                (5, '2026-12-01T13:00:00Z', '{{}}', 1, 15, 'open', NULL, 'done',
                    '2026-12-01T13:10:00Z', NULL, 2, 1);
        INSERT INTO run_stages (run, visit, stage, round, wait, wait_commit, outcome, started_at,
                ended_at)
            VALUES (1, 1, 'implement', 1, 0, NULL, 'done', '2026-12-01T09:00:01Z',
                    '2026-12-01T09:10:00Z'),
                (1, 2, 'checks', 1, 1, 'c1', 'failed', '2026-12-01T09:10:00Z',
                    '2026-12-01T09:20:00Z'),
                (1, 3, 'fix-ci', 1, 0, NULL, 'done', '2026-12-01T09:20:00Z',
                    '2026-12-01T09:30:00Z'),
                (1, 4, 'checks', 2, 1, 'c2', 'passed', '2026-12-01T09:30:00Z',
                    '2026-12-01T09:40:00Z'),
                (1, 5, 'ready', 1, 0, NULL, 'done', '2026-12-01T09:40:00Z',
                    '2026-12-01T09:50:00Z'),
                (2, 1, 'implement', 1, 0, NULL, 'done', '2026-12-01T10:00:01Z',
                    '2026-12-01T10:10:00Z'),
                (2, 2, 'checks', 1, 1, 'c3', NULL, '2026-12-01T10:10:00Z', NULL),
                (3, 1, 'implement', 1, 0, NULL, 'done', '2026-12-01T11:00:01Z',
                    '2026-12-01T11:10:00Z'),
                (3, 2, 'checks', 1, 1, 'c4', 'failed', '2026-12-01T11:10:00Z',
                    '2026-12-01T11:20:00Z'),
                (3, 3, 'fix-ci', 1, 0, NULL, NULL, '2026-12-01T11:20:00Z',
                    '2026-12-01T11:30:00Z'),
                (4, 1, 'implement', 1, 0, NULL, 'done', '2026-12-01T12:00:01Z',
                    '2026-12-01T12:10:00Z'),
                (4, 2, 'checks', 1, 1, 'c5', 'passed', '2026-12-01T12:10:00Z',
                    '2026-12-01T12:30:00Z'),
                (5, 1, 'checks', 1, 0, NULL, 'done', '2026-12-01T13:00:01Z',
                    '2026-12-01T13:10:00Z');
        INSERT INTO run_outputs (run, visit, seq, kind, number) VALUES (1, 3, 0, 'issue', 9);
        INSERT INTO run_output_ends (run, visit, output, end)
            VALUES (1, 3, 0, '{{\"end\": \"done\", \"warnings\": []}}');
        INSERT INTO run_stage_inputs (run, visit, input)
            VALUES (1, 3, '{{\"api_version\": \"v\", \"start\": \"2026-12-01T09:20:00Z\",
                \"items\": [], \"heads\": {{}}, \"properties\": {{\"resources\": {{}}}},
                \"event\": {{}}, \"session\": {{\"worker\": \"builder\", \"bytes\": 120}}}}'),
                (1, 1, '{{\"api_version\": \"v\", \"start\": \"2026-12-01T09:00:01Z\",
                \"items\": [], \"heads\": {{}}, \"properties\": {{\"resources\": {{}}}},
                \"event\": {{}}}}');"
    )
}

/// The rows of run `id` in `runs`: each visit's depth, stage, round,
/// outcome and whether it ended.
async fn tree_rows(
    runs: &crate::runs::Runs,
    id: u64,
) -> Vec<(usize, String, u32, Option<String>, bool)> {
    runs.get(RunId::new(id).unwrap())
        .await
        .unwrap()
        .unwrap()
        .stages
        .rows()
        .map(|(depth, visit)| {
            (
                depth,
                visit.stage.clone(),
                visit.round.get(),
                visit.outcome.clone(),
                visit.ended_at.is_some(),
            )
        })
        .collect()
}

fn tree_row(
    depth: usize,
    stage: &str,
    round: u32,
    outcome: Option<&str>,
    ended: bool,
) -> (usize, String, u32, Option<String>, bool) {
    (
        depth,
        stage.to_owned(),
        round,
        outcome.map(str::to_owned),
        ended,
    )
}

#[test_log::test(tokio::test)]
async fn a_database_of_0_28_opens_with_each_loop_a_run_went_through_as_a_visit_holding_its_stages()
{
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        OF_0_28,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(runs_of_0_28()))
        .execute(before.pool())
        .await
        .unwrap();
    drop(before);

    let runs = crate::runs::Runs::new(
        Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );

    assert_eq!(
        tree_rows(&runs, 1).await,
        [
            tree_row(0, "implement", 1, Some("done"), true),
            tree_row(0, "fix-checks", 1, Some("passed"), true),
            tree_row(1, "fix-ci", 1, Some("done"), true),
            tree_row(0, "ready", 1, Some("done"), true),
        ],
        "a run done after the loop, the waits in it taken out by a later upgrade"
    );
    assert_eq!(
        tree_rows(&runs, 2).await,
        [
            tree_row(0, "implement", 1, Some("done"), true),
            tree_row(0, "fix-checks", 1, None, false),
        ],
        "a run waiting in the loop, which a later upgrade cancels, leaving the loop open"
    );
    assert_eq!(
        tree_rows(&runs, 3).await,
        [
            tree_row(0, "implement", 1, Some("done"), true),
            tree_row(0, "fix-checks", 1, None, false),
            tree_row(1, "fix-ci", 1, None, true),
        ],
        "a run that failed in the loop leaves it open"
    );
    assert_eq!(
        tree_rows(&runs, 4).await,
        [
            tree_row(0, "implement", 1, Some("done"), true),
            tree_row(0, "fix-checks", 1, Some("passed"), true),
        ],
        "a run done as the loop ended"
    );
    assert_eq!(
        tree_rows(&runs, 5).await,
        [tree_row(0, "checks", 1, Some("done"), true)],
        "a run whose pipeline file does not read has no loops"
    );
    let first = runs.get(RunId::new(1).unwrap()).await.unwrap().unwrap();
    let (fix_ci, visit) = first.stages.first("fix-ci").unwrap();
    assert_eq!(visit.outputs(), [linewright_core::runs::Output::Issue(9)]);
    assert_eq!(
        runs.ends(RunId::new(1).unwrap())
            .await
            .unwrap()
            .keys()
            .map(|key| key.visit)
            .collect::<Vec<_>>(),
        [fix_ci],
        "the end of an output follows its visit"
    );
    let input = runs
        .read_stage_input(RunId::new(1).unwrap(), fix_ci)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        input.sessions,
        [linewright_core::input::SessionUpTo {
            worker: "builder".to_owned(),
            bytes: 120,
        }]
    );
    let (implement, _) = first.stages.first("implement").unwrap();
    let at_start = runs
        .read_stage_input(RunId::new(1).unwrap(), implement)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(at_start.sessions, []);
}

/// A trial's run of 0.28.0, through the loop of [`LOOPED_0_28`] and done
/// once its checks passed, as its output kept it.
const TRIAL_RUN_OF_0_28: &str = r#"{
    "id": 1, "started_at": "2026-12-01T09:00:00Z",
    "started_by": {"event": {}, "entry": 1}, "item": null, "pull": 10,
    "outcome": "done", "discarded": false, "ended_at": "2026-12-01T09:30:00Z",
    "stages": [
        {"stage": "implement", "round": 1, "wait": false, "outcome": "done",
            "outputs": [{"pull_request": 10}], "started_at": "2026-12-01T09:00:01Z",
            "ended_at": "2026-12-01T09:10:00Z", "cost": null},
        {"stage": "checks", "round": 1, "wait": true, "outcome": "passed", "outputs": [],
            "started_at": "2026-12-01T09:10:00Z", "ended_at": "2026-12-01T09:30:00Z",
            "cost": null}
    ],
    "sessions": []
}"#;

#[test_log::test(tokio::test)]
async fn a_trials_run_of_0_28_reads_with_each_loop_it_went_through_as_a_visit_holding_its_stages() {
    let work_dir = tempfile::tempdir().unwrap();
    drop(
        Database::open_in(
            work_dir.path(),
            OF_0_28,
            Absent::Make,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap(),
    );
    let benchmark_run = work_dir.path().join("benchmark-runs/1");
    let pipeline = benchmark_run.join(".kept/pipeline");
    std::fs::create_dir_all(&pipeline).unwrap();
    std::fs::write(pipeline.join("pipeline.yaml"), LOOPED_0_28).unwrap();
    let output = benchmark_run.join("1/1/1");
    std::fs::create_dir_all(output.join("runs")).unwrap();
    std::fs::write(output.join("runs/1.json"), TRIAL_RUN_OF_0_28).unwrap();

    drop(
        Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );

    let recorded: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(output.join("runs/1.json")).unwrap())
            .unwrap();
    let rows: Vec<(&str, Option<&str>)> = recorded["stages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|visit| (visit["stage"].as_str().unwrap(), visit["outcome"].as_str()))
        .collect();
    assert_eq!(
        rows,
        [("implement", Some("done")), ("fix-checks", Some("passed"))],
        "a later upgrade takes the wait out of the loop"
    );
    assert_eq!(
        recorded["stages"][0]["outputs"],
        serde_json::json!([{"pull_request": 10}])
    );
}

/// [`LOOPED_0_28`] as the upgrade brings it to the syntax of groups.
const LOOPED_IN_GROUPS: &str = "workers:\n  builder: {}\non: []\nstages:\n  implement:\n    worker: builder\n    next:\n      done:\n        then: fix-checks\n  fix-checks:\n    loop: 2\n    start: checks\n    stages:\n      checks:\n        wait: checks\n        deadline: 6h\n        next:\n          passed:\n            then: end\n          failed:\n            then: fix-ci\n      fix-ci:\n        worker: builder\n        next:\n          done:\n            then: checks\n    next:\n      passed:\n        then: ready\n  ready:\n    worker: builder\n    next:\n      done: {}\n";

#[test_log::test(tokio::test)]
async fn a_database_of_0_28_opens_with_the_pipeline_file_of_each_run_in_the_syntax_of_groups() {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        OF_0_28,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(runs_of_0_28()))
        .execute(before.pool())
        .await
        .unwrap();
    let in_groups = serde_json::to_string(&json!({ "pipeline.yaml": LOOPED_IN_GROUPS })).unwrap();
    let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(in_groups.as_bytes()));
    sqlx::query("INSERT INTO run_files (id, hash, files) VALUES (3, ?, ?)")
        .bind(&hash)
        .bind(&in_groups)
        .execute(before.pool())
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO runs (id, started_at, event, entry, item, item_at_start, outcome, ended_at,
                files, operator_env)
            VALUES (6, '2026-12-01T14:00:00Z', '{}', 1, 16, 'open', 'done',
                '2026-12-01T14:10:00Z', 3, 1)",
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);

    let runs = crate::runs::Runs::new(
        Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );

    let pipeline_of = async |id: u64| {
        let run = runs
            .as_it_goes_on(RunId::new(id).unwrap())
            .await
            .unwrap()
            .unwrap();
        let files = runs.files(run.files).await.unwrap().unwrap();
        (run.files, files["pipeline.yaml"].clone())
    };
    let (waiting_files, waiting_pipeline) = pipeline_of(2).await;
    assert_eq!(waiting_pipeline, LOOPED_IN_GROUPS);
    let (later_files, _) = pipeline_of(6).await;
    assert_eq!(
        waiting_files, later_files,
        "files that the rewrite makes those of another row are that row's"
    );
    assert_eq!(
        pipeline_of(5).await.1,
        "stages: [",
        "a file that does not read"
    );
}

#[test_log::test(tokio::test)]
async fn a_database_of_0_28_opens_with_each_pipeline_file_its_benchmark_runs_kept_in_the_syntax_of_groups()
 {
    let work_dir = tempfile::tempdir().unwrap();
    drop(
        Database::open_in(
            work_dir.path(),
            OF_0_28,
            Absent::Make,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap(),
    );
    let benchmark_run = work_dir.path().join("benchmark-runs/1");
    let dirs = [
        benchmark_run.join(".kept/pipeline"),
        benchmark_run.join(".kept/configurations/2"),
        benchmark_run.join("2/3/1/configuration"),
    ];
    for dir in &dirs {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("pipeline.yaml"), LOOPED_0_28).unwrap();
    }
    std::fs::write(dirs[0].join("prompt.md"), "Build it.\n").unwrap();

    drop(
        Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );

    for dir in &dirs {
        assert_eq!(
            std::fs::read_to_string(dir.join("pipeline.yaml")).unwrap(),
            LOOPED_IN_GROUPS,
            "{}",
            dir.display()
        );
        assert!(!dir.join(".pipeline.yaml").exists());
    }
    assert_eq!(
        std::fs::read_to_string(dirs[0].join("prompt.md")).unwrap(),
        "Build it.\n"
    );
}

/// Each of `files`, kept as the pipeline file of a configuration of a
/// benchmark run of 0.28.0, as the upgrade leaves it.
async fn kept_pipelines_after_upgrade(files: &[&[u8]]) -> Vec<Vec<u8>> {
    let work_dir = tempfile::tempdir().unwrap();
    drop(
        Database::open_in(
            work_dir.path(),
            OF_0_28,
            Absent::Make,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap(),
    );
    let dir = |i: usize| {
        work_dir
            .path()
            .join(format!("benchmark-runs/1/.kept/configurations/{}", i + 1))
    };
    for (i, file) in files.iter().enumerate() {
        std::fs::create_dir_all(dir(i)).unwrap();
        std::fs::write(dir(i).join("pipeline.yaml"), file).unwrap();
    }

    drop(
        Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
            .await
            .unwrap(),
    );

    (0..files.len())
        .map(|i| std::fs::read(dir(i).join("pipeline.yaml")).unwrap())
        .collect()
}

/// A pipeline file of 0.28.0, with comments and blank lines: the loop
/// `fix-checks` with a `then`, and the loop `merge`, which ends the run,
/// with none.
const COMMENTED_0_28: &str = "\
workers:
  w: {}
stages:
  checks:
    wait: checks
    deadline: 6h
    next:
      passed: {}
      failed:
        then: fix-checks

  # Fix the checks, twice at most.
  fix-checks:
    loop: 2
    start: fix-ci
    then: ready # what follows
    stages:
      fix-ci:
        worker: w
        prompt: p.md
        result: r.json
        next:
          done:
            then: checks-again
          gave-up:
            then: end
      checks-again:
        wait: checks
        deadline: 6h
        next:
          passed: {}
          failed:
            then: fix-ci

  ready:
    worker: w
    prompt: p.md
    result: r.json
    next:
      done:
        then: merge
  merge:
    loop: 5
    start: land
    stages:
      land:
        worker: w
        prompt: p.md
        result: r.json
        next:
          merged: {}
";

#[test_log::test(tokio::test)]
async fn a_loops_then_becomes_an_entry_of_next_for_each_outcome_that_ends_it_and_the_rest_stays() {
    let [rewritten, crlf] = &kept_pipelines_after_upgrade(&[
        COMMENTED_0_28.as_bytes(),
        COMMENTED_0_28.replace('\n', "\r\n").as_bytes(),
    ])
    .await[..] else {
        panic!("two files");
    };

    let expected = COMMENTED_0_28.replace(
        "    then: ready # what follows\n",
        "    next:\n      gave-up:\n        then: ready\n      passed:\n        then: ready\n",
    ) + "    next:\n      merged: {}\n";
    assert_eq!(String::from_utf8_lossy(rewritten), expected);
    assert_eq!(
        String::from_utf8_lossy(crlf),
        expected.replace('\n', "\r\n"),
        "the lines it writes end as the file's do"
    );
}

#[test_log::test(tokio::test)]
async fn a_kept_pipeline_file_that_needs_no_change_or_cannot_be_read_stays_as_it_is() {
    let groups = LOOPED_IN_GROUPS.as_bytes();
    let unread = b"stages: [".as_slice();
    let not_text = b"stages:\n  \xff: {}\n".as_slice();

    assert_eq!(
        kept_pipelines_after_upgrade(&[groups, unread, not_text]).await,
        [groups, unread, not_text]
    );
}

#[test_log::test(tokio::test)]
async fn a_loop_in_a_form_that_the_edit_cannot_find_is_written_again_from_what_was_read() {
    let flow = b"workers: {w: {}}\nstages: {l: {loop: 2, start: x, stages: {x: {worker: w, \
                 prompt: p.md, result: r.json, next: {passed: {}, failed: {then: x}}}}, then: \
                 after}, after: {worker: w, prompt: p.md, result: r.json, next: {passed: {}, \
                 failed: {}}}}\n";

    let [rewritten] = &kept_pipelines_after_upgrade(&[flow]).await[..] else {
        panic!("one file");
    };

    let pipeline =
        linewright_core::pipeline::check_pipeline(Some(std::str::from_utf8(rewritten).unwrap()))
            .unwrap();
    let names: Vec<&str> = pipeline
        .stages()
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(names, ["l", "after"], "the stages keep their order");
    let Some(linewright_core::pipeline::Stage::Group(l)) =
        pipeline.stage(&linewright_core::pipeline::StageName::new("l").unwrap())
    else {
        panic!("`l` is a group");
    };
    let next: Vec<(&str, &linewright_core::pipeline::Then)> = l
        .next()
        .iter()
        .map(|(outcome, then)| (outcome.as_str(), then))
        .collect();
    assert_eq!(
        next,
        [(
            "passed",
            &linewright_core::pipeline::Then::Stage(
                linewright_core::pipeline::StageName::new("after").unwrap()
            )
        )]
    );
}

/// Writes, in `dir`, a task of 0.28 of the stage `stage` of the run `run`,
/// holding a session.
fn task_of_0_28(dir: &Path, run: u64, stage: &str) {
    std::fs::create_dir_all(dir.join("session")).unwrap();
    std::fs::write(
        dir.join("task.json"),
        json!({
            "target": { "stage": stage },
            "start": "2026-12-01T09:20:00Z",
            "run": run,
            "api_version": "v",
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.join("session/transcript.jsonl"),
        "{\"type\":\"kept\"}\n",
    )
    .unwrap();
}

#[test_log::test(tokio::test)]
async fn a_tasks_session_of_0_28_is_kept_by_its_worker_and_a_task_whose_worker_is_unknown_removed()
{
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        OF_0_28,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "{}
        INSERT INTO benchmarks (id, name, stage) VALUES (1, 'fixes', 'fix-ci'),
            (2, 'implements', 'implement');
        INSERT INTO tasks (id, benchmark, name, run, seq) VALUES (1, 1, 'red', 1, 1),
            (2, 2, 'gadgets', 4, 1);",
        runs_of_0_28()
    )))
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);
    let tasks = work_dir.path().join("tasks");
    task_of_0_28(&tasks.join("1"), 1, "fix-ci");
    task_of_0_28(&tasks.join("2"), 4, "implement");
    let kept = work_dir.path().join("benchmark-runs/1/.kept/tasks");
    task_of_0_28(&kept.join("1"), 1, "fix-ci");
    task_of_0_28(&kept.join("2"), 4, "implement");

    let upgraded = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    for task in [tasks.join("1"), kept.join("1")] {
        assert_eq!(
            std::fs::read_to_string(task.join("sessions/builder/transcript.jsonl")).unwrap(),
            "{\"type\":\"kept\"}\n",
            "the worker that the run recorded at fix-ci: {}",
            task.display()
        );
        assert!(!task.join("session").exists(), "{}", task.display());
    }
    for task in [tasks.join("2"), kept.join("2")] {
        assert!(
            !task.exists(),
            "its run recorded no session: {}",
            task.display()
        );
    }
    let left: Vec<i64> = sqlx::query_scalar("SELECT id FROM tasks ORDER BY id")
        .fetch_all(upgraded.pool())
        .await
        .unwrap();
    assert_eq!(left, [1]);
    let removed: Vec<(i64, String)> = sqlx::query_as("SELECT id, name FROM removed_tasks")
        .fetch_all(upgraded.pool())
        .await
        .unwrap();
    assert_eq!(removed, [(2, "gadgets".to_owned())]);
}

/// A trial's run of 0.28.0 through `implement`, a failed check, `fix-ci`
/// and a check that passed, as its output kept it: the last three in the
/// loop `fix-checks` of [`LOOPED_0_28`].
const TRIAL_RUN_THROUGH_THE_LOOP_OF_0_28: &str = r#"{
    "id": 1, "started_at": "2026-12-01T09:00:00Z",
    "started_by": {"event": {}, "entry": 1}, "item": null, "pull": 10,
    "outcome": "done", "discarded": false, "ended_at": "2026-12-01T09:40:00Z",
    "stages": [
        {"stage": "implement", "round": 1, "wait": false, "outcome": "done", "outputs": [],
            "started_at": "2026-12-01T09:00:01Z", "ended_at": "2026-12-01T09:10:00Z",
            "cost": null},
        {"stage": "checks", "round": 1, "wait": true, "outcome": "failed", "outputs": [],
            "started_at": "2026-12-01T09:10:00Z", "ended_at": "2026-12-01T09:20:00Z",
            "cost": null},
        {"stage": "fix-ci", "round": 1, "wait": false, "outcome": "done", "outputs": [],
            "started_at": "2026-12-01T09:20:00Z", "ended_at": "2026-12-01T09:30:00Z",
            "cost": null},
        {"stage": "checks", "round": 2, "wait": true, "outcome": "passed", "outputs": [],
            "started_at": "2026-12-01T09:30:00Z", "ended_at": "2026-12-01T09:40:00Z",
            "cost": null}
    ],
    "sessions": []
}"#;

#[test_log::test(tokio::test)]
async fn a_trials_cost_by_stage_of_0_28_is_kept_over_the_stages_of_its_target() {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        OF_0_28,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO benchmarks (id, name, stage) VALUES (1, 'flows', NULL),
            (2, 'implements', 'implement');
        INSERT INTO tasks (id, benchmark, name, run, seq) VALUES (1, 1, 'red', 4, 1),
            (2, 2, 'gadgets', 4, 1);
        INSERT INTO benchmark_runs (id, benchmark, launched_at, repetitions, state, ended_at)
            VALUES (1, 1, '2026-12-02T09:00:00Z', 1, 'ended', '2026-12-02T10:00:00Z'),
                (2, 2, '2026-12-02T09:00:00Z', 1, 'ended', '2026-12-02T10:00:00Z');
        INSERT INTO benchmark_run_tasks (benchmark_run, seq, task) VALUES (1, 0, 1), (2, 0, 2);
        INSERT INTO benchmark_run_configurations (benchmark_run, seq, name)
            VALUES (1, 0, 'as-is'), (2, 0, 'as-is');
        INSERT INTO trials (benchmark_run, repetition, task_seq, configuration_seq, state,
                outcome, money, seconds, stages)
            VALUES (1, 1, 0, 0, 'ran', 'done', 0.75, 60.0,
                '[{\"stage\": \"implement\", \"money\": 0.5},
                  {\"stage\": \"fix-ci\", \"money\": 0.25}]'),
                (2, 1, 0, 0, 'ran', 'done', 0.5, 60.0,
                '[{\"stage\": \"implement\", \"money\": 0.5}]');",
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);
    let benchmark_run = work_dir.path().join("benchmark-runs/1");
    let pipeline = benchmark_run.join(".kept/pipeline");
    std::fs::create_dir_all(&pipeline).unwrap();
    std::fs::write(pipeline.join("pipeline.yaml"), LOOPED_0_28).unwrap();
    let output = benchmark_run.join("1/1/1");
    std::fs::create_dir_all(output.join("runs")).unwrap();
    std::fs::write(
        output.join("runs/1.json"),
        TRIAL_RUN_THROUGH_THE_LOOP_OF_0_28,
    )
    .unwrap();
    keep_trial_run_through_no_stage(&work_dir.path().join("benchmark-runs/2/1/2/1"));
    std::fs::write(
        output.join("cost.json"),
        json!({
            "seconds": 60.0,
            "stages": [
                {"stage": "implement", "all": {"usd": 0.5, "tokens": {
                    "input": 1, "output": 2, "cache_write": 3, "cache_read": 4}}},
                {"stage": "fix-ci", "all": {"usd": 0.25}},
            ],
        })
        .to_string(),
    )
    .unwrap();

    let upgraded = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let stages: Vec<String> =
        sqlx::query_scalar("SELECT stages FROM trials ORDER BY benchmark_run")
            .fetch_all(upgraded.pool())
            .await
            .unwrap();
    let stages: Vec<serde_json::Value> = stages
        .iter()
        .map(|stages| serde_json::from_str(stages).unwrap())
        .collect();
    assert_eq!(
        stages,
        [
            json!([
                {"stage": "implement", "money": 0.5},
                {"stage": "fix-checks", "money": 0.25},
            ]),
            json!([]),
        ],
        "a loop as one stage, and an agent stage's target has no stages"
    );
    let cost: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(output.join("cost.json")).unwrap()).unwrap();
    assert_eq!(
        cost["stages"],
        json!([
            {"stage": "implement", "all": {"usd": 0.5, "tokens": {
                "input": 1, "output": 2, "cache_write": 3, "cache_read": 4}}},
            {"stage": "fix-checks", "all": {"usd": 0.25}},
            {"stage": "fix-ci", "all": {"usd": 0.25}},
        ]),
        "each stage of the run, a loop before the first of its stages"
    );
    assert_eq!(cost["target_stages"], json!(["implement", "fix-checks"]));
}

/// A trial's run of 0.28.0 through `design` and `implement`, each in a
/// session of its own, as its output kept it: the first session cost
/// $0.25, and the harness gave no figures for the second.
const TRIAL_RUN_IN_TWO_SESSIONS_OF_0_28: &str = r#"{
    "id": 1, "started_at": "2026-12-01T09:00:00Z",
    "started_by": {"event": {}, "entry": 1}, "item": null, "pull": 10,
    "outcome": "done", "discarded": false, "ended_at": "2026-12-01T09:30:00Z",
    "stages": [
        {"stage": "design", "round": 1, "wait": false, "outcome": "designed", "outputs": [],
            "started_at": "2026-12-01T09:00:01.250Z", "ended_at": "2026-12-01T09:10:00Z",
            "cost": null},
        {"stage": "implement", "round": 1, "wait": false, "outcome": "done", "outputs": [],
            "started_at": "2026-12-01T09:10:00Z", "ended_at": "2026-12-01T09:30:00Z",
            "cost": null}
    ],
    "sessions": [
        {"dir": "sessions/stage-design/20261201T090001Z-stage-design", "worker": "designer",
            "model": "opus", "effort": "medium", "layers": {"settings": {}, "briefs": {}},
            "cost": {"seconds": 590, "models": {"opus": {"usd": 0.25}}}},
        {"dir": "sessions/stage-implement/20261201T091002Z-stage-implement",
            "worker": "builder", "model": "opus", "effort": "medium",
            "layers": {"settings": {}, "briefs": {}}, "cost": {"seconds": 1190}}
    ]
}"#;

/// The trials of 0.28 get the sessions their outputs kept: those of their
/// runs, and their scorers' where their scores name their records. A trial
/// whose output kept no run, which cost nothing known, has none. One cannot
/// be made whole, and is removed with its output, where its scorer cost
/// money and made no score, so its record is gone; where it is scored and
/// its output keeps no score; and where its run cost money and its output
/// keeps no record of it. A session goes with its trial.
#[test_log::test(tokio::test)]
async fn a_trials_sessions_of_0_28_are_kept_from_its_output() {
    let work_dir = tempfile::tempdir().unwrap();
    let before = Database::open_in(
        work_dir.path(),
        OF_0_28,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await
    .unwrap();
    sqlx::raw_sql(
        "INSERT INTO benchmarks (id, name, stage) VALUES (1, 'flows', NULL);
        INSERT INTO tasks (id, benchmark, name, run, seq) VALUES (1, 1, 'red', 4, 1);
        INSERT INTO benchmark_runs (id, benchmark, launched_at, repetitions, state, ended_at)
            VALUES (1, 1, '2026-12-01T08:00:00Z', 5, 'ended', '2026-12-01T12:00:00Z');
        INSERT INTO benchmark_run_tasks (benchmark_run, seq, task) VALUES (1, 0, 1);
        INSERT INTO benchmark_run_configurations (benchmark_run, seq, name)
            VALUES (1, 0, 'as-is');
        INSERT INTO trials (benchmark_run, repetition, task_seq, configuration_seq, state,
                outcome, money, seconds, correctness, leak, scorer_money, unscored, reason,
                stages)
            VALUES (1, 1, 0, 0, 'scored', 'done', 0.25, 1800.0, 'pass', 0, 0.05, NULL, NULL,
                    '[]'),
                (1, 2, 0, 0, 'unscored', 'done', 0.25, 1800.0, NULL, NULL, 0.02, 'scorer',
                    'it gave up', '[]'),
                (1, 3, 0, 0, 'unscored', 'failed', NULL, 30.0, NULL, NULL, NULL, 'outcome',
                    NULL, '[]'),
                (1, 4, 0, 0, 'scored', 'done', 0.25, 1800.0, 'fail', 0, 0.05, NULL, NULL,
                    '[]'),
                (1, 5, 0, 0, 'unscored', 'failed', 0.25, 1800.0, NULL, NULL, NULL, 'outcome',
                    NULL, '[]');",
    )
    .execute(before.pool())
    .await
    .unwrap();
    drop(before);
    let outputs = work_dir.path().join("benchmark-runs/1/1/1");
    for repetition in ["1", "2", "4"] {
        let runs = outputs.join(repetition).join("runs");
        std::fs::create_dir_all(&runs).unwrap();
        std::fs::write(runs.join("1.json"), TRIAL_RUN_IN_TWO_SESSIONS_OF_0_28).unwrap();
    }
    std::fs::write(
        outputs.join("1/score.json"),
        json!({"session": {"record": "scorer/20261201T094500Z-scorer"}}).to_string(),
    )
    .unwrap();
    std::fs::create_dir_all(outputs.join("3")).unwrap();
    std::fs::create_dir_all(outputs.join("5")).unwrap();

    let upgraded = Database::upgrade(work_dir.path(), &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let record = crate::benchmarks::BenchmarkRuns::new(upgraded.clone())
        .show("1".parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let session = |started_at: &str, money: Option<f64>| linewright_core::trial::SessionSpent {
        started_at: started_at.parse().unwrap(),
        money: money.map(|money| linewright_core::cost::Usd::new(money).unwrap()),
    };
    let kept: Vec<(u32, TrialState)> = record
        .trials
        .iter()
        .map(|(key, state)| (key.repetition.get(), state.clone()))
        .collect();
    let run = |outcome, money: Option<f64>, seconds, sessions| {
        linewright_core::benchmarks::TrialFigures {
            outcome: OutcomeName::Ended(outcome),
            money: money.map(|money| linewright_core::cost::Usd::new(money).unwrap()),
            time: std::time::Duration::from_secs(seconds),
            stages: vec![],
            sessions,
        }
    };
    assert_eq!(
        kept,
        [
            (
                1,
                TrialState::Ended(TrialEnd::Scored {
                    run: run(
                        linewright_core::runs::Ending::Done,
                        Some(0.25),
                        1800,
                        vec![
                            session("2026-12-01T09:00:01.250Z", Some(0.25)),
                            session("2026-12-01T09:10:00Z", None),
                        ]
                    ),
                    score: linewright_core::benchmarks::ScoreFigures {
                        correctness: linewright_core::results::Verdict::Pass,
                        leak: false,
                        scorer: session("2026-12-01T09:45:00Z", Some(0.05)),
                    },
                })
            ),
            (
                3,
                TrialState::Ended(TrialEnd::Unscored(
                    linewright_core::benchmarks::NoScore::Outcome(run(
                        linewright_core::runs::Ending::Failed,
                        None,
                        30,
                        vec![]
                    ))
                ))
            ),
        ]
    );
    assert!(outputs.join("1").exists());
    for removed in ["2", "4", "5"] {
        assert!(
            !outputs.join(removed).exists(),
            "the removed trial's output: {removed}"
        );
    }
    assert!(outputs.join("3").exists());

    sqlx::query("DELETE FROM trials WHERE repetition = 1")
        .execute(upgraded.pool())
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM trial_sessions")
        .fetch_one(upgraded.pool())
        .await
        .unwrap();
    assert_eq!(left, 0, "a trial's sessions go with it");
}

/// A pipeline file of 0.30's whose workers set models in each form a model
/// takes in a block mapping, beside a worker that sets none.
const PIPELINE_OF_0_30: &str = "workers:
  design:
    model: opus # the big one
    effort: high
  implement:
    model: \"claude-sonnet-5-5\"
  review: {}
on: []
";

/// The models of `PIPELINE_OF_0_30`, each naming Claude Code as its
/// harness, and the rest of the file as it was.
const PIPELINE_WITH_HARNESSES: &str = "workers:
  design:
    model: claude/opus # the big one
    effort: high
  implement:
    model: \"claude/claude-sonnet-5-5\"
  review: {}
on: []
";

/// What 0.30 kept of a session that ran on `model`, reported as
/// `claude-opus-5-5`.
fn ran_of_0_30(model: &str) -> serde_json::Value {
    json!({
        "model": model,
        "reported_model": "claude-opus-5-5",
        "effort": "medium",
        "layers": {"settings": {"model": "operator"}, "briefs": {}},
    })
}

fn write_file(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test_log::test(tokio::test)]
async fn an_upgrade_from_0_30_names_claude_code_as_the_harness_of_every_model_kept() {
    let work_dir = tempfile::tempdir().unwrap();
    let work = work_dir.path();
    Database::make_of_0_30(work).await;
    let mut session = ran_of_0_30("opus");
    session["dir"] = json!("sessions/issue-1/20261201T090000Z-design");
    session["worker"] = json!("design");
    crate::testing::keep_record(
        work,
        &json!({
            "id": 1,
            "started_at": "2026-12-01T09:00:00Z",
            "ended_at": "2026-12-01T09:30:00Z",
            "files": {
                "config.yaml": "model: claude-opus-5-5\neffort: high\n",
                "pipeline.yaml": PIPELINE_OF_0_30,
            },
            "sessions": [session],
        }),
    )
    .await;
    let benchmark_run = work.join("benchmark-runs/1");
    let kept = benchmark_run.join(".kept");
    write_file(&kept.join("pipeline/pipeline.yaml"), PIPELINE_OF_0_30);
    write_file(&kept.join("pipeline/config.yaml"), "model: sonnet\n");
    write_file(
        &kept.join("configurations/2/config.yaml"),
        "model: haiku\neffort: low\n",
    );
    write_file(
        &kept.join("configurations/3/config.yaml"),
        "{model: haiku}\n",
    );
    let output = benchmark_run.join("2/1/1");
    write_file(
        &output.join("configuration/config.yaml"),
        "model: haiku\neffort: low\n",
    );
    write_file(
        &output.join("configuration/pipeline.yaml"),
        PIPELINE_OF_0_30,
    );
    let mut trial_session = ran_of_0_30("haiku");
    trial_session["dir"] = json!("sessions/issue-1/20261201T090000Z-design");
    trial_session["worker"] = json!("design");
    trial_session["cost"] = json!({});
    write_file(
        &output.join("runs/1.json"),
        &json!({"id": 1, "sessions": [trial_session]}).to_string(),
    );
    let mut scorer_session = ran_of_0_30("opus");
    scorer_session["record"] = json!("scorer/20261201T100000Z-scorer");
    write_file(
        &output.join("score.json"),
        &json!({"correctness": "pass", "session": scorer_session}).to_string(),
    );

    let db = Database::upgrade(work, &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let run = crate::runs::Runs::new(db.clone())
        .get(RunId::new(1).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run.sessions[0].ran.model, "claude/opus");
    assert_eq!(
        run.sessions[0].ran.reported_model.as_deref(),
        Some("claude-opus-5-5"),
        "the model the harness reported stays as it reported it"
    );
    let files: String = sqlx::query_scalar(
        "SELECT run_files.files FROM runs JOIN run_files ON run_files.id = runs.files
            WHERE runs.id = 1",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    let files: std::collections::BTreeMap<String, String> = serde_json::from_str(&files).unwrap();
    assert_eq!(
        files["config.yaml"],
        "model: claude/claude-opus-5-5\neffort: high\n"
    );
    assert_eq!(files["pipeline.yaml"], PIPELINE_WITH_HARNESSES);
    let read = |path: &str| std::fs::read_to_string(benchmark_run.join(path)).unwrap();
    assert_eq!(
        read(".kept/pipeline/pipeline.yaml"),
        PIPELINE_WITH_HARNESSES
    );
    assert_eq!(read(".kept/pipeline/config.yaml"), "model: claude/sonnet\n");
    assert_eq!(
        read(".kept/configurations/2/config.yaml"),
        "model: claude/haiku\neffort: low\n"
    );
    assert_eq!(
        read(".kept/configurations/3/config.yaml"),
        "{model: haiku}\n",
        "a file whose model the upgrade cannot edit in place is left as it is"
    );
    assert_eq!(
        read("2/1/1/configuration/config.yaml"),
        "model: claude/haiku\neffort: low\n"
    );
    assert_eq!(
        read("2/1/1/configuration/pipeline.yaml"),
        PIPELINE_WITH_HARNESSES
    );
    let trial_run = read_json(&output.join("runs/1.json"));
    assert_eq!(trial_run["sessions"][0]["model"], "claude/haiku");
    assert_eq!(
        trial_run["sessions"][0]["reported_model"],
        "claude-opus-5-5"
    );
    let score = read_json(&output.join("score.json"));
    assert_eq!(score["session"]["model"], "claude/opus");
    assert_eq!(score["correctness"], "pass");
}

#[test_log::test(tokio::test)]
async fn an_upgrade_from_0_30_keeps_each_session_as_started_fresh_and_worked_as_its_stages_did() {
    let work_dir = tempfile::tempdir().unwrap();
    let work = work_dir.path();
    Database::make_of_0_30(work).await;
    let session = |dir: &str, worker: &str| {
        let mut session = ran_of_0_30("claude/opus");
        session["dir"] = json!(dir);
        session["worker"] = json!(worker);
        session
    };
    crate::testing::keep_record(
        work,
        &json!({
            "id": 1,
            "item": 7,
            "pull": 8,
            "started_at": "2026-12-01T09:00:00Z",
            "ended_at": "2026-12-01T10:00:00Z",
            "outcome": "failed",
            "sessions": [
                session("sessions/1/20261201T090000Z-implement", "implement"),
                session("sessions/1/20261201T093000Z-review", "review"),
            ],
            "stages": [
                {
                    "stage": "implement",
                    "started_at": "2026-12-01T09:00:00Z",
                    "ended_at": "2026-12-01T09:20:00Z",
                    "outcome": "done",
                    "session": 1,
                },
                {
                    "stage": "fix",
                    "started_at": "2026-12-01T09:40:00Z",
                    "session": 1,
                },
            ],
        }),
    )
    .await;

    let db = Database::upgrade(work, &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let runs = crate::runs::Runs::new(db);
    let later = RunId::new(2).unwrap();
    let earlier = runs
        .earlier_session(Number(8), "implement", later)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        earlier,
        linewright_core::session::Earlier {
            from: linewright_core::session::EarlierFrom::Run {
                session: linewright_core::runs::SessionOf {
                    run: RunId::new(1).unwrap(),
                    number: linewright_core::runs::SessionNumber(0),
                },
                harness: linewright_core::harness::HarnessKind::Claude,
                last_worked: linewright_core::testing::at("2026-12-01T10:00:00Z"),
            },
            record: work.join("sessions/1/20261201T090000Z-implement/transcript.jsonl"),
        },
        "it last worked as its run ended, its last stage being left open"
    );
    assert_eq!(
        runs.earlier_session(Number(7), "review", later)
            .await
            .unwrap(),
        None,
        "no stage worked in the review session, so no turn of it is known to have started"
    );
    assert_eq!(
        runs.interrupted_origin(RunId::new(1).unwrap(), "implement")
            .await
            .unwrap(),
        Some(linewright_core::session::SessionOrigin::Fresh(None))
    );
}

/// A pipeline file of 0.30's with a wait inside a group.
const PIPELINE_WITH_A_WAIT_OF_0_30: &str = "workers:
  implement: {}
on: []
stages:
  implement:
    worker: implement
    prompt: implement.md
    result: done.schema.json
    next:
      done:
        then: shepherd
  shepherd:
    start: checks
    stages:
      checks:
        wait: checks
        deadline: 6h
        next:
          passed: {}
          failed: {}
    next:
      passed: {}
      failed: {}
";

/// A pipeline file of 0.30's with no wait.
const PIPELINE_WITHOUT_A_WAIT_OF_0_30: &str = "workers:
  implement: {}
on: []
stages:
  implement:
    worker: implement
    prompt: implement.md
    result: done.schema.json
    next:
      done: {}
";

/// Makes, in a database of 0.30's, the visit `visit` of run `run` one to
/// a wait.
async fn make_wait_of_0_30(work_dir: &Path, run: i64, visit: i64) {
    let pool = crate::testing::back_door(work_dir).await;
    sqlx::query(
        "UPDATE run_stages SET kind = 'wait', wait_commit = 'abc123', session = NULL
            WHERE run = ? AND visit = ?",
    )
    .bind(run)
    .bind(visit)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
}

/// The upgrade from 0.30 cancels each run in flight whose pipeline has a
/// wait, at a wait or not, and discards each failed one, naming their
/// items, and takes every wait out of the stages of the runs it keeps,
/// numbering the visits left again. A run whose pipeline has no wait stays
/// as it was.
#[test_log::test(tokio::test)]
async fn an_upgrade_from_0_30_ends_each_run_of_a_pipeline_with_a_wait_and_lists_no_wait() {
    let work_dir = tempfile::tempdir().unwrap();
    let work = work_dir.path();
    Database::make_of_0_30(work).await;
    let visit = |name: &str, outcome: Option<&str>, outputs: serde_json::Value| {
        json!({
            "stage": name,
            "started_at": "2026-12-01T09:00:00Z",
            "ended_at": outcome.map(|_| "2026-12-01T09:20:00Z"),
            "outcome": outcome,
            "outputs": outputs,
        })
    };
    let implement_visit = visit("implement", Some("done"), json!([{"pull_request": 20}]));
    let checking = visit("checks", None, json!([]));
    let shepherd_visit = json!({
        "stage": "shepherd",
        "started_at": "2026-12-01T09:20:00Z",
        "ended_at": "2026-12-01T09:50:00Z",
        "outcome": "passed",
        "stages": [
            visit("checks", Some("failed"), json!([])),
            visit("fix", Some("done"), json!([{"issue": 31}])),
        ],
    });
    let merge_visit = visit("merge", Some("done"), json!([{"issue": 30}]));
    let with_wait = json!({"pipeline.yaml": PIPELINE_WITH_A_WAIT_OF_0_30});
    let without_wait = json!({"pipeline.yaml": PIPELINE_WITHOUT_A_WAIT_OF_0_30});
    let ended = Some("2026-12-01T10:00:00Z");
    let records = [
        (
            1,
            "waiting",
            None,
            &with_wait,
            vec![&implement_visit, &checking],
        ),
        (
            2,
            "failed",
            ended,
            &with_wait,
            vec![&implement_visit, &checking],
        ),
        (
            3,
            "done",
            ended,
            &with_wait,
            vec![&implement_visit, &shepherd_visit, &merge_visit],
        ),
        (4, "working", None, &without_wait, vec![&implement_visit]),
        (5, "working", None, &with_wait, vec![&implement_visit]),
        (6, "failed", ended, &without_wait, vec![&implement_visit]),
    ];
    for (id, outcome, ended_at, files, stages) in records {
        crate::testing::keep_record(
            work,
            &json!({
                "id": id,
                "item": 5 + 2 * id,
                "pull": 6 + 2 * id,
                "started_at": "2026-12-01T09:00:00Z",
                "ended_at": ended_at,
                "outcome": outcome,
                "files": files,
                "sessions": [],
                "stages": stages,
            }),
        )
        .await;
    }
    for (run, wait) in [(1, 2), (2, 2), (3, 3)] {
        make_wait_of_0_30(work, run, wait).await;
    }
    let pool = crate::testing::back_door(work).await;
    sqlx::raw_sql(
        "UPDATE runs SET clone = 'stage-implement-' || id;
        UPDATE runs SET resuming_since = '2026-12-01T10:30:00Z' WHERE id = 2;",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let (log, _guard) = crate::testing::Log::capture();

    let db = Database::upgrade(work, &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let runs = crate::runs::Runs::new(db);
    let mut kept = vec![];
    let mut in_shepherd = vec![];
    for id in 1..=6 {
        let run = runs
            .get(RunId::new(id).unwrap())
            .await
            .unwrap()
            .unwrap()
            .listed(linewright_core::testing::at("2026-12-02T00:00:00Z"), false);
        let listed: Vec<(String, Option<String>, Vec<linewright_core::runs::Output>)> = run
            .stages
            .iter()
            .map(|stage| {
                (
                    stage.stage.clone(),
                    stage.outcome.clone(),
                    stage.outputs.clone(),
                )
            })
            .collect();
        for top in &run.stages {
            if let linewright_core::runs::ListedKind::Group { stages } = &top.kind {
                in_shepherd.extend(stages.iter().map(|inner| inner.stage.clone()));
            }
        }
        kept.push((run.outcome, run.discarded, listed));
    }
    let named = |stage: &str, outcome: &str, outputs: Vec<linewright_core::runs::Output>| {
        (stage.to_owned(), Some(outcome.to_owned()), outputs)
    };
    let implemented = || {
        named(
            "implement",
            "done",
            vec![linewright_core::runs::Output::PullRequest(20)],
        )
    };
    let shepherded = named(
        "shepherd",
        "passed",
        vec![linewright_core::runs::Output::Issue(31)],
    );
    let merged = named(
        "merge",
        "done",
        vec![linewright_core::runs::Output::Issue(30)],
    );
    assert_eq!(
        kept,
        [
            (
                linewright_core::runs::Outcome::Cancelled,
                false,
                vec![implemented()]
            ),
            (
                linewright_core::runs::Outcome::Failed,
                true,
                vec![implemented()]
            ),
            (
                linewright_core::runs::Outcome::Done,
                false,
                vec![implemented(), shepherded, merged]
            ),
            (
                linewright_core::runs::Outcome::Working,
                false,
                vec![implemented()]
            ),
            (
                linewright_core::runs::Outcome::Cancelled,
                false,
                vec![implemented()]
            ),
            (
                linewright_core::runs::Outcome::Failed,
                false,
                vec![implemented()]
            ),
        ]
    );
    assert_eq!(in_shepherd, ["fix"], "the wait leaves the group it was in");
    assert_eq!(
        runs.clones().await.unwrap(),
        ["stage-implement-4", "stage-implement-6"],
        "the clones of the cancelled and the discarded runs go"
    );
    assert_eq!(
        runs.resuming().await.unwrap(),
        [],
        "a discarded run no longer resumes"
    );
    let warnings = log.lines("WARN");
    assert!(
        just_these(
            &warnings,
            &[
                "the upgrade cancelled run 1 of #7, as its pipeline has a wait",
                "the upgrade discarded run 2 of #9, as its pipeline has a wait",
                "the upgrade cancelled run 5 of #15, as its pipeline has a wait",
            ]
        ),
        "{warnings:#?}"
    );
}

/// The record of a trial's run of 0.30 that came to the wait `checks`.
const TRIAL_RUN_AT_A_WAIT_OF_0_30: &str = r#"{
    "id": 1, "started_at": "2026-12-01T09:00:00Z",
    "started_by": {"event": {}, "entry": 1}, "item": null, "pull": 10,
    "outcome": "waiting", "discarded": false, "ended_at": null,
    "stages": [
        {"stage": "implement", "round": 1, "kind": "agent", "outcome": "done", "outputs": [],
            "started_at": "2026-12-01T09:00:00Z", "ended_at": "2026-12-01T09:20:00Z",
            "cost": null},
        {"stage": "shepherd", "round": 1, "kind": "group", "outcome": null,
            "started_at": "2026-12-01T09:20:00Z", "ended_at": null,
            "stages": [
                {"stage": "checks", "round": 1, "kind": "wait", "outcome": null,
                    "started_at": "2026-12-01T09:20:00Z", "ended_at": null}
            ]}
    ],
    "sessions": []
}"#;

/// The upgrade from 0.30 keeps a trial whose run came to a wait as one
/// whose run ended done, to be scored, and its output says so.
#[test_log::test(tokio::test)]
async fn an_upgrade_from_0_30_keeps_a_trial_whose_run_came_to_a_wait_as_done() {
    let work_dir = tempfile::tempdir().unwrap();
    let work = work_dir.path();
    Database::make_of_0_30(work).await;
    let pool = crate::testing::back_door(work).await;
    sqlx::raw_sql(
        "INSERT INTO benchmarks (id, name, stage) VALUES (1, 'flows', NULL);
        INSERT INTO tasks (id, benchmark, name, run, seq) VALUES (1, 1, 'red', 4, 1);
        INSERT INTO benchmark_runs (id, benchmark, launched_at, repetitions, state)
            VALUES (1, 1, '2026-12-01T08:00:00Z', 1, 'open');
        INSERT INTO benchmark_run_tasks (benchmark_run, seq, task) VALUES (1, 0, 1);
        INSERT INTO benchmark_run_configurations (benchmark_run, seq, name)
            VALUES (1, 0, 'as-is');
        INSERT INTO trials (benchmark_run, repetition, task_seq, configuration_seq, state,
                outcome, money, seconds, stages)
            VALUES (1, 1, 0, 0, 'ran', 'waiting', NULL, 1200.0, '[]');",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let output = work.join("benchmark-runs/1/1/1/1");
    write_file(&output.join("outcome"), "waiting\n");
    write_file(&output.join("runs/1.json"), TRIAL_RUN_AT_A_WAIT_OF_0_30);
    write_file(
        &output.join("stages.json"),
        &json!([
            {"stage": "implement", "round": 1, "outcome": "done"},
            {"stage": "checks", "round": 1, "outcome": null},
        ])
        .to_string(),
    );

    let db = Database::upgrade(work, &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let record = crate::benchmarks::BenchmarkRuns::new(db)
        .show("1".parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let outcomes: Vec<Option<OutcomeName>> = record
        .trials
        .values()
        .map(|state| state.run().map(|run| run.outcome))
        .collect();
    assert_eq!(
        outcomes,
        [Some(OutcomeName::Ended(
            linewright_core::runs::Ending::Done
        ))]
    );
    let state = record.trials.values().next();
    assert!(
        matches!(state, Some(TrialState::Ran { .. })),
        "the trial waits for its scorer: {state:?}"
    );
    assert_eq!(
        std::fs::read_to_string(output.join("outcome")).unwrap(),
        "done\n"
    );
    let run = read_json(&output.join("runs/1.json"));
    assert_eq!(run["outcome"], "done");
    assert_eq!(
        run["ended_at"], "2026-12-01T09:20:00Z",
        "the run ended as it came to the wait"
    );
    assert_eq!(run["stages"][1]["stages"], json!([]));
    assert_eq!(run["stages"][1]["ended_at"], "2026-12-01T09:20:00Z");
    assert_eq!(
        read_json(&output.join("stages.json")),
        json!([{"stage": "implement", "round": 1, "outcome": "done"}]),
        "the stages the output lists leave the wait out"
    );
}

/// The upgrade takes out of the operator's settings that runs kept each
/// `LINEWRIGHT_*` name, which this release refuses there, keeping the
/// rest: runs whose settings come to the same then share them.
#[test_log::test(tokio::test)]
async fn an_upgrade_takes_linewright_variables_out_of_the_operators_settings_runs_kept() {
    let work_dir = tempfile::tempdir().unwrap();
    let work = work_dir.path();
    Database::before_without_reserved_variables(work)
        .await
        .pool()
        .close()
        .await;
    for id in 1..=3 {
        crate::testing::keep_record(
            work,
            &json!({
                "id": id,
                "item": 10 + id,
                "started_at": "2026-12-01T09:00:00Z",
                "ended_at": null,
                "outcome": "working",
                "files": {"pipeline.yaml": "on: []\n"},
                "sessions": [],
                "stages": [],
            }),
        )
        .await;
    }
    let kept = [
        (
            1,
            r#"{"pass":["CARGO_*","LINEWRIGHT_*"],"set":{"LINEWRIGHT_FOO":"x","MODE":"ci"}}"#,
        ),
        (
            2,
            r#"{"pass":["CARGO_*","LINEWRIGHT_FOO"],"set":{"MODE":"ci"}}"#,
        ),
        (3, r#"{"pass":["CARGO_*"],"set":{"MODE":"old"}}"#),
    ];
    let pool = crate::testing::back_door(work).await;
    for (run, env) in kept {
        sqlx::query("INSERT INTO operator_envs (hash, env) VALUES (?, ?)")
            .bind(format!("hash-{run}"))
            .bind(env)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE runs SET operator_env = (SELECT id FROM operator_envs WHERE hash = ?)
                WHERE id = ?",
        )
        .bind(format!("hash-{run}"))
        .bind(run)
        .execute(&pool)
        .await
        .unwrap();
    }
    pool.close().await;

    let db = Database::upgrade(work, &UpgradeSettings::for_tests())
        .await
        .unwrap();

    let in_flight = crate::runs::Runs::new(db.clone())
        .in_flight()
        .await
        .unwrap();
    let envs: Vec<(u64, linewright_core::session_env::OperatorEnv)> = in_flight
        .into_iter()
        .map(|run| (run.id.get(), run.operator_env))
        .collect();
    assert_eq!(
        envs,
        [
            (1, operator_env(&["CARGO_*"], "ci")),
            (2, operator_env(&["CARGO_*"], "ci")),
            (3, operator_env(&["CARGO_*"], "old")),
        ]
    );
    let kept_ci: i64 =
        sqlx::query_scalar("SELECT COUNT(DISTINCT operator_env) FROM runs WHERE id IN (1, 2)")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(
        kept_ci, 1,
        "runs whose settings come to the same share them"
    );
}
