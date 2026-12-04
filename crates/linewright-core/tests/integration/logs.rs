use linewright_core::domain::Number;
use linewright_core::logs::{self, LogsError, NoSuchRun, Which};
use linewright_core::runs::{Recorded, RunId, State};
use linewright_core::testing::logs::*;
use linewright_core::testing::*;
use linewright_core::transcript::{self, Verbosity};
use serde_json::json;

fn picked(recorded: &[Recorded], which: &Which) -> Result<String, NoSuchRun> {
    logs::pick(recorded, which).map(|run| run.id.to_string())
}

fn item(n: u64) -> Which {
    Which::Item(Number(n))
}

fn id(id: u64) -> RunId {
    RunId::new(id).unwrap()
}

fn in_flight(mut run: Recorded) -> Recorded {
    run.state = State::Working { session: None };
    run
}

#[test_log::test]
fn an_items_run_in_flight_is_the_one_shown() {
    let recorded = vec![
        run(1, Some(1), "2026-10-14T10:00:00Z", 1),
        in_flight(run(2, Some(1), "2026-10-14T11:00:00Z", 0)),
        run(3, Some(2), "2026-10-14T12:00:00Z", 1),
    ];

    assert_eq!(picked(&recorded, &item(1)).unwrap(), "2");
}

#[test_log::test]
fn the_run_that_works_on_an_item_is_shown_before_one_that_waits_on_it() {
    let mut at_wait = run(3, Some(1), "2026-10-14T12:00:00Z", 1);
    at_wait.state = State::Waiting;
    at_wait.pull = Some(Number(2));
    let working = in_flight(run(2, Some(2), "2026-10-14T11:00:00Z", 1));
    let later = run(4, Some(2), "2026-10-14T13:00:00Z", 1);

    assert_eq!(
        picked(&[at_wait.clone(), working, later.clone()], &item(2)).unwrap(),
        "2"
    );
    assert_eq!(picked(&[at_wait, later], &item(2)).unwrap(), "3");
}

#[test_log::test]
fn with_none_in_flight_the_latest_run_that_started_a_session_is_shown() {
    let recorded = vec![
        run(1, Some(1), "2026-10-14T10:00:00Z", 1),
        run(2, Some(1), "2026-10-14T11:00:00Z", 2),
        run(3, Some(1), "2026-10-14T12:00:00Z", 0),
        run(4, Some(2), "2026-10-14T13:00:00Z", 1),
    ];

    assert_eq!(picked(&recorded, &item(1)).unwrap(), "2");
}

#[test_log::test]
fn with_no_run_that_started_a_session_the_latest_run_is_shown() {
    let recorded = vec![
        run(1, Some(1), "2026-10-14T10:00:00Z", 0),
        run(2, Some(1), "2026-10-14T11:00:00Z", 0),
    ];

    assert_eq!(picked(&recorded, &item(1)).unwrap(), "2");
}

#[test_log::test]
fn a_named_run_is_the_one_shown() {
    let recorded = vec![
        run(1, Some(1), "2026-10-14T10:00:00Z", 1),
        run(2, Some(1), "2026-10-14T11:00:00Z", 1),
        run(3, None, "2026-10-14T12:00:00Z", 1),
    ];
    let named = |run: u64, of: Option<u64>| Which::Run {
        id: id(run),
        item: of.map(Number),
    };

    assert_eq!(picked(&recorded, &named(1, Some(1))).unwrap(), "1");
    assert_eq!(picked(&recorded, &named(3, None)).unwrap(), "3");
    assert_eq!(
        picked(&recorded, &named(9, None)),
        Err(NoSuchRun::NoRun(id(9)))
    );
    assert_eq!(
        picked(&recorded, &named(2, Some(2))),
        Err(NoSuchRun::NotOf {
            run: id(2),
            item: Number(2),
        })
    );
}

/// Runs on the issue #1, and on the pull request #3 that closes it.
fn ticket_and_pull() -> Vec<Recorded> {
    vec![
        run(1, Some(1), "2026-10-14T09:00:00Z", 1),
        run(2, Some(1), "2026-10-14T10:00:00Z", 1),
        run(3, Some(3), "2026-10-14T11:00:00Z", 1),
        in_flight(run(4, Some(3), "2026-10-14T11:30:00Z", 1)),
    ]
}

#[test_log::test]
fn a_pull_requests_runs_are_its_own() {
    let named = |run: u64| Which::Run {
        id: id(run),
        item: Some(Number(3)),
    };

    assert_eq!(picked(&ticket_and_pull(), &item(3)).unwrap(), "4");
    assert_eq!(picked(&ticket_and_pull(), &named(3)).unwrap(), "3");
    assert_eq!(
        picked(&ticket_and_pull(), &named(2)),
        Err(NoSuchRun::NotOf {
            run: id(2),
            item: Number(3),
        })
    );
}

#[test_log::test]
fn a_run_that_held_an_item_as_its_pull_request_is_among_its_runs() {
    let mut runs = ticket_and_pull();
    runs[1].pull = Some(Number(3));

    assert_eq!(
        picked(
            &runs,
            &Which::Run {
                id: id(2),
                item: Some(Number(3)),
            }
        )
        .unwrap(),
        "2"
    );
}

