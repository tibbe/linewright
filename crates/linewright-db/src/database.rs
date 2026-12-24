//! Linewright's own records: one SQLite database in the work directory, which
//! every Linewright process on the host may have open at once.

use std::cmp::Ordering;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use chrono::{DateTime, SecondsFormat};
use futures_util::future::BoxFuture;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Connection as _, SqlitePool};

use linewright_core::domain::Timestamp;

mod benchmark_ids;
mod benchmark_names;
mod clean_names;
mod group_syntax;
mod model_harnesses;
mod moves;
mod no_waits;
mod numbered_runs;
mod operator_env_column;
pub(crate) mod removal;
mod removed_records;
mod reserved_variables;
mod session_origins;
mod session_records;
mod stage_tree;
mod task_sessions;
mod trial_sessions;
mod trial_stage_costs;

/// The database's file, in the work directory.
const DATABASE_FILE: &str = "linewright.db";

/// The file beside the database that every handle holds a shared `flock`
/// on, and that a handle changing the schema holds exclusively.
const LOCK_FILE: &str = "linewright.db.lock";

/// How long a statement waits for another connection's write lock.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// A change of the schema, from the version before it to its own. It runs
/// with foreign keys unenforced, so that it can make a table again that
/// others refer to, and is refused when it leaves a foreign key unmet.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
#[derive(Clone, Copy)]
pub(crate) enum Migration {
    Sql(&'static str),
    /// A change of the files of the work directory that the database
    /// refers to, given the work directory. It runs inside the schema's
    /// change, which it rolls back by failing, so it must be idempotent:
    /// the next open runs it again on what a failed run left.
    WorkDir(fn(&Path) -> anyhow::Result<()>),
    /// A change of the files of the work directory, as
    /// [`Migration::WorkDir`]'s, that reads the operator's settings.
    WorkDirSettings(fn(&Path, &UpgradeSettings) -> anyhow::Result<()>),
    /// Moves of the files of the work directory that the database refers
    /// to, which the query gives, run on the schema as the change has made
    /// it so far: rows of a source and a target, each a path relative to
    /// the work directory in a directory of it.
    Moves(&'static str),
    /// Keeps in `table`, which an earlier change made with the column
    /// `name`, the name of each entry of the directory `dir` under the work
    /// directory, none when there is no such directory.
    Entries {
        table: &'static str,
        dir: &'static str,
    },
    /// A change of the rows, run on the schema as the change has made it so
    /// far.
    Rows(fn(&mut sqlx::SqliteConnection) -> BoxFuture<'_, anyhow::Result<()>>),
    /// A removal of records, run on the schema as the change has made it so
    /// far, which gives what it removed. Its paths are removed, and what it
    /// removed is logged, only once the change is committed, so no later
    /// change of the work directory in the list may move what is at them or
    /// put anything there.
    Removes(fn(&mut sqlx::SqliteConnection) -> BoxFuture<'_, anyhow::Result<removal::Removal>>),
    /// A change of the rows and of the files of the work directory, given
    /// the work directory, which gives what it removed as
    /// [`Migration::Removes`] does. It runs inside the schema's change, so
    /// its changes of the work directory must be idempotent, as
    /// [`Migration::WorkDir`]'s.
    WorkDirRemoves(
        for<'a> fn(
            &'a mut sqlx::SqliteConnection,
            &'a Path,
        ) -> BoxFuture<'a, anyhow::Result<removal::Removal>>,
    ),
    /// A change of the rows that reads the operator's settings, run on the
    /// schema as the change has made it so far.
    Settings(
        for<'a> fn(
            &'a mut sqlx::SqliteConnection,
            &'a UpgradeSettings,
        ) -> BoxFuture<'a, anyhow::Result<()>>,
    ),
}

/// Every change of the schema, in order: the schema's version is how many of
/// them a database has had. The schema a released migration makes never
/// changes; a later change is a new entry.
static MIGRATIONS: &[Migration] = &[
    RELEASES_TABLE,
    Migration::Sql(RUNS_TABLES),
    Migration::Sql(BOOKKEEPING_TABLES),
    Migration::Sql(SESSION_COSTS),
    Migration::Sql(PUSHED_BRANCHES_TABLES),
    Migration::Sql(BENCHMARKS_TABLES),
    Migration::Sql(BENCHMARK_RUNS_TABLES),
    Migration::Sql(BENCHMARK_RUN_ENDS),
    Migration::Sql(TASKS_IN_ORDER),
    Migration::Sql(benchmark_names::TABLES),
    Migration::WorkDir(benchmark_names::move_files),
    Migration::Sql(TRIALS_BUILD_FAILED),
    Migration::Sql(benchmark_ids::TASK_DIRS),
    benchmark_ids::TASK_DIRS_ENTRIES,
    Migration::Sql(benchmark_ids::TABLES),
    Migration::Moves(benchmark_ids::MOVES),
    Migration::Sql(AUTOMATION_PATHS),
    Migration::Sql(WORKFLOW_RUN_TRIGGERS),
    clean_names::CLEAN_NAMES,
    Migration::Sql(SIGN_IN_TABLES),
    Migration::Sql(OAUTH_TABLES),
    Migration::Sql(SIGN_IN_PURPOSES),
    Migration::Sql(USED_REFRESH_TOKENS),
    Migration::Sql(ENDED_BROWSER_SESSIONS),
    Migration::Sql(ALLOWED_REQUESTS),
    removed_records::OF_0_27,
    numbered_runs::TABLES,
    numbered_runs::IDS_BEFORE,
    numbered_runs::DROP_IDS_BEFORE,
    Migration::Sql(OBSERVED_TABLES),
    Migration::Sql(RESTARTS),
    Migration::Sql(BENCHMARK_TARGETS),
    Migration::Sql(STAGE_COSTS),
    Migration::Sql(OBSERVED_CONFLICTS),
    Migration::Sql(OUTPUT_ENDS),
    Migration::Sql(OBSERVED_MARKS),
    Migration::Sql(MADE_TABLE),
    Migration::Sql(ITEMS_AT_START),
    Migration::Sql(STAGE_SESSIONS),
    Migration::Sql(SESSIONS_OF_WORKERS),
    Migration::Sql(BOARD_ITEMS),
    Migration::Sql(ONE_WAITING_RUN_PER_PULL),
    Migration::Sql(WAIT_COMMITS),
    removed_records::OF_UNRELEASED_BUILDS,
    Migration::Sql(OPERATOR_ENVS),
    Migration::Sql(WHOLE_RUNS),
    Migration::Sql(RESUMES),
    Migration::Sql(WHOLE_BENCHMARKS),
    Migration::Sql(NO_HEAD_MARKS),
    operator_env_column::REQUIRED,
    stage_tree::VISITS,
    stage_tree::TRIAL_RUNS,
    group_syntax::RUN_FILES,
    group_syntax::KEPT_FILES,
    task_sessions::SESSIONS_BY_WORKER,
    trial_stage_costs::BY_TARGET,
    Migration::Sql(trial_sessions::TRIAL_SESSIONS_TABLE),
    trial_sessions::FROM_OUTPUTS,
    Migration::Sql(STAGE_STARTS),
    Migration::Sql(OBSERVED_HEEDED),
    Migration::Sql(NO_PUSH_ID_MARKS),
    Migration::Sql(CI_WATCHED_MARKS),
    session_records::OUTPUTS,
    model_harnesses::IN_DATABASE,
    model_harnesses::IN_WORK_DIR,
    session_origins::TIMES_AND_ORIGINS,
    Migration::Sql(OBSERVED_SETTLED),
    Migration::Sql(ENTRY_LIMITS),
    Migration::Sql(TURN_COSTS),
    no_waits::RECORDS,
    no_waits::TRIAL_OUTPUTS,
    Migration::Sql(MERGE_NOTICES),
    reserved_variables::WITHOUT_RESERVED,
];

/// For each pull request, the notice that a skipped merge last posted on
/// it: of which head, with which reasons, as which comment.
const MERGE_NOTICES: &str = "CREATE TABLE merge_notices (
        number INTEGER PRIMARY KEY CHECK (number > 0),
        head TEXT NOT NULL,
        reasons TEXT NOT NULL,
        comment_id TEXT NOT NULL
    ) STRICT;";

/// The dollar cost of each turn of a session of a run that ended with one,
/// in whole micro-dollars, with when it ended.
const TURN_COSTS: &str = "CREATE TABLE turn_costs (
        run INTEGER NOT NULL,
        session INTEGER NOT NULL,
        ended_at TEXT NOT NULL,
        micro_usd INTEGER NOT NULL CHECK (micro_usd >= 0)
    ) STRICT;
    CREATE INDEX turn_costs_by_end ON turn_costs (ended_at);";

/// What the `on` entries' limits count: the key of the entry that started
/// each run, NULL for each run that an earlier release kept, as no limit
/// counted it; when a person last acted on each item; and when Linewright
/// last refused an event through each entry on each item.
const ENTRY_LIMITS: &str = "ALTER TABLE runs ADD COLUMN entry_key TEXT;
    CREATE TABLE person_actions (
        item INTEGER PRIMARY KEY CHECK (item > 0),
        at TEXT NOT NULL
    ) STRICT;
    CREATE TABLE limit_refusals (
        entry_key TEXT NOT NULL,
        item INTEGER NOT NULL CHECK (item > 0),
        at TEXT NOT NULL,
        PRIMARY KEY (entry_key, item)
    ) STRICT;";

/// For each pull request, each of its head commits whose checks Linewright
/// saw settled, with how they last concluded.
const OBSERVED_SETTLED: &str = "CREATE TABLE observed_settled (
        number INTEGER NOT NULL CHECK (number > 0),
        commit_id TEXT NOT NULL,
        conclusion TEXT NOT NULL CHECK (conclusion IN ('success', 'failure')),
        PRIMARY KEY (number, commit_id)
    ) STRICT;";

/// Keeps, of the commits that earlier releases watched for CI, each that a
/// push pushed after Linewright first saw the repository and after an `on`
/// entry started using `check_suite_completed` or `commit_status`, by the
/// latest such push, and forgets the rest, which [`Mark`] cannot read.
///
/// [`Mark`]: linewright_core::store::events::Mark
const CI_WATCHED_MARKS: &str = r"
    WITH pushed (sha, at) AS (
        SELECT json_extract(mark, '$.pushed.commit'), at FROM observed_marks
            WHERE json_extract(mark, '$.pushed') IS NOT NULL
        UNION ALL
        SELECT json_extract(mark, '$.push.after'), at FROM observed_marks
            WHERE json_extract(mark, '$.push') IS NOT NULL
    ),
    ci (since) AS (
        SELECT MIN(julianday(since)) FROM observed_heeded
            WHERE event IN ('check_suite_completed', 'commit_status')
    )
    INSERT INTO observed_marks (mark, at)
        SELECT json_object('ci_watched', json_object('commit', pushed.sha)), MAX(pushed.at)
        FROM pushed, observed, ci
        WHERE julianday(pushed.at) > julianday(observed.first_sight)
            AND julianday(pushed.at) > ci.since
        GROUP BY pushed.sha;
    DELETE FROM observed_marks WHERE json_extract(mark, '$.pushed') IS NOT NULL;";

