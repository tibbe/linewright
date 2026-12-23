use std::path::PathBuf;

use linewright_core::testing::*;
use linewright_shell::api::{self, Events, RequestError, ServerEvent};
use linewright_shell::testing::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};

/// A stand-in for `serve` on the socket of `REPO`, answering requests with
/// the bytes it is told to.
struct StandIn {
    dir: PathBuf,
    listener: UnixListener,
    _runtime_dir: tempfile::TempDir,
}

impl StandIn {
    fn bind() -> StandIn {
        let runtime_dir = tempfile::tempdir().unwrap();
        let dir = socket_dir_in(runtime_dir.path());
        std::fs::create_dir_all(&dir).unwrap();
        let listener = UnixListener::bind(api::socket_path(&dir, REPO)).unwrap();
        StandIn {
            dir,
            listener,
            _runtime_dir: runtime_dir,
        }
    }

    /// Accepts a request, writes `answer` and gives back the request's head
    /// with the connection, still open.
    async fn accepts_and_answers(&self, answer: &str) -> (String, UnixStream) {
        let (mut stream, _) = self.listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte).await.unwrap();
            head.push(byte[0]);
        }
        stream.write_all(answer.as_bytes()).await.unwrap();
        (String::from_utf8(head).unwrap(), stream)
    }
}

const EVENTS_HEAD: &str =
    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";

/// `text` as one chunk of a chunked body.
fn chunk(text: &str) -> String {
    format!("{:x}\r\n{text}\r\n", text.len())
}

const LAST_CHUNK: &str = "0\r\n\r\n";

fn event(id: Option<&str>, name: &str, data: &str) -> ServerEvent {
    ServerEvent {
        id: id.map(str::to_string),
        event: name.to_string(),
        data: data.to_string(),
    }
}

/// Opens `resource` with `method` on the stand-in's socket, while the
/// stand-in answers it with `answer`.
async fn open(
    stand_in: &StandIn,
    method: hyper::Method,
    resource: &str,
    last_id: Option<&str>,
    answer: &str,
) -> (Result<Events, RequestError>, String, UnixStream) {
    let (opened, (head, stream)) = tokio::join!(
        Events::open(&stand_in.dir, REPO, method, resource, last_id),
        stand_in.accepts_and_answers(answer),
    );
    (opened, head, stream)
}

/// Opens a GET of `/api/logs`, while the stand-in answers it with `answer`.
async fn get(stand_in: &StandIn, answer: &str) -> (Result<Events, RequestError>, UnixStream) {
    let (opened, _, stream) = open(stand_in, hyper::Method::GET, "/api/logs", None, answer).await;
    (opened, stream)
}

/// An answer of events whose body holds one event and does not end.
fn one_event_unended() -> String {
    format!("{EVENTS_HEAD}{}", chunk("event: line\ndata: a\n\n"))
}

#[test_log::test(tokio::test)]
async fn events_are_read_one_at_a_time_skipping_comments_until_the_stream_ends() {
    let stand_in = StandIn::bind();
    let answer = format!(
        "{EVENTS_HEAD}{}{}{}{}{LAST_CHUNK}",
        chunk("event: begun\ndata: {\"at\":1}\n\n"),
        chunk(": keep-alive\n\n"),
        chunk("id: 7\nevent: line\ndata: a\n"),
        chunk("data: b\n\ndata: plain\n\n"),
    );

    let (opened, head, _stream) = open(
        &stand_in,
        hyper::Method::POST,
        "/api/events",
        Some("6"),
        &answer,
    )
    .await;
    let mut events = opened.unwrap();
    let mut read = vec![];
    while let Some(event) = events.next().await.unwrap() {
        read.push(event);
    }

    assert!(head.starts_with("POST /api/events HTTP/1.1\r\n"), "{head}");
    assert!(
        head.to_lowercase().contains("\r\nlast-event-id: 6\r\n"),
        "{head}"
    );
    assert_eq!(
        read,
        [
            event(None, "begun", r#"{"at":1}"#),
            event(Some("7"), "line", "a\nb"),
            event(None, "message", "plain"),
        ]
    );
}

#[test_log::test(tokio::test)]
async fn an_error_event_fails_the_read_with_what_serve_said() {
    let stand_in = StandIn::bind();
    let answer = format!(
        "{EVENTS_HEAD}{}{}",
        chunk("event: line\ndata: a\n\n"),
        chunk("event: error\ndata: {\"error\":\"the run's log is gone\"}\n\n"),
    );

    let (opened, _stream) = get(&stand_in, &answer).await;
    let mut events = opened.unwrap();
    let first = events.next().await.unwrap();
    let second = events.next().await;

    assert_eq!(first, Some(event(None, "line", "a")));
    assert!(
        matches!(&second, Err(RequestError::Other(e))
            if e.to_string() == "`serve` could not go on: the run's log is gone"),
        "{second:?}"
    );
}

#[test_log::test(tokio::test)]
async fn serve_hanging_up_mid_stream_fails_the_read_as_a_hang_up() {
    let stand_in = StandIn::bind();

    let (opened, stream) = get(&stand_in, &one_event_unended()).await;
    let mut events = opened.unwrap();
    let first = events.next().await.unwrap();
    drop(stream);
    let second = events.next().await;

    assert_eq!(first, Some(event(None, "line", "a")));
    assert!(matches!(second, Err(RequestError::HungUp(_))), "{second:?}");
}

#[test_log::test(tokio::test)]
async fn dropping_the_events_hangs_up_the_request() {
    let stand_in = StandIn::bind();

    let (opened, mut stream) = get(&stand_in, &one_event_unended()).await;
    let mut events = opened.unwrap();
    events.next().await.unwrap();
    drop(events);
    let mut rest = Vec::new();
    let ended = stream.read_to_end(&mut rest).await;

    assert!(ended.is_ok_and(|_| rest.is_empty()), "{rest:?}");
}

#[test_log::test(tokio::test)]
async fn an_error_answer_fails_the_open_as_check_says() {
    let stand_in = StandIn::bind();
    let body = r#"{"error":"there is no run 7","missing":"run"}"#;
    let answer = format!(
        "HTTP/1.1 404 Not Found\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );

    let (opened, _stream) = get(&stand_in, &answer).await;

    assert!(
        matches!(&opened, Err(RequestError::NotFound(error)) if error == "there is no run 7"),
        "{:?}",
        opened.err()
    );
}

#[test_log::test(tokio::test)]
async fn an_answer_that_is_not_events_fails_the_open() {
    let stand_in = StandIn::bind();
    let answer = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}";

    let (opened, _stream) = get(&stand_in, answer).await;

    assert!(
        matches!(&opened, Err(RequestError::Other(e))
            if e.to_string() == "`serve` did not answer with events"),
        "{:?}",
        opened.err()
    );
}

#[test_log::test(tokio::test)]
async fn nothing_listening_fails_the_open_as_not_serving() {
    let runtime_dir = tempfile::tempdir().unwrap();

    let opened = Events::open(
        &socket_dir_in(runtime_dir.path()),
        REPO,
        hyper::Method::GET,
        "/api/logs",
        None,
    )
    .await;

    assert!(
        matches!(opened, Err(RequestError::NotServing { .. })),
        "{:?}",
        opened.err()
    );
}
