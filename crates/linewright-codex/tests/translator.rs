//! The lines `codex app-server` sends, as the harness keeps them in a
//! session's output, read as a transcript. The lines are built as the
//! schema of the `codex app-server` that `schema/VERSION` names defines
//! them.

use linewright_codex::Translator;
use linewright_core::domain::Timestamp;
use linewright_core::runs::RunId;
use linewright_core::transcript::{
    self, Held, Outcome, Record, SessionRecord, StartedBy, Thread, Transcript, Translator as _,
    Verbosity, Written,
};
use serde_json::{Value, json};

const CLONE: &str = "/work/clone";
const MAIN: &str = "019b6f00-0000-7000-8000-000000000001";
const SUB_AGENT: &str = "019b6f00-0000-7000-a000-000000000001";
const OTHER_SUB_AGENT: &str = "019b6f00-0000-7000-a000-000000000002";
const TURN: &str = "019b6f00-0000-7000-9000-000000000001";
const SUB_AGENT_TURN: &str = "019b6f00-0000-7000-9000-000000000002";

/// 2026-12-23 10:00:00 UTC, in milliseconds since the Unix epoch.
const T0: i64 = 1_798_020_000_000;

fn at(millis: i64) -> Option<Timestamp> {
    Timestamp::from_timestamp_millis(millis)
}

fn notification(method: &str, params: &Value, emitted_at: i64) -> String {
    json!({"method": method, "params": params, "emittedAtMs": emitted_at}).to_string()
}

/// The answer to `thread/start` that opens the session's thread in the
/// clone.
fn opened() -> String {
    json!({"id": 3, "result": {
        "thread": {"id": MAIN, "cwd": CLONE, "parentThreadId": null, "agentRole": null},
        "model": "gpt-5.5",
        "modelProvider": "openai",
        "cwd": CLONE,
        "approvalPolicy": "never",
        "sandbox": {"type": "dangerFullAccess"},
    }})
    .to_string()
}

fn turn_started(thread: &str, turn: &str, emitted_at: i64) -> String {
    notification(
        "turn/started",
        &json!({"threadId": thread, "turn": {"id": turn, "items": [], "status": "inProgress", "error": null}}),
        emitted_at,
    )
}

fn turn_completed(thread: &str, turn: &str, emitted_at: i64) -> String {
    notification(
        "turn/completed",
        &json!({"threadId": thread, "turn": {"id": turn, "items": [], "status": "completed", "error": null}}),
        emitted_at,
    )
}

fn started(thread: &str, item: &Value, started_at: i64) -> String {
    notification(
        "item/started",
        &json!({"item": item, "threadId": thread, "turnId": TURN, "startedAtMs": started_at}),
        started_at,
    )
}

fn completed(thread: &str, item: &Value, completed_at: i64) -> String {
    notification(
        "item/completed",
        &json!({"item": item, "threadId": thread, "turnId": TURN, "completedAtMs": completed_at}),
        completed_at,
    )
}

/// The records of `lines`, read one after another by one translator, after
/// the session's thread opened and its turn started.
fn translated(lines: &[String]) -> Vec<Record> {
    let mut translator = Translator::default();
    translator.line(&opened());
    translator.line(&turn_started(MAIN, TURN, T0));
    lines
        .iter()
        .flat_map(|line| translator.line(line))
        .collect()
}

fn command(status: &str, output: Option<&str>, exit_code: Option<i32>) -> Value {
    json!({
        "type": "commandExecution",
        "id": "call_1",
        "command": "/bin/bash -lc 'cargo test'",
        "cwd": CLONE,
        "processId": null,
        "source": "agent",
        "status": status,
        "commandActions": [{"type": "unknown", "command": "cargo test"}],
        "aggregatedOutput": output,
        "exitCode": exit_code,
        "durationMs": null,
    })
}

