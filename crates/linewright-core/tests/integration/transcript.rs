use linewright_core::domain::Timestamp;
use linewright_core::runs::RunId;
use linewright_core::testing::{json_objects, output_of};
use linewright_core::transcript::{
    self, After, End, EntryAt, FollowedLine, Follower, Lasted, Live, MaintenanceStatus, Place,
    SessionLasted, SessionRecord, Transcript, Upto, Verbosity, Wait, WaitPlace, Written,
};
use serde_json::json;

fn recorded() -> SessionRecord {
    SessionRecord {
        output: [
            linewright_core::testing::TURN_1,
            linewright_core::testing::TURN_2,
        ]
        .concat(),
        brief: Some("/linewright:implement\n\n# Your task\n\nShip gh.\n".into()),
        followups: vec!["Your answer did not parse as the result.\n\nSend it again.\n".into()],
        stages: [(transcript::BRIEF.to_string(), "implement".to_string())].into(),
        worker: None,
        ran: None,
        maintenance_output: None,
    }
}

/// Following a run's sessions as they are read.
trait Follows {
    /// The next lines of `sessions`, of a run in flight whose stage works in
    /// its last session.
    fn update(&mut self, sessions: &[SessionRecord]) -> Vec<FollowedLine>;

    /// The next lines of `sessions`, of a run that has ended.
    fn end(&mut self, sessions: &[SessionRecord]) -> Vec<FollowedLine>;
}

impl Follows for Follower {
    fn update(&mut self, sessions: &[SessionRecord]) -> Vec<FollowedLine> {
        let working = Some(sessions.len()).filter(|&n| n > 0);
        self.read(sessions, Live::InFlight { working })
    }

    fn end(&mut self, sessions: &[SessionRecord]) -> Vec<FollowedLine> {
        self.read(sessions, Live::Ended)
    }
}

fn item_run(id: u64) -> RunId {
    RunId::new(id).unwrap()
}

/// The transcript of an ended run whose sessions are `sessions`.
fn of(sessions: &[SessionRecord]) -> Transcript {
    Transcript {
        run: item_run(105),
        in_flight: None,
        sessions: sessions
            .iter()
            .map(|record| transcript::parse(record, Written::Whole))
            .collect(),
    }
}

/// The transcript of a run in flight whose only session is `record`, read to
/// its end.
fn in_flight(record: &SessionRecord) -> Transcript {
    Transcript {
        run: item_run(105),
        in_flight: Some(transcript::InFlight {
            working: Some(1),
            read: Upto::of([After::Read(transcript::ReadTo {
                session: 1,
                line: record.output.lines().count(),
            })]),
        }),
        sessions: vec![transcript::parse(record, Written::SoFar)],
    }
}

