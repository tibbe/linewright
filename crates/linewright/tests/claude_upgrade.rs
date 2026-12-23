use std::path::Path;

use linewright_claude::PROGRAM;
use linewright_core::runs::RunId;
use linewright_core::testing::{TURN_1, TURN_2};
use linewright_core::transcript::{
    self, Record, SessionRecord, StartedBy, Transcript, Verbosity, Written,
};
use linewright_db::database::{Database, UpgradeSettings};

const SESSIONS: [&str; 2] = [
    "sessions/issue-105/20261013T100908Z-implement",
    "benchmark-runs/1/1/1/1/sessions/issue-105/20261013T100908Z-implement",
];

const LINEWRIGHTS_ALONE: &str = "sessions/issue-106/20261013T100000Z-implement/output.jsonl";

const SHOWN_BY_0_30: [(Verbosity, &str, &str); 2] = [
    (
        Verbosity::Compact,
        include_str!("../../linewright-claude/tests/fixtures/rendered/compact.txt"),
        include_str!("../../linewright-claude/tests/fixtures/rendered/compact.jsonl"),
    ),
    (
        Verbosity::Full,
        include_str!("../../linewright-claude/tests/fixtures/rendered/full.txt"),
        include_str!("../../linewright-claude/tests/fixtures/rendered/full.jsonl"),
    ),
];

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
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
