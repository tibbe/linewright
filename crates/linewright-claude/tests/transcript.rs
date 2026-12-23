//! Claude Code's stream, as Claude Code's harness writes it into a session's
//! output, read as a transcript.

use linewright_claude::PROGRAM;
use linewright_core::runs::RunId;
use linewright_core::transcript::{
    self, Record, SessionRecord, Thread, Transcript, Verbosity, Written,
};

const TURN_1: &str = include_str!("fixtures/turn-1.jsonl");
const TURN_2: &str = include_str!("fixtures/turn-2.jsonl");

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

fn as_written(turn: &str) -> String {
    transcript::as_records(turn, &mut *(PROGRAM.translator)())
}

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