#[test_log::test]
fn compact_shows_messages_in_full_and_each_tool_call_on_one_line() {
    let shown = transcript::render(&of(&[recorded()]), Verbosity::Compact, false);

    assert_eq!(
        shown,
        r###"Run 105
Session 1, started 2026-10-13 10:09:08 UTC
 0:03  Bash(ls; cat Dockerfile; ls deploy; cat deploy/Dockerfile 2>/dev/null; grep -n -i "im…) → exit 0, 19 lines
 0:04  Thought for 1s
 0:14  Bash(which podman buildah nerdctl hadolint; ls /var/run/docker.sock 2>&1) → exit 2
 0:15  Skill(linewright:tdd) → loaded
 0:18  Can't build images here (no Docker), and the repo has no test seam for the Dockerfile, so I'll make the Dockerfile and README changes and check them by hand.
 0:27  Read(Dockerfile) → 16 lines
 0:35  Edit(Dockerfile) → edited
 2:00  Agent(Standards review) → done, 2 tool uses, 16s
 2:02    Bash(git diff origin/main...HEAD --stat && git diff origin/main...HEAD && git log -1…) → exit 0, 7 lines
 2:45  Both reviews came back clean. One optional fix: the README and the image label use the serial comma differently. Making them match.
 2:59  {"outcome":"done","pr_title":"Ship gh and python3 in the base image","pr_body":"## Summary\n\nThe base image's `runtime` stage now installs `gh` from GitHub's apt repository and `python3` from Debian. `gh`'s keyring is checked against a pin
 2:59  Worked for 2m 59s
 3:22  Follow-up: Your answer did not parse as the result.
 3:25  Bash(git commit -qam "Ship gh and python3 in the base image…) → exit 0, 1 line
 3:28  {"outcome":"done","pr_title":"Ship gh and python3 in the base image","pr_body":"## Summary\n\nThe base image's `runtime` stage now installs `gh` from GitHub's apt repository and `python3` from Debian. `gh`'s keyring is checked against a pin
 3:28  Worked for 6s
"###
    );
}

#[test_log::test]
fn verbose_adds_the_first_prompt_the_thinking_each_tools_input_and_result_and_the_follow_ups() {
    let shown = transcript::render(&of(&[recorded()]), Verbosity::Full, false);

    for part in [
        "Session 1, started 2026-10-13 10:09:08 UTC\n \
         0:00  Implement: /linewright:implement\n\
         \n       \
         # Your task\n\
         \n       \
         Ship gh.\n \
         0:00  Event: {",
        " 0:04  Thought for 1s\n         \
         The listing has a Dockerfile.\n         \
         I'll check what the image ships.\n",
        " 0:14  Bash(which podman buildah nerdctl hadolint; ls /var/run/docker.sock 2>&1) → exit 2\n         \
         Input: {\n           \
         \"command\": \"which podman buildah nerdctl hadolint; ls /var/run/docker.sock 2>&1\"\n         \
         }\n         \
         Result: Exit code 2\n         \
         ls: cannot access '/var/run/docker.sock': No such file or directory\n         \
         Details: \"Error: Exit code 2\\nls: cannot access '/var/run/docker.sock': No such file or directory\"\n \
         0:15  Skill(",
        " 0:15  Context: Base directory for this skill: /srv/linewright/clones/issue-105-WTrFF0/plugin/skills/tdd\n",
        " 2:00    Context: Review a diff in /srv/linewright/clones/issue-105-WTrFF0/repo against its coding standards.",
        " 3:22  Follow-up: Your answer did not parse as the result.\n\
         \n       \
         Send it again.\n \
         3:22  Event: {",
    ] {
        assert!(shown.contains(part), "{part}\nnot in\n{shown}");
    }
    let events = |kind: &str| {
        shown
            .lines()
            .filter(|line| line.contains("  Event: {") && line.contains(kind))
            .count()
    };
    assert_eq!(events(r#""subtype":"init""#), 2);
    assert_eq!(events(r#""type":"result""#), 2);
    assert_eq!(events(r#""subtype":"task_notification""#), 1);
    assert!(
        shown.contains(" 0:27  Read(Dockerfile) → 16 lines\n         Input: {\n"),
        "{shown}"
    );
    assert!(shown.contains("         Details: {\n"), "{shown}");
}

#[test_log::test]
fn json_prints_one_object_per_entry_and_line() {
    let transcript = of(&[recorded()]);

    let compact: Vec<serde_json::Value> = transcript::json_lines(&transcript, Verbosity::Compact)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let full: Vec<serde_json::Value> = transcript::json_lines(&transcript, Verbosity::Full)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();

    assert_eq!(
        compact[0],
        serde_json::json!({"type": "run", "run": 105, "sessions": 1})
    );
    assert_eq!(
        compact[1],
        serde_json::json!({"type": "session", "session": 1, "started_at": "2026-10-13T10:09:08Z"})
    );
    assert_eq!(compact.len(), 15);
    assert_eq!(
        compact[9],
        serde_json::json!({
            "type": "tool",
            "session": 1,
            "at": "2026-10-13T10:11:10.102Z",
            "elapsed_seconds": 122,
            "depth": 1,
            "parent_tool_use_id": "toolu_01T5JmkDxVfWvgdZeKR3KCjP",
            "tool_use_id": "toolu_01LBDfAEHMPeecSbXMbfKv6Z",
            "tool": "Bash",
            "argument": "git diff origin/main...HEAD --stat && git diff origin/main...HEAD && git log -1…",
            "account": "exit 0, 7 lines",
            "error": false,
        })
    );
    assert_eq!(compact[8]["tool_use_id"], "toolu_01T5JmkDxVfWvgdZeKR3KCjP");
    assert_eq!(compact[8].get("parent_tool_use_id"), None);
    assert_eq!(compact[11]["type"], "message");
    assert_eq!(compact[11].get("tool_use_id"), None);
    assert_eq!(compact[11].get("parent_tool_use_id"), None);
    let sub_agents_prompt = full
        .iter()
        .find(|line| line["type"] == "context" && line["depth"] == 1)
        .unwrap();
    assert_eq!(
        sub_agents_prompt["parent_tool_use_id"],
        "toolu_01T5JmkDxVfWvgdZeKR3KCjP"
    );
    assert_eq!(
        compact[12]["summary"],
        "Your answer did not parse as the result."
    );
    assert_eq!(compact[12].get("text"), None);
    let follow_up = full
        .iter()
        .find(|line| line["type"] == "follow-up")
        .unwrap();
    assert_eq!(
        follow_up["text"],
        "Your answer did not parse as the result.\n\nSend it again.\n"
    );
    let thinking = full.iter().find(|line| line["type"] == "thinking").unwrap();
    assert_eq!(
        thinking["text"],
        "The listing has a Dockerfile.\nI'll check what the image ships."
    );
    let failed = full
        .iter()
        .find(|line| line["type"] == "tool" && line["error"] == true)
        .unwrap();
    assert_eq!(
        failed["input"],
        serde_json::json!({"command": "which podman buildah nerdctl hadolint; ls /var/run/docker.sock 2>&1"})
    );
    assert_eq!(
        failed["result"],
        "Exit code 2\nls: cannot access '/var/run/docker.sock': No such file or directory"
    );
}

#[test_log::test]
fn verbose_shows_content_of_kinds_it_has_no_line_of_its_own_for() {
    let events = [
        json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
        json!({
            "type": "assistant",
            "timestamp": "2026-10-13T10:00:01Z",
            "message": {"content": [{"type": "mystery", "data": "x"}]},
        }),
        json!({
            "type": "assistant",
            "timestamp": "2026-10-13T10:00:02Z",
            "message": {"content": [
                {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "a.png"}},
                {"type": "tool_use", "id": "t2", "name": "Read", "input": {"file_path": "b.txt"}},
            ]},
        }),
        json!({
            "type": "user",
            "timestamp": "2026-10-13T10:00:03Z",
            "message": {"content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "image", "source": "png"}]},
                {"type": "tool_result", "tool_use_id": "t2", "content": "one\ntwo"},
            ]},
            "tool_use_result": {"note": "shared"},
        }),
    ];
    let record = SessionRecord {
        output: events.iter().map(|event| format!("{event}\n")).collect(),
        ..SessionRecord::default()
    };

    let full = transcript::render(&of(std::slice::from_ref(&record)), Verbosity::Full, false);
    let compact = transcript::render(&of(&[record]), Verbosity::Compact, false);

    assert_eq!(
        full,
        r#"Run 105
Session 1, started 2026-10-13 10:00:00 UTC
 0:01  Other: {"data":"x","type":"mystery"}
 0:02  Read(a.png) → 0 lines
         Input: {
           "file_path": "a.png"
         }
         Result: 
         Content: {"source":"png","type":"image"}
 0:02  Read(b.txt) → 2 lines
         Input: {
           "file_path": "b.txt"
         }
         Result: one
         two
 0:03  Other: {"tool_use_result":{"note":"shared"}}
 0:03  Worked, interrupted
"#
    );
    assert_eq!(
        compact,
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:02  Read(a.png) → 0 lines\n \
         0:02  Read(b.txt) → 2 lines\n \
         0:02  Worked, interrupted\n"
    );
}

/// A turn in which, between two of the agent's replies, Claude Code relays a
/// message mid-turn, its user entry `relayed`.
fn relaying(relayed: serde_json::Value) -> SessionRecord {
    let events = [
        json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
        json!({
            "type": "assistant",
            "timestamp": "2026-10-13T10:00:01Z",
            "message": {"content": [{"type": "text", "text": "Reading the issue."}]},
        }),
        relayed,
        json!({
            "type": "assistant",
            "timestamp": "2026-10-13T10:00:03Z",
            "message": {"content": [{"type": "text", "text": "Done."}]},
        }),
    ];
    SessionRecord {
        output: events.iter().map(|event| format!("{event}\n")).collect(),
        ..SessionRecord::default()
    }
}

/// The user text entry marked `isSynthetic` that Claude Code streamed in
/// `TURN_1`, saying `Also check the README.` at 10:00:02.
fn relayed_message() -> serde_json::Value {
    let mut relayed = linewright_core::testing::TURN_1
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|entry| entry["type"] == "user" && entry["isSynthetic"] == true)
        .unwrap();
    relayed["timestamp"] = json!("2026-10-13T10:00:02Z");
    relayed["message"]["content"][0]["text"] = json!("Also check the README.");
    relayed
}

#[test_log::test]
fn a_relayed_user_message_marked_synthetic_reads_as_any_other() {
    let marked = relayed_message();
    let mut unmarked = marked.clone();
    unmarked.as_object_mut().unwrap().remove("isSynthetic");

    for relayed in [marked, unmarked] {
        let record = relaying(relayed);
        assert_eq!(
            transcript::render(
                &of(std::slice::from_ref(&record)),
                Verbosity::Compact,
                false
            ),
            "Run 105\n\
             Session 1, started 2026-10-13 10:00:00 UTC\n \
             0:01  Reading the issue.\n \
             0:03  Done.\n \
             0:03  Worked, interrupted\n"
        );
        assert_eq!(
            transcript::render(&of(&[record]), Verbosity::Full, false),
            "Run 105\n\
             Session 1, started 2026-10-13 10:00:00 UTC\n \
             0:01  Reading the issue.\n \
             0:02  Context: Also check the README.\n \
             0:03  Done.\n \
             0:03  Worked, interrupted\n"
        );
    }
}

#[test_log::test]
fn json_gives_a_tool_call_null_for_what_it_holds_once_it_returns() {
    let record = SessionRecord {
        output: [
            json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
            json!({
                "type": "assistant",
                "timestamp": "2026-10-13T10:00:02Z",
                "message": {"content": [
                    {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "a.txt"}},
                    {"type": "tool_use", "id": "t2", "name": "Bash", "input": {"command": "cargo test"}},
                ]},
            }),
            json!({
                "type": "user",
                "timestamp": "2026-10-13T10:00:03Z",
                "message": {"content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": "one\ntwo"},
                ]},
            }),
        ]
        .iter()
        .map(|event| format!("{event}\n"))
        .collect(),
        ..SessionRecord::default()
    };
    let json = |verbosity| json_objects(&transcript::json_lines(&in_flight(&record), verbosity));
    let with_stamp = |line| {
        with_keys(
            line,
            json!({"session": 1, "at": "2026-10-13T10:00:02Z", "elapsed_seconds": 2, "depth": 0}),
        )
    };

    assert_eq!(
        json(Verbosity::Compact)[2..],
        [
            with_stamp(json!({
                "type": "tool",
                "tool_use_id": "t1",
                "tool": "Read",
                "argument": "a.txt",
                "account": "2 lines",
                "error": false,
            })),
            with_stamp(json!({
                "type": "tool",
                "tool_use_id": "t2",
                "tool": "Bash",
                "argument": "cargo test",
                "account": "running",
                "error": null,
            })),
        ]
    );
    assert_eq!(
        json(Verbosity::Full)[2..],
        [
            with_stamp(json!({
                "type": "tool",
                "tool_use_id": "t1",
                "tool": "Read",
                "argument": "a.txt",
                "account": "2 lines",
                "error": false,
                "input": {"file_path": "a.txt"},
                "result": "one\ntwo",
                "content": null,
                "details": null,
            })),
            with_stamp(json!({
                "type": "tool",
                "tool_use_id": "t2",
                "tool": "Bash",
                "argument": "cargo test",
                "account": "running",
                "error": null,
                "input": {"command": "cargo test"},
                "result": null,
                "content": null,
                "details": null,
            })),
        ]
    );
}

/// `object` with the keys of `more` too.
fn with_keys(object: serde_json::Value, more: serde_json::Value) -> serde_json::Value {
    let (serde_json::Value::Object(mut object), serde_json::Value::Object(more)) = (object, more)
    else {
        panic!("only objects have keys");
    };
    object.extend(more);
    serde_json::Value::Object(object)
}

/// `record` as written up to the agent's first tool call, its result still
/// to come.
fn first_call_made(record: &SessionRecord) -> SessionRecord {
    let called = record.output.find(r#""type": "tool_use""#).unwrap();
    written(
        record,
        called + record.output[called..].find('\n').unwrap() + 1,
    )
}

fn written(record: &SessionRecord, bytes: usize) -> SessionRecord {
    SessionRecord {
        output: record.output[..bytes].to_string(),
        ..record.clone()
    }
}

fn text(lines: &[transcript::FollowedLine]) -> String {
    lines
        .iter()
        .map(|followed| transcript::render_line(&followed.line, Verbosity::Compact, false))
        .collect()
}

fn json(lines: &[transcript::FollowedLine]) -> Vec<serde_json::Value> {
    lines
        .iter()
        .filter_map(|followed| transcript::json_line(&followed.line))
        .map(|line| serde_json::from_str(&line).unwrap())
        .collect()
}

#[test_log::test]
fn following_shows_each_entry_once_it_is_written_and_each_tool_call_when_made_and_when_it_returns()
{
    let record = recorded();
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, Upto::default());
    let mut shown = vec![];
    let mut at_each_line = vec![];

    for (end, _) in record.output.match_indices('\n') {
        let lines = follower.update(&[written(&record, end + 1)]);
        at_each_line.push(text(&lines));
        shown.extend(lines);
    }
    shown.extend(follower.end(&[record]));

    assert_eq!(
        at_each_line[..4],
        [
            "Run 105\nSession 1, started 2026-10-13 10:09:08 UTC\n",
            "",
            " 0:03  Bash(ls; cat Dockerfile; ls deploy; cat deploy/Dockerfile 2>/dev/null; grep -n -i \"im…) → running\n",
            " 0:03  Bash(ls; cat Dockerfile; ls deploy; cat deploy/Dockerfile 2>/dev/null; grep -n -i \"im…) → exit 0, 19 lines\n",
        ]
    );
    assert_eq!(
        text(&shown),
        r###"Run 105
Session 1, started 2026-10-13 10:09:08 UTC
 0:03  Bash(ls; cat Dockerfile; ls deploy; cat deploy/Dockerfile 2>/dev/null; grep -n -i "im…) → running
 0:03  Bash(ls; cat Dockerfile; ls deploy; cat deploy/Dockerfile 2>/dev/null; grep -n -i "im…) → exit 0, 19 lines
 0:04  Thought for 1s
 0:14  Bash(which podman buildah nerdctl hadolint; ls /var/run/docker.sock 2>&1) → running
 0:14  Bash(which podman buildah nerdctl hadolint; ls /var/run/docker.sock 2>&1) → exit 2
 0:15  Skill(linewright:tdd) → running
 0:15  Skill(linewright:tdd) → loaded
 0:18  Can't build images here (no Docker), and the repo has no test seam for the Dockerfile, so I'll make the Dockerfile and README changes and check them by hand.
 0:27  Read(Dockerfile) → running
 0:27  Read(Dockerfile) → 16 lines
 0:35  Edit(Dockerfile) → running
 0:36  Edit(Dockerfile) → edited
 2:00  Agent(Standards review) → running
 2:02    Bash(git diff origin/main...HEAD --stat && git diff origin/main...HEAD && git log -1…) → running
 2:02    Bash(git diff origin/main...HEAD --stat && git diff origin/main...HEAD && git log -1…) → exit 0, 7 lines
 2:16  Agent(Standards review) → done, 2 tool uses, 16s
 2:45  Both reviews came back clean. One optional fix: the README and the image label use the serial comma differently. Making them match.
 2:59  {"outcome":"done","pr_title":"Ship gh and python3 in the base image","pr_body":"## Summary\n\nThe base image's `runtime` stage now installs `gh` from GitHub's apt repository and `python3` from Debian. `gh`'s keyring is checked against a pin
 2:59  Worked for 2m 59s
 3:22  Follow-up: Your answer did not parse as the result.
 3:25  Bash(git commit -qam "Ship gh and python3 in the base image…) → running
 3:25  Bash(git commit -qam "Ship gh and python3 in the base image…) → exit 0, 1 line
 3:28  {"outcome":"done","pr_title":"Ship gh and python3 in the base image","pr_body":"## Summary\n\nThe base image's `runtime` stage now installs `gh` from GitHub's apt repository and `python3` from Debian. `gh`'s keyring is checked against a pin
 3:28  Worked for 6s
"###
    );
}

#[test_log::test]
fn following_shows_the_same_lines_whatever_pieces_the_output_is_written_in() {
    let record = recorded();
    let follow = |ends: Vec<usize>| {
        let mut follower = Follower::new(item_run(105), Verbosity::Full, Upto::default());
        let mut shown = vec![];
        for end in ends {
            shown.extend(follower.update(&[written(&record, end)]));
        }
        shown.extend(follower.end(std::slice::from_ref(&record)));
        shown
    };
    let by_line = record.output.match_indices('\n').map(|(end, _)| end + 1);
    let by_chars = record.output.char_indices().map(|(i, _)| i).step_by(7);

    let at_once = follow(vec![]);
    let read_by_line = follow(by_line.collect());
    let read_by_chars = follow(by_chars.collect());

    assert_eq!(read_by_line, at_once);
    assert_eq!(read_by_chars, at_once);
    assert!(
        text(&at_once).contains(" 0:04  Thought for 1s\n         The listing has a Dockerfile.\n")
    );
    for transcript::FollowedLine { line, .. } in &at_once {
        let json = transcript::wire_line(line);
        assert_eq!(
            &serde_json::from_str::<transcript::Line>(&json).unwrap(),
            line,
            "{json}"
        );
    }
}

#[test_log::test]
fn following_after_a_line_gives_the_lines_after_it() {
    let record = recorded();
    let follow = |after| {
        let mut follower = Follower::new(item_run(105), Verbosity::Compact, after);
        follower.end(std::slice::from_ref(&record))
    };
    let all = follow(Upto::default());
    let at = |session, line| transcript::ReadTo { session, line };

    let after_the_third = follow(all[2].given.clone());
    let after_line_3 = follow(Upto::of([After::Read(at(1, 3))]));

    assert_eq!(after_the_third, all[3..]);
    assert_eq!(
        text(&after_line_3[..1]),
        " 0:03  Bash(ls; cat Dockerfile; ls deploy; cat deploy/Dockerfile 2>/dev/null; grep -n -i \"im…) → exit 0, 19 lines\n"
    );
}

#[test_log::test]
fn following_a_run_that_ends_shows_each_of_its_sessions_as_logs_does() {
    let record = recorded();
    let wrote_nothing = SessionRecord::default();
    let sessions = [wrote_nothing.clone(), record, wrote_nothing];
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, Upto::default());

    let mut shown = follower.update(&sessions[..1]);
    shown.extend(follower.update(&sessions[..2]));
    shown.extend(follower.end(&sessions));

    let headers = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|line| line.starts_with("Run ") || line.starts_with("Session "))
            .map(str::to_string)
            .collect()
    };
    let logs = transcript::render(&of(&sessions), Verbosity::Compact, false);

    assert_eq!(
        headers(&text(&shown)),
        [
            "Run 105",
            "Session 1",
            "Session 2, started 2026-10-13 10:09:08 UTC",
            "Session 3",
        ]
    );
    assert_eq!(headers(&text(&shown)), headers(&logs));
}

#[test_log::test]
fn following_shows_a_tool_call_as_running_as_soon_as_it_is_made() {
    let events = |events: &[serde_json::Value]| SessionRecord {
        output: events.iter().map(|event| format!("{event}\n")).collect(),
        ..SessionRecord::default()
    };
    let first = events(&[
        json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
        json!({
            "type": "assistant",
            "timestamp": "2026-10-13T10:00:02Z",
            "message": {"content": [
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "cargo test"}},
            ]},
        }),
    ]);
    let second = events(&[
        json!({"type": "linewright-turn", "started_at": "2026-10-13T11:00:00Z", "started_by": "brief"}),
        json!({
            "type": "assistant",
            "timestamp": "2026-10-13T11:00:05Z",
            "message": {"content": [{"type": "text", "text": "Starting over."}]},
        }),
    ]);
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, Upto::default());

    let one = text(&follower.update(std::slice::from_ref(&first)));
    let two = text(&follower.update(&[first, second]));
    let mut nothing = Follower::new(item_run(106), Verbosity::Compact, Upto::default());

    assert_eq!(
        one,
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:02  Bash(cargo test) → running\n"
    );
    assert_eq!(
        two,
        " 0:02  Bash(cargo test) → interrupted\n \
         0:02  Worked, interrupted\n\
         Session 2, started 2026-10-13 11:00:00 UTC\n \
         0:05  Starting over.\n"
    );
    assert_eq!(text(&nothing.update(&[])), "");
    assert_eq!(text(&nothing.end(&[])), "Run 106 (it started no session)\n");
}

#[test_log::test]
fn following_shows_a_tool_call_again_once_it_ends_in_the_background() {
    let record = SessionRecord {
        output: [
            json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
            json!({
                "type": "assistant",
                "timestamp": "2026-10-13T10:00:02Z",
                "message": {"content": [
                    {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "cargo test"}},
                ]},
            }),
            json!({
                "type": "user",
                "timestamp": "2026-10-13T10:00:04Z",
                "message": {"content": [
                    {"type": "tool_result", "tool_use_id": "t1", "content": "Moved to the background."},
                ]},
                "tool_use_result": {"backgroundTaskId": "b1"},
            }),
            json!({"type": "system", "subtype": "task_notification", "tool_use_id": "t1", "status": "completed"}),
        ]
        .iter()
        .map(|event| format!("{event}\n"))
        .collect(),
        ..SessionRecord::default()
    };
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, Upto::default());

    let lines = follower.end(&[record]);
    let shown = text(&lines);
    let ids: Vec<serde_json::Value> = json(&lines[2..])
        .into_iter()
        .map(|line| line["tool_use_id"].clone())
        .collect();

    assert_eq!(
        shown,
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:02  Bash(cargo test) → running\n \
         0:04  Bash(cargo test) → moved to the background\n \
         0:04  Bash(cargo test) → completed in the background\n \
         0:04  Worked, interrupted\n"
    );
    assert_eq!(ids, [json!("t1"), json!("t1"), json!("t1")]);
}

#[test_log::test]
fn json_ties_each_tool_call_and_sub_agent_object_to_the_agents_call_ids() {
    let tool_use = |id: &str, name: &str, input: serde_json::Value| json!({"type": "tool_use", "id": id, "name": name, "input": input});
    let result =
        |id: &str, text: &str| json!({"type": "tool_result", "tool_use_id": id, "content": text});
    let message = |kind: &str, parent: Option<&str>, content: Vec<serde_json::Value>| {
        json!({
            "type": kind,
            "timestamp": "2026-10-13T10:00:01Z",
            "parent_tool_use_id": parent,
            "message": {"content": content},
        })
    };
    let assistant = |parent, content| message("assistant", parent, content);
    let user = |parent, content| message("user", parent, content);
    let parallel_calls_with_a_nested_one_returning_out_of_order = [
        json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
        assistant(
            None,
            vec![
                tool_use("a1", "Agent", json!({"description": "Review"})),
                tool_use("b1", "Bash", json!({"command": "cargo test"})),
            ],
        ),
        user(
            Some("a1"),
            vec![json!({"type": "text", "text": "Review it."})],
        ),
        assistant(
            Some("a1"),
            vec![tool_use(
                "a2",
                "Agent",
                json!({"description": "Look deeper"}),
            )],
        ),
        assistant(
            Some("a2"),
            vec![
                json!({"type": "text", "text": "Reading."}),
                tool_use("r1", "Read", json!({"file_path": "a.rs"})),
            ],
        ),
        user(None, vec![result("b1", "ok")]),
        user(Some("a2"), vec![result("r1", "one")]),
        user(Some("a1"), vec![result("a2", "Fine.")]),
        user(None, vec![result("a1", "Clean.")]),
    ];
    let record = SessionRecord {
        output: parallel_calls_with_a_nested_one_returning_out_of_order
            .iter()
            .map(|event| format!("{event}\n"))
            .collect(),
        ..SessionRecord::default()
    };
    let summaries = |lines: Vec<serde_json::Value>| -> Vec<String> {
        lines
            .iter()
            .filter(|line| line.get("depth").is_some())
            .map(|line| {
                let field = |name| line.get(name).and_then(|id| id.as_str()).unwrap_or("-");
                format!(
                    "{} {} {} {}",
                    line["type"].as_str().unwrap(),
                    field("tool_use_id"),
                    field("parent_tool_use_id"),
                    field("account"),
                )
            })
            .collect()
    };
    let whole = |verbosity| {
        summaries(
            transcript::json_lines(&of(std::slice::from_ref(&record)), verbosity)
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect(),
        )
    };
    let followed = |verbosity| {
        let mut follower = Follower::new(item_run(105), verbosity, Upto::default());
        let mut shown = vec![];
        for (end, _) in record.output.match_indices('\n') {
            shown.extend(follower.update(&[written(&record, end + 1)]));
        }
        shown.extend(follower.end(std::slice::from_ref(&record)));
        summaries(json(&shown))
    };

    assert_eq!(
        whole(Verbosity::Compact),
        [
            "tool a1 - Clean.",
            "tool a2 a1 Fine.",
            "message - a2 -",
            "tool r1 a2 1 line",
            "tool b1 - exit 0, 1 line",
        ]
    );
    assert_eq!(
        whole(Verbosity::Full),
        [
            "tool a1 - Clean.",
            "context - a1 -",
            "tool a2 a1 Fine.",
            "message - a2 -",
            "tool r1 a2 1 line",
            "tool b1 - exit 0, 1 line",
        ]
    );
    assert_eq!(
        followed(Verbosity::Compact),
        [
            "tool a1 - running",
            "tool b1 - running",
            "tool a2 a1 running",
            "message - a2 -",
            "tool r1 a2 running",
            "tool b1 - exit 0, 1 line",
            "tool r1 a2 1 line",
            "tool a2 a1 Fine.",
            "tool a1 - Clean.",
        ]
    );
    assert_eq!(
        followed(Verbosity::Full),
        [
            "tool a1 - running",
            "tool b1 - running",
            "context - a1 -",
            "tool a2 a1 running",
            "message - a2 -",
            "tool r1 a2 running",
            "tool b1 - exit 0, 1 line",
            "tool r1 a2 1 line",
            "tool a2 a1 Fine.",
            "tool a1 - Clean.",
        ]
    );
}

#[test_log::test]
fn an_entry_that_says_no_time_shows_the_time_of_the_one_the_agent_wrote_before_it() {
    let shown = transcript::render(&of(&[recorded()]), Verbosity::Full, false);
    let mut follower = Follower::new(item_run(105), Verbosity::Full, Upto::default());
    let followed = text(&follower.end(&[recorded()]));

    let started = |text: &str| {
        text.lines()
            .find(|line| line.contains("Event: {\"description\":\"Standards review\""))
            .map(|line| line[..5].to_string())
    };
    assert_eq!(started(&shown).as_deref(), Some(" 2:00"));
    assert_eq!(started(&followed).as_deref(), Some(" 2:00"));
}

fn time(at: &str) -> Timestamp {
    at.parse().unwrap()
}

/// The record of a session whose maintenance command `command` started at
/// `start`, then, if it has, ended as `ended` gives, `(status, seconds)`,
/// having written `output`.
fn setting_up(
    start: &str,
    command: &str,
    ended: Option<(MaintenanceStatus, f64)>,
    output: &str,
) -> SessionRecord {
    let start = time(start);
    let mut events = transcript::maintenance_started(start, command) + "\n";
    let mut maintenance_output = None;
    if let Some((status, seconds)) = ended {
        let at = start
            + chrono::TimeDelta::from_std(std::time::Duration::from_secs_f64(seconds)).unwrap();
        events += &(transcript::maintenance_ended(at, status, seconds) + "\n");
        maintenance_output = Some(output.to_string());
    }
    SessionRecord {
        output: events,
        maintenance_output,
        ..SessionRecord::default()
    }
}

/// The recorded session after a maintenance command that succeeded, then one
/// whose maintenance command failed, recorded before its agent's first turn.
fn after_setting_up() -> [SessionRecord; 2] {
    let set_up = setting_up(
        "2026-10-13T10:08:56Z",
        "npm ci",
        Some((MaintenanceStatus::Exited(0), 12.4)),
        "added 3 packages\nin 12s\n",
    );
    [
        SessionRecord {
            output: set_up.output.clone() + &recorded().output,
            ..SessionRecord {
                maintenance_output: set_up.maintenance_output,
                ..recorded()
            }
        },
        setting_up(
            "2026-10-13T10:20:00Z",
            "npm ci",
            Some((MaintenanceStatus::Exited(1), 3.0)),
            "npm ERR! missing lockfile\n",
        ),
    ]
}

#[test_log::test]
fn a_maintenance_command_is_its_sessions_first_entry_at_its_start_with_its_output_only_in_full_or_when_it_failed()
 {
    let transcript = of(&after_setting_up());

    let compact = transcript::render(&transcript, Verbosity::Compact, false);
    let full = transcript::render(&transcript, Verbosity::Full, false);

    let compact: Vec<&str> = compact.lines().collect();
    assert_eq!(
        compact[..3],
        [
            "Run 105",
            "Session 1, started 2026-10-13 10:08:56 UTC",
            " 0:00  Maintenance: npm ci → exit 0, 12s",
        ]
    );
    assert!(compact[3].starts_with(" 0:15  Bash(ls;"), "{compact:#?}");
    assert_eq!(
        compact[compact.len() - 3..],
        [
            "Session 2, started 2026-10-13 10:20:00 UTC",
            " 0:00  Maintenance: npm ci → exit 1, 3s",
            "         npm ERR! missing lockfile",
        ]
    );
    let full: Vec<&str> = full.lines().collect();
    assert_eq!(
        full[2..5],
        [
            " 0:00  Maintenance: npm ci → exit 0, 12s",
            "         added 3 packages",
            "         in 12s",
        ]
    );
    assert!(full[5].starts_with(" 0:12  Implement: "), "{full:#?}");
}

#[test_log::test]
fn a_maintenance_command_shows_how_it_ended_and_its_output_unless_it_succeeded_or_was_cancelled() {
    let shown = |status| {
        let record = setting_up(
            "2026-10-13T10:00:00Z",
            "make deps",
            Some((status, 61.0)),
            "fetching\n",
        );
        let shown = transcript::render(&of(&[record]), Verbosity::Compact, false);
        shown.lines().skip(2).collect::<Vec<_>>().join("\n")
    };

    assert_eq!(
        shown(MaintenanceStatus::Signalled(9)),
        " 0:00  Maintenance: make deps → signal 9, 1m 1s\n         fetching"
    );
    assert_eq!(
        shown(MaintenanceStatus::TimedOut),
        " 0:00  Maintenance: make deps → timed out, 1m 1s\n         fetching"
    );
    assert_eq!(
        shown(MaintenanceStatus::Cancelled),
        " 0:00  Maintenance: make deps → cancelled, 1m 1s"
    );
}

#[test_log::test]
fn a_maintenance_command_shows_running_until_it_ends() {
    let running = setting_up("2026-10-13T10:00:00Z", "npm ci", None, "");
    let transcript = in_flight(&running);

    let shown = transcript::render(&transcript, Verbosity::Full, false);

    assert_eq!(
        shown,
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:00  Maintenance: npm ci → running\n"
    );
}

#[test_log::test]
fn json_gives_a_maintenance_command_with_its_account_and_output_null_until_it_has_ended() {
    let running = setting_up("2026-10-13T10:00:00Z", "npm ci", None, "");
    let [succeeded, failed] = after_setting_up();

    let json = |records: &[SessionRecord], verbosity| -> Vec<serde_json::Value> {
        transcript::json_lines(&of(records), verbosity)
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    };

    assert_eq!(
        json_objects(&transcript::json_lines(
            &in_flight(&running),
            Verbosity::Compact
        ))[2],
        json!({
            "type": "maintenance",
            "session": 1,
            "at": "2026-10-13T10:00:00Z",
            "elapsed_seconds": 0,
            "depth": 0,
            "command": "npm ci",
            "status": null,
            "duration_seconds": null,
            "output": null,
        })
    );
    for verbosity in [Verbosity::Compact, Verbosity::Full] {
        let lines = json(&[succeeded.clone(), failed.clone()], verbosity);
        assert_eq!(lines[1]["type"], "session");
        assert_eq!(
            lines[2],
            json!({
                "type": "maintenance",
                "session": 1,
                "at": "2026-10-13T10:08:56Z",
                "elapsed_seconds": 0,
                "depth": 0,
                "command": "npm ci",
                "status": {"exited": 0},
                "duration_seconds": 12.4,
                "output": "added 3 packages\nin 12s\n",
            })
        );
        assert_eq!(
            lines[lines.len() - 2..],
            [
                json!({"type": "session", "session": 2, "started_at": "2026-10-13T10:20:00Z"}),
                json!({
                    "type": "maintenance",
                    "session": 2,
                    "at": "2026-10-13T10:20:00Z",
                    "elapsed_seconds": 0,
                    "depth": 0,
                    "command": "npm ci",
                    "status": {"exited": 1},
                    "duration_seconds": 3.0,
                    "output": "npm ERR! missing lockfile\n",
                }),
            ]
        );
    }
    let timed_out = setting_up(
        "2026-10-13T10:00:00Z",
        "sleep 9",
        Some((MaintenanceStatus::TimedOut, 1.0)),
        "",
    );
    let timed_out = transcript::json_lines(&of(&[timed_out]), Verbosity::Compact);
    let line = timed_out.lines().nth(2).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(line).unwrap()["status"],
        "timed-out"
    );
    assert_eq!(
        transcript::render_line(
            &serde_json::from_str::<transcript::Line>(line).unwrap(),
            Verbosity::Compact,
            false
        ),
        " 0:00  Maintenance: sleep 9 → timed out, 1s\n"
    );
}

#[test_log::test]
fn following_gives_a_tool_call_as_the_object_it_has_running_then_the_one_it_has_ended() {
    let recorded = recorded();
    let running = first_call_made(&recorded);
    let snapshot = |record: &SessionRecord| -> Vec<serde_json::Value> {
        json_objects(&transcript::json_lines(&in_flight(record), Verbosity::Full))
            .into_iter()
            .filter(|line| line["type"] == "tool")
            .take(1)
            .collect()
    };
    let mut follower = Follower::new(item_run(105), Verbosity::Full, Upto::default());

    let mut followed = json(&follower.update(std::slice::from_ref(&running)));
    followed.extend(json(&follower.update(std::slice::from_ref(&recorded))));
    let first_call =
        followed.iter().find(|line| line["type"] == "tool").unwrap()["tool_use_id"].clone();
    let objects: Vec<serde_json::Value> = followed
        .into_iter()
        .filter(|line| line["tool_use_id"] == first_call)
        .collect();

    assert_eq!(objects.len(), 2, "{objects:#?}");
    assert_eq!(objects[0]["account"], "running");
    assert_eq!(objects[..1], snapshot(&running));
    let unstamped = |line: &serde_json::Value| {
        let mut line = line.clone();
        let fields = line.as_object_mut().unwrap();
        fields.remove("at");
        fields.remove("elapsed_seconds");
        line
    };
    assert_eq!(unstamped(&objects[1]), unstamped(&snapshot(&recorded)[0]));
}

#[test_log::test]
fn a_maintenance_line_ended_in_part_does_not_read() {
    let line = |ended| {
        serde_json::from_value::<transcript::Line>(with_keys(
            json!({
                "type": "maintenance",
                "session": 1,
                "at": "2026-10-13T10:00:00Z",
                "elapsed_seconds": 0,
                "depth": 0,
                "command": "npm ci",
            }),
            ended,
        ))
    };

    assert!(line(json!({"status": null, "duration_seconds": null, "output": null})).is_ok());
    assert!(line(json!({"status": {"exited": 0}, "duration_seconds": 1.0, "output": ""})).is_ok());
    for part in [
        json!({"status": {"exited": 0}, "duration_seconds": null, "output": null}),
        json!({"status": {"exited": 0}, "duration_seconds": 1.0, "output": null}),
        json!({"status": null, "duration_seconds": 1.0, "output": "added 3 packages\n"}),
    ] {
        assert!(line(part.clone()).is_err(), "{part}");
    }
}

#[test_log::test]
fn following_shows_a_maintenance_command_as_it_starts_and_again_at_its_end_with_its_account() {
    let [succeeded, failed] = after_setting_up();
    let started = succeeded.output.find('\n').unwrap() + 1;
    let ended = started + succeeded.output[started..].find('\n').unwrap() + 1;
    let running = SessionRecord {
        maintenance_output: None,
        ..written(&succeeded, started)
    };
    let follow = |after| Follower::new(item_run(105), Verbosity::Compact, after);
    let mut follower = follow(Upto::default());

    let before = follower.update(&[written(&running, 0)]);
    let once_started = follower.update(std::slice::from_ref(&running));
    let once_ended = follower.update(&[written(&succeeded, ended)]);
    let mut rest = follower.update(std::slice::from_ref(&succeeded));
    rest.extend(follower.end(&[succeeded.clone(), failed.clone()]));
    let all = [
        before.clone(),
        once_started.clone(),
        once_ended,
        rest.clone(),
    ]
    .concat();

    assert_eq!(text(&before), "Run 105\n");
    assert_eq!(
        text(&once_started),
        "Session 1, started 2026-10-13 10:08:56 UTC\n 0:00  Maintenance: npm ci → running\n"
    );
    assert_eq!(
        text(&all[3..4]),
        " 0:12  Maintenance: npm ci → exit 0, 12s\n"
    );
    assert!(
        text(&all[4..5]).starts_with(" 0:15  Bash(ls;"),
        "{}",
        text(&all)
    );
    assert_eq!(
        text(&rest[rest.len() - 3..]),
        "Session 2, started 2026-10-13 10:20:00 UTC\n \
         0:00  Maintenance: npm ci → running\n \
         0:03  Maintenance: npm ci → exit 1, 3s\n         \
         npm ERR! missing lockfile\n"
    );
    let at_once = follow(Upto::default()).end(&[succeeded.clone(), failed.clone()]);
    assert_eq!(all[1..], at_once[1..]);
    let after_running = follow(all[2].given.clone()).end(&[succeeded.clone(), failed.clone()]);
    assert_eq!(after_running, all[3..]);
    let read_to_it = transcript::ReadTo {
        session: 1,
        line: 1,
    };
    let after_read = follow(Upto::of([After::Read(read_to_it)])).end(&[succeeded, failed]);
    assert_eq!(after_read, all[3..]);
}

/// A maintenance command's output shows once it has ended, however its end is
/// read.
#[test_log::test]
fn a_maintenance_commands_output_is_read_once_its_end_is_even_when_a_read_stops_inside_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join(transcript::OUTPUT);
    let ended = transcript::maintenance_ended(
        time("2026-10-13T10:00:03Z"),
        MaintenanceStatus::Exited(1),
        3.0,
    ) + "\n";
    std::fs::write(
        dir.path().join(transcript::MAINTENANCE_OUTPUT),
        "npm ERR!\n",
    )
    .unwrap();
    std::fs::write(
        &output,
        transcript::maintenance_started(time("2026-10-13T10:00:00Z"), "npm ci")
            + "\n"
            + &ended[..5],
    )
    .unwrap();
    let mut record = SessionRecord::read(dir.path()).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&output)
        .unwrap();
    std::io::Write::write_all(&mut file, &ended.as_bytes()[5..]).unwrap();

    record.read_more(dir.path()).unwrap();

    assert_eq!(record.maintenance_output.as_deref(), Some("npm ERR!\n"));
    assert!(
        transcript::render(&of(&[record]), Verbosity::Compact, false)
            .ends_with(" 0:00  Maintenance: npm ci → exit 1, 3s\n         npm ERR!\n")
    );
}