/// Deletes every mark of a push by its ID in the repository's activity,
/// which [`Mark`] cannot read, and has `push` heeded from no earlier than
/// the latest of those pushes, so that a read of them again is no event.
///
/// [`Mark`]: linewright_core::store::events::Mark
const NO_PUSH_ID_MARKS: &str = r#"
    UPDATE observed_heeded SET since = latest.at
        FROM (SELECT MAX(at) AS at FROM observed_marks WHERE mark LIKE '{"push":{"id":%') AS latest
        WHERE observed_heeded.event = 'push' AND latest.at > observed_heeded.since;
    DELETE FROM observed_marks WHERE mark LIKE '{"push":{"id":%';"#;

/// Each optional event that an `on` entry uses, by its name, with when an
/// entry started using it: where Linewright has seen the repository, each
/// optional event, since it first saw it.
const OBSERVED_HEEDED: &str = "CREATE TABLE observed_heeded (
        event TEXT PRIMARY KEY,
        since TEXT NOT NULL
    ) STRICT;
    WITH optional (event) AS (
        VALUES ('push'), ('pull_request_synchronized'), ('check_suite_completed'),
            ('commit_status'), ('workflow_run_completed')
    )
    INSERT INTO observed_heeded (event, since)
        SELECT optional.event, observed.first_sight FROM optional, observed;";

/// The schema's version before the pipeline files that earlier releases
/// kept were brought to the syntax of groups: the number of the changes
/// before [`group_syntax::RUN_FILES`].
#[cfg(any(test, feature = "test-utils"))]
pub(crate) const BEFORE_GROUP_SYNTAX: u32 = 52;

/// The stage visits by when they started, so that reading those of a window
/// takes the window's rows rather than every visit kept.
const STAGE_STARTS: &str = "CREATE INDEX run_stages_by_start ON run_stages (started_at);";

/// Deletes every mark of a pull request's head, which [`Mark`] cannot read.
///
/// [`Mark`]: linewright_core::store::events::Mark
const NO_HEAD_MARKS: &str = r#"DELETE FROM observed_marks WHERE mark LIKE '{"head":%';"#;

/// Since when each failed run that a person resumed has waited to go on,
/// until it does or is discarded: NULL for every other run, and for each
/// run that an earlier release kept, as none of them is resuming.
const RESUMES: &str = "ALTER TABLE runs ADD COLUMN resuming_since TEXT
        CHECK (resuming_since IS NULL OR (outcome = 'failed' AND discarded = 0));";

/// The operator's `session-env` and `session-pass-env` that each run
/// started with, kept once for every run that started with the same, as
/// JSON. A run that an earlier release kept has none here: a later change
/// gives it the operator's settings. The values can be secrets.
const OPERATOR_ENVS: &str = "CREATE TABLE operator_envs (
        id INTEGER PRIMARY KEY,
        hash TEXT NOT NULL UNIQUE,
        env TEXT NOT NULL
    ) STRICT;
    CREATE TABLE run_operator_envs (
        run INTEGER PRIMARY KEY REFERENCES runs (id) ON DELETE CASCADE,
        env INTEGER NOT NULL REFERENCES operator_envs (id)
    ) STRICT;";

/// The record of runs as this release keeps it, each field that a run of
/// this release has required, or required where it applies: what started
/// each run, its files, how its item stood at its start, to the time where
/// it closed, its end once it ended, the commit of each wait and no session
/// for one, and what each session ran with, its worker, its ID in its
/// harness, its cost and the time its timeout counted. A row that lacks one
/// fails the change. `runs`, `run_stages` and `sessions` are
/// made again, as their columns and CHECK constraints change; `runs` keeps
/// the last ID it gave. The record of what a release made once goes.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
const WHOLE_RUNS: &str = "CREATE TEMP TABLE last_run AS
        SELECT seq FROM sqlite_sequence WHERE name = 'runs';
    CREATE TABLE runs_whole (
        id INTEGER PRIMARY KEY AUTOINCREMENT CHECK (id > 0),
        started_at TEXT NOT NULL,
        event TEXT NOT NULL,
        entry INTEGER NOT NULL CHECK (entry > 0),
        item INTEGER CHECK (item > 0),
        item_at_start TEXT CHECK (item_at_start <> 'closed'),
        pull INTEGER CHECK (pull > 0),
        branch TEXT,
        files INTEGER NOT NULL REFERENCES run_files (id),
        outcome TEXT NOT NULL
            CHECK (outcome IN ('done', 'failed', 'cancelled', 'working', 'waiting')),
        discarded INTEGER NOT NULL DEFAULT 0 CHECK (discarded IN (0, 1)),
        ended_at TEXT,
        reason TEXT,
        clone TEXT,
        taken TEXT,
        CHECK ((item IS NULL) = (item_at_start IS NULL)),
        CHECK ((reason IS NOT NULL) = (outcome = 'failed')),
        CHECK (discarded = 0 OR outcome = 'failed'),
        CHECK ((ended_at IS NULL) = (outcome IN ('working', 'waiting')))
    ) STRICT;
    INSERT INTO runs_whole (id, started_at, event, entry, item, item_at_start, pull, branch,
            files, outcome, discarded, ended_at, reason, clone, taken)
        SELECT id, started_at, event, entry, item, item_at_start, pull, branch, files, outcome,
            discarded, ended_at, reason, clone, taken
        FROM runs;
    DROP TABLE runs;
    ALTER TABLE runs_whole RENAME TO runs;
    DELETE FROM sqlite_sequence WHERE name = 'runs';
    INSERT INTO sqlite_sequence (name, seq)
        SELECT 'runs', MAX(seq) FROM (SELECT seq FROM last_run UNION ALL SELECT MAX(id) FROM runs)
        HAVING MAX(seq) IS NOT NULL;
    DROP TABLE last_run;
    CREATE INDEX runs_by_item ON runs (item);
    CREATE INDEX runs_by_pull ON runs (pull);
    CREATE INDEX runs_by_start ON runs (started_at, id);
    CREATE INDEX runs_in_flight ON runs (outcome) WHERE outcome IN ('working', 'waiting');
    CREATE UNIQUE INDEX one_waiting_run_per_pull ON runs (pull) WHERE outcome = 'waiting';
    CREATE TABLE run_stages_whole (
        run INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        visit INTEGER NOT NULL CHECK (visit > 0),
        stage TEXT NOT NULL,
        round INTEGER NOT NULL CHECK (round > 0),
        wait INTEGER NOT NULL CHECK (wait IN (0, 1)),
        wait_commit TEXT,
        session INTEGER,
        outcome TEXT,
        started_at TEXT NOT NULL,
        ended_at TEXT,
        cost TEXT,
        result TEXT,
        PRIMARY KEY (run, visit),
        CHECK ((wait = 1) = (wait_commit IS NOT NULL)),
        CHECK (wait = 0 OR session IS NULL),
        CHECK (outcome IS NULL OR ended_at IS NOT NULL)
    ) STRICT;
    INSERT INTO run_stages_whole (run, visit, stage, round, wait, wait_commit, session, outcome,
            started_at, ended_at, cost, result)
        SELECT run, visit, stage, round, wait, wait_commit, session, outcome, started_at,
            ended_at, cost, result
        FROM run_stages;
    DROP TABLE run_stages;
    ALTER TABLE run_stages_whole RENAME TO run_stages;
    CREATE INDEX run_stages_by_stage ON run_stages (stage, run);
    CREATE TABLE sessions_whole (
        run INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        dir TEXT NOT NULL,
        worker TEXT NOT NULL,
        harness TEXT NOT NULL,
        ran TEXT NOT NULL,
        cost TEXT NOT NULL,
        counted REAL NOT NULL CHECK (counted >= 0),
        goes_on INTEGER NOT NULL CHECK (goes_on IN (0, 1)),
        PRIMARY KEY (run, seq)
    ) STRICT;
    INSERT INTO sessions_whole (run, seq, dir, worker, harness, ran, cost, counted, goes_on)
        SELECT run, seq, dir, worker, harness, ran, cost, counted, goes_on FROM sessions;
    DROP TABLE sessions;
    ALTER TABLE sessions_whole RENAME TO sessions;
    CREATE INDEX sessions_of_workers ON sessions (run, worker, seq);
    DROP TABLE made;";