#[test_log::test]
fn a_command_is_a_call_from_its_start_that_returns_its_exit_and_lines_as_it_completes() {
    let records = translated(&[
        started(MAIN, &command("inProgress", None, None), T0 + 1_000),
        completed(
            MAIN,
            &command("completed", Some("running 2 tests\nok\n"), Some(0)),
            T0 + 3_000,
        ),
    ]);

    assert_eq!(
        records,
        [
            Record::Call {
                at: at(T0 + 1_000),
                thread: Thread::Main,
                id: "call_1".into(),
                tool: "commandExecution".into(),
                argument: "/bin/bash -lc 'cargo test'".into(),
                input: command("inProgress", None, None),
            },
            Record::Returned {
                at: at(T0 + 3_000),
                id: "call_1".into(),
                text: "running 2 tests\nok\n".into(),
                other: vec![],
                details: Value::Null,
                outcome: Outcome::Exited { lines: 2 },
            },
        ]
    );
}

#[test_log::test]
fn a_command_that_exits_with_an_error_fails_with_its_code() {
    let records = translated(&[completed(
        MAIN,
        &command("failed", Some("error: no test named heading\n"), Some(101)),
        T0 + 3_000,
    )]);

    assert_eq!(
        records.last().map(returned_outcome),
        Some(Outcome::Failed {
            exit: Some(101),
            error: "error: no test named heading".into(),
        })
    );
}

#[test_log::test]
fn a_command_with_no_output_exits_with_no_lines() {
    let records = translated(&[completed(
        MAIN,
        &command("completed", Some(""), Some(0)),
        T0,
    )]);

    assert_eq!(
        records.last().map(returned_outcome),
        Some(Outcome::Exited { lines: 0 })
    );
}

fn returned_outcome(record: &Record) -> Outcome {
    let Record::Returned { outcome, .. } = record else {
        panic!("not a return: {record:?}");
    };
    outcome.clone()
}

/// Each call of `records`, as its ID, thread, tool and argument.
fn calls(records: &[Record]) -> Vec<(String, Thread, String, String)> {
    records
        .iter()
        .filter_map(|record| {
            if let Record::Call {
                id,
                thread,
                tool,
                argument,
                ..
            } = record
            {
                Some((id.clone(), thread.clone(), tool.clone(), argument.clone()))
            } else {
                None
            }
        })
        .collect()
}

/// Each return of `records`, as the call it is of, its text and its
/// outcome.
fn returns(records: &[Record]) -> Vec<(String, String, Outcome)> {
    records
        .iter()
        .filter_map(|record| {
            if let Record::Returned {
                id, text, outcome, ..
            } = record
            {
                Some((id.clone(), text.clone(), outcome.clone()))
            } else {
                None
            }
        })
        .collect()
}

fn file_change(status: &str) -> Value {
    json!({
        "type": "fileChange",
        "id": "call_2",
        "status": status,
        "changes": [
            {"path": format!("{CLONE}/src/heading.rs"), "kind": {"type": "update", "move_path": null},
             "diff": "@@ -1 +1,2 @@\n fn heading() {}\n+fn duration() {}\n"},
            {"path": format!("{CLONE}/src/duration.rs"), "kind": {"type": "add"},
             "diff": "pub fn duration() {}\n\npub fn seconds() {}\n"},
        ],
    })
}

#[test_log::test]
fn a_file_change_is_an_edit_or_a_write_of_each_path_it_changes() {
    let records = translated(&[
        started(MAIN, &file_change("inProgress"), T0 + 1_000),
        completed(MAIN, &file_change("completed"), T0 + 2_000),
    ]);

    assert_eq!(
        calls(&records),
        [
            (
                "call_2:0".into(),
                Thread::Main,
                "fileChange".into(),
                format!("{CLONE}/src/heading.rs"),
            ),
            (
                "call_2:1".into(),
                Thread::Main,
                "fileChange".into(),
                format!("{CLONE}/src/duration.rs"),
            ),
        ]
    );
    assert_eq!(
        returns(&records),
        [
            (
                "call_2:0".into(),
                "@@ -1 +1,2 @@\n fn heading() {}\n+fn duration() {}\n".into(),
                Outcome::Edited
            ),
            (
                "call_2:1".into(),
                "pub fn duration() {}\n\npub fn seconds() {}\n".into(),
                Outcome::Wrote { lines: 3 }
            ),
        ]
    );
}