/// The output of a session that starts a sub-agent which runs for 3h 2m 9s
/// and makes 3 tool calls, then answers.
fn with_a_sub_agent_of_3h_2m_9s() -> String {
    let message = |kind: &str, at: &str, content: serde_json::Value| json!({"type": kind, "timestamp": at, "message": {"content": content}});
    let mut returned = message(
        "user",
        "2026-10-13T13:02:11Z",
        json!([{"type": "tool_result", "tool_use_id": "a1", "content": "Clean."}]),
    );
    returned["tool_use_result"] = json!({
        "status": "completed",
        "totalDurationMs": 10_929_400,
        "totalToolUseCount": 3,
    });
    output_of(&[
        json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
        message(
            "assistant",
            "2026-10-13T10:00:02Z",
            json!([{"type": "tool_use", "id": "a1", "name": "Agent", "input": {"description": "Review"}}]),
        ),
        returned,
        message(
            "assistant",
            "2026-10-13T13:02:15Z",
            json!([{"type": "text", "text": "The review came back clean."}]),
        ),
    ])
}

#[test_log::test]
fn a_sub_agent_that_ran_for_hours_shows_how_long_as_a_duration_and_each_line_its_time_past_the_hour()
 {
    let record = SessionRecord {
        output: with_a_sub_agent_of_3h_2m_9s(),
        ..SessionRecord::default()
    };

    let shown = transcript::render(&of(&[record]), Verbosity::Compact, false);

    assert_eq!(
        shown,
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:02  Agent(Review) → done, 3 tool uses, 3h 2m\n\
         3:02:15  The review came back clean.\n\
         3:02:15  Worked, interrupted\n"
    );
}