/// The record of benchmarks in which each task names the run it was
/// captured from by its ID, each benchmark run that ended or was cancelled
/// has its end, and each trial with a run has one of the outcomes of a run
/// of the pipeline, or `interrupted` for one a stop interrupted, with what
/// each of its stages cost: none where a trial kept no stages, as one with
/// a run kept them only where there were some. A row that lacks the rest,
/// or names its run otherwise, fails the change. `tasks`, `benchmark_runs`
/// and `trials` are made again, as their columns and CHECK constraints
/// change.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
const WHOLE_BENCHMARKS: &str = "CREATE TABLE tasks_whole (
        id INTEGER PRIMARY KEY CHECK (id > 0),
        benchmark INTEGER NOT NULL REFERENCES benchmarks (id),
        name TEXT NOT NULL,
        run INTEGER NOT NULL CHECK (run > 0),
        seq INTEGER NOT NULL CHECK (seq > 0),
        UNIQUE (benchmark, seq),
        UNIQUE (benchmark, name)
    ) STRICT;
    INSERT INTO tasks_whole (id, benchmark, name, run, seq)
        SELECT id, benchmark, name, run, seq FROM tasks;
    DROP TABLE tasks;
    ALTER TABLE tasks_whole RENAME TO tasks;
    CREATE TABLE benchmark_runs_whole (
        id INTEGER PRIMARY KEY CHECK (id > 0),
        benchmark INTEGER NOT NULL REFERENCES benchmarks (id),
        launched_at TEXT NOT NULL,
        repetitions INTEGER NOT NULL CHECK (repetitions > 0),
        state TEXT NOT NULL CHECK (state IN ('open', 'ended', 'cancelled')),
        ended_at TEXT,
        CHECK ((state = 'open') = (ended_at IS NULL))
    ) STRICT;
    INSERT INTO benchmark_runs_whole (id, benchmark, launched_at, repetitions, state, ended_at)
        SELECT id, benchmark, launched_at, repetitions, state, ended_at FROM benchmark_runs;
    DROP TABLE benchmark_runs;
    ALTER TABLE benchmark_runs_whole RENAME TO benchmark_runs;
    CREATE INDEX benchmark_runs_of_benchmarks ON benchmark_runs (benchmark);
    CREATE TABLE trials_whole (
        benchmark_run INTEGER NOT NULL REFERENCES benchmark_runs (id),
        repetition INTEGER NOT NULL CHECK (repetition > 0),
        task_seq INTEGER NOT NULL,
        configuration_seq INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN
            ('pending', 'running', 'ran', 'scoring', 'scored', 'unscored')),
        outcome TEXT CHECK (outcome IN ('done', 'cancelled', 'failed', 'waiting',
            'interrupted')),
        money REAL CHECK (money >= 0),
        seconds REAL CHECK (seconds >= 0),
        correctness TEXT CHECK (correctness IN ('pass', 'fail')),
        leak INTEGER CHECK (leak IN (0, 1)),
        scorer_money REAL CHECK (scorer_money >= 0),
        unscored TEXT CHECK (unscored IN ('build', 'refused', 'outcome', 'scorer', 'cancelled')),
        reason TEXT,
        stages TEXT,
        PRIMARY KEY (benchmark_run, repetition, task_seq, configuration_seq),
        FOREIGN KEY (benchmark_run, task_seq) REFERENCES benchmark_run_tasks (benchmark_run, seq),
        FOREIGN KEY (benchmark_run, configuration_seq)
            REFERENCES benchmark_run_configurations (benchmark_run, seq),
        CHECK (unscored IN ('build', 'refused') OR (outcome IS NULL) = (seconds IS NULL)),
        CHECK (unscored NOT IN ('build', 'refused') OR outcome IS NULL AND seconds IS NOT NULL),
        CHECK (money IS NULL OR outcome IS NOT NULL),
        CHECK ((stages IS NULL) = (outcome IS NULL)),
        CHECK (state NOT IN ('pending', 'running') OR outcome IS NULL),
        CHECK (state NOT IN ('ran', 'scoring', 'scored') OR outcome IS NOT NULL),
        CHECK ((correctness IS NOT NULL) = (state = 'scored')),
        CHECK ((leak IS NOT NULL) = (state = 'scored')),
        CHECK (scorer_money IS NULL OR state = 'scored' OR unscored IS 'scorer'),
        CHECK ((unscored IS NOT NULL) = (state = 'unscored')),
        CHECK (unscored IS NOT 'outcome' AND unscored IS NOT 'scorer' OR outcome IS NOT NULL),
        CHECK ((reason IS NOT NULL) = (unscored IN ('scorer', 'refused')))
    ) STRICT;
    INSERT INTO trials_whole (benchmark_run, repetition, task_seq, configuration_seq, state,
            outcome, money, seconds, correctness, leak, scorer_money, unscored, reason, stages)
        SELECT benchmark_run, repetition, task_seq, configuration_seq, state, outcome, money,
            seconds, correctness, leak, scorer_money, unscored, reason,
            CASE WHEN outcome IS NULL THEN stages ELSE COALESCE(stages, '[]') END
        FROM trials;
    DROP TABLE trials;
    ALTER TABLE trials_whole RENAME TO trials;";

/// The table of the records that a release made once from what earlier
/// releases stored, and the migration that makes it: a database with no run
/// kept without what started it has them all.
const MADE_TABLE: &str = "CREATE TABLE made (
        record TEXT PRIMARY KEY CHECK (record IN ('filed'))
    ) STRICT;
    INSERT INTO made (record)
        SELECT 'filed' WHERE NOT EXISTS (SELECT 1 FROM runs WHERE event IS NULL);";

/// At most one run waits on a pull request: of those that an earlier
/// release left waiting on one, all but the last begun are cancelled now.
const ONE_WAITING_RUN_PER_PULL: &str = "
    CREATE TEMP TABLE superseded AS
        SELECT earlier.id FROM runs AS earlier
            WHERE earlier.outcome = 'waiting' AND EXISTS (SELECT 1 FROM runs AS later
                WHERE later.outcome = 'waiting' AND later.pull = earlier.pull
                    AND later.id > earlier.id);
    UPDATE run_stages SET ended_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
        WHERE ended_at IS NULL AND run IN (SELECT id FROM superseded);
    UPDATE runs SET outcome = 'cancelled', ended_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
        WHERE id IN (SELECT id FROM superseded);
    DROP TABLE superseded;
    CREATE UNIQUE INDEX one_waiting_run_per_pull ON runs (pull) WHERE outcome = 'waiting';";

/// The commit that each wait is about: the head of its run's pull request
/// when the run came to it. NULL for an agent stage, and for a wait kept
/// before waits kept their commits.
const WAIT_COMMITS: &str = "ALTER TABLE run_stages ADD COLUMN wait_commit TEXT
        CHECK (wait = 1 OR wait_commit IS NULL);";

/// What the board last read of each item: `seen` is the JSON of what it
/// read, and `stale` whether the item changed in the store since, or its
/// last read failed.
const BOARD_ITEMS: &str = "CREATE TABLE board_items (
        number INTEGER PRIMARY KEY,
        seen TEXT NOT NULL,
        stale INTEGER NOT NULL CHECK (stale IN (0, 1))
    ) STRICT;";

/// A worker can have many sessions in a run: each that a restart or a
/// retry ended is kept beside the one that followed it.
const SESSIONS_OF_WORKERS: &str = "DROP INDEX sessions_of_workers;
    CREATE INDEX sessions_of_workers ON sessions (run, worker, seq) WHERE worker IS NOT NULL;";

/// Which session each stage visit works in, by its `seq` in the run: NULL
/// for a wait, and for a visit kept before visits kept their sessions. And
/// whether a later stage of a session's worker goes on in it: each session
/// kept before then does.
const STAGE_SESSIONS: &str = "ALTER TABLE run_stages ADD COLUMN session INTEGER;
    ALTER TABLE sessions ADD COLUMN goes_on INTEGER NOT NULL DEFAULT 1
        CHECK (goes_on IN (0, 1));";

/// How each run's item stood when the run started: `open`, `closed` at an
/// unknown time, or the time it closed. NULL for a run without an item, and
/// for one kept before runs kept it.
const ITEMS_AT_START: &str = "ALTER TABLE runs ADD COLUMN item_at_start TEXT;";

/// The pushes, check suites and commits' statuses that Linewright remembers
/// having seen: `mark` is the JSON of what tells each apart, and `at` when it
/// happened.
const OBSERVED_MARKS: &str = "CREATE TABLE observed_marks (
        mark TEXT PRIMARY KEY,
        at TEXT NOT NULL
    ) STRICT;";

/// The journal of a run's writes, by the output's index in its result and
/// the write's among the output's, and how each output of a run's result
/// ended: `end` is a JSON object, done, skipped or failed. The writes of an
/// entry of `on`, at visit 0, go: an entry makes none.
const OUTPUT_ENDS: &str = "ALTER TABLE run_actions RENAME TO run_writes;
    ALTER TABLE run_writes RENAME COLUMN action TO output;
    ALTER TABLE run_writes RENAME COLUMN entry TO write;
    DELETE FROM run_writes WHERE visit = 0;
    CREATE TABLE run_output_ends (
        run INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        visit INTEGER NOT NULL CHECK (visit > 0),
        output INTEGER NOT NULL CHECK (output >= 0),
        end TEXT NOT NULL,
        PRIMARY KEY (run, visit, output)
    ) STRICT;";

/// What Linewright saw of each pull request's conflicts: a JSON list of
/// objects of `head` and `base`, the commits of each pair that it saw in
/// conflict.
const OBSERVED_CONFLICTS: &str =
    "ALTER TABLE observed_items ADD COLUMN conflicts TEXT NOT NULL DEFAULT '[]';
    ALTER TABLE observed_items DROP COLUMN conflicting;";

/// What each agent stage of a trial's run cost: a JSON list of objects of
/// `stage` and `money`, in its pipeline file's order, NULL where the trial
/// has no run or its run went through no agent stage.
const STAGE_COSTS: &str = "ALTER TABLE trials ADD COLUMN stages TEXT;";

/// Benchmarks of a stage by its name or of the whole pipeline, the input
/// that runs record as each agent stage starts, and trials whose run came
/// to a wait. A benchmark's `stage` is its target's stage, NULL for the
/// whole pipeline: an earlier benchmark keeps its stage. `run_stage_inputs`
/// holds the input of the visit of a run's stage. `benchmarks` and `trials`
/// are made again, as their CHECK constraints hold the values that change.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
const BENCHMARK_TARGETS: &str = "CREATE TABLE run_stage_inputs (
        run INTEGER NOT NULL,
        visit INTEGER NOT NULL,
        input TEXT NOT NULL,
        PRIMARY KEY (run, visit),
        FOREIGN KEY (run, visit) REFERENCES run_stages (run, visit) ON DELETE CASCADE
    ) STRICT;
    CREATE TABLE benchmarks_targeted (
        id INTEGER PRIMARY KEY CHECK (id > 0),
        name TEXT NOT NULL UNIQUE,
        stage TEXT
    ) STRICT;
    INSERT INTO benchmarks_targeted (id, name, stage) SELECT id, name, stage FROM benchmarks;
    DROP TABLE benchmarks;
    ALTER TABLE benchmarks_targeted RENAME TO benchmarks;
    CREATE TABLE trials_waiting (
        benchmark_run INTEGER NOT NULL REFERENCES benchmark_runs (id),
        repetition INTEGER NOT NULL CHECK (repetition > 0),
        task_seq INTEGER NOT NULL,
        configuration_seq INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN
            ('pending', 'running', 'ran', 'scoring', 'scored', 'unscored')),
        outcome TEXT CHECK (outcome IN ('done', 'handed-back', 'cancelled', 'usage-limit',
            'failed', 'waiting', 'in-flight', 'interrupted')),
        money REAL CHECK (money >= 0),
        seconds REAL CHECK (seconds >= 0),
        correctness TEXT CHECK (correctness IN ('pass', 'fail')),
        leak INTEGER CHECK (leak IN (0, 1)),
        scorer_money REAL CHECK (scorer_money >= 0),
        unscored TEXT CHECK (unscored IN ('build', 'refused', 'outcome', 'scorer', 'cancelled')),
        reason TEXT,
        PRIMARY KEY (benchmark_run, repetition, task_seq, configuration_seq),
        FOREIGN KEY (benchmark_run, task_seq) REFERENCES benchmark_run_tasks (benchmark_run, seq),
        FOREIGN KEY (benchmark_run, configuration_seq)
            REFERENCES benchmark_run_configurations (benchmark_run, seq),
        CHECK (unscored IN ('build', 'refused') OR (outcome IS NULL) = (seconds IS NULL)),
        CHECK (unscored NOT IN ('build', 'refused') OR outcome IS NULL AND seconds IS NOT NULL),
        CHECK (money IS NULL OR outcome IS NOT NULL),
        CHECK (state NOT IN ('pending', 'running') OR outcome IS NULL),
        CHECK (state NOT IN ('ran', 'scoring', 'scored') OR outcome IS NOT NULL),
        CHECK ((correctness IS NOT NULL) = (state = 'scored')),
        CHECK ((leak IS NOT NULL) = (state = 'scored')),
        CHECK (scorer_money IS NULL OR state = 'scored' OR unscored IS 'scorer'),
        CHECK ((unscored IS NOT NULL) = (state = 'unscored')),
        CHECK (unscored IS NOT 'outcome' AND unscored IS NOT 'scorer' OR outcome IS NOT NULL),
        CHECK ((reason IS NOT NULL) = (unscored IN ('scorer', 'refused')))
    ) STRICT;
    INSERT INTO trials_waiting SELECT * FROM trials;
    DROP TABLE trials;
    ALTER TABLE trials_waiting RENAME TO trials;";