#[test_log::test]
fn a_file_change_that_failed_fails_each_path() {
    let records = translated(&[completed(MAIN, &file_change("declined"), T0)]);

    assert_eq!(
        returns(&records)
            .into_iter()
            .map(|(id, _, outcome)| (id, outcome))
            .collect::<Vec<_>>(),
        [
            (
                "call_2:0".into(),
                Outcome::Failed {
                    exit: None,
                    error: "declined".into()
                }
            ),
            (
                "call_2:1".into(),
                Outcome::Failed {
                    exit: None,
                    error: "declined".into()
                }
            ),
        ]
    );
}

fn mcp_call(status: &str, result: &Value, error: &Value) -> Value {
    json!({
        "type": "mcpToolCall",
        "id": "call_3",
        "server": "github",
        "tool": "get_issue",
        "status": status,
        "arguments": {"number": 2313, "repo": "tibbe/linewright"},
        "result": result,
        "error": error,
        "durationMs": null,
    })
}

#[test_log::test]
fn an_mcp_tool_call_is_named_by_its_tool_with_its_first_text_input_and_says_its_result() {
    let result = json!({"content": [{"type": "text", "text": "Give Codex transcripts every kind of entry"}]});
    let records = translated(&[
        started(
            MAIN,
            &mcp_call("inProgress", &Value::Null, &Value::Null),
            T0,
        ),
        completed(
            MAIN,
            &mcp_call("completed", &result, &Value::Null),
            T0 + 500,
        ),
    ]);

    assert_eq!(
        calls(&records),
        [(
            "call_3".into(),
            Thread::Main,
            "get_issue".into(),
            "tibbe/linewright".into()
        )]
    );
    assert_eq!(
        returns(&records),
        [(
            "call_3".into(),
            "Give Codex transcripts every kind of entry".into(),
            Outcome::Said
        )]
    );
}

#[test_log::test]
fn an_mcp_tool_call_that_failed_fails_with_its_error() {
    let records = translated(&[completed(
        MAIN,
        &mcp_call("failed", &Value::Null, &json!({"message": "rate limited"})),
        T0,
    )]);

    assert_eq!(
        records.last().map(returned_outcome),
        Some(Outcome::Failed {
            exit: None,
            error: "rate limited".into()
        })
    );
}

fn dynamic_call(status: &str, success: Option<bool>, text: &str) -> Value {
    json!({
        "type": "dynamicToolCall",
        "id": "call_4",
        "tool": "lookup_ticket",
        "namespace": null,
        "status": status,
        "arguments": {"ticket": "2313"},
        "contentItems": [{"type": "inputText", "text": text}],
        "success": success,
        "durationMs": 12,
    })
}

#[test_log::test]
fn a_dynamic_tool_call_is_named_by_its_tool_and_says_its_text_content() {
    let records = translated(&[completed(
        MAIN,
        &dynamic_call("completed", Some(true), "open"),
        T0,
    )]);

    assert_eq!(
        calls(&records),
        [(
            "call_4".into(),
            Thread::Main,
            "lookup_ticket".into(),
            "2313".into()
        )]
    );
    assert_eq!(
        returns(&records),
        [("call_4".into(), "open".into(), Outcome::Said)]
    );
}

#[test_log::test]
fn a_dynamic_tool_call_that_did_not_succeed_fails_with_its_text_content() {
    let records = translated(&[completed(
        MAIN,
        &dynamic_call("failed", Some(false), "no such ticket"),
        T0,
    )]);

    assert_eq!(
        records.last().map(returned_outcome),
        Some(Outcome::Failed {
            exit: None,
            error: "no such ticket".into()
        })
    );
}