#[test_log::test]
fn an_agent_call_that_returns_nothing_of_a_sub_agent_that_neither_finished_nor_went_on_is_done() {
    let message = |kind: &str, at: &str, content: serde_json::Value| json!({"type": kind, "timestamp": at, "message": {"content": content}});
    let record = SessionRecord {
        output: output_of(&[
            json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
            message(
                "assistant",
                "2026-10-13T10:00:02Z",
                json!([
                    {"type": "tool_use", "id": "a1", "name": "Agent", "input": {"description": "Review"}},
                    {"type": "tool_use", "id": "t1", "name": "Task", "input": {"description": "Test"}},
                ]),
            ),
            message(
                "user",
                "2026-10-13T10:00:05Z",
                json!([
                    {"type": "tool_result", "tool_use_id": "a1", "content": ""},
                    {"type": "tool_result", "tool_use_id": "t1", "content": " \n"},
                ]),
            ),
        ]),
        ..SessionRecord::default()
    };

    let shown = transcript::render(&of(&[record]), Verbosity::Compact, false);

    assert!(shown.contains("Agent(Review) → done\n"), "{shown}");
    assert!(shown.contains("Task(Test) → done\n"), "{shown}");
}

#[test_log::test]
fn a_run_that_started_no_session_says_so() {
    let transcript = Transcript {
        run: item_run(2),
        ..of(&[])
    };

    assert_eq!(
        transcript::render(&transcript, Verbosity::Compact, false),
        "Run 2 (it started no session)\n"
    );
    assert_eq!(
        transcript::json_lines(&transcript, Verbosity::Compact),
        "{\"type\":\"run\",\"run\":2,\"sessions\":0}\n"
    );
}

#[test_log::test]
fn following_a_session_yet_to_write_anything_shows_the_runs_header_once() {
    let record = recorded();
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, Upto::default());
    let third_line = record.output.match_indices('\n').nth(2).unwrap().0 + 1;

    let before = text(&follower.update(&[SessionRecord::default()]));
    let still = text(&follower.update(&[SessionRecord::default()]));
    let written = text(&follower.update(&[written(&record, third_line)]));

    assert_eq!(
        [before, still, written],
        [
            "Run 105\n".to_string(),
            String::new(),
            "Session 1, started 2026-10-13 10:09:08 UTC\n \
             0:03  Bash(ls; cat Dockerfile; ls deploy; cat deploy/Dockerfile 2>/dev/null; grep -n -i \"im…) → running\n"
                .to_string(),
        ]
    );
}

/// The lines of a session's clone that started being made at `start`, then,
/// if it has, ended `seconds` later with `error`, as `ended` gives them.
fn cloning(start: &str, ended: Option<(f64, Option<&str>)>) -> String {
    let start = time(start);
    let mut events = transcript::clone_started(start) + "\n";
    if let Some((seconds, error)) = ended {
        let at = start
            + chrono::TimeDelta::from_std(std::time::Duration::from_secs_f64(seconds)).unwrap();
        events += &(transcript::clone_ended(at, seconds, error) + "\n");
    }
    events
}

/// The recorded session after its clone was made in 6.2 seconds and its
/// maintenance command succeeded, then a session whose clone could not be
/// made.
fn after_cloning() -> [SessionRecord; 2] {
    let [set_up, _] = after_setting_up();
    [
        SessionRecord {
            output: cloning("2026-10-13T10:08:50Z", Some((6.2, None))) + &set_up.output,
            ..set_up
        },
        SessionRecord {
            output: cloning(
                "2026-10-13T10:20:00Z",
                Some((
                    3.0,
                    Some("fetching origin: fatal: could not read from remote"),
                )),
            ),
            ..SessionRecord::default()
        },
    ]
}

#[test_log::test]
fn the_clone_is_its_sessions_first_entry_at_its_start_with_how_long_it_took_and_its_error_if_it_failed()
 {
    let transcript = of(&after_cloning());

    let shown = transcript::render(&transcript, Verbosity::Compact, false);

    let shown: Vec<&str> = shown.lines().collect();
    assert_eq!(
        shown[..4],
        [
            "Run 105",
            "Session 1, started 2026-10-13 10:08:50 UTC",
            " 0:00  Clone → 6s",
            " 0:06  Maintenance: npm ci → exit 0, 12s",
        ]
    );
    assert_eq!(
        shown[shown.len() - 3..],
        [
            "Session 2, started 2026-10-13 10:20:00 UTC",
            " 0:00  Clone → 3s",
            "         fetching origin: fatal: could not read from remote",
        ]
    );
    let coloured = transcript::render(&of(&after_cloning()[1..]), Verbosity::Compact, true);
    assert!(
        coloured.contains("\u{1b}[31mfetching origin: fatal: could not read from remote"),
        "{coloured:?}"
    );
}

