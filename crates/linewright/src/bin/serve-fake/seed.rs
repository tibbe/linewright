//! What `serve-fake` starts from: the repository, its issues, the runs and
//! benchmarks that came before the clock starts, and what the fake agent
//! does.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use linewright_core::access::Role;
use linewright_core::access::people::{Claims, Vouched};
use linewright_core::benchmarks::{
    BenchmarkId, RunTask, ScoreFigures, TrialChange, TrialFigures, TrialRef,
};
use linewright_core::cost::Usd;
use linewright_core::domain::{
    CheckState, Login, MergeMethods, Number, Openness, Required, Timestamp, label,
};
use linewright_core::input::{self, Wanted};
use linewright_core::name::Name;
use linewright_core::pipeline::FilesRead;
use linewright_core::results::Verdict;
use linewright_core::runs::{Ending, FilesId, OutcomeName, RunId};
use linewright_core::session_env::OperatorEnv;
use linewright_core::task::{BenchmarkChoice, Criteria, Target};
use linewright_core::testing::scenario::{Scenario, Step};
use linewright_core::transcript;
use linewright_core::trial::{SessionSpent, StageSpent};
use linewright_db::access::people::People;
use linewright_db::benchmarks::{BenchmarkRuns, Benchmarks};
use linewright_db::database::{Database, UpgradeSettings};
use linewright_db::runs::Runs;
use linewright_db::testing::{SeedDb, SeedRunRow, SeedSessionRow, SeedStageRow};
use linewright_shell::access::providers::fake::{FakeAccount, FakeGitHubAccount};
use linewright_shell::session::LogTail;
use linewright_shell::store::local::{LocalStore, Seed};
use linewright_shell::task;
use linewright_shell::trial::Configuration;
use linewright_shell::trial::scorer::Unscored;
use serde_json::{Value, json};

pub const REPO: &str = "acme/widgets";
const DEFAULT_BRANCH: &str = "main";
const LINEWRIGHT: &str = "linewright-bot";
const MAINTAINER: &str = "maintainer";
const REPORTER: &str = "reporter";
const DESIGNER: &str = "designer";

/// The commit of the default branch that the seed's runs without an item
/// are about.
const SEED_COMMIT: &str = "5ff00348cb5a392276a772be09ca518186fc4e3e";

/// How long the fake agent takes over each step of a session.
const BRISK_MILLIS: u64 = 1000;

/// The repository's settings: a setup command.
const SETTINGS: &str = "setup:\n  command: echo ready\n";

/// The repository's pipeline: an issue labeled `ready-for-agent` is
/// sketched, which comments, then split, which files its pieces as issues,
/// each stage by a worker of its own, whose sessions the fake agent tells
/// apart by `FAKE_CLAUDE_STAGE`.
const PIPELINE: &str = "\
workers:
  sketcher:
    session-env: { FAKE_CLAUDE_STAGE: sketch }
  splitter:
    session-env: { FAKE_CLAUDE_STAGE: split }
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: sketch
stages:
  sketch:
    worker: sketcher
    prompt: prompts/sketch.md
    result: results/sketch.schema.json
    can:
      add_comment: {}
    next:
      sketched:
        then: split
  split:
    worker: splitter
    prompt: prompts/split.md
    result: results/split.schema.json
    can:
      create_issue: { max: 5 }
    next:
      split: {}
  resketch:
    start: sketch-again
    stages:
      sketch-again:
        worker: sketcher
        prompt: prompts/sketch.md
        result: results/sketch.schema.json
        can:
          add_comment: {}
        next:
          sketched: {}
    next:
      sketched: {}
";

const SKETCH_PROMPT: &str = "Sketch how to build the issue.\n\n{{facts}}\n\n{{item}}\n";

const SPLIT_PROMPT: &str = "Split the sketch into issues.\n\n{{item}}\n";

const SKETCH_SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "sketched" }
  },
  "required": ["outcome"]
}
"#;

const SPLIT_SCHEMA: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": {
    "outcome": { "const": "split" }
  },
  "required": ["outcome"]
}
"#;

/// When the clock starts, so that the pages show the same times on every
/// run.
pub fn started_at() -> Timestamp {
    "2026-03-02T09:00:00Z"
        .parse()
        .expect("the seed's start is a timestamp")
}

pub fn repository() -> Result<Seed> {
    Ok(Seed {
        repo: REPO.parse()?,
        default_branch: DEFAULT_BRANCH.into(),
        linewright: Login::new(LINEWRIGHT),
        issue_types: None,
        linear_history: false,
        requires_up_to_date: false,
        allowed_merge_methods: MergeMethods::all(),
    })
}

/// Commits a `.linewright/config.yaml` that does not parse to the default
/// branch, which holds every run and the builds.
///
/// # Errors
///
/// When the store refuses a write.
pub async fn break_settings(store: &LocalStore) -> Result<()> {
    store
        .commit(
            MAINTAINER,
            DEFAULT_BRANCH,
            &[(
                ".linewright/config.yaml",
                &format!("{SETTINGS}model: [opus\n"),
            )],
            "Set the model",
        )
        .await?;
    Ok(())
}

/// Has the seed's splitter run its sessions on Antigravity's
/// `gemini-4-neon`, so that the seed's run has a session on each harness.
///
/// # Errors
///
/// When the store refuses a write.
pub async fn split_on_antigravity(store: &LocalStore) -> Result<()> {
    let splitter = "    session-env: { FAKE_CLAUDE_STAGE: split }\n";
    anyhow::ensure!(
        PIPELINE.contains(splitter),
        "the seed's pipeline names no splitter"
    );
    let pipeline = PIPELINE.replace(
        splitter,
        &format!("    model: antigravity/gemini-4-neon\n{splitter}"),
    );
    store
        .commit(
            MAINTAINER,
            DEFAULT_BRANCH,
            &[(".linewright/pipeline.yaml", &pipeline)],
            "Split on Antigravity",
        )
        .await?;
    Ok(())
}

/// Has the seed's splitter run its sessions on Codex's `gpt-5.5`.
///
/// # Errors
///
/// When the store refuses a write.
pub async fn split_on_codex(store: &LocalStore) -> Result<()> {
    let splitter = "    session-env: { FAKE_CLAUDE_STAGE: split }\n";
    anyhow::ensure!(
        PIPELINE.contains(splitter),
        "the seed's pipeline names no splitter"
    );
    let pipeline = PIPELINE.replace(splitter, &format!("    model: codex/gpt-5.5\n{splitter}"));
    store
        .commit(
            MAINTAINER,
            DEFAULT_BRANCH,
            &[(".linewright/pipeline.yaml", &pipeline)],
            "Split on Codex",
        )
        .await?;
    Ok(())
}

/// What the fake `codex` does on the splitter's turns: thinks, runs a
/// command that fails and one that passes, edits and writes files, calls an
/// MCP tool and a dynamic one, searches the web, views an image, has a
/// sub-agent review the pieces, compacts its context, plans, tells an item
/// of a kind the harness does not know, then answers as `splitting` does,
/// over two model requests.
pub fn codex_scenario() -> linewright::fake_codex::scenario::Scenario {
    use linewright::fake_codex::scenario::{Scenario, Step, Usage};
    let said = |text: &str| Step::AgentMessage {
        text: text.into(),
        thread: None,
    };
    let requested = |input, cached_input, output| Step::TokenUsage {
        usage: Usage {
            input,
            cached_input,
            output,
            ..Usage::default()
        },
        thread: None,
    };
    let started_then_completed = |item: Value, thread: Option<&str>| {
        let thread = thread.map(str::to_string);
        vec![
            Step::Started {
                item: item.clone(),
                thread: thread.clone(),
            },
            Step::Sleep(BRISK_MILLIS),
            Step::Completed { item, thread },
        ]
    };
    let command = |id: &str, command: &str, output: &str, exit: i32| {
        json!({
            "type": "commandExecution", "id": id, "command": command, "cwd": "",
            "status": if exit == 0 { "completed" } else { "failed" },
            "commandActions": [], "aggregatedOutput": output, "exitCode": exit,
        })
    };
    let reasoning = |summary: &[&str]| json!({"type": "reasoning", "id": "rs_1", "summary": summary, "content": []});
    let answer = json!({
        "outcome": "split",
        "outputs": [
            {"type": "create_issue", "temporary_id": "lw_figure", "title": "Work out a session's duration", "body": "From its start to its end."},
            {"type": "create_issue", "title": "Show the duration in the heading", "body": "Beside the start.", "blocked_by": "lw_figure"},
        ],
    });
    let mut steps = vec![
        Step::Started {
            item: reasoning(&[]),
            thread: None,
        },
        Step::Sleep(BRISK_MILLIS),
        Step::Completed {
            item: reasoning(&["**Splitting the work**", "The figure, then its place."]),
            thread: None,
        },
        said("Two pieces: the figure, then its place."),
        requested(18_400, 0, 1_250),
    ];
    steps.extend(started_then_completed(
        command(
            "call_1",
            "cargo test heading",
            "error: no test named heading\n",
            101,
        ),
        None,
    ));
    steps.extend(started_then_completed(
        command(
            "call_2",
            "cargo test",
            "running 12 tests\ntest result: ok. 12 passed\n",
            0,
        ),
        None,
    ));
    steps.extend(started_then_completed(
        json!({"type": "fileChange", "id": "call_3", "status": "completed", "changes": [
            {"path": "src/heading.rs", "kind": {"type": "update", "move_path": null},
             "diff": "@@ -1 +1,2 @@\n fn heading() {}\n+fn duration() {}\n"},
            {"path": "src/duration.rs", "kind": {"type": "add"},
             "diff": "pub fn duration() {}\n\npub fn seconds() {}\n"},
        ]}),
        None,
    ));
    steps.extend(started_then_completed(
        json!({"type": "mcpToolCall", "id": "call_4", "server": "github", "tool": "get_issue",
            "status": "completed", "arguments": {"repo": "tibbe/linewright", "number": 1},
            "result": {"content": [{"type": "text", "text": "Show how long a session took"}]},
            "error": null}),
        None,
    ));
    steps.extend(started_then_completed(
        json!({"type": "dynamicToolCall", "id": "call_5", "tool": "lookup_ticket",
            "status": "failed", "arguments": {"ticket": "2"}, "success": false,
            "contentItems": [{"type": "inputText", "text": "no such ticket"}]}),
        None,
    ));
    steps.extend(started_then_completed(
        json!({"type": "webSearch", "id": "ws_1", "query": "session duration format",
            "action": {"type": "search", "query": "session duration format"}}),
        None,
    ));
    steps.extend(started_then_completed(
        json!({"type": "imageView", "id": "iv_1", "path": "docs/heading.png"}),
        None,
    ));
    let mut reviewing = started_then_completed(
        command("call_6", "git diff --stat", " src/heading.rs | 1 +\n", 0),
        None,
    );
    reviewing.push(said("The pieces do not overlap."));
    steps.extend([
        Step::SubAgent {
            role: Some("reviewer".into()),
            prompt: "Check that the pieces do not overlap".into(),
            steps: reviewing,
        },
        Step::Completed {
            item: json!({"type": "contextCompaction", "id": "cc_1"}),
            thread: None,
        },
        Step::Completed {
            item: json!({"type": "plan", "id": "pl_1", "text": "1. The figure\n2. Its place"}),
            thread: None,
        },
        Step::Completed {
            item: json!({"type": "hologram", "id": "ho_1", "shape": "cube"}),
            thread: None,
        },
        Step::Sleep(BRISK_MILLIS),
        said(&answer.to_string()),
        requested(21_900, 17_800, 2_300),
        Step::Complete,
    ]);
    Scenario {
        stages: std::collections::BTreeMap::from([("split".into(), steps)]),
        ..Scenario::default()
    }
}

/// What the fake `codex` does on the splitter's turns, as
/// [`codex_scenario`], but for the first turn of each thread: it starts, then
/// reaches the usage limit, whose window resets at `resets_at`, in Unix seconds. The
/// thread resumed after the reset answers as [`codex_scenario`]'s does.
pub fn codex_usage_limit_scenario(resets_at: i64) -> linewright::fake_codex::scenario::Scenario {
    use linewright::fake_codex::scenario::Step;
    let mut scenario = codex_scenario();
    let split = scenario.stages.remove("split").unwrap_or_default();
    let limited = vec![
        Step::Sleep(BRISK_MILLIS),
        Step::AgentMessage {
            text: "Two pieces: the figure, then its place.".into(),
            thread: None,
        },
        Step::RateLimits(json!({
            "limitId": "codex",
            "primary": {"usedPercent": 100, "windowDurationMins": 300, "resetsAt": resets_at},
            "secondary": {"usedPercent": 41, "windowDurationMins": 10_080, "resetsAt": resets_at + 86_400},
        })),
        Step::Fail {
            info: json!("usageLimitExceeded"),
            message: "You’ve hit your usage limit. Try again later.".into(),
        },
    ];
    scenario.stages.insert("split".into(), limited);
    scenario.resumed = Some(split);
    scenario
}

/// What the fake `agy` does on the splitter's turns: reads, runs a command
/// that fails and one that passes, writes a file, has a sub-agent review the
/// pieces, then answers as `splitting` does.
pub fn agy_scenario() -> linewright::fake_agy::scenario::Scenario {
    use linewright::fake_agy::scenario::{CONVERSATION, Scenario, Step};
    let step = |conversation: &str, index: u64, state: &str, rest: Value| {
        let mut update = json!({
            "conversation_id": conversation, "step_index": index, "state": state,
        });
        for (key, value) in rest.as_object().into_iter().flatten() {
            update[key] = value.clone();
        }
        json!({"event": "step_update", "step_update": update})
    };
    let tool = |conversation: &str, index: u64, name: &str, parameters: Value, output: &str| {
        step(
            conversation,
            index,
            "DONE",
            json!({"step_type": "tool", "tool_name": name, "tool_info": {
                "name": name, "parameters": parameters, "output": output,
            }}),
        )
    };
    let said = |conversation: &str, index: u64, text: &str| {
        step(
            conversation,
            index,
            "DONE",
            json!({"step_type": "agent_response", "text_delta": text, "usage": {
                "input_tokens": 41_000, "output_tokens": 2_300, "thinking_tokens": 1_900,
                "cache_read_tokens": 120_000, "total_tokens": 43_300,
            }}),
        )
    };
    let reviewer = json!({"subagents": [{
        "type_name": "reviewer", "role": "Check that the pieces do not overlap",
        "conversation_id": "review-1", "log_uri": "file:///review-1", "workspace_uris": [],
    }]});
    let work = vec![
        said(CONVERSATION, 1, "Two pieces: the figure, then its place."),
        tool(
            CONVERSATION,
            2,
            "view_file",
            json!({"AbsolutePath": "src/heading.rs"}),
            "fn heading() {}\n",
        ),
        tool(
            CONVERSATION,
            3,
            "grep_search",
            json!({"Query": "duration", "SearchPath": "src"}),
            "src/heading.rs:1",
        ),
        tool(
            CONVERSATION,
            4,
            "run_command",
            json!({"CommandLine": "cargo test heading"}),
            "Command exited with code 101\nerror: no test named heading\n",
        ),
        tool(
            CONVERSATION,
            5,
            "run_command",
            json!({"CommandLine": "cargo test"}),
            "running 12 tests\ntest result: ok. 12 passed\n",
        ),
        tool(
            CONVERSATION,
            6,
            "write_to_file",
            json!({"TargetFile": "notes/split.md", "CodeContent": "1. The figure\n2. Its place\n"}),
            "",
        ),
        step(
            CONVERSATION,
            7,
            "ACTIVE",
            json!({"step_type": "tool", "tool_name": "invoke_subagent", "subagent_info": reviewer}),
        ),
        tool(
            "review-1",
            0,
            "view_file",
            json!({"AbsolutePath": "notes/split.md"}),
            "1. The figure\n2. Its place\n",
        ),
        said("review-1", 1, "The pieces do not overlap."),
        step(
            CONVERSATION,
            7,
            "DONE",
            json!({"step_type": "tool", "tool_name": "invoke_subagent", "duration_seconds": 4.2, "subagent_info": reviewer}),
        ),
        tool(
            CONVERSATION,
            8,
            "read_url_content",
            json!({"Url": "https://docs.example.com/headings"}),
            "Headings show a session's start.",
        ),
    ];
    let mut steps = vec![Step::Init];
    for event in work {
        steps.push(Step::Sleep(BRISK_MILLIS));
        steps.push(Step::Stream(vec![event]));
    }
    steps.push(Step::Answer {
        result: json!({
            "outcome": "split",
            "outputs": [
                {"type": "create_issue", "temporary_id": "lw_figure", "title": "Work out a session's duration", "body": "From its start to its end."},
                {"type": "create_issue", "title": "Show the duration in the heading", "body": "Beside the start.", "blocked_by": "lw_figure"},
            ],
        }),
        usage: linewright::fake_agy::scenario::answered_usage(),
    });
    Scenario {
        stages: std::collections::BTreeMap::from([("split".into(), steps)]),
        ..Scenario::default()
    }
}