#[test_log::test]
fn a_tickets_runs_are_none_of_its_pull_requests() {
    assert_eq!(picked(&ticket_and_pull(), &item(1)).unwrap(), "2");
}

#[test_log::test]
fn an_item_with_no_runs_has_none_to_show() {
    let recorded = vec![run(1, Some(1), "2026-10-14T10:00:00Z", 1)];

    assert_eq!(
        picked(&recorded, &item(2)),
        Err(NoSuchRun::NoRuns(Number(2)))
    );
}

#[test_log::test(tokio::test)]
async fn a_run_recorded_before_sessions_kept_what_they_ran_with_shows_its_transcript() {
    let record = item_run_record(
        1,
        5,
        "rework",
        Some("done"),
        &json!(["sessions/5/rework-1"]),
    );
    let output = output_of(&[
        json!({"type": "linewright-turn", "started_at": "2026-10-14T12:00:05Z", "started_by": "brief"}),
        json!({
            "type": "assistant",
            "timestamp": "2026-10-14T12:00:09Z",
            "message": {"content": [{"type": "text", "text": "Renamed it."}]},
        }),
        json!({"type": "result", "subtype": "success", "is_error": false, "result": "Renamed it."}),
        json!({"type": "linewright-turn-ended", "at": "2026-10-14T12:00:09Z"}),
    ]);
    let (_base, work_dir) =
        work_dir_keeping(&[&record], &[("sessions/5/rework-1/output.jsonl", &output)]).await;

    let transcript = logs::answer(Some(&runs_in(&work_dir.resolve()).await), &item(5))
        .await
        .unwrap();

    assert_eq!(
        transcript::render(&transcript, Verbosity::Compact, false),
        "run: 1\n\
         session 1: started 2026-10-14 12:00:05 UTC\n \
         0:04  Renamed it.\n \
         0:04  worked for 4s\n"
    );
}

#[test_log::test(tokio::test)]
async fn a_named_run_whose_record_does_not_read_fails_saying_why() {
    let (_base, work_dir) = work_dir_holding(&[]);
    let runs = runs_in(&work_dir.resolve()).await;
    let unreadable_session = json!([{"dir": "sessions/1/implement-1", "model": 5}]);
    let record = item_run_record(1, 1, "implement", Some("done"), &unreadable_session);
    keep_record(&work_dir.resolve(), &serde_json::from_str(&record).unwrap()).await;
    let named = Which::Run {
        id: id(1),
        item: None,
    };

    let answered = logs::answer(Some(&runs), &named).await;

    let Err(LogsError::Other(e)) = answered else {
        panic!("not a failure to read: {answered:?}");
    };
    assert_eq!(
        format!("{e:#}"),
        format!(
            "reading the record of 1: reading the run 1: reading what the session in {} ran with: invalid type: integer `5`, expected a string at line 1 column 10",
            work_dir.resolve().join("sessions/1/implement-1").display()
        )
    );
}

#[test_log::test(tokio::test)]
async fn a_session_yet_to_write_anything_counts_as_started() {
    let record = item_run_record(1, 1, "triage", None, &json!(["sessions/1/triage-1"]));
    let (base, work_dir) = work_dir_keeping(&[&record], &[]).await;
    let repo_dir = base.path().join(REPO);
    std::fs::create_dir_all(repo_dir.join("sessions/1/triage-1")).unwrap();

    let transcript = logs::answer(Some(&runs_in(&work_dir.resolve()).await), &item(1))
        .await
        .unwrap();

    assert_eq!(
        transcript::render(&transcript, Verbosity::Compact, false),
        "run: 1\n"
    );
    assert_eq!(
        transcript::json_lines(&transcript, Verbosity::Compact),
        "{\"type\":\"run\",\"run\":1,\"sessions\":1}\n"
    );
    let answer = serde_json::to_string(&transcript).unwrap();
    assert_eq!(
        serde_json::from_str::<transcript::Transcript>(&answer).unwrap(),
        transcript,
        "the CLI reads `serve`'s answer of a transcript it shows nothing of"
    );
}

#[test_log::test]
fn the_cli_reads_a_transcript_in_flight_as_an_earlier_releases_serve_answered_it() {
    let earlier = |in_flight: serde_json::Value| {
        serde_json::from_value::<transcript::Transcript>(json!({
            "run": 1,
            "in_flight": in_flight,
            "sessions": [],
        }))
        .unwrap()
        .in_flight
        .unwrap()
        .read
        .to_string()
    };

    assert_eq!(earlier(json!("unread")), "");
    assert_eq!(
        earlier(json!({"read-to": {"session": 2, "line": 3}})),
        format!("1.{},2.3", usize::MAX),
        "every session before the one it was read to, whole"
    );
}