#[test_log::test]
fn the_clone_shows_running_until_it_is_made() {
    let running = SessionRecord {
        output: cloning("2026-10-13T10:00:00Z", None),
        ..SessionRecord::default()
    };
    let transcript = in_flight(&running);

    let shown = transcript::render(&transcript, Verbosity::Full, false);

    assert_eq!(
        shown,
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:00  Clone → running\n"
    );
}

#[test_log::test]
fn json_gives_the_clone_with_how_long_it_took_and_its_error_null_until_it_is_made() {
    let running = SessionRecord {
        output: cloning("2026-10-13T10:00:00Z", None),
        ..SessionRecord::default()
    };
    let clone = |seconds: serde_json::Value, error: serde_json::Value, session, at| {
        json!({
            "type": "clone",
            "session": session,
            "at": at,
            "elapsed_seconds": 0,
            "depth": 0,
            "duration_seconds": seconds,
            "error": error,
        })
    };

    let running = json_objects(&transcript::json_lines(
        &in_flight(&running),
        Verbosity::Compact,
    ));
    let made = json_objects(&transcript::json_lines(
        &of(&after_cloning()),
        Verbosity::Full,
    ));

    assert_eq!(
        running[2],
        clone(json!(null), json!(null), 1, "2026-10-13T10:00:00Z")
    );
    assert_eq!(
        made[2],
        clone(json!(6.2), json!(null), 1, "2026-10-13T10:08:50Z")
    );
    assert_eq!(made[3]["type"], "maintenance");
    assert_eq!(
        made[made.len() - 1],
        clone(
            json!(3.0),
            json!("fetching origin: fatal: could not read from remote"),
            2,
            "2026-10-13T10:20:00Z"
        )
    );
    let line = serde_json::from_value::<transcript::Line>(made[made.len() - 1].clone()).unwrap();
    assert_eq!(
        transcript::render_line(&line, Verbosity::Compact, false),
        " 0:00  Clone → 3s\n         fetching origin: fatal: could not read from remote\n"
    );
    let error_alone = with_keys(
        clone(json!(null), json!("cancelled"), 1, "2026-10-13T10:00:00Z"),
        json!({}),
    );
    assert!(serde_json::from_value::<transcript::Line>(error_alone).is_err());
}

#[test_log::test]
fn following_gives_the_clone_as_it_starts_and_again_once_it_ends() {
    let [made, failed] = after_cloning();
    let started = made.output.find('\n').unwrap() + 1;
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, Upto::default());

    let once_started = follower.update(&[written(&made, started)]);
    let mut rest = follower.update(std::slice::from_ref(&made));
    rest.extend(follower.end(&[made, failed]));

    assert_eq!(
        text(&once_started),
        "Run 105\n\
         Session 1, started 2026-10-13 10:08:50 UTC\n \
         0:00  Clone → running\n"
    );
    let objects = json(&[once_started, rest.clone()].concat());
    let clones: Vec<&serde_json::Value> = objects
        .iter()
        .filter(|line| line["type"] == "clone" && line["session"] == 1)
        .collect();
    assert_eq!(clones.len(), 2, "{objects:#?}");
    assert_eq!(clones[0]["duration_seconds"], json!(null));
    assert_eq!(clones[1]["duration_seconds"], json!(6.2));
    assert_eq!(clones[1]["elapsed_seconds"], json!(6));
    assert_eq!(
        text(&rest[..2]),
        " 0:06  Clone → 6s\n 0:06  Maintenance: npm ci → running\n"
    );
    assert_eq!(
        text(&rest[rest.len() - 3..]),
        "Session 2, started 2026-10-13 10:20:00 UTC\n \
         0:00  Clone → running\n \
         0:03  Clone → 3s\n         \
         fetching origin: fatal: could not read from remote\n"
    );
}

/// A session that started at 10:00:00 with a turn whose `Bash` call `t1`,
/// made at 10:00:02, is followed by `events`.
fn calling(events: &[serde_json::Value]) -> SessionRecord {
    let mut all = vec![
        json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
        json!({
            "type": "assistant",
            "timestamp": "2026-10-13T10:00:02Z",
            "message": {"content": [
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "cargo test"}},
            ]},
        }),
    ];
    all.extend_from_slice(events);
    SessionRecord {
        output: output_of(&all),
        ..SessionRecord::default()
    }
}

fn session_ended(at: &str) -> serde_json::Value {
    serde_json::from_str(&transcript::session_ended(time(at))).unwrap()
}

#[test_log::test]
fn a_tool_call_its_session_ends_first_shows_interrupted_where_it_showed_running() {
    let known = calling(&[session_ended("2026-10-13T10:00:09Z")]);
    let unknown = calling(&[]);

    for (record, turns_end) in [
        (known, " 0:09  Worked for 9s, interrupted\n"),
        (unknown, " 0:02  Worked, interrupted\n"),
    ] {
        let shown = transcript::render(&of(&[record]), Verbosity::Compact, false);

        assert_eq!(
            shown,
            "Run 105\n\
             Session 1, started 2026-10-13 10:00:00 UTC\n \
             0:02  Bash(cargo test) → interrupted\n"
                .to_string()
                + turns_end
        );
    }
}

fn returned(at: &str, result: &serde_json::Value) -> serde_json::Value {
    json!({
        "type": "user",
        "timestamp": at,
        "message": {"content": [
            {"type": "tool_result", "tool_use_id": "t1", "content": "Done."},
        ]},
        "tool_use_result": result.clone(),
    })
}

/// How long the call `t1` that `record` makes lasted, as much of it
/// `written`.
fn call_lasted(record: &SessionRecord, written: Written) -> Option<Lasted> {
    let first = Place::Entry(EntryAt {
        turn: 0,
        path: vec![0],
    });
    transcript::parse(record, written).lasted(&first)
}

#[test_log::test]
fn a_tool_call_runs_until_it_returns_or_ends_in_the_background_or_its_session_ends() {
    let returned_at_5 = calling(&[returned("2026-10-13T10:00:05Z", &json!({}))]);
    let moved = returned("2026-10-13T10:00:03Z", &json!({"backgroundTaskId": "b1"}));
    let in_the_background = calling(std::slice::from_ref(&moved));
    let ended_in_the_background = calling(&[
        moved,
        json!({"type": "system", "subtype": "task_notification", "timestamp": "2026-10-13T10:00:12Z", "tool_use_id": "t1", "status": "completed"}),
    ]);
    let ended_at_9 = calling(&[session_ended("2026-10-13T10:00:09Z")]);
    let made = calling(&[]);

    assert_eq!(
        call_lasted(&returned_at_5, Written::Whole),
        Some(Lasted::Took { seconds: Some(3.0) })
    );
    assert_eq!(
        call_lasted(&in_the_background, Written::SoFar),
        Some(Lasted::Running {
            since: Some(time("2026-10-13T10:00:02Z"))
        })
    );
    assert_eq!(
        call_lasted(&ended_in_the_background, Written::Whole),
        Some(Lasted::Took {
            seconds: Some(10.0)
        })
    );
    assert_eq!(
        call_lasted(&ended_at_9, Written::SoFar),
        Some(Lasted::Interrupted { seconds: Some(7.0) })
    );
    assert_eq!(
        call_lasted(&made, Written::SoFar),
        Some(Lasted::Running {
            since: Some(time("2026-10-13T10:00:02Z"))
        })
    );
    assert_eq!(
        call_lasted(&made, Written::Whole),
        Some(Lasted::Interrupted { seconds: None })
    );
    assert_eq!(
        call_lasted(&in_the_background, Written::Whole),
        Some(Lasted::Interrupted { seconds: None })
    );
}

#[test_log::test]
fn the_clone_and_the_maintenance_command_last_until_they_end_or_their_session_does() {
    let cloned = SessionRecord {
        output: cloning("2026-10-13T10:00:00Z", Some((6.2, None))),
        ..SessionRecord::default()
    };
    let cloning_cut = SessionRecord {
        output: cloning("2026-10-13T10:00:00Z", None)
            + &transcript::session_ended(time("2026-10-13T10:00:04Z"))
            + "\n",
        ..SessionRecord::default()
    };
    let maintaining = setting_up("2026-10-13T10:00:00Z", "npm ci", None, "");
    let maintained = setting_up(
        "2026-10-13T10:00:00Z",
        "npm ci",
        Some((MaintenanceStatus::Exited(0), 12.4)),
        "",
    );
    let lasted =
        |record: &SessionRecord, whole, place| transcript::parse(record, whole).lasted(&place);

    assert_eq!(
        lasted(&cloned, Written::Whole, Place::Clone),
        Some(Lasted::Took { seconds: Some(6.2) })
    );
    assert_eq!(
        lasted(&cloning_cut, Written::SoFar, Place::Clone),
        Some(Lasted::Interrupted { seconds: Some(4.0) })
    );
    assert_eq!(
        lasted(&maintaining, Written::SoFar, Place::Maintenance),
        Some(Lasted::Running {
            since: Some(time("2026-10-13T10:00:00Z"))
        })
    );
    assert_eq!(
        lasted(&maintaining, Written::Whole, Place::Maintenance),
        Some(Lasted::Interrupted { seconds: None })
    );
    assert_eq!(
        lasted(&maintained, Written::Whole, Place::Maintenance),
        Some(Lasted::Took {
            seconds: Some(12.4)
        })
    );
}

#[test_log::test]
fn a_session_goes_on_until_it_ends_at_the_time_its_record_gives_if_any() {
    let going = transcript::parse(&calling(&[]), Written::SoFar);
    let not_known = transcript::parse(&calling(&[]), Written::Whole);
    let ended = transcript::parse(
        &calling(&[session_ended("2026-10-13T12:01:00Z")]),
        Written::Whole,
    );

    assert_eq!(going.end, End::Going);
    assert_eq!(going.waits, []);
    assert_eq!(not_known.end, End::NotKnown);
    assert_eq!(ended.end, End::At(time("2026-10-13T12:01:00Z")));
}

#[test_log::test]
fn a_wait_after_a_turn_the_harness_ended_comes_before_its_follow_up() {
    let follow_up = json!({"type": "linewright-turn", "started_at": "2026-10-13T12:00:01Z", "started_by": "follow-up"});
    let mut waited = calling(&[
        returned("2026-10-13T10:00:03Z", &json!({})),
        turn_ended("2026-10-13T10:00:04Z"),
        waiting("2026-10-13T10:00:05Z", "2026-10-13T12:00:00Z"),
        waited("2026-10-13T12:00:01Z"),
        follow_up,
        json!({
            "type": "assistant",
            "timestamp": "2026-10-13T12:00:06Z",
            "message": {"content": [{"type": "text", "text": "Done."}]},
        }),
        turn_ended("2026-10-13T12:00:07Z"),
        waiting_with_no_reset("2026-10-13T12:00:30Z"),
        session_ended("2026-10-13T12:01:00Z"),
    ]);
    waited.followups = vec!["The usage limit has reset.\n".into()];

    let ended = transcript::parse(&waited, Written::Whole);

    assert_eq!(
        ended.waits,
        [
            Wait {
                at: time("2026-10-13T10:00:05Z"),
                until: Some(time("2026-10-13T12:00:00Z")),
                end: End::At(time("2026-10-13T12:00:01Z")),
                place: WaitPlace::AfterTurn(0),
            },
            Wait {
                at: time("2026-10-13T12:00:30Z"),
                until: None,
                end: End::At(time("2026-10-13T12:01:00Z")),
                place: WaitPlace::AfterTurn(1),
            },
        ]
    );
    assert_eq!(
        ended.lasted_so_far(),
        Some(SessionLasted::Held { seconds: 34.0 }),
        "10:00:00 to 12:01:00, but for the waits of 1h 59m 56s and 30s"
    );
    assert_eq!(
        transcript::render(
            &of(std::slice::from_ref(&waited)),
            Verbosity::Compact,
            false
        ),
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:02  Bash(cargo test) → exit 0, 1 line\n \
         0:04  Worked for 3s\n \
         0:05  Waited 1h 59m for the usage limit\n\
         2:00:01  Follow-up: The usage limit has reset.\n\
         2:00:06  Done.\n\
         2:00:07  Worked for 5s\n\
         2:00:30  Waited 30s for the usage limit\n"
    );
    assert!(
        json_objects(&transcript::json_lines(&of(&[waited]), Verbosity::Full))
            .iter()
            .all(|line| line["type"] != "waited"),
        "a wait is Linewright's, as a turn's length is"
    );
}