/// What a restart goes on from: each run's clone, by its name under
/// `clones`, and the head of its branch that it last took or pushed; and the
/// result of a stage, kept once accepted, which its actions read.
const RESTARTS: &str = "ALTER TABLE runs ADD COLUMN clone TEXT;
    ALTER TABLE runs ADD COLUMN taken TEXT;
    ALTER TABLE run_stages ADD COLUMN result TEXT;";

/// What Linewright last saw of the store: when it first saw it and where its
/// next read starts, in one row, and what it saw of each item and the
/// attempts of workflow runs that it remembers.
const OBSERVED_TABLES: &str = "CREATE TABLE observed (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        first_sight TEXT NOT NULL,
        cursor TEXT NOT NULL
    ) STRICT;
    CREATE TABLE observed_items (
        number INTEGER PRIMARY KEY CHECK (number > 0),
        through TEXT NOT NULL,
        at_through TEXT NOT NULL,
        conflicting INTEGER CHECK (conflicting IN (0, 1))
    ) STRICT;
    CREATE TABLE observed_attempts (
        run INTEGER NOT NULL CHECK (run >= 0),
        attempt INTEGER NOT NULL CHECK (attempt > 0),
        completed_at TEXT NOT NULL,
        PRIMARY KEY (run, attempt)
    ) STRICT;";

/// The table of the release that made each schema version.
const RELEASES_TABLE: Migration = Migration::Sql(
    "CREATE TABLE releases (
        version INTEGER PRIMARY KEY,
        release TEXT NOT NULL
    ) STRICT",
);

/// Each run outside a trial, its sessions and the input it recorded.
const RUNS_TABLES: &str = "CREATE TABLE runs (
        id INTEGER PRIMARY KEY,
        kind TEXT NOT NULL CHECK (kind IN ('item', 'automation')),
        item INTEGER,
        stage TEXT,
        automation TEXT,
        n INTEGER NOT NULL CHECK (n > 0),
        started_by TEXT CHECK (started_by IN ('schedule', 'hand')),
        started_at TEXT NOT NULL,
        ended_at TEXT,
        ending TEXT CHECK (ending IN ('done', 'handed-back', 'cancelled', 'usage-limit', 'failed')),
        answered_until TEXT,
        CHECK (
            (kind = 'item' AND item IS NOT NULL AND stage IS NOT NULL
                AND automation IS NULL AND started_by IS NULL)
            OR (kind = 'automation' AND automation IS NOT NULL AND started_by IS NOT NULL
                AND item IS NULL AND stage IS NULL)
        ),
        CHECK ((ended_at IS NULL) = (ending IS NULL))
    ) STRICT;
    CREATE UNIQUE INDEX runs_of_items ON runs (item, stage, n) WHERE kind = 'item';
    CREATE UNIQUE INDEX runs_of_automations ON runs (automation, n) WHERE kind = 'automation';
    CREATE TABLE sessions (
        run INTEGER NOT NULL REFERENCES runs (id) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        dir TEXT NOT NULL,
        ran TEXT,
        PRIMARY KEY (run, seq)
    ) STRICT;
    CREATE TABLE run_inputs (
        run INTEGER PRIMARY KEY REFERENCES runs (id) ON DELETE CASCADE,
        input TEXT NOT NULL
    ) STRICT;";

/// Linewright's record of its pull requests, each automation's last
/// scheduled run and the state of each environment.
const BOOKKEEPING_TABLES: &str = "CREATE TABLE kept (
        record TEXT PRIMARY KEY CHECK (record IN ('pull-records'))
    ) STRICT;
    CREATE TABLE pull_records (
        pr INTEGER PRIMARY KEY,
        commented_at TEXT
    ) STRICT;
    CREATE TABLE failed_merges (
        pr INTEGER NOT NULL REFERENCES pull_records (pr) ON DELETE CASCADE,
        seq INTEGER NOT NULL,
        reason TEXT NOT NULL,
        at TEXT NOT NULL,
        PRIMARY KEY (pr, seq)
    ) STRICT;
    CREATE TABLE automation_schedules (
        name TEXT PRIMARY KEY,
        last_scheduled_run TEXT NOT NULL
    ) STRICT;
    CREATE TABLE environments (
        dir TEXT PRIMARY KEY,
        build INTEGER,
        built_from TEXT,
        built_at TEXT,
        fingerprint TEXT,
        setup_command INTEGER CHECK (setup_command IN (0, 1)),
        CHECK (
            (build IS NULL) = (built_from IS NULL)
            AND (build IS NULL) = (built_at IS NULL)
            AND (build IS NULL) = (fingerprint IS NULL)
        )
    ) STRICT;";

/// What each session cost, `NULL` for one recorded before costs were kept.
const SESSION_COSTS: &str = "ALTER TABLE sessions ADD COLUMN cost TEXT";

/// The ticket branches Linewright pushed, and whether those it pushed before
/// it kept this record are adopted into it.
const PUSHED_BRANCHES_TABLES: &str = "CREATE TABLE pushed_branches (
        name TEXT PRIMARY KEY,
        recorded_at TEXT NOT NULL
    ) STRICT;
    CREATE TABLE adopted (
        record TEXT PRIMARY KEY CHECK (record IN ('pushed-branches'))
    ) STRICT;";

/// The benchmarks, and the task each holds by name, whose directory is in
/// `cases/`.
const BENCHMARKS_TABLES: &str = "CREATE TABLE suites (
        name TEXT PRIMARY KEY,
        stage TEXT NOT NULL CHECK (stage IN ('triage', 'design', 'implement'))
    ) STRICT;
    CREATE TABLE cases (
        name TEXT PRIMARY KEY,
        suite TEXT NOT NULL REFERENCES suites (name),
        run TEXT NOT NULL
    ) STRICT;
    CREATE INDEX cases_of_suites ON cases (suite);";

/// The benchmark runs, each with the tasks and configurations it was launched
/// with, in order, and its trials, whose copies and outputs are in
/// `experiments/`. A trial's row holds the figures of its run and its
/// scorer once its state has them, and only then: a trial cancelled before
/// its run ended has none.
const BENCHMARK_RUNS_TABLES: &str = "CREATE TABLE experiments (
        id INTEGER PRIMARY KEY CHECK (id > 0),
        suite TEXT NOT NULL REFERENCES suites (name),
        launched_at TEXT NOT NULL,
        repetitions INTEGER NOT NULL CHECK (repetitions > 0),
        state TEXT NOT NULL CHECK (state IN ('open', 'ended', 'cancelled'))
    ) STRICT;
    CREATE INDEX experiments_of_suites ON experiments (suite);
    CREATE TABLE experiment_cases (
        experiment INTEGER NOT NULL REFERENCES experiments (id),
        seq INTEGER NOT NULL CHECK (seq >= 0),
        name TEXT NOT NULL,
        PRIMARY KEY (experiment, seq),
        UNIQUE (experiment, name)
    ) STRICT;
    CREATE TABLE experiment_configurations (
        experiment INTEGER NOT NULL REFERENCES experiments (id),
        seq INTEGER NOT NULL CHECK (seq >= 0),
        name TEXT NOT NULL,
        PRIMARY KEY (experiment, seq),
        UNIQUE (experiment, name),
        CHECK ((seq = 0) = (name = 'as-is'))
    ) STRICT;
    CREATE TABLE trials (
        experiment INTEGER NOT NULL REFERENCES experiments (id),
        repetition INTEGER NOT NULL CHECK (repetition > 0),
        case_seq INTEGER NOT NULL,
        configuration_seq INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN
            ('pending', 'replaying', 'replayed', 'judging', 'judged', 'unjudged')),
        outcome TEXT CHECK (outcome IN ('done', 'handed-back', 'cancelled', 'usage-limit',
            'failed', 'in-flight', 'interrupted')),
        money REAL CHECK (money >= 0),
        seconds REAL CHECK (seconds >= 0),
        correctness TEXT CHECK (correctness IN ('pass', 'fail')),
        leak INTEGER CHECK (leak IN (0, 1)),
        judge_money REAL CHECK (judge_money >= 0),
        unjudged TEXT CHECK (unjudged IN ('outcome', 'judge', 'cancelled')),
        reason TEXT,
        PRIMARY KEY (experiment, repetition, case_seq, configuration_seq),
        FOREIGN KEY (experiment, case_seq) REFERENCES experiment_cases (experiment, seq),
        FOREIGN KEY (experiment, configuration_seq)
            REFERENCES experiment_configurations (experiment, seq),
        CHECK ((outcome IS NULL) = (seconds IS NULL)),
        CHECK (money IS NULL OR outcome IS NOT NULL),
        CHECK (state NOT IN ('pending', 'replaying') OR outcome IS NULL),
        CHECK (state NOT IN ('replayed', 'judging', 'judged') OR outcome IS NOT NULL),
        CHECK ((correctness IS NOT NULL) = (state = 'judged')),
        CHECK ((leak IS NOT NULL) = (state = 'judged')),
        CHECK (judge_money IS NULL OR state = 'judged' OR unjudged IS 'judge'),
        CHECK ((unjudged IS NOT NULL) = (state = 'unjudged')),
        CHECK (unjudged IS NOT 'outcome' AND unjudged IS NOT 'judge' OR outcome IS NOT NULL),
        CHECK ((reason IS NOT NULL) = (unjudged IS 'judge'))
    ) STRICT;";

/// When each benchmark run ended or was cancelled, kept from this version on: a
/// benchmark run that ended before has none, and an open one never has one.
const BENCHMARK_RUN_ENDS: &str = "ALTER TABLE experiments
    ADD COLUMN ended_at TEXT CHECK (state <> 'open' OR ended_at IS NULL)";

/// Each task's place in its benchmark's order, the order of their captures: one
/// more than the highest in its benchmark at its capture. The tasks kept before
/// were inserted in that order, so their row IDs give it.
const TASKS_IN_ORDER: &str = "CREATE TABLE cases_in_order (
        name TEXT PRIMARY KEY,
        suite TEXT NOT NULL REFERENCES suites (name),
        run TEXT NOT NULL,
        seq INTEGER NOT NULL CHECK (seq > 0),
        UNIQUE (suite, seq)
    ) STRICT;
    INSERT INTO cases_in_order (name, suite, run, seq) SELECT name, suite, run, rowid FROM cases;
    DROP TABLE cases;
    ALTER TABLE cases_in_order RENAME TO cases;";