#[test_log::test(tokio::test)]
async fn every_session_but_the_one_a_run_in_flight_works_in_shows_a_call_that_never_returned_as_interrupted()
 {
    let made = |at: &str| {
        output_of(&[
            json!({"type": "linewright-turn", "started_at": at, "started_by": "brief"}),
            json!({
                "type": "assistant",
                "timestamp": at,
                "message": {"content": [
                    {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "cargo test"}},
                ]},
            }),
        ])
    };
    let shown = async |ending: Option<&str>| {
        let sessions = json!(["sessions/5/rework-1", "sessions/5/rework-1-2"]);
        let record = item_run_record(1, 5, "rework", ending, &sessions);
        let (_base, work_dir) = work_dir_keeping(
            &[&record],
            &[
                (
                    "sessions/5/rework-1/output.jsonl",
                    &made("2026-10-14T12:00:05Z"),
                ),
                (
                    "sessions/5/rework-1-2/output.jsonl",
                    &made("2026-10-14T12:00:30Z"),
                ),
            ],
        )
        .await;
        let transcript = logs::answer(Some(&runs_in(&work_dir.resolve()).await), &item(5))
            .await
            .unwrap();
        transcript::render(&transcript, Verbosity::Compact, false)
    };

    assert_eq!(
        shown(None).await,
        "run: 1\n\
         session 1: started 2026-10-14 12:00:05 UTC\n \
         0:00  Bash(cargo test) → interrupted\n \
         0:00  worked for, interrupted\n\
         session 2: started 2026-10-14 12:00:30 UTC\n \
         0:00  Bash(cargo test) → running\n"
    );
    assert_eq!(
        shown(Some("done")).await,
        "run: 1\n\
         session 1: started 2026-10-14 12:00:05 UTC\n \
         0:00  Bash(cargo test) → interrupted\n \
         0:00  worked for, interrupted\n\
         session 2: started 2026-10-14 12:00:30 UTC\n \
         0:00  Bash(cargo test) → interrupted\n \
         0:00  worked for, interrupted\n"
    );
}

/// The transcript of run 1 on #5, whose implementer's session, the first,
/// went on after the reviewer's, the second, and is at `last`, the stage
/// that it is at, in flight; each session has a call that has not
/// returned, and the first has a line still being written.
async fn gone_on_at(last: serde_json::Value) -> transcript::Transcript {
    let made = |at: &str| {
        output_of(&[
            json!({"type": "linewright-turn", "started_at": at, "started_by": "brief"}),
            json!({
                "type": "assistant",
                "timestamp": at,
                "message": {"content": [
                    {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "cargo test"}},
                ]},
            }),
        ])
    };
    let half_written = r#"{"type": "assistant", "timestamp": "2026-10-14T12:"#;
    let record = json!({
        "id": 1,
        "item": 5,
        "started_at": "2026-10-14T12:00:00Z",
        "outcome": "working",
        "stages": [
            {"stage": "implement", "ended_at": "2026-10-14T12:00:20Z"},
            {"stage": "review", "ended_at": "2026-10-14T12:00:40Z"},
            last,
        ],
        "sessions": ["sessions/5/implement-1", "sessions/5/review-1"],
    })
    .to_string();
    let (_base, work_dir) = work_dir_keeping(
        &[&record],
        &[
            (
                "sessions/5/implement-1/output.jsonl",
                &format!("{}{half_written}", made("2026-10-14T12:00:05Z")),
            ),
            (
                "sessions/5/review-1/output.jsonl",
                &made("2026-10-14T12:00:30Z"),
            ),
        ],
    )
    .await;
    logs::answer(Some(&runs_in(&work_dir.resolve()).await), &item(5))
        .await
        .unwrap()
}

#[test_log::test(tokio::test)]
async fn a_session_that_goes_on_after_a_later_one_shows_its_running_call_as_running_and_its_line_being_written_waits()
 {
    let transcript = gone_on_at(json!({"stage": "implement", "session": 1})).await;

    assert_eq!(
        transcript::render(&transcript, Verbosity::Compact, false),
        "run: 1\n\
         session 1: started 2026-10-14 12:00:05 UTC\n \
         0:00  Bash(cargo test) → running\n\
         session 2: started 2026-10-14 12:00:30 UTC\n \
         0:00  Bash(cargo test) → interrupted\n \
         0:00  worked for, interrupted\n"
    );
    let in_flight = transcript.in_flight.unwrap();
    assert_eq!(in_flight.working, Some(1));
    assert_eq!(
        in_flight.read.to_string(),
        "1.2,2.2",
        "each session is read to its whole lines"
    );
}

#[test_log::test(tokio::test)]
async fn a_run_in_flight_at_a_wait_shows_each_session_whole_but_a_line_being_written() {
    let transcript = gone_on_at(json!({"stage": "checks", "wait": true})).await;

    assert_eq!(
        transcript::render(&transcript, Verbosity::Compact, false),
        "run: 1\n\
         session 1: started 2026-10-14 12:00:05 UTC\n \
         0:00  Bash(cargo test) → interrupted\n \
         0:00  worked for, interrupted\n\
         session 2: started 2026-10-14 12:00:30 UTC\n \
         0:00  Bash(cargo test) → interrupted\n \
         0:00  worked for, interrupted\n"
    );
    assert_eq!(transcript.in_flight.unwrap().working, None);
}