/// A record kept before a wait could have no reset time.
#[test_log::test]
fn an_old_records_wait_reads_with_its_reset_time() {
    let record = calling(&[
        serde_json::json!({
            "type": "linewright-usage-limit",
            "at": "2026-10-13T10:00:05Z",
            "until": "2026-10-13T12:00:00Z",
        }),
        serde_json::json!({"type": "linewright-usage-limit-ended", "at": "2026-10-13T12:00:01Z"}),
    ]);

    let session = transcript::parse(&record, Written::Whole);

    assert_eq!(
        session.waits,
        [Wait {
            at: time("2026-10-13T10:00:05Z"),
            until: Some(time("2026-10-13T12:00:00Z")),
            end: End::At(time("2026-10-13T12:00:01Z")),
            place: WaitPlace::AfterTurn(0),
        }]
    );
}

fn waiting(at: &str, until: &str) -> serde_json::Value {
    serde_json::from_str(&transcript::usage_limit_waiting(
        time(at),
        Some(time(until)),
    ))
    .unwrap()
}

/// The line that says the session started at `at` to wait for the usage
/// limit, with no reset time.
fn waiting_with_no_reset(at: &str) -> serde_json::Value {
    serde_json::from_str(&transcript::usage_limit_waiting(time(at), None)).unwrap()
}

fn waited(at: &str) -> serde_json::Value {
    serde_json::from_str(&transcript::usage_limit_waited(time(at))).unwrap()
}

/// How long the session `record` holds has run, as much of it `written`.
fn session_lasted(record: &SessionRecord, written: Written) -> Option<SessionLasted> {
    transcript::parse(record, written).lasted_so_far()
}

#[test_log::test]
fn a_session_lasts_from_its_start_to_its_end_leaving_out_its_waits_for_the_usage_limit() {
    let ended_at_9 = calling(&[session_ended("2026-10-13T10:00:09Z")]);
    let waited_twice = calling(&[
        waiting("2026-10-13T10:00:05Z", "2026-10-13T12:00:00Z"),
        waited("2026-10-13T12:00:01Z"),
        waiting("2026-10-13T12:00:30Z", "2026-10-13T14:00:00Z"),
        session_ended("2026-10-13T12:01:00Z"),
    ]);

    assert_eq!(
        session_lasted(&ended_at_9, Written::Whole),
        Some(SessionLasted::Held { seconds: 9.0 })
    );
    assert_eq!(
        session_lasted(&waited_twice, Written::Whole),
        Some(SessionLasted::Held { seconds: 34.0 }),
        "5s, then 29s between the waits"
    );
}

#[test_log::test]
fn a_session_whose_end_is_not_known_lasts_to_its_last_entry() {
    let returned_at_5 = calling(&[returned("2026-10-13T10:00:05Z", &json!({}))]);
    let cut_off_waiting = calling(&[
        returned("2026-10-13T10:00:05Z", &json!({})),
        waiting("2026-10-13T10:00:06Z", "2026-10-13T12:00:00Z"),
    ]);
    let waited_between = calling(&[
        waiting("2026-10-13T10:00:03Z", "2026-10-13T12:00:00Z"),
        waited("2026-10-13T12:00:00Z"),
        returned("2026-10-13T12:00:05Z", &json!({})),
    ]);

    assert_eq!(
        session_lasted(&returned_at_5, Written::Whole),
        Some(SessionLasted::Held { seconds: 5.0 })
    );
    assert_eq!(
        session_lasted(&cut_off_waiting, Written::Whole),
        Some(SessionLasted::Held { seconds: 5.0 })
    );
    assert_eq!(
        session_lasted(&waited_between, Written::Whole),
        Some(SessionLasted::Held { seconds: 8.0 })
    );
}

#[test_log::test]
fn a_session_that_goes_on_lasts_to_now_and_holds_still_while_it_waits_for_the_usage_limit() {
    let going = calling(&[]);
    let after_a_wait = calling(&[
        waiting("2026-10-13T10:00:05Z", "2026-10-13T12:00:00Z"),
        waited("2026-10-13T10:00:15Z"),
    ]);
    let waiting_since_5 = calling(&[waiting("2026-10-13T10:00:05Z", "2026-10-13T12:00:00Z")]);
    let now = time("2026-10-13T10:01:00Z");

    let going = session_lasted(&going, Written::SoFar).unwrap();
    assert_eq!(
        going,
        SessionLasted::Going {
            since: time("2026-10-13T10:00:00Z")
        }
    );
    assert_eq!(going.seconds(now), 60.0);
    let after_a_wait = session_lasted(&after_a_wait, Written::SoFar).unwrap();
    assert_eq!(
        after_a_wait,
        SessionLasted::Going {
            since: time("2026-10-13T10:00:10Z")
        },
        "its start moved on by the 10s it waited"
    );
    assert_eq!(after_a_wait.seconds(now), 50.0);
    let waiting_since_5 = session_lasted(&waiting_since_5, Written::SoFar).unwrap();
    assert_eq!(waiting_since_5, SessionLasted::Held { seconds: 5.0 });
    assert_eq!(waiting_since_5.seconds(now), 5.0);
}

#[test_log::test]
fn a_session_with_no_start_has_no_duration() {
    let record = SessionRecord {
        output: output_of(&[session_ended("2026-10-13T10:00:09Z")]),
        ..SessionRecord::default()
    };

    assert_eq!(session_lasted(&record, Written::Whole), None);
}

#[test_log::test]
fn json_gives_an_interrupted_entry_the_account_interrupted_and_what_it_holds_as_if_running() {
    let call = calling(&[]);
    let clone = SessionRecord {
        output: cloning("2026-10-13T10:00:00Z", None),
        ..SessionRecord::default()
    };
    let maintenance = setting_up("2026-10-13T10:00:00Z", "npm ci", None, "");
    let entry =
        |record: &SessionRecord, transcript: fn(&SessionRecord) -> Transcript, verbosity| {
            let lines = transcript::json_lines(&transcript(record), verbosity);
            for line in lines.lines() {
                let read: transcript::Line = serde_json::from_str(line).unwrap();
                assert_eq!(transcript::json_line(&read), Some(format!("{line}\n")));
            }
            json_objects(&lines).swap_remove(2)
        };
    let ended = |record: &SessionRecord| of(std::slice::from_ref(record));

    for verbosity in [Verbosity::Compact, Verbosity::Full] {
        assert_eq!(
            entry(&call, ended, verbosity),
            with_keys(
                entry(&call, in_flight, verbosity),
                json!({"account": "interrupted"})
            )
        );
    }
    assert_eq!(
        entry(&clone, ended, Verbosity::Compact),
        with_keys(
            entry(&clone, in_flight, Verbosity::Compact),
            json!({"account": "interrupted"})
        )
    );
    assert_eq!(
        entry(&maintenance, ended, Verbosity::Full),
        with_keys(
            entry(&maintenance, in_flight, Verbosity::Full),
            json!({"account": "interrupted"})
        )
    );
}

#[test_log::test]
fn following_shows_each_entry_still_running_again_as_interrupted_once_its_session_ends() {
    let maintaining = cloning("2026-10-13T10:00:00Z", Some((2.0, None)))
        + &transcript::maintenance_started(time("2026-10-13T10:00:02Z"), "npm ci")
        + "\n";
    let cut = SessionRecord {
        output: maintaining + &transcript::session_ended(time("2026-10-13T10:00:30Z")) + "\n",
        ..SessionRecord::default()
    };
    let cloning_only = SessionRecord {
        output: cloning("2026-10-13T11:00:00Z", None),
        ..SessionRecord::default()
    };
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, Upto::default());

    let ended_itself = text(&follower.update(std::slice::from_ref(&cut)));
    let so_far = text(&follower.update(&[cut.clone(), cloning_only.clone()]));
    let run_ended = text(&follower.end(&[cut, cloning_only]));

    assert_eq!(
        ended_itself,
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:00  Clone → running\n \
         0:02  Clone → 2s\n \
         0:02  Maintenance: npm ci → running\n \
         0:30  Maintenance: npm ci → interrupted\n"
    );
    assert_eq!(
        so_far,
        "Session 2, started 2026-10-13 11:00:00 UTC\n \
         0:00  Clone → running\n"
    );
    assert_eq!(run_ended, " 0:00  Clone → interrupted\n");
}

fn turn_ended(at: &str) -> serde_json::Value {
    serde_json::from_str(&transcript::turn_ended_marker(time(at))).unwrap()
}

fn thinking_tokens() -> serde_json::Value {
    json!({"type": "system", "subtype": "thinking_tokens", "parent_tool_use_id": null})
}

/// An assistant event at `at` thinking `text`, of the sub-agent the call
/// `parent` started, if any.
fn thinking(at: &str, text: &str, parent: Option<&str>) -> serde_json::Value {
    json!({
        "type": "assistant",
        "timestamp": at,
        "parent_tool_use_id": parent,
        "message": {"content": [{"type": "thinking", "thinking": text, "signature": "s"}]},
    })
}

/// A session whose turn starts at 10:00:00, thinks with no text shown until
/// 10:00:04, starts a sub-agent at 10:00:05 and, while it works, runs `cargo
/// test` from 10:00:07 to 10:00:20. The sub-agent thinks until 10:00:25 and
/// returns at 10:00:30. The agent then thinks until 10:00:33, answers at
/// 10:00:34, and its output ends at 10:00:35.
fn thinking_between_calls() -> SessionRecord {
    let assistant = |at: &str, parent: Option<&str>, content: serde_json::Value| json!({"type": "assistant", "timestamp": at, "parent_tool_use_id": parent, "message": {"content": content}});
    let result = |at: &str, id: &str, text: &str| {
        json!({"type": "user", "timestamp": at, "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "content": text},
        ]}})
    };
    let events = [
        json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
        thinking_tokens(),
        thinking("2026-10-13T10:00:04Z", "", None),
        assistant(
            "2026-10-13T10:00:05Z",
            None,
            json!([{"type": "tool_use", "id": "a1", "name": "Agent", "input": {"description": "Review"}}]),
        ),
        assistant(
            "2026-10-13T10:00:07Z",
            None,
            json!([{"type": "tool_use", "id": "b1", "name": "Bash", "input": {"command": "cargo test"}}]),
        ),
        result("2026-10-13T10:00:20Z", "b1", "ok"),
        thinking("2026-10-13T10:00:25Z", "The diff is small.", Some("a1")),
        result("2026-10-13T10:00:30Z", "a1", "Clean."),
        thinking_tokens(),
        thinking("2026-10-13T10:00:33Z", "Both are done.", None),
        assistant(
            "2026-10-13T10:00:34Z",
            None,
            json!([{"type": "text", "text": "Done."}]),
        ),
        json!({"type": "result", "subtype": "success", "is_error": false, "result": "Done."}),
        turn_ended("2026-10-13T10:00:35Z"),
    ];
    SessionRecord {
        output: output_of(&events),
        ..SessionRecord::default()
    }
}

#[test_log::test]
fn a_thought_lasts_from_the_last_thing_before_it_in_its_agents_work_and_a_turn_ends_with_how_long_it_worked()
 {
    let shown = transcript::render(&of(&[thinking_between_calls()]), Verbosity::Compact, false);

    assert_eq!(
        shown,
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:04  Thought for 4s\n \
         0:05  Agent(Review) → Clean.\n \
         0:25    Thought for 20s\n \
         0:07  Bash(cargo test) → exit 0, 1 line\n \
         0:33  Thought for 3s\n \
         0:34  Done.\n \
         0:35  Worked for 34s\n"
    );
}

#[test_log::test]
fn in_full_a_thought_shows_its_text_and_json_gives_only_the_thinking_the_agent_gave() {
    let transcript = of(&[thinking_between_calls()]);

    let full = transcript::render(&transcript, Verbosity::Full, false);
    let json = |verbosity| {
        json_objects(&transcript::json_lines(&transcript, verbosity))
            .into_iter()
            .filter(|line| !matches!(line["type"].as_str(), Some("event" | "context")))
            .map(|line| {
                (
                    line["type"].clone(),
                    line["at"].clone(),
                    line["text"].clone(),
                )
            })
            .collect::<Vec<_>>()
    };

    assert!(
        full.contains(" 0:04  Thought for 4s\n 0:05  Agent(Review)"),
        "{full}"
    );
    assert!(
        full.contains(" 0:33  Thought for 3s\n         Both are done.\n"),
        "{full}"
    );
    let tool = |at: &str| (json!("tool"), json!(at), json!(null));
    let header = |kind: &str| (json!(kind), json!(null), json!(null));
    assert_eq!(
        json(Verbosity::Compact),
        [
            header("run"),
            header("session"),
            tool("2026-10-13T10:00:05Z"),
            tool("2026-10-13T10:00:07Z"),
            (
                json!("message"),
                json!("2026-10-13T10:00:34Z"),
                json!("Done.")
            ),
        ]
    );
    let thought = |at: &str, text: &str| (json!("thinking"), json!(at), json!(text));
    assert_eq!(
        json(Verbosity::Full),
        [
            header("run"),
            header("session"),
            tool("2026-10-13T10:00:05Z"),
            thought("2026-10-13T10:00:25Z", "The diff is small."),
            tool("2026-10-13T10:00:07Z"),
            thought("2026-10-13T10:00:33Z", "Both are done."),
            (
                json!("message"),
                json!("2026-10-13T10:00:34Z"),
                json!("Done.")
            ),
        ]
    );
}