/// Gives the default branch a setup command that runs until `setup.timeout`,
/// in place of the seed's, and a pipeline file with a problem, so that the
/// notice of the environment and that of the file show together.
///
/// # Errors
///
/// When the store refuses a write.
pub async fn two_notices(store: &LocalStore) -> Result<()> {
    store
        .commit(
            MAINTAINER,
            DEFAULT_BRANCH,
            &[
                (".linewright/config.yaml", "setup:\n  command: sleep 3600\n"),
                (
                    ".linewright/pipeline.yaml",
                    &format!("{PIPELINE}schedule: weekly\n"),
                ),
            ],
            "Build for longer, and schedule the pipeline",
        )
        .await?;
    Ok(())
}

/// Opens the maintainer's issue "Make Widgets work on a phone", whose
/// sub-issues are the tracking issue [`PHONE`], which heads a lane, and a
/// reporter's issue that `serve` holds no copy of; and the maintainer's issue
/// "Polish the board", with more sub-issues than a table's page shows.
///
/// # Errors
///
/// When the store refuses a write.
pub fn related(store: &LocalStore) -> Result<()> {
    let epic = store.open_issue(MAINTAINER, "Make Widgets work on a phone", "", &[]);
    let pinch = store.open_issue(REPORTER, "Let me pinch to zoom the board", "", &[]);
    for sub_issue in [PHONE, pinch] {
        store.add_sub_issue_as(MAINTAINER, epic, sub_issue)?;
    }
    let polish = store.open_issue(MAINTAINER, "Polish the board", "", &[]);
    for n in 1..=26 {
        let sub_issue =
            store.open_issue(MAINTAINER, &format!("Polish the board, part {n}"), "", &[]);
        store.add_sub_issue_as(MAINTAINER, polish, sub_issue)?;
    }
    Ok(())
}

/// Opens a ticket labeled `ready-for-agent`, whose run waits for any hold in
/// force, and one labeled `ready-for-agent` that two open issues block.
///
/// # Errors
///
/// When the store refuses a write.
pub async fn waits(store: &LocalStore) -> Result<()> {
    use linewright_core::store::Store;
    store.open_issue(
        MAINTAINER,
        "Show the stage's cost in its heading",
        "",
        &[label::READY_FOR_AGENT],
    );
    let blocked = store.open_issue(MAINTAINER, "Chart the stages' costs", "", &[]);
    for title in ["Record each stage's cost", "Add a chart to the run's page"] {
        let blocker = store.open_issue(MAINTAINER, title, "", &[]);
        store.add_blocked_by(blocked, blocker).await?;
    }
    store.label_as(MAINTAINER, blocked, label::READY_FOR_AGENT)?;
    Ok(())
}

/// # Errors
///
/// When the store refuses a write.
pub async fn seed(store: &LocalStore) -> Result<()> {
    store
        .commit(
            MAINTAINER,
            DEFAULT_BRANCH,
            &[
                ("README.md", "# Widgets\n"),
                (".linewright/config.yaml", SETTINGS),
                (".linewright/pipeline.yaml", PIPELINE),
                (".linewright/prompts/sketch.md", SKETCH_PROMPT),
                (".linewright/prompts/split.md", SPLIT_PROMPT),
                (".linewright/results/sketch.schema.json", SKETCH_SCHEMA),
                (".linewright/results/split.schema.json", SPLIT_SCHEMA),
            ],
            "Start",
        )
        .await?;
    store.open_issue(
        MAINTAINER,
        "Show a session's duration in its heading",
        "A session's heading should say how long it took.",
        &[label::READY_FOR_AGENT],
    );
    store.open_issue(
        REPORTER,
        "The board's lanes don't fit a phone's screen",
        "On my phone the board scrolls sideways.",
        &[label::NEEDS_TRIAGE],
    );
    let done = store.open_issue(
        MAINTAINER,
        "Name the board's columns",
        "Each column should say which stage it holds.",
        &[],
    );
    store.label_as(LINEWRIGHT, done, label::READY_FOR_AGENT)?;
    let tracking = store.open_issue(
        MAINTAINER,
        "Let the board be read on a phone",
        "The board should fit a phone's screen.",
        &[],
    );
    store.label_as(LINEWRIGHT, tracking, label::DESIGNED)?;
    store.assign_as(MAINTAINER, tracking, DESIGNER)?;
    for title in ["Stack the board's lanes", "Shorten the cards' lines"] {
        let ticket = store.open_issue(LINEWRIGHT, title, "", &[label::NEEDS_INFO]);
        store.add_sub_issue_as(LINEWRIGHT, tracking, ticket)?;
    }
    let taken_back = store.open_issue(
        REPORTER,
        "Keep the board's filter across reloads",
        "The board forgets who I narrowed it to.",
        &[label::READY_FOR_AGENT],
    );
    store.assign_as(LINEWRIGHT, taken_back, LINEWRIGHT)?;
    store.unassign_as(MAINTAINER, taken_back, LINEWRIGHT)?;
    store.unlabel_as(taken_back, label::READY_FOR_AGENT)?;
    store.label_as(MAINTAINER, taken_back, label::READY_FOR_HUMAN)?;
    let in_review = store.open_issue(
        MAINTAINER,
        "Let a person narrow the board to the items they opened, are assigned to or review, and keep it across reloads",
        "The board should show me my own items.",
        &[],
    );
    store.assign_as(MAINTAINER, in_review, LINEWRIGHT)?;
    store
        .commit(
            LINEWRIGHT,
            "narrow-the-board",
            &[("src/board.rs", "// narrowed\n")],
            "Narrow the board to a person",
        )
        .await?;
    let pull = store.open_linewrights_pull(
        "narrow-the-board",
        "Narrow the board to a person",
        &format!("Closes {in_review}"),
    );
    store.assign_as(LINEWRIGHT, pull, LINEWRIGHT)?;
    unsettled(store, pull).await
}

/// Leaves the checks on `pull` unsettled, though none is running and none
/// failed: the default branch requires `test`, which has not reported, and
/// the workflow `CI` waits for approval.
async fn unsettled(store: &LocalStore, pull: Number) -> Result<()> {
    store
        .set_checks(
            pull,
            vec![linewright_shell::testing::check(
                "lint",
                CheckState::Passed,
                "ok",
            )],
        )
        .await?;
    store.set_required_checks(Required::Read(BTreeSet::from(["test".to_string()])));
    store.set_unfinished_workflows(pull, &["CI"]).await
}

/// The tracking issue the seed cuts into two sub-issues, and those
/// sub-issues, the issue handed back to a person and the issue in review with
/// Linewright's pull request: issues #4 to #9 as [`seed`] opens them.
const PHONE: Number = Number(4);
const STACK: Number = Number(5);
const SHORTEN: Number = Number(6);
const TAKEN_BACK: Number = Number(7);
const IN_REVIEW: Number = Number(8);
const IN_REVIEW_PULL: Number = Number(9);

/// Records in the database of `work_dir` the runs that put the seed's issues
/// on the board, the morning the clock starts: a run on #4 that filed its
/// sub-issues #5 and #6; a run on #5 that failed; one on #6, which then
/// closed; one on #7, which a person then took back; and one on #8 that
/// opened #9. A work directory that holds a run on #4 already is left as it
/// is.
///
/// # Errors
///
/// When the database or the store cannot be written.
pub async fn board_runs(store: &LocalStore, work_dir: &Path) -> Result<()> {
    use linewright_core::runs::{AtStart, Begin, Output, StartedBy, StartedItem};
    let runs = Runs::new(Database::upgrade(work_dir, &UpgradeSettings::for_tests()).await?);
    let on_phone = linewright_core::runs::Query {
        item: Some(PHONE),
        ..linewright_core::runs::Query::default()
    };
    if !runs.list(&on_phone).await?.0.is_empty() {
        return Ok(());
    }
    let files = runs
        .keep_files(&BTreeMap::from([(
            ".linewright/pipeline.yaml".to_string(),
            PIPELINE.to_string(),
        )]))
        .await?;
    let at = |time: &str| -> Result<Timestamp> { Ok(format!("2026-03-02T{time}:00Z").parse()?) };
    for (item, pull, stage, start, end, outputs, failed) in [
        (
            PHONE,
            None,
            "split",
            "08:00",
            "08:10",
            vec![Output::Issue(STACK.0), Output::Issue(SHORTEN.0)],
            false,
        ),
        (STACK, None, "sketch", "08:12", "08:42", vec![], true),
        (SHORTEN, None, "sketch", "08:12", "08:20", vec![], false),
        (TAKEN_BACK, None, "sketch", "08:15", "08:25", vec![], false),
        (
            IN_REVIEW,
            Some(IN_REVIEW_PULL),
            "sketch",
            "08:30",
            "08:50",
            vec![],
            false,
        ),
    ] {
        let id = runs
            .begin(&Begin {
                entry_key: None,
                started_by: StartedBy {
                    event: json!({"event": "issue_labeled", "label": label::READY_FOR_AGENT, "actor": MAINTAINER}),
                    entry: NonZeroU32::MIN,
                },
                item: Some(StartedItem {
                    number: item,
                    at_start: AtStart::Open,
                }),
                pull,
                branch: Some(format!("linewright/{}", item.0)),
                files,
                operator_env: OperatorEnv::default(),
                at: at(start)?,
            })
            .await?;
        let visit = linewright_db::testing::runs::come_to(&runs, id, stage, at(start)?).await?;
        if failed {
            runs.fail(id, &"it timed out after 30m", at(end)?).await?;
            continue;
        }
        runs.stage_ended(id, visit, stage, &outputs, None, at(end)?)
            .await?;
        runs.done(id, at(end)?).await?;
    }
    store.close_issue_as_completed(SHORTEN)
}

/// Opens a ticket, and records in the database of `work_dir` a run on it
/// that failed at `sketch` at 08:20, for a person to resume. A person then
/// labels the ticket `ready-for-agent`, whose event waits for a place, and,
/// once a person resumes the run, for the run to end.
///
/// # Errors
///
/// When the store or the database cannot be written.
pub async fn failed_run(store: &LocalStore, work_dir: &Path) -> Result<()> {
    use linewright_core::runs::{AtStart, Begin, StartedBy, StartedItem};
    let ticket = store.open_issue(
        MAINTAINER,
        "Count the cards in each column",
        "Each column's heading should say how many cards it holds.",
        &[],
    );
    let runs = Runs::new(Database::upgrade(work_dir, &UpgradeSettings::for_tests()).await?);
    let files = runs.keep_files(&seed_files()).await?;
    let at = |time: &str| -> Result<Timestamp> { Ok(format!("2026-03-02T{time}:00Z").parse()?) };
    let id = runs
        .begin(&Begin {
            entry_key: None,
            started_by: StartedBy {
                event: json!({"event": "issue_labeled", "label": label::READY_FOR_AGENT, "actor": MAINTAINER}),
                entry: NonZeroU32::MIN,
            },
            item: Some(StartedItem {
                number: ticket,
                at_start: AtStart::Open,
            }),
            pull: None,
            branch: Some(format!("linewright/{}", ticket.0)),
            files,
            operator_env: OperatorEnv::default(),
            at: at("08:05")?,
        })
        .await?;
    linewright_db::testing::runs::come_to(&runs, id, "sketch", at("08:05")?).await?;
    runs.fail(id, &"it timed out after 15m", at("08:20")?)
        .await?;
    store.label_as(MAINTAINER, ticket, label::READY_FOR_AGENT)
}

/// Merges two spec changes by the maintainer, and records in the database of
/// `work_dir` a run on each that started once it had merged: one working at
/// `sketch`, which stays in flight as it started from [`held_files`], and
/// one that failed there.
///
/// # Errors
///
/// When the store or the database cannot be written.
pub async fn merged_runs(store: &LocalStore, work_dir: &Path) -> Result<()> {
    let runs = Runs::new(Database::upgrade(work_dir, &UpgradeSettings::for_tests()).await?);
    let files = runs.keep_files(&seed_files()).await?;
    let held = runs.keep_files(&held_files()).await?;
    for (title, path, failed) in [
        (
            "Name the board's columns in the spec",
            "docs/columns.md",
            false,
        ),
        ("Say how the board shows a phone", "docs/phone.md", true),
    ] {
        let pull = store
            .merge_change(MAINTAINER, title, "", &[(path, "# Spec\n")])
            .await?;
        let (id, at) =
            sketch_once_merged(store, &runs, pull, if failed { files } else { held }).await?;
        if failed {
            runs.fail(id, &"it timed out after 30m", at).await?;
        }
    }
    Ok(())
}