#[test_log::test]
fn a_web_search_is_a_call_of_its_query_once_it_has_one() {
    let searching = json!({"type": "webSearch", "id": "ws_1", "query": "", "action": null});
    let searched = json!({"type": "webSearch", "id": "ws_1", "query": "codex app-server items",
        "action": {"type": "search", "query": "codex app-server items", "queries": null}});
    let records = translated(&[
        started(MAIN, &searching, T0),
        completed(MAIN, &searched, T0 + 800),
    ]);

    assert_eq!(
        calls(&records),
        [(
            "ws_1".into(),
            Thread::Main,
            "webSearch".into(),
            "codex app-server items".into()
        )]
    );
    assert_eq!(
        returns(&records),
        [("ws_1".into(), String::new(), Outcome::Said)]
    );
}

#[test_log::test]
fn a_web_search_that_opens_a_page_is_a_call_of_its_url() {
    let opened = json!({"type": "webSearch", "id": "ws_2", "query": "",
        "action": {"type": "openPage", "url": "https://example.com/durations"}});

    assert_eq!(
        calls(&translated(&[completed(MAIN, &opened, T0)])),
        [(
            "ws_2".into(),
            Thread::Main,
            "webSearch".into(),
            "https://example.com/durations".into()
        )]
    );
}

#[test_log::test]
fn an_image_view_is_a_read_of_its_path() {
    let viewed =
        json!({"type": "imageView", "id": "iv_1", "path": format!("{CLONE}/docs/run.png")});
    let records = translated(&[started(MAIN, &viewed, T0), completed(MAIN, &viewed, T0)]);

    assert_eq!(
        calls(&records),
        [(
            "iv_1".into(),
            Thread::Main,
            "imageView".into(),
            format!("{CLONE}/docs/run.png")
        )]
    );
    assert_eq!(
        returns(&records),
        [("iv_1".into(), String::new(), Outcome::Read { lines: 0 })]
    );
}

#[test_log::test]
fn reasoning_is_thinking_from_its_start_and_a_thought_of_its_summary_as_it_completes() {
    let thinking = json!({"type": "reasoning", "id": "rs_1", "summary": [], "content": []});
    let thought = json!({"type": "reasoning", "id": "rs_1",
        "summary": ["**Splitting the work**", "Two pieces."], "content": []});
    let records = translated(&[
        started(MAIN, &thinking, T0 + 1_000),
        notification(
            "item/reasoning/summaryTextDelta",
            &json!({"threadId": MAIN, "turnId": TURN, "itemId": "rs_1", "delta": "Two", "summaryIndex": 1}),
            T0 + 1_500,
        ),
        completed(MAIN, &thought, T0 + 4_000),
    ]);

    assert_eq!(
        records,
        [
            Record::Thinking {
                at: at(T0 + 1_000),
                thread: Thread::Main,
            },
            Record::Thought {
                at: at(T0 + 4_000),
                thread: Thread::Main,
                held: Held::Text("**Splitting the work**\n\nTwo pieces.".into()),
            },
        ]
    );
}

#[test_log::test]
fn a_compaction_is_an_event_and_a_plan_or_an_unknown_item_is_other_output() {
    let compaction = completed(
        MAIN,
        &json!({"type": "contextCompaction", "id": "cc_1"}),
        T0,
    );
    let plan = completed(
        MAIN,
        &json!({"type": "plan", "id": "pl_1", "text": "1. Split"}),
        T0,
    );
    let unknown = completed(
        MAIN,
        &json!({"type": "hologram", "id": "ho_1", "shape": "cube"}),
        T0,
    );
    let records = translated(&[compaction.clone(), plan.clone(), unknown.clone()]);

    let value = |line: &str| serde_json::from_str::<Value>(line).unwrap();
    assert_eq!(
        records,
        [
            Record::Event {
                at: at(T0),
                value: value(&compaction),
            },
            Record::Other {
                at: at(T0),
                thread: Thread::Main,
                value: value(&plan),
            },
            Record::Other {
                at: at(T0),
                thread: Thread::Main,
                value: value(&unknown),
            },
        ]
    );
}