#[test_log::test]
fn a_thought_its_turn_ends_first_is_interrupted_up_to_that_end_where_it_is_known() {
    let thinking_after_a_call = |end: &[serde_json::Value]| {
        let mut events = vec![
            returned("2026-10-13T10:00:03Z", &json!({})),
            thinking_tokens(),
            thinking_tokens(),
        ];
        events.extend_from_slice(end);
        calling(&events)
    };
    let refused = thinking_after_a_call(&[turn_ended("2026-10-13T10:00:10Z")]);
    let session_ended_first = thinking_after_a_call(&[session_ended("2026-10-13T10:00:20Z")]);
    let end_not_known = thinking_after_a_call(&[]);
    let cut = Place::Entry(EntryAt {
        turn: 0,
        path: vec![1],
    });
    let lasted = |record: &SessionRecord| transcript::parse(record, Written::Whole).lasted(&cut);
    let shown = |record: &SessionRecord| {
        let shown =
            transcript::render(&of(std::slice::from_ref(record)), Verbosity::Compact, false);
        let mut follower = Follower::new(item_run(105), Verbosity::Compact, Upto::default());
        let last_two = |text: &str| {
            let lines: Vec<&str> = text.lines().collect();
            lines[lines.len() - 2..].join("\n")
        };
        let followed = text(&follower.end(std::slice::from_ref(record)));
        assert_eq!(last_two(&followed), last_two(&shown));
        last_two(&shown)
    };

    assert_eq!(
        lasted(&refused),
        Some(Lasted::Interrupted { seconds: Some(7.0) })
    );
    assert_eq!(
        lasted(&session_ended_first),
        Some(Lasted::Interrupted {
            seconds: Some(17.0)
        })
    );
    assert_eq!(
        lasted(&end_not_known),
        Some(Lasted::Interrupted { seconds: None })
    );
    assert_eq!(
        shown(&refused),
        " 0:10  Thought for 7s, interrupted\n 0:10  Worked for 10s"
    );
    assert_eq!(
        shown(&session_ended_first),
        " 0:20  Thought for 17s, interrupted\n 0:20  Worked for 20s, interrupted"
    );
    assert_eq!(
        shown(&end_not_known),
        " 0:03  Thought, interrupted\n 0:03  Worked, interrupted"
    );
}

#[test_log::test]
fn a_turn_works_from_its_prompt_to_its_last_entry_once_it_ends() {
    let answered = returned("2026-10-13T10:00:05Z", &json!({}));
    let result =
        json!({"type": "result", "subtype": "success", "is_error": false, "result": "Done."});
    let worked_for =
        |record: SessionRecord, written| transcript::parse(&record, written).worked_for(0);

    assert_eq!(
        worked_for(
            calling(&[answered.clone(), turn_ended("2026-10-13T10:00:07Z")]),
            Written::SoFar
        ),
        Some(Lasted::Took { seconds: Some(5.0) }),
    );
    assert_eq!(
        worked_for(calling(&[answered.clone(), result]), Written::Whole),
        Some(Lasted::Interrupted { seconds: None }),
        "a result does not end a turn",
    );
    assert_eq!(worked_for(calling(&[answered]), Written::SoFar), None);
    assert_eq!(
        worked_for(
            calling(&[session_ended("2026-10-13T10:00:09Z")]),
            Written::Whole
        ),
        Some(Lasted::Interrupted { seconds: Some(9.0) }),
    );
    assert_eq!(
        worked_for(calling(&[]), Written::Whole),
        Some(Lasted::Interrupted { seconds: None }),
    );
}

#[test_log::test]
fn a_turn_whose_output_has_no_end_ends_as_the_next_turn_starts() {
    let follow_up = json!({"type": "linewright-turn", "started_at": "2026-10-13T11:00:00Z", "started_by": "follow-up"});
    let record = calling(&[returned("2026-10-13T10:00:05Z", &json!({})), follow_up]);

    let session = transcript::parse(&record, Written::SoFar);

    assert_eq!(
        session.turns[0].end,
        transcript::Course::Ended(time("2026-10-13T11:00:00Z"))
    );
    assert_eq!(
        session.worked_for(0),
        Some(Lasted::Took { seconds: Some(5.0) })
    );
}

#[test_log::test]
fn what_a_session_writes_before_its_first_turn_starts_is_no_entry() {
    let said = json!({
        "type": "assistant",
        "timestamp": "2026-10-13T10:00:02Z",
        "message": {"content": [{"type": "text", "text": "Hello."}]},
    });
    let record = SessionRecord {
        output: output_of(&[said]),
        ..SessionRecord::default()
    };

    let session = transcript::parse(&record, Written::Whole);

    assert!(session.turns.is_empty(), "{:?}", session.turns);
}

#[test_log::test]
fn a_turn_goes_on_from_its_prompt_until_it_ends() {
    let so_far = |events: &[serde_json::Value]| {
        transcript::parse(&calling(events), Written::SoFar).turn_so_far()
    };

    assert_eq!(
        so_far(&[returned("2026-10-13T10:00:05Z", &json!({}))]),
        Some(SessionLasted::Going {
            since: time("2026-10-13T10:00:00Z")
        })
    );
    assert_eq!(so_far(&[turn_ended("2026-10-13T10:00:07Z")]), None);
    assert_eq!(
        so_far(&[waiting_with_no_reset("2026-10-13T10:00:05Z")]),
        Some(SessionLasted::Held { seconds: 5.0 }),
        "it holds still while it waits in the turn"
    );
}

#[test_log::test]
fn following_shows_a_thought_once_it_ends_and_a_turns_length_once_it_ends() {
    let record = thinking_between_calls();
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, Upto::default());
    let mut at_each_line = vec![];

    for (end, _) in record.output.match_indices('\n') {
        at_each_line.push(text(&follower.update(&[written(&record, end + 1)])));
    }

    assert_eq!(
        at_each_line[..3],
        [
            "Run 105\nSession 1, started 2026-10-13 10:00:00 UTC\n",
            "",
            " 0:04  Thought for 4s\n",
        ]
    );
    assert_eq!(at_each_line.last().unwrap(), " 0:35  Worked for 34s\n");
}

#[test_log::test]
fn a_redacted_thought_shows_as_one_and_in_full_gives_the_agents_block() {
    let record = SessionRecord {
        output: output_of(&[
            json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
            json!({
                "type": "assistant",
                "timestamp": "2026-10-13T10:00:03Z",
                "message": {"content": [{"type": "redacted_thinking", "data": "x"}]},
            }),
            turn_ended("2026-10-13T10:00:04Z"),
        ]),
        ..SessionRecord::default()
    };
    let transcript = of(&[record]);

    let shown = |verbosity| transcript::render(&transcript, verbosity, false);
    let full_json = json_objects(&transcript::json_lines(&transcript, Verbosity::Full));

    assert!(
        shown(Verbosity::Compact).ends_with(" 0:03  Thought for 3s\n 0:04  Worked for 3s\n"),
        "{}",
        shown(Verbosity::Compact)
    );
    assert!(
        shown(Verbosity::Full).contains(
            " 0:03  Thought for 3s\n         Other: {\"data\":\"x\",\"type\":\"redacted_thinking\"}\n"
        ),
        "{}",
        shown(Verbosity::Full)
    );
    assert_eq!(
        full_json[2],
        json!({
            "type": "other",
            "session": 1,
            "at": "2026-10-13T10:00:03Z",
            "elapsed_seconds": 3,
            "depth": 0,
            "other": {"type": "redacted_thinking", "data": "x"},
        })
    );
}

#[test_log::test]
fn a_thought_whose_thinking_says_no_time_has_no_duration() {
    let record = calling(&[
        returned("2026-10-13T10:00:05Z", &json!({})),
        json!({
            "type": "assistant",
            "message": {"content": [{"type": "thinking", "thinking": "", "signature": "s"}]},
        }),
    ]);
    let thought = Place::Entry(EntryAt {
        turn: 0,
        path: vec![1],
    });

    assert_eq!(
        transcript::parse(&record, Written::SoFar).lasted(&thought),
        Some(Lasted::Took { seconds: None })
    );
}

/// A session whose call `t1` returns at 10:00:03, then thinks, waiting for
/// the usage limit from 10:00:04 to 11:00:04 with `waits` in between, until
/// 11:00:10, answers at 11:00:11 and ends its turn at 11:00:12.
fn waiting_in_a_thought(waits: &[serde_json::Value]) -> SessionRecord {
    let mut events = vec![
        returned("2026-10-13T10:00:03Z", &json!({})),
        thinking_tokens(),
    ];
    events.extend_from_slice(waits);
    events.extend([
        waited("2026-10-13T11:00:04Z"),
        thinking("2026-10-13T11:00:10Z", "Next.", None),
        json!({
            "type": "assistant",
            "timestamp": "2026-10-13T11:00:11Z",
            "message": {"content": [{"type": "text", "text": "Done."}]},
        }),
        turn_ended("2026-10-13T11:00:12Z"),
    ]);
    calling(&events)
}

#[test_log::test]
fn a_wait_inside_a_thought_comes_before_it_with_the_reset_time_stated_last_and_its_times_leave_it_out()
 {
    let restated = waiting_in_a_thought(&[
        waiting("2026-10-13T10:00:04Z", "2026-10-13T12:00:00Z"),
        waiting("2026-10-13T10:30:04Z", "2026-10-13T12:30:00Z"),
    ]);
    let thought = EntryAt {
        turn: 0,
        path: vec![1],
    };

    let session = transcript::parse(&restated, Written::Whole);

    assert_eq!(
        session.waits,
        [Wait {
            at: time("2026-10-13T10:00:04Z"),
            until: Some(time("2026-10-13T12:30:00Z")),
            end: End::At(time("2026-10-13T11:00:04Z")),
            place: WaitPlace::Before(thought.clone()),
        }]
    );
    assert_eq!(session.turns.len(), 1, "the wait does not end the turn");
    let stated_none_again = waiting_in_a_thought(&[
        waiting("2026-10-13T10:00:04Z", "2026-10-13T12:00:00Z"),
        waiting_with_no_reset("2026-10-13T10:30:04Z"),
    ]);
    assert_eq!(
        transcript::parse(&stated_none_again, Written::Whole).waits[0].until,
        Some(time("2026-10-13T12:00:00Z")),
        "a line that states no reset time leaves the one stated last"
    );
    assert_eq!(
        session.lasted(&Place::Entry(thought)),
        Some(Lasted::Took { seconds: Some(7.0) }),
        "10:00:03 to 11:00:10, but for the hour waited"
    );
    assert_eq!(
        session.worked_for(0),
        Some(Lasted::Took {
            seconds: Some(11.0)
        })
    );
    assert_eq!(
        transcript::render(&of(&[restated]), Verbosity::Compact, false),
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:02  Bash(cargo test) → exit 0, 1 line\n \
         0:04  Waited 1h for the usage limit\n\
         1:00:10  Thought for 7s\n\
         1:00:11  Done.\n\
         1:00:12  Worked for 11s\n"
    );
}

#[test_log::test]
fn a_call_a_wait_falls_inside_runs_but_for_the_wait_and_holds_still_while_it_goes_on() {
    let waiting = [waiting_with_no_reset("2026-10-13T10:00:03Z")];
    let after = [
        waiting_with_no_reset("2026-10-13T10:00:03Z"),
        waited("2026-10-13T10:10:03Z"),
    ];
    let returned_after = [
        waiting_with_no_reset("2026-10-13T10:00:03Z"),
        waited("2026-10-13T10:10:03Z"),
        returned("2026-10-13T10:10:05Z", &json!({})),
        thinking_tokens(),
        thinking("2026-10-13T10:10:08Z", "", None),
        turn_ended("2026-10-13T10:10:09Z"),
    ];

    assert_eq!(
        call_lasted(&calling(&waiting), Written::SoFar),
        Some(Lasted::Paused { seconds: 1.0 })
    );
    assert_eq!(
        call_lasted(&calling(&after), Written::SoFar),
        Some(Lasted::Running {
            since: Some(time("2026-10-13T10:10:02Z"))
        }),
        "its start moved on by the 10m waited"
    );
    assert_eq!(
        call_lasted(&calling(&returned_after), Written::Whole),
        Some(Lasted::Took { seconds: Some(3.0) })
    );
    let session = transcript::parse(&calling(&returned_after), Written::Whole);
    assert_eq!(
        session.waits[0].place,
        WaitPlace::Before(EntryAt {
            turn: 0,
            path: vec![1]
        }),
        "the first step after the wait"
    );
    assert_eq!(
        transcript::render(&of(&[calling(&returned_after)]), Verbosity::Compact, false),
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:02  Bash(cargo test) → exit 0, 1 line\n \
         0:03  Waited 10m for the usage limit\n\
         10:08  Thought for 3s\n\
         10:09  Worked for 8s\n"
    );
}