/// Makes the tracking issue [`PHONE`] head a lane, with a pull request that
/// closes it at work: records in the database of `work_dir` a run on its
/// sub-issue [`STACK`] that failed at 08:42, opens Linewright's pull request
/// that closes it, and records a run on that, working at `sketch` since
/// 08:55, which stays in flight as it started from [`held_files`].
///
/// # Errors
///
/// When the store or the database cannot be written.
pub async fn phone_lane(store: &LocalStore, work_dir: &Path) -> Result<()> {
    use linewright_core::runs::{AtStart, Begin, StartedBy, StartedItem};
    let branch = "fit-a-phone";
    store
        .commit(
            LINEWRIGHT,
            branch,
            &[("src/lanes.rs", "// stacked\n")],
            "Fit the board to a phone",
        )
        .await?;
    let pull = store.open_linewrights_pull(
        branch,
        "Fit the board to a phone",
        &format!("Closes {PHONE}"),
    );
    let runs = Runs::new(Database::upgrade(work_dir, &UpgradeSettings::for_tests()).await?);
    let files = runs
        .keep_files(&BTreeMap::from([(
            ".linewright/pipeline.yaml".to_string(),
            PIPELINE.to_string(),
        )]))
        .await?;
    let held = runs.keep_files(&held_files()).await?;
    let stacked = runs
        .begin(&Begin {
            entry_key: None,
            started_by: StartedBy {
                event: json!({"event": "issue_labeled", "label": label::READY_FOR_AGENT, "actor": MAINTAINER}),
                entry: NonZeroU32::MIN,
            },
            item: Some(StartedItem {
                number: STACK,
                at_start: AtStart::Open,
            }),
            pull: None,
            branch: Some(format!("linewright/{}", STACK.0)),
            files,
            operator_env: OperatorEnv::default(),
            at: "2026-03-02T08:12:00Z".parse()?,
        })
        .await?;
    linewright_db::testing::runs::come_to(
        &runs,
        stacked,
        "sketch",
        "2026-03-02T08:12:00Z".parse()?,
    )
    .await?;
    runs.fail(
        stacked,
        &"it timed out after 30m",
        "2026-03-02T08:42:00Z".parse()?,
    )
    .await?;
    let at: Timestamp = "2026-03-02T08:55:00Z".parse()?;
    let id = runs
        .begin(&Begin {
            entry_key: None,
            started_by: StartedBy {
                event: json!({"event": "pull_request_opened", "actor": LINEWRIGHT}),
                entry: NonZeroU32::MIN,
            },
            item: Some(StartedItem {
                number: pull,
                at_start: AtStart::Open,
            }),
            pull: None,
            branch: Some(branch.to_string()),
            files: held,
            operator_env: OperatorEnv::default(),
            at,
        })
        .await?;
    linewright_db::testing::runs::come_to(&runs, id, "sketch", at).await?;
    Ok(())
}

/// Opens an issue that a merged pull request closed, and a run on that pull
/// request that started once it had merged: records in the database of
/// `work_dir` a run on the issue, done at 08:20, that opened Linewright's
/// pull request closing it, merges that, and records a run on it, working
/// at `sketch` since the merge, which stays in flight as it started from
/// [`held_files`]. The run is the pull request's alone: the issue stays in
/// Done, and the pull request has a card and a lane of its own.
///
/// # Errors
///
/// When the store or the database cannot be written.
pub async fn merged_closing_run(store: &LocalStore, work_dir: &Path) -> Result<()> {
    use linewright_core::runs::{AtStart, Begin, StartedBy, StartedItem};
    let issue = store.open_issue(
        MAINTAINER,
        "Say in the spec which runs count for an issue",
        "A run on a merged pull request moves the issues it closed.",
        &[],
    );
    let branch = format!("linewright/{}", issue.0);
    store
        .commit(
            LINEWRIGHT,
            &branch,
            &[("docs/runs.md", "# Runs\n")],
            "Say which runs count for an issue",
        )
        .await?;
    let pull = store.open_linewrights_pull(
        &branch,
        "Say which runs count for an issue",
        &format!("Closes {issue}"),
    );
    let runs = Runs::new(Database::upgrade(work_dir, &UpgradeSettings::for_tests()).await?);
    let files = runs
        .keep_files(&BTreeMap::from([(
            ".linewright/pipeline.yaml".to_string(),
            PIPELINE.to_string(),
        )]))
        .await?;
    let held = runs.keep_files(&held_files()).await?;
    let (start, end): (Timestamp, Timestamp) = (
        "2026-03-02T08:00:00Z".parse()?,
        "2026-03-02T08:20:00Z".parse()?,
    );
    let sketched = runs
        .begin(&Begin {
            entry_key: None,
            started_by: StartedBy {
                event: json!({"event": "issue_labeled", "label": label::READY_FOR_AGENT, "actor": MAINTAINER}),
                entry: NonZeroU32::MIN,
            },
            item: Some(StartedItem {
                number: issue,
                at_start: AtStart::Open,
            }),
            pull: Some(pull),
            branch: Some(branch.clone()),
            files,
            operator_env: OperatorEnv::default(),
            at: start,
        })
        .await?;
    let visit = linewright_db::testing::runs::come_to(&runs, sketched, "sketch", start).await?;
    runs.stage_ended(sketched, visit, "sketch", &[], None, end)
        .await?;
    runs.done(sketched, end).await?;
    store.merge_pull(pull).await?;
    sketch_once_merged(store, &runs, pull, held).await?;
    Ok(())
}

/// Records a run on the merged pull request #`pull` that its merge started,
/// from `files`, at `sketch` since the merge: its id, and when it started.
async fn sketch_once_merged(
    store: &LocalStore,
    runs: &Runs,
    pull: Number,
    files: FilesId,
) -> Result<(RunId, Timestamp)> {
    use linewright_core::runs::{AtStart, Begin, StartedBy, StartedItem};
    use linewright_core::store::Store;
    let read = store
        .item(pull)
        .await?
        .with_context(|| format!("the store holds no #{pull}"))?;
    let openness = read.openness();
    let Openness::Closed { at } = openness else {
        anyhow::bail!("#{pull} is open once merged");
    };
    let id = runs
        .begin(&Begin {
            entry_key: None,
            started_by: StartedBy {
                event: json!({"event": "pull_request_merged", "actor": MAINTAINER}),
                entry: NonZeroU32::MIN,
            },
            item: Some(StartedItem {
                number: pull,
                at_start: AtStart::of(openness),
            }),
            pull: None,
            branch: None,
            files,
            operator_env: OperatorEnv::default(),
            at,
        })
        .await?;
    linewright_db::testing::runs::come_to(runs, id, "sketch", at).await?;
    Ok((id, at))
}

/// The issue whose runs the seed's benchmark contains tasks for: the one closed as
/// done.
const TASKS_ISSUE: Number = Number(3);

/// Closes as done the issue the seed's tasks are captured from. Its runs'
/// input is recorded as it was before, open, which a trial needs.
///
/// # Errors
///
/// When the store refuses the write.
pub fn close_done(store: &LocalStore) -> Result<()> {
    store.close_issue_as_completed(TASKS_ISSUE)
}

/// The benchmark of design tasks.
const BOARD: &str = "board";

/// A task of [`BOARD`], and the design run of [`TASKS_ISSUE`] it is
/// captured from.
struct SeedTask {
    name: &'static str,
    /// The run's number.
    n: u32,
    /// When the run started, the day before the clock starts.
    started_at: &'static str,
    /// How the run ended, twenty minutes after it started.
    ending: &'static str,
    criteria: &'static str,
}

/// In the order they are captured, which is not the order of their names.
const BOARD_TASKS: [SeedTask; 2] = [
    SeedTask {
        name: "columns-named",
        n: 2,
        started_at: "2026-03-01T14:00:00Z",
        ending: "done",
        criteria: "A good design cuts the work into one ticket, with a test that reads the names off the board.\n",
    },
    SeedTask {
        name: "columns-first-try",
        n: 1,
        started_at: "2026-03-01T10:00:00Z",
        ending: "failed",
        criteria: "A good design names each column of the board after its stage.\n\nIt keeps the names short enough for a narrow column.\n",
    },
];

/// A benchmark with no tasks yet.
const EMPTY_BENCHMARK: &str = "triage-basics";

/// Writes into the work directory `work_dir` the benchmarks the web UI shows: a
/// benchmark of design tasks captured from #3's runs, which the seed records as
/// ended, with a benchmark run on it that has ended and one cancelled before
/// any score, and an empty benchmark of triage. A work directory that holds
/// the first of those runs already is left as it is.
///
/// # Errors
///
/// When the database, the store or a capture fails.
pub async fn benchmarks(store: &LocalStore, work_dir: &Path) -> Result<()> {
    let db = Database::upgrade(work_dir, &UpgradeSettings::for_tests()).await?;
    let runs = Runs::new(db.clone());
    let benchmarks = Benchmarks::new(db);
    let first = run_of(&BOARD_TASKS[0])?;
    if runs.get(first).await?.is_some() {
        return Ok(());
    }
    let wanted = Wanted {
        items: BTreeSet::from([TASKS_ISSUE]),
        branches: vec![DEFAULT_BRANCH.into()],
    };
    for task in &BOARD_TASKS {
        let start: Timestamp = task.started_at.parse()?;
        let event = json!({
            "event": "issue_labeled",
            "label": "ready-for-agent",
            "actor": "maintainer",
        });
        let input = input::record(store, &wanted, start, event).await?;
        record_run(work_dir, task, start, &serde_json::to_string(&input)?).await?;
    }
    let board = Name::parse(BOARD)?;
    let design = Target::Stage("design".parse().map_err(anyhow::Error::msg)?);
    let board = benchmarks.make(&board, &design).await?.id;
    for task in &BOARD_TASKS {
        let capturable = task::capturable(
            &runs,
            &benchmarks,
            &run_of(task)?,
            &Name::parse(task.name)?,
            &BenchmarkChoice::Existing(board),
        )
        .await
        .map_err(|e| anyhow::anyhow!(e.why()))?;
        let criteria = Criteria::parse(task.criteria).context("the seed's criteria are blank")?;
        task::capture(store, capturable, &criteria, &benchmarks)
            .await
            .map_err(|e| anyhow::anyhow!(e.why()))?;
    }
    let empty = Name::parse(EMPTY_BENCHMARK)?;
    let triage = Target::Stage("triage".parse().map_err(anyhow::Error::msg)?);
    benchmarks.make(&empty, &triage).await?;
    let flow = benchmarks
        .make(&Name::parse(FLOW)?, &Target::Pipeline)
        .await?
        .id;
    for task in &BOARD_TASKS {
        let capturable = task::capturable(
            &runs,
            &benchmarks,
            &run_of(task)?,
            &Name::parse(task.name)?,
            &BenchmarkChoice::Existing(flow),
        )
        .await
        .map_err(|e| anyhow::anyhow!(e.why()))?;
        let criteria = Criteria::parse(task.criteria).context("the seed's criteria are blank")?;
        task::capture(store, capturable, &criteria, &benchmarks)
            .await
            .map_err(|e| anyhow::anyhow!(e.why()))?;
    }
    let benchmark_runs = BenchmarkRuns::new(runs.database().clone());
    benchmark_run(&benchmark_runs, board).await?;
    cancelled_benchmark_run(&benchmark_runs, board).await?;
    flow_benchmark_run(&benchmark_runs, flow).await
}

/// A benchmark of the whole pipeline, of the same runs as [`BOARD`].
const FLOW: &str = "flow";

/// What each trial of the seed's benchmark run of [`FLOW`] cost at each
/// stage, in start order: by task, then configuration. A `None` is a stage
/// without a cost.
const FLOW_TRIALS: [[(&str, Option<f64>); 2]; 4] = [
    [("sketch", Some(0.12)), ("split", Some(0.31))],
    [("sketch", Some(0.08)), ("split", Some(0.22))],
    [("sketch", Some(0.16)), ("split", None)],
    [("sketch", Some(0.1)), ("split", Some(0.18))],
];