/// A trial with no score as the build of its environment failed: `unscored =
/// 'build'`, with its time and no outcome or money. `trials` is
/// made again, as its CHECK constraints hold the values that change.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
const TRIALS_BUILD_FAILED: &str = "CREATE TABLE trials_build_failed (
        benchmark_run INTEGER NOT NULL REFERENCES benchmark_runs (id),
        repetition INTEGER NOT NULL CHECK (repetition > 0),
        task_seq INTEGER NOT NULL,
        configuration_seq INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN
            ('pending', 'running', 'ran', 'scoring', 'scored', 'unscored')),
        outcome TEXT CHECK (outcome IN ('done', 'handed-back', 'cancelled', 'usage-limit',
            'failed', 'in-flight', 'interrupted')),
        money REAL CHECK (money >= 0),
        seconds REAL CHECK (seconds >= 0),
        correctness TEXT CHECK (correctness IN ('pass', 'fail')),
        leak INTEGER CHECK (leak IN (0, 1)),
        scorer_money REAL CHECK (scorer_money >= 0),
        unscored TEXT CHECK (unscored IN ('build', 'outcome', 'scorer', 'cancelled')),
        reason TEXT,
        PRIMARY KEY (benchmark_run, repetition, task_seq, configuration_seq),
        FOREIGN KEY (benchmark_run, task_seq) REFERENCES benchmark_run_tasks (benchmark_run, seq),
        FOREIGN KEY (benchmark_run, configuration_seq)
            REFERENCES benchmark_run_configurations (benchmark_run, seq),
        CHECK (unscored IS 'build' OR (outcome IS NULL) = (seconds IS NULL)),
        CHECK (unscored IS NOT 'build' OR outcome IS NULL AND seconds IS NOT NULL),
        CHECK (money IS NULL OR outcome IS NOT NULL),
        CHECK (state NOT IN ('pending', 'running') OR outcome IS NULL),
        CHECK (state NOT IN ('ran', 'scoring', 'scored') OR outcome IS NOT NULL),
        CHECK ((correctness IS NOT NULL) = (state = 'scored')),
        CHECK ((leak IS NOT NULL) = (state = 'scored')),
        CHECK (scorer_money IS NULL OR state = 'scored' OR unscored IS 'scorer'),
        CHECK ((unscored IS NOT NULL) = (state = 'unscored')),
        CHECK (unscored IS NOT 'outcome' AND unscored IS NOT 'scorer' OR outcome IS NOT NULL),
        CHECK ((reason IS NOT NULL) = (unscored IS 'scorer'))
    ) STRICT;
    INSERT INTO trials_build_failed SELECT * FROM trials;
    DROP TABLE trials;
    ALTER TABLE trials_build_failed RENAME TO trials;";

/// Names each automation recorded by its file's name without `.md` by its
/// path under `.linewright/automations/`: that name with `.md`.
const AUTOMATION_PATHS: &str = "UPDATE automation_schedules SET name = name || '.md';
    UPDATE runs SET automation = automation || '.md' WHERE kind = 'automation';";

/// The completed attempts of workflow runs Linewright read, each
/// automation's workflow-run filters and when it first saw them, and the
/// attempt that started each automation's run it started. `runs` is made
/// again, as its CHECK constraints hold the values that change.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
const WORKFLOW_RUN_TRIGGERS: &str = "CREATE TABLE workflow_attempts (
        run INTEGER NOT NULL CHECK (run > 0),
        attempt INTEGER NOT NULL CHECK (attempt > 0),
        workflow TEXT NOT NULL,
        run_created_at TEXT NOT NULL,
        completed_at TEXT NOT NULL,
        conclusion TEXT NOT NULL,
        branch TEXT,
        commit_sha TEXT NOT NULL,
        link TEXT NOT NULL,
        PRIMARY KEY (run, attempt)
    ) STRICT;
    CREATE TABLE automation_workflow_triggers (
        name TEXT PRIMARY KEY,
        filters TEXT NOT NULL,
        since TEXT NOT NULL
    ) STRICT;
    CREATE TABLE runs_triggered (
        id INTEGER PRIMARY KEY,
        kind TEXT NOT NULL CHECK (kind IN ('item', 'automation')),
        item INTEGER,
        stage TEXT,
        automation TEXT,
        n INTEGER NOT NULL CHECK (n > 0),
        started_by TEXT CHECK (started_by IN ('schedule', 'hand', 'workflow-run')),
        workflow_run INTEGER CHECK (workflow_run > 0),
        run_attempt INTEGER CHECK (run_attempt > 0),
        started_at TEXT NOT NULL,
        ended_at TEXT,
        ending TEXT CHECK (ending IN ('done', 'handed-back', 'cancelled', 'usage-limit', 'failed')),
        answered_until TEXT,
        CHECK (
            (kind = 'item' AND item IS NOT NULL AND stage IS NOT NULL
                AND automation IS NULL AND started_by IS NULL)
            OR (kind = 'automation' AND automation IS NOT NULL AND started_by IS NOT NULL
                AND item IS NULL AND stage IS NULL)
        ),
        CHECK ((started_by IS 'workflow-run') = (workflow_run IS NOT NULL)),
        CHECK ((started_by IS 'workflow-run') = (run_attempt IS NOT NULL)),
        CHECK ((ended_at IS NULL) = (ending IS NULL))
    ) STRICT;
    INSERT INTO runs_triggered
        (id, kind, item, stage, automation, n, started_by, started_at, ended_at, ending,
            answered_until)
        SELECT id, kind, item, stage, automation, n, started_by, started_at, ended_at, ending,
            answered_until FROM runs;
    DROP TABLE runs;
    ALTER TABLE runs_triggered RENAME TO runs;
    CREATE UNIQUE INDEX runs_of_items ON runs (item, stage, n) WHERE kind = 'item';
    CREATE UNIQUE INDEX runs_of_automations ON runs (automation, n) WHERE kind = 'automation';";

/// The people Linewright signs in, each browser's sign-in as the SHA-256 of its
/// cookie, and each sign-in begun at an identity provider and not yet back, by
/// the SHA-256 of its `state` and of the cookie of the browser that began it.
const SIGN_IN_TABLES: &str = "CREATE TABLE people (
        id INTEGER PRIMARY KEY CHECK (id > 0),
        provider TEXT NOT NULL CHECK (provider IN ('google', 'github')),
        subject TEXT NOT NULL,
        shown_as TEXT NOT NULL,
        name TEXT,
        avatar TEXT,
        role TEXT NOT NULL CHECK (role IN ('viewer', 'contributor', 'manager')),
        state TEXT NOT NULL CHECK (state IN ('enabled', 'disabled')),
        signed_in_at TEXT NOT NULL,
        UNIQUE (provider, subject)
    ) STRICT;
    CREATE TABLE browser_sessions (
        hash BLOB PRIMARY KEY,
        person INTEGER NOT NULL REFERENCES people (id) ON DELETE CASCADE,
        expires_at TEXT NOT NULL
    ) STRICT;
    CREATE INDEX browser_sessions_of_people ON browser_sessions (person);
    CREATE TABLE pending_sign_ins (
        state BLOB PRIMARY KEY,
        browser BLOB NOT NULL,
        provider TEXT NOT NULL CHECK (provider IN ('google', 'github')),
        verifier TEXT NOT NULL,
        nonce TEXT NOT NULL,
        return_to TEXT NOT NULL,
        expires_at TEXT NOT NULL
    ) STRICT;";

/// The authorization server's records: the clients, each by its ID, with when
/// Linewright last fetched the metadata document of one that has one; each
/// authorization request waiting for its person to sign in and allow or deny
/// its client; the authorizations; and the codes, access tokens and refresh
/// tokens, each only as its SHA-256.
const OAUTH_TABLES: &str = "CREATE TABLE clients (
        id TEXT PRIMARY KEY,
        registration TEXT NOT NULL CHECK (registration IN ('dynamic', 'metadata-document')),
        name TEXT,
        redirect_uris TEXT NOT NULL,
        registered_at TEXT NOT NULL,
        fresh_until TEXT,
        CHECK ((registration = 'metadata-document') = (fresh_until IS NOT NULL))
    ) STRICT;
    CREATE TABLE authorization_requests (
        hash BLOB PRIMARY KEY,
        client TEXT NOT NULL REFERENCES clients (id) ON DELETE CASCADE,
        redirect_uri TEXT NOT NULL,
        challenge TEXT NOT NULL,
        state TEXT,
        person INTEGER REFERENCES people (id) ON DELETE CASCADE,
        signed_in_at TEXT,
        expires_at TEXT NOT NULL,
        CHECK ((person IS NULL) = (signed_in_at IS NULL))
    ) STRICT;
    CREATE TABLE authorizations (
        id INTEGER PRIMARY KEY CHECK (id > 0),
        person INTEGER NOT NULL REFERENCES people (id) ON DELETE CASCADE,
        client TEXT NOT NULL REFERENCES clients (id),
        redirect_uri TEXT NOT NULL,
        resource TEXT NOT NULL,
        allowed_at TEXT NOT NULL,
        ends_at TEXT NOT NULL,
        ended_at TEXT
    ) STRICT;
    CREATE INDEX authorizations_of_people ON authorizations (person);
    CREATE TABLE codes (
        hash BLOB PRIMARY KEY,
        authorization INTEGER NOT NULL REFERENCES authorizations (id) ON DELETE CASCADE,
        challenge TEXT NOT NULL,
        redirect_uri TEXT NOT NULL,
        expires_at TEXT NOT NULL,
        used INTEGER NOT NULL CHECK (used IN (0, 1))
    ) STRICT;
    CREATE TABLE access_tokens (
        hash BLOB PRIMARY KEY,
        authorization INTEGER NOT NULL REFERENCES authorizations (id) ON DELETE CASCADE,
        expires_at TEXT NOT NULL
    ) STRICT;
    CREATE INDEX access_tokens_of_authorizations ON access_tokens (authorization);
    CREATE TABLE refresh_tokens (
        hash BLOB PRIMARY KEY,
        authorization INTEGER NOT NULL REFERENCES authorizations (id) ON DELETE CASCADE,
        state TEXT NOT NULL CHECK (state IN ('current', 'previous', 'retired'))
    ) STRICT;
    CREATE INDEX refresh_tokens_of_authorizations ON refresh_tokens (authorization);";

/// What each sign-in begun is for: the path of the screen it returns to, or
/// the handle of the authorization request it signs in for, which one begun
/// before kept as the path of the request's Consent, `/oauth/authorize?waiting=`
/// and the handle.
const SIGN_IN_PURPOSES: &str = "CREATE TABLE pending_sign_ins_with_purposes (
        state BLOB PRIMARY KEY,
        browser BLOB NOT NULL,
        provider TEXT NOT NULL CHECK (provider IN ('google', 'github')),
        verifier TEXT NOT NULL,
        nonce TEXT NOT NULL,
        return_to TEXT,
        authorization_request TEXT,
        expires_at TEXT NOT NULL,
        CHECK ((return_to IS NULL) != (authorization_request IS NULL))
    ) STRICT;
    INSERT INTO pending_sign_ins_with_purposes
        (state, browser, provider, verifier, nonce, return_to, authorization_request,
         expires_at)
        SELECT state, browser, provider, verifier, nonce,
            CASE WHEN request IS NULL THEN return_to END, request, expires_at
        FROM (
            SELECT *, CASE
                WHEN substr(return_to, 1, 25) = '/oauth/authorize?waiting='
                    AND instr(substr(return_to, 26), '&') = 0
                    AND instr(substr(return_to, 26), '=') = 0
                THEN substr(return_to, 26)
            END AS request
            FROM pending_sign_ins
        );
    DROP TABLE pending_sign_ins;
    ALTER TABLE pending_sign_ins_with_purposes RENAME TO pending_sign_ins;";