#[test_log::test]
fn a_wait_in_a_sub_agents_work_comes_before_its_step_under_the_call_that_started_it() {
    let record = SessionRecord {
        output: output_of(&[
            json!({"type": "linewright-turn", "started_at": "2026-10-13T10:00:00Z", "started_by": "brief"}),
            json!({
                "type": "assistant",
                "timestamp": "2026-10-13T10:00:02Z",
                "message": {"content": [
                    {"type": "tool_use", "id": "a1", "name": "Agent", "input": {"description": "Review"}},
                ]},
            }),
            waiting("2026-10-13T10:00:04Z", "2026-10-13T11:00:00Z"),
            waited("2026-10-13T10:30:04Z"),
            thinking("2026-10-13T10:30:06Z", "Small.", Some("a1")),
            json!({"type": "user", "timestamp": "2026-10-13T10:30:10Z", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "a1", "content": "Clean."},
            ]}}),
            turn_ended("2026-10-13T10:30:11Z"),
        ]),
        ..SessionRecord::default()
    };

    let session = transcript::parse(&record, Written::Whole);

    assert_eq!(
        session.waits[0].place,
        WaitPlace::Before(EntryAt {
            turn: 0,
            path: vec![0, 0]
        })
    );
    assert_eq!(
        session.lasted(&Place::Entry(EntryAt {
            turn: 0,
            path: vec![0]
        })),
        Some(Lasted::Took { seconds: Some(8.0) }),
        "10:00:02 to 10:30:10, but for the 30m waited"
    );
    assert_eq!(
        transcript::render(&of(&[record]), Verbosity::Compact, false),
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         0:02  Agent(Review) → Clean.\n \
         0:04    Waited 30m for the usage limit\n\
         30:06    Thought for 4s\n\
         30:11  Worked for 10s\n"
    );
}

#[test_log::test]
fn following_shows_each_wait_once_it_has_ended_where_logs_shows_it() {
    let answered_after_a_block = json!({
        "type": "assistant",
        "timestamp": "2026-10-13T11:00:06Z",
        "message": {"content": [
            {"type": "server_tool_use", "id": "s1"},
            {"type": "text", "text": "After."},
        ]},
    });
    let records = [
        waiting_in_a_thought(&[waiting("2026-10-13T10:00:04Z", "2026-10-13T12:00:00Z")]),
        calling(&[
            returned("2026-10-13T10:00:03Z", &json!({})),
            turn_ended("2026-10-13T10:00:04Z"),
            waiting("2026-10-13T10:00:05Z", "2026-10-13T12:00:00Z"),
            waited("2026-10-13T12:00:01Z"),
        ]),
        calling(&[
            returned("2026-10-13T10:00:03Z", &json!({})),
            waiting_with_no_reset("2026-10-13T10:00:04Z"),
            session_ended("2026-10-13T10:30:00Z"),
        ]),
        calling(&[
            returned("2026-10-13T10:00:03Z", &json!({})),
            waiting_with_no_reset("2026-10-13T10:00:04Z"),
            waited("2026-10-13T11:00:04Z"),
            answered_after_a_block,
        ]),
        calling(&[
            returned("2026-10-13T10:00:03Z", &json!({})),
            thinking_tokens(),
            waiting("2026-10-13T10:00:05Z", "2026-10-13T12:00:00Z"),
            waited("2026-10-13T12:00:00Z"),
            json!({"type": "linewright-turn", "started_at": "2026-10-13T12:00:00Z", "started_by": "follow-up"}),
        ]),
    ];

    for (record, verbosity) in records.into_iter().flat_map(|record| {
        [
            (record.clone(), Verbosity::Compact),
            (record, Verbosity::Full),
        ]
    }) {
        let mut follower = Follower::new(item_run(105), verbosity, Upto::default());
        let mut followed = String::new();
        for (end, _) in record.output.match_indices('\n') {
            followed += &text(&follower.update(&[written(&record, end + 1)]));
        }
        followed += &text(&follower.end(std::slice::from_ref(&record)));
        let but_the_call = |shown: &str| -> Vec<String> {
            shown
                .lines()
                .filter(|line| !line.contains("Bash(cargo test)") && !line.starts_with("       "))
                .map(str::to_string)
                .collect()
        };

        assert_eq!(
            but_the_call(&followed),
            but_the_call(&transcript::render(&of(&[record]), verbosity, false)),
            "followed, each wait shows where logs shows it"
        );
    }
}

/// A session that the stage `design` started and the stage `implement`
/// went on in, with a follow-up between, its record as the run shell
/// writes it in a directory of its own.
fn two_stages() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let marker = |at: &str, by| transcript::turn_marker(time(at), by) + "\n";
    let ended = |at: &str| transcript::turn_ended_marker(time(at)) + "\n";
    let output = [
        marker("2026-10-13T10:00:00Z", transcript::StartedBy::Brief),
        ended("2026-10-13T10:01:00Z"),
        marker("2026-10-13T10:02:00Z", transcript::StartedBy::FollowUp),
        ended("2026-10-13T10:03:00Z"),
        marker("2026-10-13T10:04:00Z", transcript::StartedBy::FollowUp),
        ended("2026-10-13T10:05:00Z"),
    ]
    .concat();
    let files = [
        (transcript::BRIEF, "# Design the issue\n\nIt is #12.\n"),
        (
            "followup-1.md",
            "Your final message could not be used: no outcome\n\nAnswer again.\n",
        ),
        ("followup-2.md", "# Implement the design\n\nIt is #12.\n"),
        (transcript::OUTPUT, &output),
    ];
    for (name, text) in files {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    transcript::record_prompt_stage(dir.path(), transcript::BRIEF, "design").unwrap();
    transcript::record_prompt_stage(dir.path(), "followup-2.md", "implement").unwrap();
    dir
}

#[test_log::test]
fn a_prompts_line_is_its_first_line_whatever_whitespace_comes_before_it_verbose_or_not() {
    let dir = two_stages();
    std::fs::write(
        dir.path().join("followup-2.md"),
        "\n  # Implement the design  \n\nIt is #12.\n",
    )
    .unwrap();
    let record = SessionRecord::read(dir.path()).unwrap();

    for verbosity in [Verbosity::Compact, Verbosity::Full] {
        let shown = transcript::render(&of(std::slice::from_ref(&record)), verbosity, false);

        assert!(
            shown.contains(" 4:00  Implement: # Implement the design\n"),
            "{verbosity:?}: {shown}"
        );
    }
}

#[test_log::test]
fn logs_begins_a_stages_prompt_with_the_stage_and_a_follow_up_with_follow_up_and_shows_the_first_only_verbose()
 {
    let dir = two_stages();
    let record = SessionRecord::read(dir.path()).unwrap();

    let compact = transcript::render(
        &of(std::slice::from_ref(&record)),
        Verbosity::Compact,
        false,
    );
    let full = transcript::render(&of(&[record]), Verbosity::Full, false);

    assert_eq!(
        compact,
        "Run 105\n\
         Session 1, started 2026-10-13 10:00:00 UTC\n \
         1:00  Worked\n \
         2:00  Follow-up: Your final message could not be used: no outcome\n \
         3:00  Worked\n \
         4:00  Implement: # Implement the design\n \
         5:00  Worked\n"
    );
    assert!(
        full.starts_with(
            "Run 105\n\
             Session 1, started 2026-10-13 10:00:00 UTC\n \
             0:00  Design: # Design the issue\n\
             \n       \
             It is #12.\n"
        ),
        "{full}"
    );
    assert!(
        full.contains(" 4:00  Implement: # Implement the design\n\n       It is #12.\n"),
        "{full}"
    );
}

#[test_log::test]
fn a_prompt_that_no_stage_sent_begins_with_prompt() {
    let dir = two_stages();
    std::fs::remove_file(dir.path().join(transcript::PROMPT_STAGES)).unwrap();
    let record = SessionRecord::read(dir.path()).unwrap();

    let full = transcript::render(&of(&[record]), Verbosity::Full, false);

    assert!(
        full.contains(" 0:00  Prompt: # Design the issue\n"),
        "{full}"
    );
}

/// A session's record whose output is `events`, each a line.
fn of_events(events: &[serde_json::Value]) -> SessionRecord {
    SessionRecord {
        output: output_of(events),
        ..SessionRecord::default()
    }
}

/// A turn started at `at`, by the brief or a follow-up as `by` says, with a
/// call of `cargo test` as the tool use `id`.
fn turn_calling(at: &str, by: &str, id: &str) -> [serde_json::Value; 2] {
    [
        json!({"type": "linewright-turn", "started_at": at, "started_by": by}),
        json!({
            "type": "assistant",
            "timestamp": at,
            "message": {"content": [
                {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": "cargo test"}},
            ]},
        }),
    ]
}

/// The implementer's session, which went on after the reviewer's, as its
/// record grows: first its first stage, ended, then its second stage's
/// turn and call.
fn gone_on() -> (SessionRecord, SessionRecord, SessionRecord) {
    let first = turn_calling("2026-10-14T12:00:05Z", "brief", "t1");
    let ended = json!({"type": "linewright-session-ended", "at": "2026-10-14T12:00:10Z"});
    let implemented = of_events(&[first[0].clone(), first[1].clone(), ended.clone()]);
    let again = turn_calling("2026-10-14T12:01:00Z", "follow-up", "t2");
    let reworking = of_events(&[
        first[0].clone(),
        first[1].clone(),
        ended,
        again[0].clone(),
        again[1].clone(),
    ]);
    let reviewed = of_events(&turn_calling("2026-10-14T12:00:30Z", "brief", "r1"));
    (implemented, reworking, reviewed)
}

#[test_log::test]
fn following_a_session_that_goes_on_after_a_later_one_shows_its_call_running_and_loses_no_line_written_in_halves()
 {
    let (implemented, reworking, reviewed) = gone_on();
    let working = |session| Live::InFlight {
        working: Some(session),
    };
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, Upto::default());
    follower.read(&[implemented.clone(), reviewed.clone()], working(2));
    follower.read(&[implemented, reviewed.clone()], working(1));
    let cut = reworking.output.len() - 20;

    let half = follower.read(&[written(&reworking, cut), reviewed.clone()], working(1));
    let whole = follower.read(&[reworking, reviewed], working(1));

    assert_eq!(
        text(&half),
        " 0:55  Follow-up: \n",
        "the call's line, being written, waits"
    );
    assert_eq!(text(&whole), " 0:55  Bash(cargo test) → running\n");
    assert_eq!(
        json(&whole)[0]["account"],
        "running",
        "as `logs --follow --json` gives it"
    );
}

#[test_log::test]
fn following_on_from_where_a_transcript_was_shown_gives_what_a_session_that_goes_on_after_a_later_one_writes()
 {
    let (implemented, reworking, reviewed) = gone_on();
    let working = Live::InFlight { working: Some(1) };
    let printed = Upto::of([
        After::Read(transcript::ReadTo {
            session: 1,
            line: implemented.output.lines().count(),
        }),
        After::Read(transcript::ReadTo {
            session: 2,
            line: reviewed.output.lines().count(),
        }),
    ]);
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, printed);

    let before = follower.read(&[implemented, reviewed.clone()], working);
    let after = follower.read(&[reworking, reviewed], working);

    assert_eq!(text(&before), "");
    assert_eq!(
        text(&after),
        " 0:55  Follow-up: \n 0:55  Bash(cargo test) → running\n"
    );
    let given = after.last().unwrap().given.to_string();
    assert_eq!(given, "1.5.1,2.2");
    assert_eq!(given.parse::<Upto>().unwrap(), after.last().unwrap().given);
}

#[test_log::test]
fn where_an_earlier_release_followed_a_transcript_to_takes_each_session_before_its_own_as_given() {
    let earlier: Upto = "2.2.1".parse().unwrap();
    let (implemented, _, reviewed) = gone_on();
    let mut follower = Follower::new(item_run(105), Verbosity::Compact, earlier);

    let shown = follower.read(&[implemented, reviewed], Live::Ended);

    assert_eq!(
        text(&shown),
        " 0:00  Bash(cargo test) → interrupted\n 0:00  Worked, interrupted\n",
        "nothing of the first session, and of the second, what came after the first \
         thing made at its second line"
    );
}