#[test_log::test]
fn an_item_that_does_not_read_as_its_type_is_other_output() {
    let broken = completed(
        MAIN,
        &json!({"type": "commandExecution", "id": "call_9", "command": 7}),
        T0,
    );

    assert_eq!(
        translated(std::slice::from_ref(&broken)),
        [Record::Other {
            at: at(T0),
            thread: Thread::Main,
            value: serde_json::from_str(&broken).unwrap(),
        }]
    );
}

fn spawn(status: &str, receivers: &[&str], states: &Value) -> Value {
    json!({
        "type": "collabAgentToolCall",
        "id": "call_5",
        "tool": "spawnAgent",
        "status": status,
        "senderThreadId": MAIN,
        "receiverThreadIds": receivers,
        "prompt": "Check that the pieces do not overlap",
        "model": null,
        "reasoningEffort": null,
        "agentsStates": states,
    })
}

fn sub_agent_started() -> String {
    notification(
        "thread/started",
        &json!({"thread": {
            "id": SUB_AGENT, "cwd": CLONE, "parentThreadId": MAIN,
            "agentRole": "reviewer", "agentNickname": "Euclid",
        }}),
        T0 + 2_100,
    )
}

/// A sub-agent's work, from the call that spawns it to the end of its turn,
/// as `codex app-server` tells it: two commands, a change of two files and
/// a message in the sub-agent's thread.
fn sub_agent_work() -> Vec<String> {
    let in_sub_agent = |id: &str| {
        let mut item = command("completed", Some("ok\n"), Some(0));
        item["id"] = json!(id);
        item
    };
    vec![
        started(MAIN, &spawn("inProgress", &[], &json!({})), T0 + 2_000),
        sub_agent_started(),
        completed(
            MAIN,
            &spawn(
                "completed",
                &[SUB_AGENT],
                &json!({SUB_AGENT: {"status": "pendingInit", "message": null}}),
            ),
            T0 + 2_200,
        ),
        turn_started(SUB_AGENT, SUB_AGENT_TURN, T0 + 2_300),
        started(SUB_AGENT, &in_sub_agent("call_6"), T0 + 3_000),
        completed(SUB_AGENT, &in_sub_agent("call_6"), T0 + 4_000),
        started(SUB_AGENT, &in_sub_agent("call_7"), T0 + 5_000),
        completed(SUB_AGENT, &in_sub_agent("call_7"), T0 + 6_000),
        completed(SUB_AGENT, &file_change("completed"), T0 + 6_500),
        completed(
            SUB_AGENT,
            &json!({"type": "agentMessage", "id": "msg_9", "text": "They do not overlap.", "phase": null}),
            T0 + 7_000,
        ),
        turn_completed(SUB_AGENT, SUB_AGENT_TURN, T0 + 8_000),
    ]
}

#[test_log::test]
fn a_sub_agent_is_a_call_of_its_role_its_threads_work_under_it_done_once_its_turn_completes() {
    let records = translated(&sub_agent_work());

    assert_eq!(
        calls(&records),
        [
            (
                "call_5".into(),
                Thread::Main,
                "spawnAgent".into(),
                "reviewer".into()
            ),
            (
                "call_6".into(),
                Thread::SubAgent {
                    call: "call_5".into()
                },
                "commandExecution".into(),
                "/bin/bash -lc 'cargo test'".into()
            ),
            (
                "call_7".into(),
                Thread::SubAgent {
                    call: "call_5".into()
                },
                "commandExecution".into(),
                "/bin/bash -lc 'cargo test'".into()
            ),
            (
                "call_2:0".into(),
                Thread::SubAgent {
                    call: "call_5".into()
                },
                "fileChange".into(),
                format!("{CLONE}/src/heading.rs")
            ),
            (
                "call_2:1".into(),
                Thread::SubAgent {
                    call: "call_5".into()
                },
                "fileChange".into(),
                format!("{CLONE}/src/duration.rs")
            ),
        ]
    );
    assert_eq!(
        records.last(),
        Some(&Record::Returned {
            at: at(T0 + 8_000),
            id: "call_5".into(),
            text: "They do not overlap.".into(),
            other: vec![],
            details: Value::Null,
            outcome: Outcome::SubAgentDone {
                tool_uses: 3,
                seconds: None
            },
        })
    );
}