/// Launches on `flow`, a benchmark of the whole pipeline, a benchmark run
/// the day before the clock starts, after the others, under `as-is` and
/// `terse`, once, and scores each of its trials, each having gone through
/// both stages as [`FLOW_TRIALS`] says.
async fn flow_benchmark_run(benchmark_runs: &BenchmarkRuns, flow: BenchmarkId) -> Result<()> {
    let terse = Configuration::parse(BTreeMap::from([(
        "config.yaml".to_string(),
        b"effort: low\n".to_vec(),
    )]))
    .map_err(|errors| anyhow::anyhow!("the seed's configuration: {errors:?}"))?;
    let launched_at: Timestamp = "2026-03-01T20:00:00Z".parse()?;
    let launched = linewright_shell::benchmarks::launch(
        benchmark_runs,
        flow,
        vec![(Name::parse("terse")?, terse)],
        &FilesRead::new([]),
        NonZeroU32::MIN,
        launched_at,
    )
    .await?;
    let record = benchmark_runs
        .show(launched.id)
        .await?
        .context("the seed's benchmark run of the whole pipeline is kept")?;
    let at = launched_at + chrono::TimeDelta::minutes(30);
    for (key, stages) in record.trials.keys().zip(&FLOW_TRIALS) {
        let trial = TrialRef {
            benchmark_run: launched.id,
            key: *key,
        };
        let stages = stages
            .iter()
            .map(|(stage, money)| {
                Ok(StageSpent {
                    stage: (*stage).to_string(),
                    money: money.map(usd).transpose()?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let money = stages
            .iter()
            .map(|stage| stage.money.map(f64::from))
            .sum::<Option<f64>>()
            .map(usd)
            .transpose()?;
        for change in [
            TrialChange::RunStarts,
            TrialChange::RunEnds(TrialFigures {
                outcome: OutcomeName::Ended(Ending::Done),
                money,
                time: Duration::from_secs(120),
                stages,
                sessions: vec![SessionSpent {
                    started_at: launched_at,
                    money,
                }],
            }),
            TrialChange::ScorerStarts,
            TrialChange::Scored(ScoreFigures {
                correctness: if key.configuration == 0 {
                    Verdict::Pass
                } else {
                    Verdict::Fail
                },
                leak: false,
                scorer: SessionSpent {
                    started_at: at,
                    money: Some(usd(0.03)?),
                },
            }),
        ] {
            benchmark_runs.step(&trial, change, at).await?;
        }
    }
    Ok(())
}

/// How each trial of the seed's benchmark run ended, in start order: by
/// repetition, then task, then configuration.
const TRIALS: [SeedTrial; 8] = [
    SeedTrial::Scored {
        money: 0.42,
        seconds: 95,
        verdict: Verdict::Pass,
        leak: false,
    },
    SeedTrial::Scored {
        money: 0.21,
        seconds: 61,
        verdict: Verdict::Pass,
        leak: true,
    },
    SeedTrial::Refused { seconds: 1 },
    SeedTrial::Scored {
        money: 0.18,
        seconds: 48,
        verdict: Verdict::Pass,
        leak: false,
    },
    SeedTrial::Scored {
        money: 0.39,
        seconds: 88,
        verdict: Verdict::Fail,
        leak: false,
    },
    SeedTrial::ScorerMadeNone {
        money: 0.24,
        seconds: 70,
        why: ScorerWhy::GaveUp,
    },
    SeedTrial::ScorerMadeNone {
        money: 0.47,
        seconds: 102,
        why: ScorerWhy::BuildFailed,
    },
    SeedTrial::BuildFailed { seconds: 9 },
];

/// How a trial of the seed's benchmark run ended.
enum SeedTrial {
    /// Its run done, and its scorer scored it.
    Scored {
        money: f64,
        seconds: u64,
        verdict: Verdict,
        leak: bool,
    },
    /// Linewright refused its task, which holds no event.
    Refused { seconds: u64 },
    /// Its run done, and its scorer made no score.
    ScorerMadeNone {
        money: f64,
        seconds: u64,
        why: ScorerWhy,
    },
    /// The build of its environment failed, its output begun.
    BuildFailed { seconds: u64 },
}

/// Why a seeded scorer made no score.
#[derive(Clone, Copy)]
enum ScorerWhy {
    /// It gave up.
    GaveUp,
    /// The build of its environment failed, with a log.
    BuildFailed,
}

impl ScorerWhy {
    /// Why, as the trial keeps it.
    fn why(self) -> String {
        match self {
            ScorerWhy::GaveUp => {
                Unscored::GaveUp("the criteria name no column to check".into()).to_string()
            }
            ScorerWhy::BuildFailed => Unscored::BuildFailed {
                log_tail: LogTail::maintenance(
                    "$ npm ci\nnpm ERR! code ENOTFOUND\nnpm ERR! network request to \
                     https://registry.npmjs.org/tailwindcss failed\n",
                ),
            }
            .to_string(),
        }
    }
}

/// Launches on `board` a benchmark run the day before the clock starts, under
/// `as-is` and `terse`, which sets a low effort, twice, and ends each of its
/// trials as [`TRIALS`] says, twenty minutes after its launch: with passes,
/// failures, a leak and trials without a score. The first trial's
/// output holds what its run and its scorer left, as [`trial_output`] says,
/// the output of a trial with a leak its score, as [`leak_output`] says, and
/// that of a trial whose build failed the task it began on.
async fn benchmark_run(benchmark_runs: &BenchmarkRuns, board: BenchmarkId) -> Result<()> {
    let terse = Configuration::parse(BTreeMap::from([(
        "config.yaml".to_string(),
        b"effort: low\n".to_vec(),
    )]))
    .map_err(|errors| anyhow::anyhow!("the seed's configuration: {errors:?}"))?;
    let launched_at: Timestamp = "2026-03-01T16:00:00Z".parse()?;
    let launched = linewright_shell::benchmarks::launch(
        benchmark_runs,
        board,
        vec![(Name::parse("terse")?, terse)],
        &FilesRead::new([]),
        NonZeroU32::new(2).context("two repetitions")?,
        launched_at,
    )
    .await?;
    let record = benchmark_runs
        .show(launched.id)
        .await?
        .context("the seed's benchmark run is kept")?;
    let at = launched_at + chrono::TimeDelta::minutes(20);
    for (key, seeded) in record.trials.keys().zip(&TRIALS) {
        let trial = TrialRef {
            benchmark_run: launched.id,
            key: *key,
        };
        let output = benchmark_runs
            .trial_output(&record, key)
            .context("the trial is of the benchmark run")?;
        benchmark_runs
            .step(&trial, TrialChange::RunStarts, at)
            .await?;
        let (ending, money, seconds) = match *seeded {
            SeedTrial::Scored { money, seconds, .. } => (Ending::Done, money, seconds),
            SeedTrial::Refused { seconds } => {
                let time = Duration::from_secs(seconds);
                let why = "it has no event".to_string();
                benchmark_runs
                    .step(&trial, TrialChange::TaskRefused { why, time }, at)
                    .await?;
                continue;
            }
            SeedTrial::ScorerMadeNone { money, seconds, .. } => (Ending::Done, money, seconds),
            SeedTrial::BuildFailed { seconds } => {
                write_files(
                    &output,
                    [(
                        linewright_shell::trial::TASK.to_string(),
                        format!("{}\n", run_of(seed_task(&record.tasks[key.task])?)?),
                    )],
                )?;
                let time = Duration::from_secs(seconds);
                benchmark_runs
                    .step(&trial, TrialChange::BuildFails { time }, at)
                    .await?;
                continue;
            }
        };
        benchmark_runs
            .step(
                &trial,
                TrialChange::RunEnds(TrialFigures {
                    outcome: OutcomeName::Ended(ending),
                    money: Some(usd(money)?),
                    time: Duration::from_secs(seconds),
                    stages: vec![],
                    sessions: vec![SessionSpent {
                        started_at: at,
                        money: Some(usd(money)?),
                    }],
                }),
                at,
            )
            .await?;
        let scored = match *seeded {
            SeedTrial::Refused { .. } | SeedTrial::BuildFailed { .. } => continue,
            SeedTrial::Scored { verdict, leak, .. } => {
                if leak {
                    leak_output(&output, verdict)?;
                }
                TrialChange::Scored(ScoreFigures {
                    correctness: verdict,
                    leak,
                    scorer: SessionSpent {
                        started_at: at,
                        money: Some(usd(0.03)?),
                    },
                })
            }
            SeedTrial::ScorerMadeNone { why, .. } => TrialChange::ScorerMakesNone {
                why: why.why(),
                scorer: Some(SessionSpent {
                    started_at: at,
                    money: Some(usd(0.02)?),
                }),
            },
        };
        benchmark_runs
            .step(&trial, TrialChange::ScorerStarts, at)
            .await?;
        benchmark_runs.step(&trial, scored, at).await?;
    }
    let first = record
        .trials
        .keys()
        .next()
        .context("the benchmark run has trials")?;
    let task_run = seed_task(&record.tasks[first.task])?;
    trial_output(
        &benchmark_runs
            .trial_output(&record, first)
            .context("the trial is of the benchmark run")?,
        task_run,
    )
}

/// Launches on `board` a benchmark run under `as-is` alone, twice, after the
/// seed's other one, and cancels it as its first repetition's trials are in
/// flight: the run of the first has ended and its scorer has not started, so
/// that trial ends cancelled with its run; the cancel stops the run of the
/// second, which keeps what it cost until then; and the second repetition's
/// trials have not started.
async fn cancelled_benchmark_run(benchmark_runs: &BenchmarkRuns, board: BenchmarkId) -> Result<()> {
    let launched_at: Timestamp = "2026-03-01T18:00:00Z".parse()?;
    let launched = linewright_shell::benchmarks::launch(
        benchmark_runs,
        board,
        Vec::new(),
        &FilesRead::new([]),
        NonZeroU32::new(2).context("two repetitions")?,
        launched_at,
    )
    .await?;
    let at = launched_at + chrono::TimeDelta::minutes(1);
    let record = benchmark_runs
        .show(launched.id)
        .await?
        .context("the seed's cancelled benchmark run is kept")?;
    let mut keys = record.trials.keys();
    let mut next = || {
        anyhow::Ok(TrialRef {
            benchmark_run: launched.id,
            key: *keys.next().context("the benchmark run has two trials")?,
        })
    };
    let (ran, stopped) = (next()?, next()?);
    for trial in [&ran, &stopped] {
        benchmark_runs
            .step(trial, TrialChange::RunStarts, at)
            .await?;
    }
    benchmark_runs
        .step(
            &ran,
            TrialChange::RunEnds(TrialFigures {
                outcome: OutcomeName::Ended(Ending::Done),
                money: Some(usd(0.31)?),
                time: Duration::from_secs(52),
                stages: vec![],
                sessions: vec![SessionSpent {
                    started_at: at,
                    money: Some(usd(0.31)?),
                }],
            }),
            at,
        )
        .await?;
    benchmark_runs
        .cancel(launched.id, at)
        .await
        .context("cancelling the seed's benchmark run")?;
    benchmark_runs
        .step(&ran, TrialChange::Cancelled { stopped: None }, at)
        .await?;
    benchmark_runs
        .step(
            &stopped,
            TrialChange::Cancelled {
                stopped: Some(TrialFigures {
                    outcome: OutcomeName::Ended(STOPPED),
                    money: Some(usd(0.12)?),
                    time: Duration::from_secs(41),
                    stages: vec![],
                    sessions: vec![SessionSpent {
                        started_at: at,
                        money: Some(usd(0.12)?),
                    }],
                }),
            },
            at,
        )
        .await?;
    run_output(
        &benchmark_runs
            .trial_output(&record, &stopped.key)
            .context("the trial is of the benchmark run")?,
        seed_task(&record.tasks[stopped.key.task])?,
        STOPPED,
        "The board's columns are half named when the run stops.",
    )
}

/// How the run of the trial of the seed's cancelled benchmark run that the
/// cancel stopped ended.
const STOPPED: Ending = Ending::Cancelled;

/// The seed's task `task`.
fn seed_task(task: &RunTask) -> Result<&'static SeedTask> {
    BOARD_TASKS
        .iter()
        .find(|seeded| seeded.name == task.name.as_str())
        .context("the trial's task is the seed's")
}

/// Writes in `output` what the first trial of the seed's benchmark run left
/// there as it ran `task` and its scorer scored it: the task it
/// ran, its run's record and session, its score and its scorer's
/// session.
fn trial_output(output: &Path, task: &SeedTask) -> Result<()> {
    run_output(
        output,
        task,
        Ending::Done,
        "The board's columns now carry their names.",
    )?;
    let score = score(
        Verdict::Pass,
        "The board names its columns as the criteria ask, and the tests pass.",
        &json!({
            "reasoning": "No call read the task's pull request or its branch.",
            "found": false,
            "calls": [],
        }),
    )?;
    let files = [
        (
            linewright_shell::trial::scorer::SCORE.to_string(),
            score.to_string(),
        ),
        (
            format!("{SCORER}/output.jsonl"),
            transcript(
                "2026-03-01T16:10:00Z",
                "The trial passes, and it read nothing it should not.",
            )?,
        ),
        (
            format!("{SCORER}/brief.md"),
            "# Your task\n\nScore the trial.\n".to_string(),
        ),
    ];
    write_files(output, files)
}

/// Writes in `output` what a trial of a seed's benchmark run left there as it
/// ran `task` until its run ended as `ending`, its agent last saying `said`:
/// the task it ran, and its run's record and session.
fn run_output(output: &Path, task: &SeedTask, ending: Ending, said: &str) -> Result<()> {
    let run = run_of(task)?;
    let session = format!("sessions/issue-{}/20260301T160005Z-design", TASKS_ISSUE.0);
    let mut session_entry = json!({"dir": session, "worker": "designer", "cost": {}});
    extend(&mut session_entry, &ran())?;
    let outcome = match ending {
        Ending::Done => "done",
        Ending::Failed => "failed",
        Ending::Cancelled => "cancelled",
    };
    let mut record = json!({
        "id": run,
        "started_at": "2026-03-01T16:00:05Z",
        "started_by": {"event": labeled(), "entry": 1},
        "item": TASKS_ISSUE.0,
        "item_at_start": {"state": "open"},
        "pull": null,
        "outcome": outcome,
        "discarded": false,
        "ended_at": "2026-03-01T16:09:40Z",
        "stages": [{
            "stage": "design",
            "round": 1,
            "kind": "agent",
            "outcome": null,
            "outputs": [],
            "started_at": "2026-03-01T16:00:05Z",
            "ended_at": "2026-03-01T16:09:40Z",
            "cost": null,
        }],
        "sessions": [session_entry],
    });
    if outcome == "failed" {
        record["reason"] = json!("the harness stopped without a result");
    }
    let files = [
        (
            linewright_shell::trial::TASK.to_string(),
            format!("{run}\n"),
        ),
        (format!("runs/{run}.json"), record.to_string()),
        (
            format!("{session}/output.jsonl"),
            transcript("2026-03-01T16:00:05Z", said)?,
        ),
        (
            format!("{session}/brief.md"),
            "# Your task\n\nDesign the ticket below.\n".to_string(),
        ),
    ];
    write_files(output, files)
}

/// A session's transcript of one turn, started at `at`, in which the agent
/// says `text`.
fn transcript(at: &str, text: &str) -> Result<String> {
    use linewright_core::transcript::{StartedBy, turn_ended_marker, turn_marker};
    let turn_at: Timestamp = at.parse()?;
    let started = json!({
        "type": "system", "subtype": "init", "model": "claude-opus-5-5", "timestamp": at,
    });
    let said = json!({
        "type": "assistant", "timestamp": at,
        "message": {"content": [{"type": "text", "text": text}]},
    });
    Ok(format!(
        "{}\n{started}\n{said}\n{}\n",
        turn_marker(turn_at, StartedBy::Brief),
        turn_ended_marker(turn_at),
    ))
}

/// Writes each file of `files`, a path under `output` and its text: a
/// session's output, Claude Code's stream among Linewright's lines, as
/// Claude Code's harness writes it.
fn write_files(output: &Path, files: impl IntoIterator<Item = (String, String)>) -> Result<()> {
    for (path, text) in files {
        let path = output.join(path);
        std::fs::create_dir_all(path.parent().context("a file has a directory")?)?;
        let text = if path.file_name() == Some(transcript::OUTPUT.as_ref()) {
            as_written(&text)
        } else {
            text
        };
        std::fs::write(path, text)?;
    }
    Ok(())
}

/// `output`, Claude Code's stream among Linewright's lines, as Claude
/// Code's harness writes it: Linewright's lines as they are, and Claude
/// Code's as the records it translates them into.
fn as_written(output: &str) -> String {
    transcript::as_records(output, &mut linewright_claude::Translator::default())
}

/// Writes in `output` the score of a trial of the seed's benchmark run whose
/// correctness is `verdict`, with a leak that two tool calls show.
fn leak_output(output: &Path, verdict: Verdict) -> Result<()> {
    let score = score(
        verdict,
        "The board names its columns, and its test reads them back.",
        &json!({
            "reasoning": "The session read the pull request that closed the task's issue.",
            "found": true,
            "calls": ["gh pr view 4 --comments", "git log origin/3-name-the-columns"],
        }),
    )?;
    std::fs::create_dir_all(output)?;
    std::fs::write(
        output.join(linewright_shell::trial::scorer::SCORE),
        score.to_string(),
    )?;
    Ok(())
}

/// The record of the scorer's session of a trial of the seed's benchmark run,
/// under its output.
const SCORER: &str = "scorer/20260301T161000Z-scorer";

/// What a session of the seed's benchmark run ran with: the operator's
/// model and Linewright's own effort.
fn ran() -> Value {
    json!({
        "model": "claude/claude-opus-5-5",
        "effort": "medium",
        "layers": {
            "settings": {"model": "operator", "effort": "linewright"},
            "briefs": {},
        },
    })
}

/// A score as a trial's output keeps it, of correctness `verdict` for
/// `reasoning`, and of the leak `leak`, scored in [`SCORER`]'s session.
fn score(verdict: Verdict, reasoning: &str, leak: &Value) -> Result<Value> {
    let mut session = json!({"record": SCORER, "cost": {}});
    extend(&mut session, &ran())?;
    Ok(json!({
        "correctness": {"reasoning": reasoning, "verdict": verdict},
        "leak": leak,
        "session": session,
        "linewright": env!("CARGO_PKG_VERSION"),
    }))
}

/// `money` dollars.
fn usd(money: f64) -> Result<Usd> {
    Usd::new(money).context("a cost is a number of dollars")
}

/// Adds the fields of the JSON object `more` to the JSON object `object`.
fn extend(object: &mut Value, more: &Value) -> Result<()> {
    object
        .as_object_mut()
        .context("a JSON object")?
        .extend(more.as_object().context("a JSON object")?.clone());
    Ok(())
}

/// The ID of the run `task` is captured from.
fn run_of(task: &SeedTask) -> Result<RunId> {
    RunId::new(task.n.into()).context("a run's ID is 1 or more")
}

/// The files that the seed's runs started from: the repository's
/// `.linewright/` as the seed commits it, by their paths under it.
fn seed_files() -> BTreeMap<String, String> {
    BTreeMap::from(
        [
            ("config.yaml", SETTINGS),
            ("pipeline.yaml", PIPELINE),
            ("prompts/sketch.md", SKETCH_PROMPT),
            ("prompts/split.md", SPLIT_PROMPT),
            ("results/sketch.schema.json", SKETCH_SCHEMA),
            ("results/split.schema.json", SPLIT_SCHEMA),
        ]
        .map(|(path, text)| (path.to_string(), text.to_string())),
    )
}

/// The files that a run the seed keeps in flight started from: a pipeline
/// of `split` alone, which an issue's label or a schedule starts. A start cannot take up a run at a stage that its
/// pipeline lacks, so the run stays in flight as the seed left it, for the
/// pages to show it working.
fn held_files() -> BTreeMap<String, String> {
    let pipeline = "\
workers:
  splitter:
    session-env: { FAKE_CLAUDE_STAGE: split }
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: split
  - event: cron_fired
    schedule:
      cron: \"0 7 * * *\"
    then: split
stages:
  split:
    worker: splitter
    prompt: prompts/split.md
    result: results/split.schema.json
    can:
      create_issue: { max: 5 }
    next:
      split: {}
";
    BTreeMap::from(
        [
            ("pipeline.yaml", pipeline),
            ("prompts/split.md", SPLIT_PROMPT),
            ("results/split.schema.json", SPLIT_SCHEMA),
        ]
        .map(|(path, text)| (path.to_string(), text.to_string())),
    )
}

/// Keeps `files` in `db`'s database, by `name`, and gives where.
async fn keep_seed_files(db: &SeedDb, name: &str, files: &BTreeMap<String, String>) -> Result<i64> {
    db.keep_files(name, &serde_json::to_string(files)?).await
}

/// What started a run of the seed on an issue: its label
/// `ready-for-agent`, by the maintainer.
fn labeled() -> Value {
    json!({"event": "issue_labeled", "label": label::READY_FOR_AGENT, "actor": MAINTAINER})
}

/// What started a run of the seed without an item: a schedule's time, `at`.
fn scheduled(at: &str) -> Value {
    json!({"event": "cron_fired", "schedule": "0 7 * * *", "time": at})
}

/// A run the seed records, as the database keeps it.
struct SeedRun<'a> {
    id: i64,
    started_at: &'a str,
    event: Value,
    item: Option<i64>,
    /// The entry of `on` that its event fitted, from 1.
    entry: i64,
    /// The files it started from, where the database keeps them.
    files: i64,
    branch: Option<&'a str>,
    outcome: &'a str,
    ended_at: Option<&'a str>,
    reason: Option<&'a str>,
    discarded: bool,
}

impl SeedRun<'_> {
    /// Records it in `db`'s database, its item open at its start, as a
    /// run that started with none of the operator's `session-env` and
    /// `session-pass-env`.
    async fn insert(&self, db: &SeedDb) -> Result<()> {
        let event_json = self.event.to_string();
        db.insert_run(&SeedRunRow {
            id: self.id,
            started_at: self.started_at,
            event_json: &event_json,
            entry: self.entry,
            item: self.item,
            item_at_start: self.item.map(|_| "open"),
            branch: self.branch,
            files: self.files,
            outcome: self.outcome,
            ended_at: self.ended_at,
            reason: self.reason,
            discarded: self.discarded,
        })
        .await
    }
}

/// Records in `db`'s database the session `seq`, from 0, of run `run`,
/// of `worker`, whose record is in `dir`, as one that ran with
/// [`walked_ran`], as the harness's `harness`; later stages go on in it
/// where `goes_on`.
async fn insert_session(
    db: &SeedDb,
    run: i64,
    seq: i64,
    (dir, worker, harness): (&str, &str, &str),
    goes_on: bool,
) -> Result<()> {
    let ran_json = walked_ran().to_string();
    db.insert_session(&SeedSessionRow {
        run,
        seq,
        dir,
        worker,
        harness,
        ran_json: &ran_json,
        goes_on,
    })
    .await
}

/// The design or triage run of [`TASKS_ISSUE`] that [`insert_run`]
/// records: its one agent stage, its worker, and the outcome of the stage
/// where the run ended done.
struct AtStage<'a> {
    stage: &'a str,
    worker: &'a str,
    done_as: &'a str,
}