/// Each refresh token as current or used: one that was previous or retired is
/// used. SQLite changes a `CHECK` only by making the table again.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
const USED_REFRESH_TOKENS: &str = "CREATE TABLE refresh_tokens_used (
        hash BLOB PRIMARY KEY,
        authorization INTEGER NOT NULL REFERENCES authorizations (id) ON DELETE CASCADE,
        state TEXT NOT NULL CHECK (state IN ('current', 'used'))
    ) STRICT;
    INSERT INTO refresh_tokens_used (hash, authorization, state)
        SELECT hash, authorization, CASE state WHEN 'current' THEN 'current' ELSE 'used' END
        FROM refresh_tokens;
    DROP TABLE refresh_tokens;
    ALTER TABLE refresh_tokens_used RENAME TO refresh_tokens;
    CREATE INDEX refresh_tokens_of_authorizations ON refresh_tokens (authorization);";

/// Why each browser's sign-in that ended before its 30 days ended: the
/// person signed out, or was disabled. Such a sign-in's `expires_at` is
/// when it ended, so that Linewright knows it as long as an expired one.
const ENDED_BROWSER_SESSIONS: &str = "ALTER TABLE browser_sessions
    ADD COLUMN ended TEXT CHECK (ended IN ('signed-out', 'disabled'))";

/// Each authorization request asked on Consent before its sign-in, and the
/// hash of the handle "Allow" gives it once allowed, in place of who signed
/// in for it: a request that waited for its person's Consent after their
/// sign-in is asked again.
const ALLOWED_REQUESTS: &str = "CREATE TABLE authorization_requests_allowed (
        hash BLOB PRIMARY KEY,
        client TEXT NOT NULL REFERENCES clients (id) ON DELETE CASCADE,
        redirect_uri TEXT NOT NULL,
        challenge TEXT NOT NULL,
        state TEXT,
        allowed_hash BLOB UNIQUE,
        expires_at TEXT NOT NULL
    ) STRICT;
    INSERT INTO authorization_requests_allowed
        (hash, client, redirect_uri, challenge, state, expires_at)
        SELECT hash, client, redirect_uri, challenge, state, expires_at
        FROM authorization_requests;
    DROP TABLE authorization_requests;
    ALTER TABLE authorization_requests_allowed RENAME TO authorization_requests;";

/// The records whose meaning went with the fixed stages and the automations:
/// the automations' schedules, the workflow runs' attempts read and the
/// attempts that ran each automation, the record of Linewright's pull requests
/// and the ticket branches it pushed. A trial may end with no score as
/// Linewright refused its task: `unscored = 'refused'`, with its time and the
/// reason, and no outcome or money. `trials` is made again, as its CHECK
/// constraints hold the values that change.
/// <https://www.sqlite.org/lang_altertable.html#otheralter>
const FIXED_STAGES_REMOVED: &str = "DROP TABLE automation_schedules;
    DROP TABLE workflow_attempts;
    DROP TABLE automation_workflow_triggers;
    DROP TABLE failed_merges;
    DROP TABLE pull_records;
    DROP TABLE kept;
    DROP TABLE pushed_branches;
    DROP TABLE adopted;
    CREATE TABLE trials_refused (
        benchmark_run INTEGER NOT NULL REFERENCES benchmark_runs (id),
        repetition INTEGER NOT NULL CHECK (repetition > 0),
        task_seq INTEGER NOT NULL,
        configuration_seq INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN
            ('pending', 'running', 'ran', 'scoring', 'scored', 'unscored')),
        outcome TEXT CHECK (outcome IN ('done', 'handed-back', 'cancelled', 'usage-limit',
            'failed', 'in-flight', 'interrupted')),
        money REAL CHECK (money >= 0),
        seconds REAL CHECK (seconds >= 0),
        correctness TEXT CHECK (correctness IN ('pass', 'fail')),
        leak INTEGER CHECK (leak IN (0, 1)),
        scorer_money REAL CHECK (scorer_money >= 0),
        unscored TEXT CHECK (unscored IN ('build', 'refused', 'outcome', 'scorer', 'cancelled')),
        reason TEXT,
        PRIMARY KEY (benchmark_run, repetition, task_seq, configuration_seq),
        FOREIGN KEY (benchmark_run, task_seq) REFERENCES benchmark_run_tasks (benchmark_run, seq),
        FOREIGN KEY (benchmark_run, configuration_seq)
            REFERENCES benchmark_run_configurations (benchmark_run, seq),
        CHECK (unscored IN ('build', 'refused') OR (outcome IS NULL) = (seconds IS NULL)),
        CHECK (unscored NOT IN ('build', 'refused') OR outcome IS NULL AND seconds IS NOT NULL),
        CHECK (money IS NULL OR outcome IS NOT NULL),
        CHECK (state NOT IN ('pending', 'running') OR outcome IS NULL),
        CHECK (state NOT IN ('ran', 'scoring', 'scored') OR outcome IS NOT NULL),
        CHECK ((correctness IS NOT NULL) = (state = 'scored')),
        CHECK ((leak IS NOT NULL) = (state = 'scored')),
        CHECK (scorer_money IS NULL OR state = 'scored' OR unscored IS 'scorer'),
        CHECK ((unscored IS NOT NULL) = (state = 'unscored')),
        CHECK (unscored IS NOT 'outcome' AND unscored IS NOT 'scorer' OR outcome IS NOT NULL),
        CHECK ((reason IS NOT NULL) = (unscored IN ('scorer', 'refused')))
    ) STRICT;
    INSERT INTO trials_refused SELECT * FROM trials;
    DROP TABLE trials;
    ALTER TABLE trials_refused RENAME TO trials;";

/// A handle on the work directory's database. It holds a shared `flock` on
/// the lock file beside the database for as long as it, or a clone of it,
/// lives.
#[derive(Clone, Debug)]
pub struct Database {
    pool: SqlitePool,
    work_dir: Arc<Path>,
    _lock: Lock,
}

/// Why the database could not be opened.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error(
        "another Linewright process has the database open, and this release must change its schema: stop the other Linewright processes and start again"
    )]
    OthersOpen,
    #[error("The database is from Linewright {release}. Start `lw serve` once to upgrade it.")]
    Older { release: String },
    #[error(
        "the database's schema (version {version}) was made by Linewright {release}, a newer release: to run this release, restore a backup of the work directory from before {release}"
    )]
    Newer { version: u32, release: String },
    #[error(
        "{} belongs to records that the database's schema change removed, and could not be removed: make it removable and start again",
        path.display()
    )]
    Unremoved {
        path: PathBuf,
        #[source]
        error: anyhow::Error,
    },
    #[error(
        "another Linewright process has the database open, and the files of records that the database's schema change removed are still to be removed, as {} plans: stop the other Linewright processes and start again",
        plan.display()
    )]
    RemovalPending { plan: PathBuf },
    #[error(transparent)]
    Failed(#[from] anyhow::Error),
}

/// Whether opening makes the database when there is none.
#[derive(Clone, Copy)]
enum Absent {
    Make,
    Leave,
}

/// What the operator's settings give an upgrade of the database.
#[derive(Clone, Debug)]
pub struct UpgradeSettings {
    /// The operator's `session-env` and `session-pass-env`.
    operator_env: linewright_core::session_env::OperatorEnv,
    /// What translates the native stream that earlier releases kept in
    /// sessions' outputs.
    translator: linewright_core::transcript::NewTranslator,
    /// Removes committed migration paths under the work directory.
    remover: fn(&Path) -> anyhow::Result<()>,
}

impl UpgradeSettings {
    /// Builds upgrade settings from the operator's session environment and
    /// the transcript translator for earlier releases' sessions.
    pub fn new(
        operator_env: linewright_core::session_env::OperatorEnv,
        translator: linewright_core::transcript::NewTranslator,
    ) -> UpgradeSettings {
        UpgradeSettings {
            operator_env,
            translator,
            remover: removal::remove_fallback,
        }
    }

    /// Sets the tree remover used to delete work-directory paths for
    /// committed migration removals.
    #[must_use]
    pub fn with_remover(mut self, remover: fn(&Path) -> anyhow::Result<()>) -> UpgradeSettings {
        self.remover = remover;
        self
    }

    /// The settings of an upgrade in a test or a fake, which has no
    /// operator's config: no `session-env` or `session-pass-env`, and
    /// sessions' outputs kept as records.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn for_tests() -> UpgradeSettings {
        UpgradeSettings {
            operator_env: linewright_core::session_env::OperatorEnv::default(),
            translator: || Box::new(linewright_core::transcript::Records),
            remover: removal::remove_fallback,
        }
    }

    /// The settings of an upgrade in a test, translating what earlier
    /// releases' sessions kept with `translator`.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn translating(translator: linewright_core::transcript::NewTranslator) -> UpgradeSettings {
        UpgradeSettings {
            translator,
            ..UpgradeSettings::for_tests()
        }
    }
}

/// Whether opening brings an earlier release's database to this release's
/// schema, or refuses it.
#[derive(Clone, Copy)]
enum Upgrade<'a> {
    With(&'a UpgradeSettings),
    Refuse,
}

/// How a handle holds the lock while it opens the database.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    Alone,
    Shared,
}

/// How opening left a database's schema.
enum Settled {
    /// At this release's.
    Open,
    /// With none, which opening refused to make.
    Unmade,
}

/// Where a database's schema stands against this release's. A newer one is
/// refused as it is read.
enum Standing {
    Current,
    Behind(u32),
}

#[cfg(any(test, feature = "test-utils"))]
impl Database {
    /// Makes the work directory's database as Linewright 0.30 left it, and
    /// closes it, for a test of the upgrade from that release.
    pub async fn make_of_0_30(work_dir: &Path) {
        let (of_0_30, _) = MIGRATIONS.split_at(SCHEMA_OF_0_30);
        let made = Self::open_in(
            work_dir,
            of_0_30,
            Absent::Make,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap();
        made.pool().close().await;
    }
}

/// How many of [`MIGRATIONS`] Linewright 0.30 made.
#[cfg(any(test, feature = "test-utils"))]
const SCHEMA_OF_0_30: usize = 62;

#[cfg(test)]
impl Database {
    /// Opens the work directory's database, making it when there is none,
    /// with the schema of the changes before [`OBSERVED_HEEDED`].
    pub(crate) async fn before_observed_heeded(work_dir: &Path) -> Database {
        Self::before(work_dir, 59).await
    }

    /// Opens the work directory's database, making it when there is none,
    /// with the schema of the changes before [`NO_PUSH_ID_MARKS`].
    pub(crate) async fn before_no_push_id_marks(work_dir: &Path) -> Database {
        Self::before(work_dir, 60).await
    }