#[test_log::test]
fn a_sub_agent_whose_thread_is_not_told_is_a_call_of_its_prompt() {
    let records = translated(&[completed(
        MAIN,
        &spawn(
            "completed",
            &[SUB_AGENT],
            &json!({SUB_AGENT: {"status": "completed", "message": "Done."}}),
        ),
        T0,
    )]);

    assert_eq!(
        calls(&records),
        [(
            "call_5".into(),
            Thread::Main,
            "spawnAgent".into(),
            "Check that the pieces do not overlap".into()
        )]
    );
    assert_eq!(
        returns(&records),
        [(
            "call_5".into(),
            "Done.".into(),
            Outcome::SubAgentDone {
                tool_uses: 0,
                seconds: None
            }
        )]
    );
}

#[test_log::test]
fn a_sub_agent_whose_turn_failed_fails_its_spawn_with_the_turns_error() {
    let mut lines = sub_agent_work();
    lines.pop();
    lines.push(notification(
        "turn/completed",
        &json!({"threadId": SUB_AGENT, "turn": {"id": SUB_AGENT_TURN, "items": [], "status": "failed",
            "error": {"message": "stream disconnected", "codexErrorInfo": null}}}),
        T0 + 8_000,
    ));

    assert_eq!(
        translated(&lines).last().map(returned_outcome),
        Some(Outcome::Failed {
            exit: None,
            error: "stream disconnected".into()
        })
    );
}

#[test_log::test]
fn each_sub_agent_is_kept_under_its_own_spawn_whatever_order_their_threads_start_in() {
    let spawn_of = |id: &str, status: &str, receivers: &[&str]| {
        let mut item = spawn(status, receivers, &json!({}));
        item["id"] = json!(id);
        item
    };
    let thread_started = |id: &str, role: &str| {
        notification(
            "thread/started",
            &json!({"thread": {"id": id, "parentThreadId": MAIN, "agentRole": role}}),
            T0,
        )
    };
    let in_thread = |thread: &str, id: &str| {
        let mut item = command("completed", Some(""), Some(0));
        item["id"] = json!(id);
        completed(thread, &item, T0)
    };
    let records = translated(&[
        started(MAIN, &spawn_of("call_a", "inProgress", &[]), T0),
        started(MAIN, &spawn_of("call_b", "inProgress", &[]), T0),
        completed(MAIN, &spawn_of("call_a", "completed", &[SUB_AGENT]), T0),
        thread_started(SUB_AGENT, "reviewer"),
        thread_started(OTHER_SUB_AGENT, "tester"),
        in_thread(SUB_AGENT, "call_1"),
        in_thread(OTHER_SUB_AGENT, "call_2"),
    ]);

    let under = |call: &str| Thread::SubAgent { call: call.into() };
    assert_eq!(
        calls(&records),
        [
            (
                "call_a".into(),
                Thread::Main,
                "spawnAgent".into(),
                "Check that the pieces do not overlap".into()
            ),
            (
                "call_b".into(),
                Thread::Main,
                "spawnAgent".into(),
                "tester".into()
            ),
            (
                "call_1".into(),
                under("call_a"),
                "commandExecution".into(),
                "/bin/bash -lc 'cargo test'".into()
            ),
            (
                "call_2".into(),
                under("call_b"),
                "commandExecution".into(),
                "/bin/bash -lc 'cargo test'".into()
            ),
        ]
    );
}