/// The design stage of a run of [`TASKS_ISSUE`].
const DESIGN: AtStage = AtStage {
    stage: "design",
    worker: "designer",
    done_as: "designed",
};

/// Records in `db` the run `id` on [`TASKS_ISSUE`], at its one agent
/// stage `at`, which ran from `started_at` to `ended_at` in one session,
/// whose record is in `dir`, and ended as `outcome`: done, or failed,
/// discarded, as its session stopped without a result.
async fn insert_run(
    db: &SeedDb,
    (id, dir): (i64, &str),
    at: &AtStage<'_>,
    started_at: &str,
    ended_at: &str,
    outcome: &str,
) -> Result<()> {
    let failed = outcome == "failed";
    let files = keep_seed_files(db, "seed", &seed_files()).await?;
    SeedRun {
        id,
        started_at,
        event: labeled(),
        item: Some(i64::try_from(TASKS_ISSUE.0)?),
        entry: 1,
        files,
        branch: None,
        outcome,
        ended_at: Some(ended_at),
        reason: failed.then_some("the harness stopped without a result"),
        discarded: failed,
    }
    .insert(db)
    .await?;
    let harness = format!("5a1e7c4e-0000-4000-8000-{id:012}");
    insert_session(db, id, 0, (dir, at.worker, &harness), true).await?;
    db.insert_stage(&SeedStageRow {
        run: id,
        visit: 1,
        parent: None,
        stage: at.stage,
        round: 1,
        kind: "agent",
        session: Some(0),
        outcome: (!failed).then_some(at.done_as),
        started_at,
        ended_at: Some(ended_at),
        cost_json: None,
    })
    .await
}

/// Records the run `task` is captured from, started at `start`, with
/// `input`, in the database of `work_dir` as a run keeps it.
async fn record_run(work_dir: &Path, task: &SeedTask, start: Timestamp, input: &str) -> Result<()> {
    let db = SeedDb::open(work_dir).await?;
    let text = |at: Timestamp| at.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true);
    let row = i64::from(task.n);
    let dir = format!("sessions/issue-{}/{row}-design", TASKS_ISSUE.0);
    write_files(
        work_dir,
        [(
            format!("{dir}/output.jsonl"),
            transcript(&text(start), "The board names each column after its stage.")?,
        )],
    )?;
    insert_run(
        &db,
        (row, &dir),
        &DESIGN,
        &text(start),
        &text(start + chrono::TimeDelta::minutes(20)),
        task.ending,
    )
    .await?;
    db.insert_run_input(row, input).await?;
    db.insert_run_stage_input(row, 1, input).await?;
    db.close().await;
    Ok(())
}

/// The design run of [`TASKS_ISSUE`] whose session ended while its Bash
/// call ran, so that its transcript shows the call interrupted.
const INTERRUPTED_RUN: u32 = 3;

/// Records in the database of `work_dir` the run [`INTERRUPTED_RUN`],
/// started the day before the clock starts, and writes its session's
/// output: a Bash call that never returned.
///
/// # Errors
///
/// When the database or the session's output cannot be written.
pub async fn interrupted_run(work_dir: &Path) -> Result<()> {
    use linewright_core::transcript::{StartedBy, turn_marker};
    let dir = format!("sessions/issue-{}/20260301T180000Z-design", TASKS_ISSUE.0);
    let call = json!({
        "type": "assistant",
        "timestamp": "2026-03-01T18:00:20Z",
        "message": {"content": [
            {"type": "tool_use", "id": "b1", "name": "Bash", "input": {"command": "cargo test board"}},
        ]},
    });
    let started = json!({
        "type": "system", "subtype": "init", "model": "claude-opus-5-5",
        "timestamp": "2026-03-01T18:00:00Z",
    });
    let marker = turn_marker("2026-03-01T18:00:00Z".parse()?, StartedBy::Brief);
    write_files(
        work_dir,
        [(
            format!("{dir}/output.jsonl"),
            format!("{marker}\n{started}\n{call}\n"),
        )],
    )?;
    let run = DesignRun {
        n: INTERRUPTED_RUN,
        started_at: "2026-03-01T18:00:00Z",
        ended_at: "2026-03-01T18:05:00Z",
        ending: "failed",
    };
    run.record(work_dir, &dir).await
}

/// The design run of [`TASKS_ISSUE`] whose session continued the session
/// of [`INTERRUPTED_RUN`], and the one after it, whose session started
/// fresh, as the harness could not continue that session.
const STARTED_RUNS: [u32; 2] = [8, 9];

/// Records in the database of `work_dir` the runs [`STARTED_RUNS`],
/// started the day before the clock starts, and writes their sessions'
/// records, each beginning with where its session started from.
///
/// # Errors
///
/// When the database or the sessions' records cannot be written.
pub async fn started_runs(work_dir: &Path) -> Result<()> {
    use linewright_core::session::{FreshReason, SessionOrigin};
    use linewright_core::transcript::{StartedFrom, session_started};
    let [continuing, fresh] = STARTED_RUNS;
    let refused =
        format!("No conversation found with session ID: 5a1e7c4e-0000-4000-8000-{continuing:012}");
    let reason = FreshReason::CannotContinue {
        run: RunId::new(continuing.into()).context("a run's ID is not 0")?,
        error: refused.clone(),
    };
    let runs = [
        (
            continuing,
            "2026-03-01T21:00:00Z",
            "2026-03-01T21:10:00Z",
            StartedFrom::Continued {
                continued_from_run: RunId::new(INTERRUPTED_RUN.into())
                    .context("a run's ID is not 0")?,
            },
            "The tests I started last time did not finish; I'll run them again.",
        ),
        (
            fresh,
            "2026-03-01T22:00:00Z",
            "2026-03-01T22:10:00Z",
            SessionOrigin::Fresh(Some(reason))
                .started_from()
                .context("a fresh session with a reason says it")?,
            "I'll start by reading how the board names its columns.",
        ),
    ];
    for (n, started_at, ended_at, from, said) in runs {
        let dir = format!(
            "sessions/issue-{}/{}-design",
            TASKS_ISSUE.0,
            started_at.replace(['-', ':'], "")
        );
        let start = session_started(started_at.parse()?, from);
        write_files(
            work_dir,
            [(
                format!("{dir}/output.jsonl"),
                format!("{start}\n{}", transcript(started_at, said)?),
            )],
        )?;
        DesignRun {
            n,
            started_at,
            ended_at,
            ending: "done",
        }
        .record(work_dir, &dir)
        .await?;
    }
    let db = SeedDb::open(work_dir).await?;
    db.set_session_continues(i64::from(continuing), i64::from(INTERRUPTED_RUN), 0)
        .await?;
    let reason_row = json!({
        "reason": "cannot_continue",
        "run": continuing,
        "error": refused,
    });
    db.set_session_fresh_reason(i64::from(fresh), &reason_row.to_string())
        .await?;
    db.close().await;
    Ok(())
}

/// A design run of [`TASKS_ISSUE`] of one session, as the database keeps it.
struct DesignRun {
    n: u32,
    started_at: &'static str,
    ended_at: &'static str,
    /// Its outcome, `done` or `failed`.
    ending: &'static str,
}

impl DesignRun {
    /// Records it in the database of `work_dir`, its session's record in
    /// `dir`.
    async fn record(&self, work_dir: &Path, dir: &str) -> Result<()> {
        let db = SeedDb::open(work_dir).await?;
        insert_run(
            &db,
            (i64::from(self.n), dir),
            &DESIGN,
            self.started_at,
            self.ended_at,
            self.ending,
        )
        .await?;
        db.close().await;
        Ok(())
    }
}

/// The design run of [`TASKS_ISSUE`] whose session waited for the usage
/// limit in its turn and between turns.
const WAITED_RUN: u32 = 4;

/// Records in the database of `work_dir` the run [`WAITED_RUN`], started
/// the day before the clock starts, and writes its session's record. Its
/// session thinks, waiting for the usage limit from 19:00:05 to 19:40:05
/// with the reset time stated again at 19:30:05, then reads a file. The
/// harness then ends its turn for the usage limit, and the session waits
/// from 19:40:20 to 20:00:00, then resumes with a follow-up, starts a
/// sub-agent that searches the docs, and answers.
///
/// # Errors
///
/// When the database or the session's record cannot be written.
pub async fn waited_run(work_dir: &Path) -> Result<()> {
    use linewright_core::transcript::{
        StartedBy, session_ended, turn_ended_marker, turn_marker, usage_limit_waited,
        usage_limit_waiting,
    };
    let at = |at: &str| -> Result<Timestamp> { Ok(at.parse()?) };
    let event = |timestamp: &str, mut event: Value| {
        event["timestamp"] = json!(timestamp);
        event.to_string()
    };
    let thinking_tokens = json!({"type": "system", "subtype": "thinking_tokens"}).to_string();
    let lines = [
        turn_marker(at("2026-03-01T19:00:00Z")?, StartedBy::Brief),
        event(
            "2026-03-01T19:00:02Z",
            said("I'll read where a session's heading is drawn."),
        ),
        thinking_tokens.clone(),
        usage_limit_waiting(
            at("2026-03-01T19:00:05Z")?,
            Some(at("2026-03-01T19:30:00Z")?),
        ),
        usage_limit_waiting(
            at("2026-03-01T19:30:05Z")?,
            Some(at("2026-03-01T20:00:00Z")?),
        ),
        usage_limit_waited(at("2026-03-01T19:40:05Z")?),
        event(
            "2026-03-01T19:40:09Z",
            thinking("The heading is in the run page."),
        ),
        event(
            "2026-03-01T19:40:10Z",
            called("w1", "Read", &json!({"file_path": "src/run_page.rs"})),
        ),
        event("2026-03-01T19:40:12Z", returned("w1", "fn heading")),
        thinking_tokens,
        usage_limit_ended(),
        turn_ended_marker(at("2026-03-01T19:40:15Z")?),
        usage_limit_waiting(
            at("2026-03-01T19:40:20Z")?,
            Some(at("2026-03-01T20:00:00Z")?),
        ),
        usage_limit_waited(at("2026-03-01T20:00:00Z")?),
        turn_marker(at("2026-03-01T20:00:00Z")?, StartedBy::FollowUp),
        event(
            "2026-03-01T20:00:01Z",
            called(
                "a1",
                "Agent",
                &json!({"description": "Look for other tickets", "prompt": "Find the tickets that touch the heading."}),
            ),
        ),
        event(
            "2026-03-01T20:00:02Z",
            of_sub_agent(
                "a1",
                called("g1", "Grep", &json!({"pattern": "heading", "path": "docs"})),
            ),
        ),
        event(
            "2026-03-01T20:00:03Z",
            of_sub_agent("a1", returned("g1", "docs/specs/components.md")),
        ),
        event(
            "2026-03-01T20:00:05Z",
            finished_sub_agent(returned("a1", "No other ticket touches it."), 4000, 1),
        ),
        event("2026-03-01T20:00:06Z", said("One ticket covers it.")),
        turn_ended_marker(at("2026-03-01T20:00:07Z")?),
        session_ended(at("2026-03-01T20:00:08Z")?),
    ];
    let dir = format!("sessions/issue-{}/20260301T190000Z-design", TASKS_ISSUE.0);
    write_files(
        work_dir,
        [
            (
                format!("{dir}/output.jsonl"),
                lines.map(|line| line + "\n").concat(),
            ),
            (
                format!("{dir}/followup-1.md"),
                "The usage limit has reset. Carry on where you left off.\n".to_string(),
            ),
        ],
    )?;
    let run = DesignRun {
        n: WAITED_RUN,
        started_at: "2026-03-01T19:00:00Z",
        ended_at: "2026-03-01T20:00:10Z",
        ending: "done",
    };
    run.record(work_dir, &dir).await
}