    /// Opens the work directory's database, making it when there is none,
    /// with the schema of the changes before [`CI_WATCHED_MARKS`].
    pub(crate) async fn before_ci_watched_marks(work_dir: &Path) -> Database {
        Self::before(work_dir, 61).await
    }

    /// Opens the work directory's database, making it when there is none,
    /// with the schema of the changes before
    /// [`reserved_variables::WITHOUT_RESERVED`].
    pub(crate) async fn before_without_reserved_variables(work_dir: &Path) -> Database {
        Self::before(work_dir, 72).await
    }

    /// Opens the work directory's database, making it when there is none,
    /// with the schema of the first `changes` of [`MIGRATIONS`].
    async fn before(work_dir: &Path, changes: usize) -> Database {
        let (before, _) = MIGRATIONS.split_at(changes);
        Self::open_in(
            work_dir,
            before,
            Absent::Make,
            Upgrade::With(&UpgradeSettings::for_tests()),
        )
        .await
        .unwrap()
    }
}

impl Database {
    /// Opens the work directory's database, making it, and the work
    /// directory, when there is none, and brings its schema to this
    /// release's with `settings`. It warns first when the work directory is
    /// on a network filesystem.
    pub async fn upgrade(
        work_dir: &Path,
        settings: &UpgradeSettings,
    ) -> Result<Database, OpenError> {
        std::fs::create_dir_all(work_dir)
            .with_context(|| format!("creating {}", work_dir.display()))?;
        if let Some(filesystem) = network_filesystem(work_dir) {
            tracing::warn!(
                work_dir = %work_dir.display(),
                filesystem,
                "the work directory is on a network filesystem: keep it on a local filesystem"
            );
        }
        Self::open_in(work_dir, MIGRATIONS, Absent::Make, Upgrade::With(settings)).await
    }

    /// Opens the work directory's database, or gives `None`, making
    /// nothing, when there is none or its file has no schema yet. It
    /// refuses a database of an earlier release with [`OpenError::Older`],
    /// changing nothing.
    pub async fn open_existing(work_dir: &Path) -> Result<Option<Database>, OpenError> {
        if !exists(&work_dir.join(DATABASE_FILE))? {
            return Ok(None);
        }
        Self::opened(work_dir, MIGRATIONS, Absent::Leave, Upgrade::Refuse).await
    }

    pub(crate) fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// The work directory the database is in.
    pub fn work_dir(&self) -> &Path {
        &self.work_dir
    }

    /// Opens the database in `work_dir` as [`Database::opened`] does, and
    /// refuses a file with no schema.
    async fn open_in(
        work_dir: &Path,
        migrations: &'static [Migration],
        absent: Absent,
        upgrade: Upgrade<'_>,
    ) -> Result<Database, OpenError> {
        Self::opened(work_dir, migrations, absent, upgrade)
            .await?
            .ok_or_else(|| anyhow::anyhow!("the database has no schema").into())
    }

    /// Opens the database in `work_dir` with the schema `migrations` make,
    /// changing the schema, as `upgrade` allows, only while no other handle
    /// has the database open: `None` where `upgrade` refuses to make the
    /// schema of a file that has none. A database it made and could not
    /// open is removed.
    async fn opened(
        work_dir: &Path,
        migrations: &'static [Migration],
        absent: Absent,
        upgrade: Upgrade<'_>,
    ) -> Result<Option<Database>, OpenError> {
        let lock = Lock::open(work_dir.join(LOCK_FILE))?;
        let held = if lock.try_exclusive()? {
            Held::Alone
        } else {
            lock.shared().await?;
            Held::Shared
        };
        let path = work_dir.join(DATABASE_FILE);
        let made = !exists(&path)?;
        let pool = connect(&path, absent).await?;
        match settle(&pool, work_dir, &lock, held, migrations, upgrade).await {
            Ok(Settled::Open) => Ok(Some(Database {
                pool,
                work_dir: work_dir.into(),
                _lock: lock,
            })),
            Ok(Settled::Unmade) => {
                pool.close().await;
                Ok(None)
            }
            Err(e) => {
                pool.close().await;
                if made {
                    remove_made(&path);
                }
                Err(e)
            }
        }
    }
}

/// The lock file beside the database, open.
#[derive(Clone, Debug)]
struct Lock {
    file: Arc<File>,
    path: Arc<Path>,
}

impl Lock {
    fn open(path: PathBuf) -> anyhow::Result<Lock> {
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        Ok(Lock {
            file: Arc::new(file),
            path: path.into(),
        })
    }

    /// Takes the lock exclusively, or converts a shared lock to it, without
    /// blocking: `false` while another handle holds it.
    fn try_exclusive(&self) -> anyhow::Result<bool> {
        match self.file.try_lock() {
            Ok(()) => Ok(true),
            Err(TryLockError::WouldBlock) => Ok(false),
            Err(TryLockError::Error(e)) => {
                Err(anyhow::Error::new(e).context(format!("locking {}", self.path.display())))
            }
        }
    }

    /// Waits, off the runtime's threads, for the lock shared, or converts an
    /// exclusive lock to it.
    async fn shared(&self) -> anyhow::Result<()> {
        let lock = self.clone();
        tokio::task::spawn_blocking(move || {
            lock.file
                .lock_shared()
                .with_context(|| format!("locking {} shared", lock.path.display()))
        })
        .await
        .context("waiting for the database's lock")?
    }
}

/// Brings the schema to `migrations`', as `upgrade` allows, and leaves the
/// lock shared. A schema behind it that `upgrade` refuses is left as it is,
/// and so is the work directory. A handle holding the lock shared changes
/// the schema only once it converts the lock to exclusive. Converting a
/// lock can let another handle take it in between, so the schema is read
/// again once the lock is shared.
/// <https://man7.org/linux/man-pages/man2/flock.2.html>
async fn settle(
    pool: &SqlitePool,
    work_dir: &Path,
    lock: &Lock,
    held: Held,
    migrations: &'static [Migration],
    upgrade: Upgrade<'_>,
) -> Result<Settled, OpenError> {
    let target = schema_version(migrations);
    let remover = match upgrade {
        Upgrade::With(settings) => settings.remover,
        Upgrade::Refuse => removal::remove_fallback,
    };
    match (standing(pool, migrations).await?, upgrade) {
        (Standing::Current, _) if held == Held::Shared => {
            return none_pending(work_dir, target).map(|()| Settled::Open);
        }
        (Standing::Current, _) => carry_out_removals(work_dir, lock, target, remover).await?,
        (Standing::Behind(0), Upgrade::Refuse) => return Ok(Settled::Unmade),
        (Standing::Behind(version), Upgrade::Refuse) => {
            return Err(OpenError::Older {
                release: release_of(pool, version).await?,
            });
        }
        (Standing::Behind(_), Upgrade::With(_))
            if held == Held::Shared && !lock.try_exclusive()? =>
        {
            return Err(OpenError::OthersOpen);
        }
        (Standing::Behind(version), Upgrade::With(settings)) => {
            carry_out_removals(work_dir, lock, version, remover).await?;
            migrate(pool, work_dir, lock, version, migrations, settings).await?;
            carry_out_removals(work_dir, lock, target, remover).await?;
        }
    }
    lock.shared().await?;
    match standing(pool, migrations).await? {
        Standing::Current => none_pending(work_dir, target).map(|()| Settled::Open),
        Standing::Behind(_) => Err(OpenError::OthersOpen),
    }
}

/// Carries out, off the runtime's threads, the removals in `work_dir` of
/// the migrations up to `version`, which are committed, holding `lock` until
/// they end. What they log goes where the caller's log goes, in its span.
async fn carry_out_removals(
    work_dir: &Path,
    lock: &Lock,
    version: u32,
    remover: removal::RemoveTree,
) -> Result<(), OpenError> {
    let (work_dir, held) = (work_dir.to_path_buf(), lock.clone());
    let (dispatch, span) = (
        tracing::dispatcher::get_default(Clone::clone),
        tracing::Span::current(),
    );
    tokio::task::spawn_blocking(move || {
        let _held = held;
        tracing::dispatcher::with_default(&dispatch, || {
            span.in_scope(|| removal::carry_out(&work_dir, version, remover))
        })
    })
    .await
    .context("waiting for the work directory")?
}

/// Refuses a database whose migrations up to `version` left a removal in
/// `work_dir` that is not carried out.
fn none_pending(work_dir: &Path, version: u32) -> Result<(), OpenError> {
    match removal::first_pending(work_dir, version)? {
        None => Ok(()),
        Some(plan) => Err(OpenError::RemovalPending { plan }),
    }
}

/// Runs the migrations after `version` on the database and on `work_dir` in
/// one `BEGIN IMMEDIATE` transaction, on a connection of its own with foreign
/// keys unenforced, which ends by checking them, setting the version and
/// recording this release as the one that made it. It commits only once
/// every migration has succeeded, and on disk, so that the work directory's
/// changes are never ahead of a commit that is lost. A change of the work
/// directory holds `lock` until it ends, even when the schema change is
/// dropped first, and starts only once the foreign keys are met.
async fn migrate(
    pool: &SqlitePool,
    work_dir: &Path,
    lock: &Lock,
    version: u32,
    migrations: &'static [Migration],
    settings: &UpgradeSettings,
) -> anyhow::Result<()> {
    moves::clear(work_dir, version);
    removal::discard_rolled_back(work_dir, version)?;
    let mut conn = pool
        .acquire()
        .await
        .context("connecting for the database's schema change")?
        .detach();
    sqlx::raw_sql("PRAGMA foreign_keys = OFF; PRAGMA synchronous = FULL")
        .execute(&mut conn)
        .await
        .context("setting up the connection of the database's schema change")?;
    let migrated = migrate_on(&mut conn, work_dir, lock, version, migrations, settings).await;
    if let Err(e) = conn.close().await {
        tracing::warn!(error = %e, "closing the connection of the database's schema change failed");
    }
    migrated?;
    moves::clear(work_dir, schema_version(migrations));
    Ok(())
}

/// Runs the migrations after `version` on `conn`, as [`migrate`] says.
async fn migrate_on(
    conn: &mut sqlx::SqliteConnection,
    work_dir: &Path,
    lock: &Lock,
    version: u32,
    migrations: &'static [Migration],
    settings: &UpgradeSettings,
) -> anyhow::Result<()> {
    let mut tx = conn
        .begin_with("BEGIN IMMEDIATE")
        .await
        .context("beginning the database's schema change")?;
    for (index, migration) in migrations.iter().enumerate().skip(version as usize) {
        let to = u32::try_from(index + 1).expect("fewer than 2^32 migrations");
        let changing = || format!("changing the database's schema to version {to}");
        match migration {
            Migration::Sql(sql) => {
                sqlx::raw_sql(sqlx::AssertSqlSafe(*sql))
                    .execute(&mut *tx)
                    .await
                    .with_context(changing)?;
            }
            Migration::WorkDir(change) => {
                foreign_keys_met(&mut tx).await.with_context(changing)?;
                let change = *change;
                on_work_dir(work_dir, lock, change)
                    .await
                    .context("changing the work directory")
                    .with_context(changing)?;
            }
            Migration::WorkDirSettings(change) => {
                foreign_keys_met(&mut tx).await.with_context(changing)?;
                let (change, settings) = (*change, settings.clone());
                on_work_dir(work_dir, lock, move |work_dir| change(work_dir, &settings))
                    .await
                    .context("changing the work directory")
                    .with_context(changing)?;
            }
            Migration::Moves(query) => {
                foreign_keys_met(&mut tx).await.with_context(changing)?;
                let rows: Vec<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(*query))
                    .fetch_all(&mut *tx)
                    .await
                    .context("reading the moves of the work directory")
                    .with_context(changing)?;
                let moves = rows
                    .into_iter()
                    .map(|(source, target)| moves::Move::of(source, target))
                    .collect::<anyhow::Result<Vec<_>>>()
                    .with_context(changing)?;
                on_work_dir(work_dir, lock, move |work_dir| {
                    moves::carry_out(work_dir, to, &moves)
                })
                .await
                .context("moving the files of the work directory")
                .with_context(changing)?;
            }
            Migration::Entries { table, dir } => {
                let listed = work_dir.join(dir);
                let names = on_work_dir(work_dir, lock, move |_| entry_names(&listed))
                    .await
                    .with_context(changing)?;
                for name in names {
                    sqlx::query(sqlx::AssertSqlSafe(format!(
                        "INSERT INTO {table} (name) VALUES (?)"
                    )))
                    .bind(name)
                    .execute(&mut *tx)
                    .await
                    .with_context(changing)?;
                }
            }
            Migration::Rows(change) => change(&mut tx).await.with_context(changing)?,
            Migration::Settings(change) => {
                change(&mut tx, settings).await.with_context(changing)?;
            }
            Migration::WorkDirRemoves(step) => {
                foreign_keys_met(&mut tx).await.with_context(changing)?;
                let removed = step(&mut tx, work_dir).await.with_context(changing)?;
                plan_removal(work_dir, lock, to, removed)
                    .await
                    .with_context(changing)?;
            }
            Migration::Removes(step) => {
                let removed = step(&mut tx).await.with_context(changing)?;
                plan_removal(work_dir, lock, to, removed)
                    .await
                    .with_context(changing)?;
            }
        }
    }
    foreign_keys_met(&mut tx).await?;
    let target = schema_version(migrations);
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "PRAGMA user_version = {target}"
    )))
    .execute(&mut *tx)
    .await
    .context("setting the database's schema version")?;
    sqlx::query("INSERT INTO releases (version, release) VALUES (?, ?)")
        .bind(target)
        .bind(linewright_core::VERSION)
        .execute(&mut *tx)
        .await
        .context("recording the release that made the database's schema")?;
    tx.commit()
        .await
        .context("committing the database's schema change")
}