#[test_log::test]
fn a_sub_agents_work_in_a_later_turn_is_kept_under_the_call_that_wakes_it() {
    let woken = json!({
        "type": "collabAgentToolCall", "id": "call_8", "tool": "sendInput",
        "status": "completed", "senderThreadId": MAIN, "receiverThreadIds": [SUB_AGENT],
        "prompt": "Check the tests too", "agentsStates": {},
    });
    let records = translated(&[
        completed(MAIN, &woken, T0),
        completed(
            SUB_AGENT,
            &command("completed", Some(""), Some(0)),
            T0 + 1_000,
        ),
    ]);

    assert_eq!(
        calls(&records),
        [
            (
                "call_8".into(),
                Thread::Main,
                "sendInput".into(),
                "Check the tests too".into()
            ),
            (
                "call_1".into(),
                Thread::SubAgent {
                    call: "call_8".into()
                },
                "commandExecution".into(),
                "/bin/bash -lc 'cargo test'".into()
            ),
        ]
    );
}

#[test_log::test]
fn a_thread_no_call_started_is_left_out() {
    let records = translated(&[completed(
        "019b6f00-0000-7000-b000-000000000001",
        &command("completed", Some("ok\n"), Some(0)),
        T0,
    )]);

    assert_eq!(records, []);
}

/// `lines`, as the harness keeps them in a session's output over one turn
/// that started at `T0` and whose records ended at `ended`, laid out as
/// `lw logs` does.
fn shown(lines: &[String], ended: i64) -> String {
    let mut native = vec![
        transcript::turn_marker(at(T0).unwrap(), StartedBy::Brief),
        opened(),
        turn_started(MAIN, TURN, T0),
    ];
    native.extend(lines.iter().cloned());
    native.push(transcript::turn_ended_marker(at(ended).unwrap()));
    let output = transcript::as_records(
        &format!("{}\n", native.join("\n")),
        &mut Translator::default(),
    );
    let record = SessionRecord {
        output,
        brief: Some("Split the work.\n".into()),
        followups: vec![],
        stages: std::collections::BTreeMap::new(),
        worker: None,
        ran: None,
        maintenance_output: None,
    };
    let transcript = Transcript {
        run: RunId::new(7).unwrap(),
        in_flight: None,
        sessions: vec![transcript::parse(&record, Written::Whole)],
    };
    transcript::render(&transcript, Verbosity::Compact, false)
}

#[test_log::test]
fn a_sub_agents_work_shows_indented_under_its_call_and_paths_without_the_clone() {
    let mut lines = sub_agent_work();
    let mut change = file_change("completed");
    change["id"] = json!("call_3");
    lines.push(completed(MAIN, &change, T0 + 9_000));

    assert_eq!(
        shown(&lines, T0 + 10_000),
        "Run 7\n\
         Session 1, started 2026-12-23 10:00:00 UTC\n \
         0:02  spawnAgent(reviewer) → done, 3 tool uses\n \
         0:03    commandExecution(/bin/bash -lc 'cargo test') → exit 0, 1 line\n \
         0:05    commandExecution(/bin/bash -lc 'cargo test') → exit 0, 1 line\n \
         0:06    fileChange(src/heading.rs) → edited\n \
         0:06    fileChange(src/duration.rs) → wrote 3 lines\n \
         0:07    They do not overlap.\n \
         0:09  fileChange(src/heading.rs) → edited\n \
         0:09  fileChange(src/duration.rs) → wrote 3 lines\n \
         0:10  Worked for 9s\n"
    );
}

#[test_log::test]
fn a_turn_cut_off_mid_thought_shows_the_thought_interrupted() {
    let thinking = json!({"type": "reasoning", "id": "rs_1", "summary": [], "content": []});

    assert_eq!(
        shown(&[started(MAIN, &thinking, T0 + 1_000)], T0 + 6_000),
        "Run 7\n\
         Session 1, started 2026-12-23 10:00:00 UTC\n \
         0:06  Thought for 6s, interrupted\n \
         0:06  Worked for 6s\n"
    );
}