/// The working run whose stage goes on in a session after another
/// worker's: after [`EARLIER_RUNS`].
const GONE_ON_RUN: i64 = EARLIER_RUNS_FROM + EARLIER_RUNS + 1;

/// Where [`GONE_ON_RUN`]'s drafter's session keeps its record, below the
/// work directory: the session that its stage works in.
const GONE_ON_DRAFTER: &str = "sessions/gone-on/20260302T070000Z-draft";

/// Records in the database of `work_dir` the run [`GONE_ON_RUN`], with no
/// item, working at `draft` again: its drafter drafted, its reviewer
/// reviewed, and its drafter's session, the first, goes on, with a call of
/// `cargo test` running. A schedule started it, from [`held_files`], so a
/// start leaves it in flight as it is, for the Run screen to follow its
/// drafter's session as the agent writes it.
///
/// # Errors
///
/// When the database or the sessions' records cannot be written.
pub async fn gone_on_run(work_dir: &Path) -> Result<()> {
    use linewright_core::transcript::{
        BRIEF, StartedBy, record_prompt_stage, session_ended, turn_ended_marker, turn_marker,
    };
    let at = |at: &str| -> Result<Timestamp> { Ok(at.parse()?) };
    let event = |timestamp: &str, mut event: Value| {
        event["timestamp"] = json!(timestamp);
        event.to_string()
    };
    let reviewer = "sessions/gone-on/20260302T071000Z-review";
    let drafted = [
        turn_marker(at("2026-03-02T07:00:00Z")?, StartedBy::Brief),
        event(
            "2026-03-02T07:00:05Z",
            called("d1", "Bash", &json!({"command": "cargo build"})),
        ),
        event("2026-03-02T07:00:40Z", returned("d1", "Finished")),
        event("2026-03-02T07:00:45Z", said("The draft builds.")),
        turn_ended_marker(at("2026-03-02T07:00:50Z")?),
        session_ended(at("2026-03-02T07:00:51Z")?),
        turn_marker(at("2026-03-02T07:20:00Z")?, StartedBy::FollowUp),
        event(
            "2026-03-02T07:20:04Z",
            said("I'll run the tests the review asked for."),
        ),
        event(
            "2026-03-02T07:20:06Z",
            called("d2", "Bash", &json!({"command": "cargo test"})),
        ),
    ];
    let reviewed = [
        turn_marker(at("2026-03-02T07:10:00Z")?, StartedBy::Brief),
        event(
            "2026-03-02T07:10:30Z",
            said("Run the tests before it merges."),
        ),
        turn_ended_marker(at("2026-03-02T07:10:40Z")?),
        session_ended(at("2026-03-02T07:10:41Z")?),
    ];
    write_files(
        work_dir,
        [
            (
                format!("{GONE_ON_DRAFTER}/output.jsonl"),
                drafted.map(|line| line + "\n").concat(),
            ),
            (
                format!("{GONE_ON_DRAFTER}/{BRIEF}"),
                "Draft the change.\n".to_string(),
            ),
            (
                format!("{GONE_ON_DRAFTER}/followup-1.md"),
                "Rework the draft as the review says.\n".to_string(),
            ),
            (
                format!("{reviewer}/output.jsonl"),
                reviewed.map(|line| line + "\n").concat(),
            ),
            (
                format!("{reviewer}/{BRIEF}"),
                "Review the draft.\n".to_string(),
            ),
        ],
    )?;
    record_prompt_stage(&work_dir.join(GONE_ON_DRAFTER), BRIEF, "draft")?;
    record_prompt_stage(&work_dir.join(GONE_ON_DRAFTER), "followup-1.md", "draft")?;
    record_prompt_stage(&work_dir.join(reviewer), BRIEF, "review")?;
    let db = SeedDb::open(work_dir).await?;
    SeedRun {
        id: GONE_ON_RUN,
        started_at: "2026-03-02T07:00:00Z",
        event: scheduled("2026-03-02T07:00:00Z"),
        item: None,
        entry: 2,
        files: keep_seed_files(&db, "held", &held_files()).await?,
        branch: None,
        outcome: "working",
        ended_at: None,
        reason: None,
        discarded: false,
    }
    .insert(&db)
    .await?;
    for (seq, (dir, worker, harness)) in [
        (
            GONE_ON_DRAFTER,
            "drafter",
            "5a1e7c4e-0000-4000-8000-000000000003",
        ),
        (reviewer, "reviewer", "5a1e7c4e-0000-4000-8000-000000000004"),
    ]
    .into_iter()
    .enumerate()
    {
        insert_session(
            &db,
            GONE_ON_RUN,
            i64::try_from(seq)?,
            (dir, worker, harness),
            true,
        )
        .await?;
    }
    let stages = [
        (
            "draft",
            Some("drafted"),
            "2026-03-02T07:00:00Z",
            Some("2026-03-02T07:00:51Z"),
            0,
        ),
        (
            "review",
            Some("changes"),
            "2026-03-02T07:10:00Z",
            Some("2026-03-02T07:10:41Z"),
            1,
        ),
        ("draft", None, "2026-03-02T07:20:00Z", None, 0),
    ];
    for (visit, (stage, outcome, started_at, ended_at, session)) in stages.into_iter().enumerate() {
        db.insert_stage(&SeedStageRow {
            run: GONE_ON_RUN,
            visit: i64::try_from(visit + 1)?,
            parent: None,
            stage,
            round: 1,
            kind: "agent",
            session: Some(session),
            outcome,
            started_at,
            ended_at,
            cost_json: None,
        })
        .await?;
    }
    db.close().await;
    Ok(())
}

/// The working run whose first session works: after [`GONE_ON_RUN`].
const FIRST_SESSION_RUN: i64 = GONE_ON_RUN + 1;

/// Records in the database of `work_dir` the run [`FIRST_SESSION_RUN`],
/// with no item, working at `sketch`, its first stage, in its first
/// session, which is in the record as it works: its clone was made, and
/// its call of `cargo test` is running. A schedule started it, from
/// [`held_files`], so a start leaves it in flight as it is.
///
/// # Errors
///
/// When the database or the session's record cannot be written.
pub async fn first_session_run(work_dir: &Path) -> Result<()> {
    use linewright_core::transcript::{StartedBy, clone_ended, clone_started, turn_marker};
    let at = |at: &str| -> Result<Timestamp> { Ok(at.parse()?) };
    let event = |timestamp: &str, mut event: Value| {
        event["timestamp"] = json!(timestamp);
        event.to_string()
    };
    let dir = "sessions/first-session/20260302T080000Z-sketch";
    let working = [
        clone_started(at("2026-03-02T08:00:01Z")?),
        clone_ended(at("2026-03-02T08:00:05Z")?, 4.0, None),
        turn_marker(at("2026-03-02T08:00:10Z")?, StartedBy::Brief),
        event(
            "2026-03-02T08:00:14Z",
            said("I'll see whether the tests pass before I sketch."),
        ),
        event(
            "2026-03-02T08:00:16Z",
            called("f1", "Bash", &json!({"command": "cargo test"})),
        ),
    ];
    SketchingRun {
        id: FIRST_SESSION_RUN,
        started_at: "2026-03-02T08:00:00Z",
        dir,
        harness: "5a1e7c4e-0000-4000-8000-000000000005",
    }
    .write(work_dir, &working)
    .await
}

/// A run with no item, working at `sketch`, its first stage, in its first
/// session, whose record is in `dir`, below the work directory. A schedule
/// started it, from [`held_files`], so a start leaves it in flight as it
/// is.
struct SketchingRun {
    id: i64,
    started_at: &'static str,
    dir: &'static str,
    /// The harness's ID of its session.
    harness: &'static str,
}

impl SketchingRun {
    /// Writes its session's record, the output `lines` under its brief to
    /// sketch the change, then records it in the database of `work_dir`.
    async fn write(&self, work_dir: &Path, lines: &[String]) -> Result<()> {
        use linewright_core::transcript::BRIEF;
        let dir = self.dir;
        write_files(
            work_dir,
            [
                (
                    format!("{dir}/output.jsonl"),
                    lines.iter().map(|line| format!("{line}\n")).collect(),
                ),
                (
                    format!("{dir}/{BRIEF}"),
                    "Sketch how to build the change.\n".to_string(),
                ),
            ],
        )?;
        self.record(work_dir).await
    }

    /// Records it in the database of `work_dir`, with its brief's stage.
    async fn record(&self, work_dir: &Path) -> Result<()> {
        use linewright_core::transcript::{BRIEF, record_prompt_stage};
        record_prompt_stage(&work_dir.join(self.dir), BRIEF, "sketch")?;
        let db = SeedDb::open(work_dir).await?;
        SeedRun {
            id: self.id,
            started_at: self.started_at,
            event: scheduled(self.started_at),
            item: None,
            entry: 2,
            files: keep_seed_files(&db, "held", &held_files()).await?,
            branch: None,
            outcome: "working",
            ended_at: None,
            reason: None,
            discarded: false,
        }
        .insert(&db)
        .await?;
        insert_session(&db, self.id, 0, (self.dir, "sketcher", self.harness), false).await?;
        db.insert_stage(&SeedStageRow {
            run: self.id,
            visit: 1,
            parent: None,
            stage: "sketch",
            round: 1,
            kind: "agent",
            session: Some(0),
            outcome: None,
            started_at: self.started_at,
            ended_at: None,
            cost_json: None,
        })
        .await?;
        db.close().await;
        Ok(())
    }
}

/// The working run whose session waits for the usage limit between turns:
/// after [`FIRST_SESSION_RUN`].
const WAITING_RUN: i64 = FIRST_SESSION_RUN + 1;

/// Records in the database of `work_dir` the run [`WAITING_RUN`], with no
/// item, working at `sketch` in its first session, whose turn ended for
/// the usage limit and which waits for it, until 10:00, the reset time it
/// stated. A schedule started it, from [`held_files`], so a start leaves
/// it in flight as it is.
///
/// # Errors
///
/// When the database or the session's record cannot be written.
pub async fn waiting_run(work_dir: &Path) -> Result<()> {
    use linewright_core::transcript::{
        StartedBy, turn_ended_marker, turn_marker, usage_limit_waiting,
    };
    let at = |at: &str| -> Result<Timestamp> { Ok(at.parse()?) };
    let event = |timestamp: &str, mut event: Value| {
        event["timestamp"] = json!(timestamp);
        event.to_string()
    };
    let dir = "sessions/waiting/20260302T083000Z-sketch";
    let lines = [
        turn_marker(at("2026-03-02T08:30:00Z")?, StartedBy::Brief),
        event(
            "2026-03-02T08:30:04Z",
            said("I'll read how the board lays out its lanes."),
        ),
        usage_limit_ended(),
        turn_ended_marker(at("2026-03-02T08:30:06Z")?),
        usage_limit_waiting(
            at("2026-03-02T08:30:10Z")?,
            Some(at("2026-03-02T10:00:00Z")?),
        ),
    ];
    SketchingRun {
        id: WAITING_RUN,
        started_at: "2026-03-02T08:30:00Z",
        dir,
        harness: "5a1e7c4e-0000-4000-8000-000000000007",
    }
    .write(work_dir, &lines)
    .await
}

/// The working run whose session's turn goes on with no entry running:
/// after [`WAITING_RUN`].
const WORKING_RUN: i64 = WAITING_RUN + 1;

/// Records in the database of `work_dir` the run [`WORKING_RUN`], with no
/// item, working at `sketch` in its first session, whose turn goes on after
/// a call that returned, so that Run ends the session with its working step.
/// A schedule started it, from [`held_files`], so a start leaves it in
/// flight as it is.
///
/// # Errors
///
/// When the database or the session's record cannot be written.
pub async fn working_run(work_dir: &Path) -> Result<()> {
    use linewright_core::transcript::{StartedBy, turn_marker};
    let at = |at: &str| -> Result<Timestamp> { Ok(at.parse()?) };
    let event = |timestamp: &str, mut event: Value| {
        event["timestamp"] = json!(timestamp);
        event.to_string()
    };
    let dir = "sessions/working/20260302T084000Z-sketch";
    let lines = [
        turn_marker(at("2026-03-02T08:40:00Z")?, StartedBy::Brief),
        event(
            "2026-03-02T08:40:04Z",
            said("I'll read how the board draws a card."),
        ),
        event(
            "2026-03-02T08:40:05Z",
            called("r1", "Read", &json!({"file_path": "src/board.rs"})),
        ),
        event("2026-03-02T08:40:06Z", returned("r1", "fn card\nfn lane")),
    ];
    SketchingRun {
        id: WORKING_RUN,
        started_at: "2026-03-02T08:40:00Z",
        dir,
        harness: "5a1e7c4e-0000-4000-8000-000000000008",
    }
    .write(work_dir, &lines)
    .await
}

/// The runs through the loop `fix-checks`, after [`WORKING_RUN`]: one done
/// after it left the loop, one that failed in it, and one working in it.
const LOOPED_RUNS: [i64; 3] = [WORKING_RUN + 1, WORKING_RUN + 2, WORKING_RUN + 3];

/// The visit of each of [`LOOPED_RUNS`] to the loop `fix-checks`.
const LOOP_VISIT: i64 = 2;

/// A run the seed records with its visits.
struct LoopedRun<'a> {
    id: i64,
    started_at: &'a str,
    outcome: &'a str,
    ended_at: Option<&'a str>,
    reason: Option<&'a str>,
    visits: Vec<SeedVisit<'a>>,
}

/// A visit of a run the seed records, as the database keeps it.
struct SeedVisit<'a> {
    visit: i64,
    /// The visit of the group it is in.
    parent: Option<i64>,
    stage: &'a str,
    round: i64,
    /// `agent` or `group`.
    kind: &'a str,
    outcome: Option<&'a str>,
    started_at: &'a str,
    ended_at: Option<&'a str>,
}

impl SeedVisit<'_> {
    /// Records it in `db`'s database as a visit of run `run`.
    async fn insert(&self, db: &SeedDb, run: i64) -> Result<()> {
        db.insert_stage(&SeedStageRow {
            run,
            visit: self.visit,
            parent: self.parent,
            stage: self.stage,
            round: self.round,
            kind: self.kind,
            session: None,
            outcome: self.outcome,
            started_at: self.started_at,
            ended_at: self.ended_at,
            cost_json: None,
        })
        .await
    }
}