/// Writes `removed`, what the migration to `to` removed, as its plan in
/// `work_dir`, holding `lock`.
async fn plan_removal(
    work_dir: &Path,
    lock: &Lock,
    to: u32,
    removed: removal::Removal,
) -> anyhow::Result<()> {
    on_work_dir(work_dir, lock, move |work_dir| {
        removal::plan(work_dir, to, &removed)
    })
    .await
    .context("planning the removal of the work directory's files")
}

/// Runs `change` on `work_dir` off the runtime's threads, holding `lock`
/// until it ends.
async fn on_work_dir<T: Send + 'static>(
    work_dir: &Path,
    lock: &Lock,
    change: impl FnOnce(&Path) -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let (work_dir, held) = (work_dir.to_path_buf(), lock.clone());
    tokio::task::spawn_blocking(move || {
        let _held = held;
        change(&work_dir)
    })
    .await
    .context("waiting for the work directory")
    .flatten()
}

/// Refuses a schema change that leaves a row referring to one that does not
/// exist.
async fn foreign_keys_met(conn: &mut sqlx::SqliteConnection) -> anyhow::Result<()> {
    let unmet: Vec<(String,)> = sqlx::query_as("SELECT \"table\" FROM pragma_foreign_key_check")
        .fetch_all(&mut *conn)
        .await
        .context("checking the foreign keys of the database's schema change")?;
    match unmet.first() {
        None => Ok(()),
        Some((table,)) => anyhow::bail!(
            "the database's schema change leaves a row of {table} referring to one that does not exist"
        ),
    }
}

/// The names of the entries of `dir`, none when there is no `dir`.
fn entry_names(dir: &Path) -> anyhow::Result<Vec<String>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut names = vec![];
    for entry in entries {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        if let Some(name) = entry.file_name().to_str() {
            names.push(name.to_string());
        }
    }
    Ok(names)
}

/// Reads where the schema stands against the one `migrations` make, and
/// refuses a newer one, naming the release that made it.
async fn standing(pool: &SqlitePool, migrations: &[Migration]) -> Result<Standing, OpenError> {
    let version: u32 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(pool)
        .await
        .context("reading the database's schema version")?;
    match version.cmp(&schema_version(migrations)) {
        Ordering::Less => Ok(Standing::Behind(version)),
        Ordering::Equal => Ok(Standing::Current),
        Ordering::Greater => Err(OpenError::Newer {
            version,
            release: release_of(pool, version).await?,
        }),
    }
}

/// The release that made schema version `version`, which `releases`
/// records.
async fn release_of(pool: &SqlitePool, version: u32) -> anyhow::Result<String> {
    sqlx::query_scalar("SELECT release FROM releases WHERE version = ?")
        .bind(version)
        .fetch_one(pool)
        .await
        .with_context(|| format!("reading the release that made schema version {version}"))
}

async fn connect(path: &Path, absent: Absent) -> anyhow::Result<SqlitePool> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(matches!(absent, Absent::Make))
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(BUSY_TIMEOUT)
        .foreign_keys(true);
    SqlitePoolOptions::new()
        .connect_with(options)
        .await
        .with_context(|| format!("opening {}", path.display()))
}

fn exists(path: &Path) -> anyhow::Result<bool> {
    path.try_exists()
        .with_context(|| format!("looking for {}", path.display()))
}

/// Removes the database at `path` and the files SQLite keeps beside it in
/// WAL mode. <https://www.sqlite.org/wal.html#the_wal_file>
fn remove_made(path: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        let file = PathBuf::from(file);
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!(path = %file.display(), error = %e, "removing a database that failed to open failed");
            }
        }
    }
}

/// The name of the network filesystem `path` is on, or `None` when it is on
/// a local one, or its filesystem cannot be told.
pub fn network_filesystem(path: &Path) -> Option<String> {
    let stat = rustix::fs::statfs(path).ok()?;
    network_filesystem_of(&stat).map(str::to_owned)
}

/// The magic numbers of `statfs(2)`'s `f_type` that name a network
/// filesystem. <https://man7.org/linux/man-pages/man2/statfs.2.html>
#[cfg(target_os = "linux")]
const NETWORK_FILESYSTEMS: &[(u32, &str)] = &[
    (0x6969, "nfs"),
    (0x517B, "smb"),
    (0xFF53_4D42, "cifs"),
    (0xFE53_4D42, "smb2"),
    (0x5346_414F, "afs"),
    (0x6B41_4653, "afs"),
    (0x7375_7245, "coda"),
    (0x564C, "ncp"),
    (0x00C3_6400, "ceph"),
    (0x0102_1997, "9p"),
    (0x7461_636F, "ocfs2"),
    (0x0116_1970, "gfs2"),
    (0x0BD0_0BD0, "lustre"),
    (0x2003_0528, "orangefs"),
];

#[cfg(target_os = "linux")]
fn network_filesystem_of(stat: &rustix::fs::StatFs) -> Option<&'static str> {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::unnecessary_cast,
        reason = "the magic numbers are 32 bits, which `f_type` holds wider or signed on some targets"
    )]
    let magic = stat.f_type as u32;
    NETWORK_FILESYSTEMS
        .iter()
        .find(|(network, _)| *network == magic)
        .map(|(_, name)| *name)
}

/// The names of `statfs(2)`'s `f_fstypename` that are network filesystems.
/// <https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/statfs.2.html>
#[cfg(target_os = "macos")]
const NETWORK_FILESYSTEMS: &[&str] = &["nfs", "smbfs", "afpfs", "webdav", "cifs", "ftp"];

#[cfg(target_os = "macos")]
fn network_filesystem_of(stat: &rustix::fs::StatFs) -> Option<&'static str> {
    let name: Vec<u8> = stat
        .f_fstypename
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| u8::from_ne_bytes(c.to_ne_bytes()))
        .collect();
    NETWORK_FILESYSTEMS
        .iter()
        .find(|network| network.as_bytes() == name)
        .copied()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn network_filesystem_of(_: &rustix::fs::StatFs) -> Option<&'static str> {
    None
}

/// A timestamp as the database keeps it: RFC 3339 in UTC, to the
/// nanosecond, so that the text of two times sorts as the times do.
pub fn time_text(at: Timestamp) -> String {
    at.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

/// A time the database keeps, as [`time_text`] gives it.
pub fn parse_time(at: &str) -> anyhow::Result<Timestamp> {
    Ok(DateTime::parse_from_rfc3339(at)
        .with_context(|| format!("{at:?} is not a time"))?
        .to_utc())
}

/// Seeds a database just before the `operator_env` column migration with run 3
/// (carrying its own operator settings) and run 4 (carrying none).
///
/// # Errors
///
/// When the database cannot be opened or seeded.
#[cfg(any(test, feature = "test-utils"))]
pub async fn seed_before_operator_env_column(work_dir: &Path) -> anyhow::Result<()> {
    let before = Database::open_in(
        work_dir,
        MIGRATIONS.split_at(49).0,
        Absent::Make,
        Upgrade::With(&UpgradeSettings::for_tests()),
    )
    .await?;
    sqlx::raw_sql(
        "INSERT INTO run_files (id, hash, files) VALUES (1, 'h', '{\"pipeline.yaml\":\"on: []\\n\"}');
         INSERT INTO runs (id, started_at, event, entry, item, item_at_start, files, outcome)
             VALUES (3, '2026-12-01T09:00:00.000Z', '{}', 1, 7, 'open', 1, 'working'),
                 (4, '2026-12-01T09:05:00.000Z', '{}', 1, 8, 'open', 1, 'working');
         INSERT INTO operator_envs (id, hash, env)
             VALUES (1, 'k', '{\"pass\":[\"CARGO_*\"],\"set\":{\"MODE\":\"then\"}}');
         INSERT INTO run_operator_envs (run, env) VALUES (3, 1);",
    )
    .execute(before.pool())
    .await?;
    Ok(())
}

fn schema_version(migrations: &[Migration]) -> u32 {
    u32::try_from(migrations.len()).expect("fewer than 2^32 migrations")
}

#[cfg(test)]
mod tests;
