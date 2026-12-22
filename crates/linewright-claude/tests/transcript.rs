//! Claude Code's stream, as Claude Code's harness writes it into a session's
//! output, and as an upgrade from Linewright 0.30 rewrites what that release
//! kept, read as a transcript.

use std::path::Path;

use linewright_claude::PROGRAM;
use linewright_core::database::{Database, UpgradeSettings};
use linewright_core::runs::RunId;
use linewright_core::transcript::{
    self, Record, SessionRecord, StartedBy, Thread, Transcript, Verbosity, Written,
};

/// A recorded session's first turn, as Claude Code 2.1.287 streamed it,
/// among the lines Linewright 0.30 wrote around it.
const TURN_1: &str = include_str!("fixtures/turn-1.jsonl");
/// Its second turn.
const TURN_2: &str = include_str!("fixtures/turn-2.jsonl");

/// The recorded session as Linewright 0.30 showed it, read from its
/// stream: `logs`, `logs --verbose`, `logs --json` and `logs --json
/// --verbose`.
const SHOWN_BY_0_30: [(Verbosity, &str, &str); 2] = [
    (
        Verbosity::Compact,
        include_str!("fixtures/rendered/compact.txt"),
        include_str!("fixtures/rendered/compact.jsonl"),
    ),
    (
        Verbosity::Full,
        include_str!("fixtures/rendered/full.txt"),
        include_str!("fixtures/rendered/full.jsonl"),
    ),
];

/// `turn`, a turn's stream among Linewright's lines, as the harness writes
/// it: Linewright's lines as they are, and Claude Code's as the records a
/// fresh translator makes of them.
fn as_written(turn: &str) -> String {
    transcript::as_records(turn, &mut *(PROGRAM.translator)())
}

/// The recorded session's record, its output `output`.
fn recorded(output: String) -> SessionRecord {
    SessionRecord {
        output,
        brief: Some("/linewright:implement\n\n# Your task\n\nShip gh.\n".into()),
        followups: vec!["Your answer did not parse as the result.\n\nSend it again.\n".into()],
        stages: [(transcript::BRIEF.to_string(), "implement".to_string())].into(),
        worker: None,
        ran: None,
        maintenance_output: None,
    }
}

/// Asserts that the run of the session `record` shows as Linewright 0.30
/// showed the recorded session.
fn assert_shows_as_0_30_did(record: &SessionRecord) {
    let transcript = Transcript {
        run: RunId::new(105).unwrap(),
        in_flight: None,
        sessions: vec![transcript::parse(record, Written::Whole)],
    };
    for (verbosity, text, json) in SHOWN_BY_0_30 {
        assert_eq!(
            transcript::render(&transcript, verbosity, false),
            text,
            "{verbosity:?}"
        );
        assert_eq!(
            transcript::json_lines(&transcript, verbosity),
            json,
            "{verbosity:?}"
        );
    }
}

#[test_log::test]
fn a_recorded_session_written_as_records_shows_as_it_did_read_from_its_stream() {
    let output = [as_written(TURN_1), as_written(TURN_2)].concat();

    assert_shows_as_0_30_did(&recorded(output));
}

#[test_log::test]
fn a_message_relayed_mid_turn_is_context_whether_or_not_it_is_marked_synthetic() {
    let marked: serde_json::Value = TURN_1
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find(|event| event["type"] == "user" && event["isSynthetic"] == true)
        .unwrap();
    let mut unmarked = marked.clone();
    unmarked.as_object_mut().unwrap().remove("isSynthetic");

    for relayed in [marked, unmarked] {
        let records = (PROGRAM.translator)().line(&relayed.to_string());

        assert_eq!(
            records,
            [Record::Context {
                at: Some("2026-10-13T10:09:23.209Z".parse().unwrap()),
                thread: Thread::Main,
                text: relayed["message"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            }]
        );
    }
}

/// Where a session of a run and a session of a trial's run keep their
/// records in a work directory.
const SESSIONS: [&str; 2] = [
    "sessions/issue-105/20261013T100908Z-implement",
    "benchmark-runs/1/1/1/1/sessions/issue-105/20261013T100908Z-implement",
];

/// The output of a session of a run that holds Linewright's lines alone.
const LINEWRIGHTS_ALONE: &str = "sessions/issue-106/20261013T100000Z-implement/output.jsonl";

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test_log::test(tokio::test)]
async fn an_upgrade_from_0_30_rewrites_each_sessions_output_so_that_its_run_shows_as_before() {
    let work_dir = tempfile::tempdir().unwrap();
    Database::make_of_0_30(work_dir.path()).await;
    let kept_by_0_30 = [TURN_1, TURN_2].concat();
    for session in SESSIONS {
        write(
            &work_dir.path().join(session).join(transcript::OUTPUT),
            &kept_by_0_30,
        );
    }
    let at = |time: &str| time.parse().unwrap();
    let linewrights_alone: String = [
        transcript::clone_started(at("2026-10-13T10:00:00Z")),
        transcript::clone_ended(at("2026-10-13T10:00:03Z"), 3.0, None),
        transcript::maintenance_started(at("2026-10-13T10:00:03Z"), "npm ci"),
        transcript::maintenance_ended(
            at("2026-10-13T10:00:05Z"),
            transcript::MaintenanceStatus::Exited(0),
            2.0,
        ),
        transcript::turn_marker(at("2026-10-13T10:00:05Z"), StartedBy::Brief),
        transcript::usage_limit_waiting(
            at("2026-10-13T10:00:06Z"),
            Some(at("2026-10-13T11:00:00Z")),
        ),
        transcript::usage_limit_waited(at("2026-10-13T11:00:00Z")),
        transcript::turn_ended_marker(at("2026-10-13T11:00:01Z")),
        transcript::session_ended(at("2026-10-13T11:00:02Z")),
    ]
    .map(|line| line + "\n")
    .concat();
    let unclaimed = work_dir.path().join(LINEWRIGHTS_ALONE);
    write(&unclaimed, linewrights_alone.trim_end());
    let attached = work_dir
        .path()
        .join(SESSIONS[0])
        .join("attachments")
        .join(transcript::OUTPUT);
    let attachment = "{\"type\": \"user\"}\nnot JSON\n";
    write(&attached, attachment);

    Database::upgrade(
        work_dir.path(),
        &UpgradeSettings::translating(PROGRAM.translator),
    )
    .await
    .unwrap();

    for session in SESSIONS {
        let output =
            std::fs::read_to_string(work_dir.path().join(session).join(transcript::OUTPUT))
                .unwrap();
        assert!(
            output.lines().all(|line| Record::read(line).is_some()),
            "{session}: {output}"
        );
        assert_eq!(
            output.lines().next(),
            TURN_1.lines().next(),
            "{session}: Linewright's lines stay as they are"
        );
        assert_shows_as_0_30_did(&recorded(output));
    }
    assert_eq!(
        std::fs::read_to_string(&unclaimed).unwrap(),
        linewrights_alone,
        "a session's output of Linewright's lines alone stays as it is, \
         its last line ended"
    );
    assert_eq!(
        std::fs::read_to_string(&attached).unwrap(),
        attachment,
        "an attachment named as a session's output stays as it is"
    );
}