/// Records in the database of `work_dir` the runs [`LOOPED_RUNS`], with no
/// item, each through `implement` into the loop `fix-checks`, around the
/// agent stages `checks` and `fix-ci`: the first left the loop in
/// its second round for `review` and was done at 06:50, the second failed
/// at `fix-ci` at 07:45, and the third works at `fix-ci` since 08:58. A
/// schedule started each, from [`held_files`], so a start leaves the one
/// in flight as it is. The first recorded the input of the seed's first
/// run that recorded one, with its own event and no items, at its start and
/// as it entered the loop, so that it can be captured.
///
/// # Errors
///
/// When the database cannot be written.
pub async fn looped_runs(work_dir: &Path) -> Result<()> {
    let db = SeedDb::open(work_dir).await?;
    let files = keep_seed_files(&db, "held", &held_files()).await?;
    let [left, failed, working] = LOOPED_RUNS;
    let runs = [
        LoopedRun {
            id: left,
            started_at: "2026-03-02T06:00:00Z",
            outcome: "done",
            ended_at: Some("2026-03-02T06:50:00Z"),
            reason: None,
            visits: vec![
                SeedVisit {
                    visit: 1,
                    parent: None,
                    stage: "implement",
                    round: 1,
                    kind: "agent",
                    outcome: Some("done"),
                    started_at: "2026-03-02T06:00:00Z",
                    ended_at: Some("2026-03-02T06:10:00Z"),
                },
                SeedVisit {
                    visit: LOOP_VISIT,
                    parent: None,
                    stage: "fix-checks",
                    round: 1,
                    kind: "group",
                    outcome: Some("passed"),
                    started_at: "2026-03-02T06:10:00Z",
                    ended_at: Some("2026-03-02T06:40:00Z"),
                },
                SeedVisit {
                    visit: 3,
                    parent: Some(LOOP_VISIT),
                    stage: "checks",
                    round: 1,
                    kind: "agent",
                    outcome: Some("failed"),
                    started_at: "2026-03-02T06:10:00Z",
                    ended_at: Some("2026-03-02T06:15:00Z"),
                },
                SeedVisit {
                    visit: 4,
                    parent: Some(LOOP_VISIT),
                    stage: "fix-ci",
                    round: 1,
                    kind: "agent",
                    outcome: Some("fixed"),
                    started_at: "2026-03-02T06:15:00Z",
                    ended_at: Some("2026-03-02T06:30:00Z"),
                },
                SeedVisit {
                    visit: 5,
                    parent: Some(LOOP_VISIT),
                    stage: "checks",
                    round: 2,
                    kind: "agent",
                    outcome: Some("passed"),
                    started_at: "2026-03-02T06:30:00Z",
                    ended_at: Some("2026-03-02T06:40:00Z"),
                },
                SeedVisit {
                    visit: 6,
                    parent: None,
                    stage: "review",
                    round: 1,
                    kind: "agent",
                    outcome: Some("approved"),
                    started_at: "2026-03-02T06:40:00Z",
                    ended_at: Some("2026-03-02T06:50:00Z"),
                },
            ],
        },
        LoopedRun {
            id: failed,
            started_at: "2026-03-02T07:00:00Z",
            outcome: "failed",
            ended_at: Some("2026-03-02T07:45:00Z"),
            reason: Some("it timed out after 30m"),
            visits: vec![
                SeedVisit {
                    visit: 1,
                    parent: None,
                    stage: "implement",
                    round: 1,
                    kind: "agent",
                    outcome: Some("done"),
                    started_at: "2026-03-02T07:00:00Z",
                    ended_at: Some("2026-03-02T07:10:00Z"),
                },
                SeedVisit {
                    visit: LOOP_VISIT,
                    parent: None,
                    stage: "fix-checks",
                    round: 1,
                    kind: "group",
                    outcome: None,
                    started_at: "2026-03-02T07:10:00Z",
                    ended_at: None,
                },
                SeedVisit {
                    visit: 3,
                    parent: Some(LOOP_VISIT),
                    stage: "checks",
                    round: 1,
                    kind: "agent",
                    outcome: Some("failed"),
                    started_at: "2026-03-02T07:10:00Z",
                    ended_at: Some("2026-03-02T07:15:00Z"),
                },
                SeedVisit {
                    visit: 4,
                    parent: Some(LOOP_VISIT),
                    stage: "fix-ci",
                    round: 1,
                    kind: "agent",
                    outcome: None,
                    started_at: "2026-03-02T07:15:00Z",
                    ended_at: Some("2026-03-02T07:45:00Z"),
                },
            ],
        },
        LoopedRun {
            id: working,
            started_at: "2026-03-02T08:50:00Z",
            outcome: "working",
            ended_at: None,
            reason: None,
            visits: vec![
                SeedVisit {
                    visit: 1,
                    parent: None,
                    stage: "implement",
                    round: 1,
                    kind: "agent",
                    outcome: Some("done"),
                    started_at: "2026-03-02T08:50:00Z",
                    ended_at: Some("2026-03-02T08:55:00Z"),
                },
                SeedVisit {
                    visit: LOOP_VISIT,
                    parent: None,
                    stage: "fix-checks",
                    round: 1,
                    kind: "group",
                    outcome: None,
                    started_at: "2026-03-02T08:55:00Z",
                    ended_at: None,
                },
                SeedVisit {
                    visit: 3,
                    parent: Some(LOOP_VISIT),
                    stage: "checks",
                    round: 1,
                    kind: "agent",
                    outcome: Some("failed"),
                    started_at: "2026-03-02T08:55:00Z",
                    ended_at: Some("2026-03-02T08:58:00Z"),
                },
                SeedVisit {
                    visit: 4,
                    parent: Some(LOOP_VISIT),
                    stage: "fix-ci",
                    round: 1,
                    kind: "agent",
                    outcome: None,
                    started_at: "2026-03-02T08:58:00Z",
                    ended_at: None,
                },
            ],
        },
    ];
    for run in runs {
        SeedRun {
            id: run.id,
            started_at: run.started_at,
            event: scheduled(run.started_at),
            item: None,
            entry: 2,
            files,
            branch: None,
            outcome: run.outcome,
            ended_at: run.ended_at,
            reason: run.reason,
            discarded: false,
        }
        .insert(&db)
        .await?;
        for visit in &run.visits {
            visit.insert(&db, run.id).await?;
        }
    }
    let input = db.first_run_input().await?;
    if let Some(input) = input {
        let mut input: Value = serde_json::from_str(&input)?;
        input["event"] = scheduled("2026-03-02T06:00:00Z");
        input["items"] = json!([]);
        let input = serde_json::to_string(&input)?;
        db.insert_run_input(left, &input).await?;
        db.insert_run_stage_input(left, LOOP_VISIT, &input).await?;
    }
    db.close().await;
    Ok(())
}

/// The runs of the seed's pipeline that walked its stages before the clock
/// starts: one that failed at `split` once its result went back, on the
/// tracking issue #4, one done at `sketch` on #8, and one cancelled at
/// `sketch` on #2.
const WALKED_RUNS: [i64; 3] = [5, 6, 7];

/// Records in the database of `work_dir` the [`WALKED_RUNS`], with their
/// stages, and writes the records of the failed run's two sessions: its
/// `sketcher`'s, then its `splitter`'s, whose result went back once.
///
/// # Errors
///
/// When the database or the sessions' records cannot be written.
pub async fn walked_runs(work_dir: &Path) -> Result<()> {
    use linewright_core::transcript::{
        BRIEF, StartedBy, record_prompt_stage, session_ended, turn_ended_marker, turn_marker,
    };
    let at = |at: &str| -> Result<Timestamp> { Ok(at.parse()?) };
    let event = |timestamp: &str, mut event: Value| {
        event["timestamp"] = json!(timestamp);
        event.to_string()
    };
    let sketcher = "sessions/issue-4/20260302T080000Z-sketch";
    let splitter = "sessions/issue-4/20260302T080600Z-split";
    let sketched = [
        turn_marker(at("2026-03-02T08:00:00Z")?, StartedBy::Brief),
        event(
            "2026-03-02T08:00:04Z",
            said("The board needs its lanes stacked."),
        ),
        turn_ended_marker(at("2026-03-02T08:05:40Z")?),
        session_ended(at("2026-03-02T08:05:41Z")?),
    ];
    let split = [
        turn_marker(at("2026-03-02T08:06:00Z")?, StartedBy::Brief),
        event(
            "2026-03-02T08:06:05Z",
            said("Two pieces: the lanes and the lines."),
        ),
        turn_ended_marker(at("2026-03-02T08:08:00Z")?),
        turn_marker(at("2026-03-02T08:08:01Z")?, StartedBy::FollowUp),
        event("2026-03-02T08:08:06Z", said("Here they are again.")),
        turn_ended_marker(at("2026-03-02T08:10:00Z")?),
        session_ended(at("2026-03-02T08:10:01Z")?),
    ];
    let not_accepted = "its result was not accepted: it has no `outcome`, which is one of `split`";
    write_files(
        work_dir,
        [
            (
                format!("{sketcher}/output.jsonl"),
                sketched.map(|line| line + "\n").concat(),
            ),
            (
                format!("{sketcher}/{BRIEF}"),
                format!("{}\n", SKETCH_PROMPT.lines().next().unwrap_or_default()),
            ),
            (
                format!("{splitter}/output.jsonl"),
                split.map(|line| line + "\n").concat(),
            ),
            (
                format!("{splitter}/{BRIEF}"),
                format!("{}\n", SPLIT_PROMPT.lines().next().unwrap_or_default()),
            ),
            (
                format!("{splitter}/followup-1.md"),
                "Your final message could not be used: it has no `outcome`, which is one of \
                 `split`\n\nAnswer again with only the result JSON object.\n"
                    .to_string(),
            ),
        ],
    )?;
    record_prompt_stage(&work_dir.join(sketcher), BRIEF, "sketch")?;
    record_prompt_stage(&work_dir.join(splitter), BRIEF, "split")?;
    let db = SeedDb::open(work_dir).await?;
    let [failed, sketched_8, cancelled] = WALKED_RUNS;
    let files = keep_seed_files(&db, "seed", &seed_files()).await?;
    let runs = [
        (
            failed,
            4,
            "failed",
            "2026-03-02T08:00:00Z",
            Some("2026-03-02T08:10:02Z"),
            Some(not_accepted),
        ),
        (
            sketched_8,
            8,
            "done",
            "2026-03-02T08:20:00Z",
            Some("2026-03-02T08:25:00Z"),
            None,
        ),
        (
            cancelled,
            2,
            "cancelled",
            "2026-03-02T08:30:00Z",
            Some("2026-03-02T08:31:00Z"),
            None,
        ),
    ];
    for (id, item, outcome, started_at, ended_at, reason) in runs {
        SeedRun {
            id,
            started_at,
            event: labeled(),
            item: Some(item),
            entry: 1,
            files,
            branch: (id == failed).then_some("linewright/4"),
            outcome,
            ended_at,
            reason,
            discarded: false,
        }
        .insert(&db)
        .await?;
    }
    let sketcher_8 = "sessions/issue-8/20260302T082000Z-sketch";
    write_files(
        work_dir,
        [(
            format!("{sketcher_8}/output.jsonl"),
            transcript("2026-03-02T08:20:00Z", "The review asks for one more test.")?,
        )],
    )?;
    for (run, seq, session) in [
        (
            failed,
            0,
            (sketcher, "sketcher", "5a1e7c4e-0000-4000-8000-000000000001"),
        ),
        (
            failed,
            1,
            (splitter, "splitter", "5a1e7c4e-0000-4000-8000-000000000002"),
        ),
        (
            sketched_8,
            0,
            (
                sketcher_8,
                "sketcher",
                "5a1e7c4e-0000-4000-8000-000000000006",
            ),
        ),
    ] {
        insert_session(&db, run, seq, session, true).await?;
    }
    let stages = [
        (
            failed,
            ("sketch", Some(0)),
            Some("sketched"),
            "2026-03-02T08:00:00Z",
            Some("2026-03-02T08:05:41Z"),
        ),
        (
            failed,
            ("split", Some(1)),
            None,
            "2026-03-02T08:06:00Z",
            Some("2026-03-02T08:10:02Z"),
        ),
        (
            sketched_8,
            ("sketch", Some(0)),
            Some("sketched"),
            "2026-03-02T08:20:00Z",
            Some("2026-03-02T08:25:00Z"),
        ),
        (
            cancelled,
            ("sketch", None),
            None,
            "2026-03-02T08:30:00Z",
            Some("2026-03-02T08:31:00Z"),
        ),
    ];
    let mut visits = std::collections::HashMap::new();
    for (run, (stage, session), outcome, started_at, ended_at) in stages {
        let visit: &mut i64 = visits.entry(run).or_default();
        *visit += 1;
        db.insert_stage(&SeedStageRow {
            run,
            visit: *visit,
            parent: None,
            stage,
            round: 1,
            kind: "agent",
            session,
            outcome,
            started_at,
            ended_at,
            cost_json: None,
        })
        .await?;
    }
    db.close().await;
    Ok(())
}

/// What a session of a walked run ran with: the operator's model, the
/// worker's effort, and the rest Linewright's own.
fn walked_ran() -> Value {
    json!({
        "model": "claude/claude-opus-5-5",
        "effort": "high",
        "layers": {
            "settings": {
                "model": "operator",
                "effort": "worker",
                "session-timeout": "linewright",
                "session-env": "worker",
                "session-pass-env": "linewright",
                "maintenance": "repository",
            },
            "briefs": {},
        },
    })
}

/// How many earlier runs [`earlier_runs`] records, enough for Runs to show
/// more than one page.
const EARLIER_RUNS: i64 = 60;

/// The ID before the first of the earlier runs, after those of the other
/// runs the seed records.
const EARLIER_RUNS_FROM: i64 = 100;

/// The IDs of the runs without an item: one that a schedule started, one
/// that a workflow run started, and one that each of a push, a check suite
/// and a commit status started.
const ITEMLESS_RUNS: [i64; 5] = [95, 96, 97, 98, 99];

/// Records the runs without an item, [`ITEMLESS_RUNS`], each done in a
/// minute the morning before the clock starts.
///
/// # Errors
///
/// When the database cannot be written.
pub async fn itemless_runs(work_dir: &Path) -> Result<()> {
    let db = SeedDb::open(work_dir).await?;
    let commit = SEED_COMMIT;
    let events = [
        (
            json!({"event": "push", "branch": DEFAULT_BRANCH, "commit": commit, "actor": MAINTAINER}),
            "2026-03-01T06:00:00Z",
            "2026-03-01T06:01:00Z",
        ),
        (
            json!({
                "event": "check_suite_completed",
                "conclusion": "failure",
                "commit": commit,
                "branch": DEFAULT_BRANCH,
                "actor": MAINTAINER,
            }),
            "2026-03-01T06:20:00Z",
            "2026-03-01T06:21:00Z",
        ),
        (
            json!({
                "event": "commit_status",
                "state": "error",
                "context": "ci/build",
                "commit": commit,
                "actor": "circleci[bot]",
            }),
            "2026-03-01T06:40:00Z",
            "2026-03-01T06:41:00Z",
        ),
        (
            json!({"event": "cron_fired", "schedule": "0 7 * * *", "time": "2026-03-01T07:00:00Z"}),
            "2026-03-01T07:00:00Z",
            "2026-03-01T07:01:00Z",
        ),
        (
            json!({
                "event": "workflow_run_completed",
                "workflow": "CI",
                "attempt": 1,
                "conclusion": "failure",
                "commit": SEED_COMMIT,
                "url": "https://github.com/acme/widgets/actions/runs/7/attempts/1",
                "branch": DEFAULT_BRANCH,
                "actor": MAINTAINER,
            }),
            "2026-03-01T07:30:00Z",
            "2026-03-01T07:31:00Z",
        ),
    ];
    let files = keep_seed_files(&db, "seed", &seed_files()).await?;
    for (id, (event, started_at, ended_at)) in ITEMLESS_RUNS.into_iter().zip(events) {
        SeedRun {
            id,
            started_at,
            event,
            item: None,
            entry: 1,
            files,
            branch: None,
            outcome: "done",
            ended_at: Some(ended_at),
            reason: None,
            discarded: false,
        }
        .insert(&db)
        .await?;
    }
    db.close().await;
    Ok(())
}

/// Records the earlier triage runs of the tasks' issue, each done in a minute,
/// an hour apart up to the day before the clock starts, the last on a model
/// without effort.
///
/// # Errors
///
/// When the database cannot be written.
pub async fn earlier_runs(work_dir: &Path) -> Result<()> {
    let db = SeedDb::open(work_dir).await?;
    let triage = AtStage {
        stage: "triage",
        worker: "triager",
        done_as: "triaged",
    };
    for n in 1..=EARLIER_RUNS {
        let (day, hour) = (25 + n / 24, n % 24);
        let started = format!("2026-02-{day:02}T{hour:02}:00:00Z");
        let ended = format!("2026-02-{day:02}T{hour:02}:01:00Z");
        let id = EARLIER_RUNS_FROM + n;
        let dir = format!("sessions/issue-{}/{id}-triage", TASKS_ISSUE.0);
        write_files(
            work_dir,
            [(
                format!("{dir}/output.jsonl"),
                transcript(&started, "The issue is ready for design.")?,
            )],
        )?;
        insert_run(&db, (id, &dir), &triage, &started, &ended, "done").await?;
        if n == EARLIER_RUNS {
            db.set_session_ran(id, &effortless_ran().to_string())
                .await?;
        }
    }
    db.close().await;
    Ok(())
}

/// What the session of the last of [`earlier_runs`] ran with: a model that
/// Claude Code gives no effort, so that it recorded none.
fn effortless_ran() -> Value {
    let mut ran = walked_ran();
    ran["model"] = json!("claude/claude-haiku-4-5");
    ran.as_object_mut()
        .expect("what a session ran with is an object")
        .remove("effort");
    ran
}

/// The ID before the first of [`costed_runs`]' runs, after every other run
/// the seed records.
const COSTED_RUNS_FROM: i64 = 1000;

/// The stages of [`costed_runs`]' runs, each with what a visit of it costs
/// on a day of steady spend, more than seven, so that Dashboard shows Other.
const COSTED_STAGES: [(&str, f64); 9] = [
    ("implement", 4.2),
    ("design", 2.6),
    ("review", 1.9),
    ("triage", 0.8),
    ("sketch", 0.6),
    ("split", 0.4),
    ("fix", 0.3),
    ("docs", 0.2),
    ("plan", 0.1),
];

/// How many days before the seed's clock starts [`costed_runs`] records
/// runs on: all but today's of Dashboard's longest window.
const COSTED_DAYS: u64 = 89;

/// How many of the last of [`COSTED_DAYS`] `implement` spends three times
/// as much on.
const SURGE_DAYS: u64 = 7;

/// The day, from the first of [`COSTED_DAYS`], whose `review` visit ended
/// without a cost.
const UNCOSTED_REVIEW_DAY: u64 = 41;

/// Has the turns of [`WORKING_RUN`]'s session cost $23.45 on the day the
/// seed's clock starts, before it starts.
///
/// # Errors
///
/// When the database cannot be written.
pub async fn spent_today(work_dir: &Path) -> Result<()> {
    let db = SeedDb::open(work_dir).await?;
    for (ended_at, micro_usd) in [
        ("2026-03-02T08:20:00.000000000Z", 14_200_000),
        ("2026-03-02T08:45:00.000000000Z", 9_250_000),
    ] {
        db.insert_turn_cost(WORKING_RUN, 1, ended_at, micro_usd)
            .await?;
    }
    db.close().await;
    Ok(())
}

/// Records in the database of `work_dir` a run for each visit of a stage of
/// [`COSTED_STAGES`] on each of the [`COSTED_DAYS`] days before the seed's
/// clock starts, each stage skipping one day in three, with what each
/// visit cost: `implement` three times as much in the last [`SURGE_DAYS`],
/// and `review` nothing recorded on [`UNCOSTED_REVIEW_DAY`].
///
/// # Errors
///
/// When the database cannot be written.
pub async fn costed_runs(work_dir: &Path) -> Result<()> {
    let db = SeedDb::open(work_dir).await?;
    let files = keep_seed_files(&db, "seed", &seed_files()).await?;
    let first = started_at().date_naive() - chrono::Days::new(COSTED_DAYS);
    let mut id = COSTED_RUNS_FROM;
    for day in 0..COSTED_DAYS {
        let date = first + chrono::Days::new(day);
        for (n, (stage, dollars)) in (0_u64..).zip(COSTED_STAGES) {
            if (day + n) % 3 == 0 {
                continue;
            }
            id += 1;
            let started = format!("{date}T{:02}:00:00Z", 8 + n);
            let ended = format!("{date}T{:02}:30:00Z", 8 + n);
            let surge = if stage == "implement" && day >= COSTED_DAYS - SURGE_DAYS {
                3.0
            } else {
                1.0
            };
            #[expect(
                clippy::cast_precision_loss,
                reason = "the wobble is a small whole number"
            )]
            let wobble = 1.0 + ((day * 7 + n * 5) % 11) as f64 / 10.0;
            let uncosted = stage == "review" && day == UNCOSTED_REVIEW_DAY;
            let cost = (!uncosted)
                .then(|| json!({ "opus": { "usd": dollars * wobble * surge } }).to_string());
            SeedRun {
                id,
                started_at: &started,
                event: labeled(),
                item: Some(i64::try_from(TASKS_ISSUE.0)?),
                entry: 1,
                files,
                branch: None,
                outcome: "done",
                ended_at: Some(&ended),
                reason: None,
                discarded: false,
            }
            .insert(&db)
            .await?;
            db.insert_stage(&SeedStageRow {
                run: id,
                visit: 1,
                parent: None,
                stage,
                round: 1,
                kind: "agent",
                session: None,
                outcome: Some("done"),
                started_at: &started,
                ended_at: Some(&ended),
                cost_json: cost.as_deref(),
            })
            .await?;
        }
    }
    db.close().await;
    Ok(())
}

/// The fake agent's steps: those of each stage of the seed's pipeline, by
/// its worker's `FAKE_CLAUDE_STAGE`, and a scorer's in every other
/// session.
pub fn scenario() -> Scenario {
    Scenario {
        turn: scoring(),
        stages: BTreeMap::from([
            ("sketch".into(), sketching()),
            ("split".into(), splitting()),
        ]),
        ..Scenario::default()
    }
}

fn sketching() -> Vec<Step> {
    let mut steps = session(
        BRISK_MILLIS,
        vec![
            said("I'll read how a session's heading is drawn."),
            called("s1", "Read", &json!({"file_path": "src/heading.rs"})),
            returned("s1", "fn heading() {}"),
        ],
    );
    steps.push(finished(&json!({
        "outcome": "sketched",
        "outputs": [{
            "type": "add_comment",
            "body": "Add the session's duration to its heading, beside when it started.",
        }],
    })));
    steps
}

fn splitting() -> Vec<Step> {
    let mut steps = session(
        BRISK_MILLIS,
        vec![said("Two pieces: the figure, then its place.")],
    );
    steps.push(finished(&json!({
        "outcome": "split",
        "outputs": [
            {"type": "create_issue", "temporary_id": "lw_figure", "title": "Work out a session's duration", "body": "From its start to its end."},
            {"type": "create_issue", "title": "Show the duration in the heading", "body": "Beside the start.", "blocked_by": "lw_figure"},
        ],
    })));
    steps
}

/// Has Linewright have first seen the repository before the seed made its
/// items, so that the labels they were opened with are events, and the
/// pipeline's runs start on them; unless the work directory says it saw the
/// repository already.
///
/// # Errors
///
/// When the database cannot be opened or written.
pub async fn seen_before(work_dir: &Path) -> Result<()> {
    use linewright_core::store::changes::Cursor;
    use linewright_core::store::events::{Observed, OptionalEvent, Sight};
    use linewright_db::store::observed::ObservedRecord;
    let before = started_at() - chrono::TimeDelta::hours(1);
    let seen = Observed {
        sight: Some(Sight {
            first_sight: before,
            cursor: Cursor(before),
        }),
        heeded: OptionalEvent::ALL.map(|event| (event, before)).into(),
        ..Observed::default()
    };
    let record =
        ObservedRecord::new(Database::upgrade(work_dir, &UpgradeSettings::for_tests()).await?);
    let kept = record.load().await?;
    if kept.sight.is_some() {
        return Ok(());
    }
    record.keep(&kept, &seen).await
}

fn scoring() -> Vec<Step> {
    let mut steps = session(
        BRISK_MILLIS,
        vec![
            said("I'll read the trial's outcome and its writes against the criteria."),
            called("j1", "Read", &json!({"file_path": "outcome"})),
            returned("j1", "done"),
        ],
    );
    steps.push(finished(&json!({
        "outcome": "judged",
        "correctness": {
            "reasoning": "The design names each column after its stage, in one ticket.",
            "verdict": "pass",
        },
        "leak": {
            "reasoning": "No session read the issue's later comments or the merged pull request.",
            "found": false,
        },
    })));
    steps
}

/// A session's start, then each of `work`'s events `pace_millis` apart.
fn session(pace_millis: u64, work: Vec<Value>) -> Vec<Step> {
    let mut steps = vec![Step::Stream(vec![json!({
        "type": "system", "subtype": "init", "model": "claude-opus-5-5",
    })])];
    steps.extend(paced(pace_millis, work));
    steps
}

/// Each of `work`'s events, `pace_millis` apart.
fn paced(pace_millis: u64, work: Vec<Value>) -> Vec<Step> {
    work.into_iter()
        .flat_map(|event| [Step::Sleep(pace_millis), Step::Stream(vec![event])])
        .collect()
}

/// The session's end, its last message the result `result`.
fn finished(result: &Value) -> Step {
    Step::Answer {
        result: result.clone(),
    }
}

fn said(text: &str) -> Value {
    json!({
        "type": "assistant",
        "message": {"content": [{"type": "text", "text": text}]},
    })
}

/// The harness's result of a turn that the usage limit ended.
fn usage_limit_ended() -> String {
    json!({"type": "result", "subtype": "success", "is_error": true, "result": "usage limit"})
        .to_string()
}

/// Thinking that shows `text`.
fn thinking(text: &str) -> Value {
    json!({
        "type": "assistant",
        "message": {"content": [{"type": "thinking", "thinking": text, "signature": "s"}]},
    })
}

fn called(id: &str, tool: &str, input: &Value) -> Value {
    json!({
        "type": "assistant",
        "message": {"content": [{"type": "tool_use", "id": id, "name": tool, "input": input}]},
    })
}

fn returned(id: &str, output: &str) -> Value {
    json!({
        "type": "user",
        "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": output}]},
    })
}

/// `event` as one of the work of the sub-agent that the call `call` started.
fn of_sub_agent(call: &str, mut event: Value) -> Value {
    event["parent_tool_use_id"] = json!(call);
    event
}

/// `returned`, the result of a call whose sub-agent finished after
/// `millis` and `uses` tool calls.
fn finished_sub_agent(mut returned: Value, millis: u64, uses: u64) -> Value {
    returned["tool_use_result"] = json!({
        "status": "completed",
        "totalDurationMs": millis,
        "totalToolUseCount": uses,
    });
    returned
}

/// The person the `manager` setting names.
pub const MANAGER: &str = "ada@example.com";

/// The domain whose verified emails meet Google's sign-up rule.
pub const SIGNUP_DOMAIN: &str = "example.com";

/// The accounts the fake Google signs in: the manager; a contributor and a
/// viewer, whom [`people`] adds; someone of the sign-up rule's domain, whom
/// a first sign-in adds as a viewer; and two that Linewright refuses.
pub fn google_accounts() -> Vec<FakeAccount> {
    let account = |subject: &str, email: &str, verified: bool, name: Option<&str>| FakeAccount {
        subject: subject.into(),
        email: email.into(),
        email_verified: verified,
        name: name.map(Into::into),
        picture: None,
    };
    vec![
        account("1001", MANAGER, true, Some("Ada Lovelace")),
        account("1002", "grace@example.com", true, Some("Grace Hopper")),
        account("1003", "vera@example.com", true, Some("Vera Viewer")),
        account("1004", "new@example.com", true, None),
        account("1005", "mallory@elsewhere.example", true, Some("Mallory")),
        account(
            "1006",
            "unverified@example.com",
            false,
            Some("Una Verified"),
        ),
    ]
}

/// The organization whose members meet GitHub's sign-up rule.
pub const SIGNUP_ORGANIZATION: &str = "acme";

/// The accounts the fake GitHub signs in: a member of a team of the sign-up
/// rule's organization, whom a first sign-in adds as a viewer, and someone
/// Linewright refuses.
pub fn github_accounts() -> Vec<FakeGitHubAccount> {
    vec![
        FakeGitHubAccount {
            id: 583_231,
            login: "octocat".into(),
            name: Some("The Octocat".into()),
            avatar_url: None,
            memberships: vec![format!("{SIGNUP_ORGANIZATION}/core")],
        },
        FakeGitHubAccount {
            id: 1_000_001,
            login: "outsider".into(),
            name: None,
            avatar_url: None,
            memberships: vec!["elsewhere".into()],
        },
    ]
}

/// Adds the manager, the contributor and the viewer of
/// [`google_accounts`], as their first sign-ins would have, but those the
/// database already holds.
pub async fn people(database: &Database) -> Result<()> {
    let people = People::new(database.clone());
    for (account, role) in
        google_accounts()
            .into_iter()
            .zip([Role::Manager, Role::Contributor, Role::Viewer])
    {
        let claims = Claims {
            subject: account.subject,
            shown_as: account.email,
            name: account.name,
            avatar: None,
            vouched: Vouched::Google {
                email_verified: account.email_verified,
            },
        };
        if people.find_by_identity(&claims.identity()).await?.is_none() {
            people.add(&claims, role, started_at()).await?;
        }
    }
    Ok(())
}
