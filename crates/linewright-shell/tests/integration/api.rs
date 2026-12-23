use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use axum::Router;
use axum::body::Bytes;
use axum::http::StatusCode;
use linewright_core::drain::{Asked, Timeout};
use linewright_core::ending::Ends;
use linewright_core::testing::*;
use linewright_db::testing::*;
use linewright_shell::api::{self, Api, ClaimError, RequestError, Sources};
use linewright_shell::testing::*;
use tokio_util::sync::CancellationToken;

/// The local API's router, driven in-process, over a work directory whose
/// database keeps each of `records`, a run's record in the form a run's
/// record file has.
struct Routed {
    router: Router,
    ends: Ends,
    stopping: CancellationToken,
    _work_dir: tempfile::TempDir,
}

impl Routed {
    async fn over(records: &[&str]) -> Routed {
        let (dir, work_dir) = work_dir_keeping(records, &[]).await;
        let sources = sources_before_polling(work_dir).await;
        let ends = sources.ends.clone();
        let stopping = CancellationToken::new();
        Routed {
            router: api::router(sources, stopping.clone()),
            ends,
            stopping,
            _work_dir: dir,
        }
    }

    async fn response(
        &self,
        method: hyper::Method,
        host: Option<&str>,
        path: &str,
    ) -> axum::response::Response {
        routed(&self.router, method, host, path).await
    }

    async fn answer(&self, method: hyper::Method, host: Option<&str>, path: &str) -> (u16, String) {
        status_and_body(self.response(method, host, path).await).await
    }
}

impl Drop for Routed {
    /// Ends the event streams.
    fn drop(&mut self) {
        self.stopping.cancel();
    }
}

/// The local API answers under `/api/`, and serves none of the web UI.
#[test_log::test(tokio::test)]
async fn the_api_answers_under_api_and_nothing_else() {
    let routed = Routed::over(&[]).await;
    let elsewhere = [
        (hyper::Method::GET, "/"),
        (hyper::Method::GET, "/items/1"),
        (hyper::Method::GET, "/events/items/1"),
        (hyper::Method::GET, "/server"),
        (hyper::Method::GET, "/assets/linewright.css"),
        (hyper::Method::GET, "/status"),
        (hyper::Method::GET, "/logs?item=1"),
        (hyper::Method::GET, "/logs/follow?item=1"),
        (hyper::Method::GET, "/stop"),
        (hyper::Method::POST, "/drain"),
    ];

    for (method, path) in elsewhere {
        let (status, body) = routed.answer(method, Some("localhost"), path).await;

        assert_eq!(status, 404, "{path}: {body}");
        assert_eq!(body, r#"{"error":"no such resource"}"#, "{path}");
    }
    let (status, body) = routed
        .answer(hyper::Method::GET, Some("localhost"), "/api/status")
        .await;
    assert_eq!(status, 200, "{body}");
}

/// The status answer holds the trials and scorers of benchmark runs in flight
/// as `serve` last published them.
#[test_log::test(tokio::test)]
async fn the_status_answer_holds_the_trials_and_scorers_serve_has_in_flight() {
    let (_dir, work_dir) = work_dir_keeping(&[], &[]).await;
    let (publish, links) = api::Publish::new();
    publish.benchmark_runs.shown(
        linewright_shell::benchmark_runs::runner::BenchmarkRunsShown {
            in_flight: 2,
            max_trials: 3,
            ..Default::default()
        },
    );
    let sources = Sources {
        benchmark_runs: links.benchmark_runs,
        failed_runs: links.failed_runs,
        ..sources_before_polling(work_dir).await
    };
    let router = api::router(sources, CancellationToken::new());

    let (status, body) = status_and_body(
        routed(
            &router,
            hyper::Method::GET,
            Some("localhost"),
            "/api/status",
        )
        .await,
    )
    .await;

    assert_eq!(status, 200, "{body}");
    let answer: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        answer["linewright"]["trials_in_flight"],
        serde_json::json!({"in_flight": 2, "max_trials": 3})
    );
}

#[test_log::test(tokio::test)]
async fn a_request_whose_host_is_not_local_is_refused() {
    let routed = Routed::over(&[]).await;

    for host in [Some("evil.example"), None] {
        let (status, body) = routed.answer(hyper::Method::GET, host, "/api/status").await;

        assert_eq!(status, 403, "{host:?}");
        assert_eq!(
            body, r#"{"error":"only requests whose `Host` is local are answered"}"#,
            "{host:?}"
        );
    }
}

#[test_log::test(tokio::test)]
async fn a_drain_whose_host_is_not_local_is_refused_and_changes_nothing() {
    let routed = Routed::over(&[]).await;

    let (status, _) = routed
        .answer(hyper::Method::POST, Some("evil.example"), "/api/drain")
        .await;

    assert_eq!(status, 403);
    assert!(!routed.ends.draining().is_cancelled());
    assert!(!routed.ends.stopping().is_cancelled());
}

#[test_log::test(tokio::test)]
async fn following_a_transcript_passes_through_a_proxy_unbuffered_unchanged_and_uncached() {
    let record = item_run_record(1, 1, "triage", Some("done"), &serde_json::json!([]));
    let routed = Routed::over(&[&record]).await;

    let response = routed
        .response(
            hyper::Method::GET,
            Some("localhost"),
            "/api/logs/follow?item=1",
        )
        .await;

    assert_eq!(response.status(), 200);
    assert_passes_through_a_proxy(response.headers());
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// Only the user `serve` runs as can open its socket.
#[test_log::test(tokio::test)]
async fn a_claim_lets_only_its_user_open_the_socket() {
    let runtime_dir = tempfile::tempdir().unwrap();
    let dir = socket_dir_in(runtime_dir.path());

    let _claimed = api::claim(&dir, REPO).unwrap();

    assert_eq!(mode(&dir), 0o700);
    assert_eq!(mode(&api::socket_path(&dir, REPO)), 0o600);
}

/// GitHub names repositories case-insensitively.
#[test_log::test]
fn a_repositorys_socket_is_the_same_whatever_the_case_of_its_name() {
    let dir = Path::new("/run/user/1000/linewright");

    assert_eq!(
        api::socket_path(dir, "Owner/Widgets"),
        api::socket_path(dir, "owner/widgets")
    );
    assert_ne!(
        api::socket_path(dir, "owner/gadgets"),
        api::socket_path(dir, "owner/widgets")
    );
}

#[test_log::test(tokio::test)]
async fn a_claim_is_held_until_the_api_stops_and_then_can_be_taken_again() {
    let runtime_dir = tempfile::tempdir().unwrap();
    let dir = socket_dir_in(runtime_dir.path());
    let (_work_dir, work_dir) = work_dir_holding(&[]);
    let api = Api::serve(
        api::claim(&dir, REPO).unwrap(),
        sources_before_polling(work_dir).await,
    );

    let claimed_while_served = api::is_claimed(&dir, REPO).unwrap();
    let second_claim = api::claim(&dir, REPO);
    api.stop().await;

    assert!(claimed_while_served);
    assert!(
        matches!(second_claim, Err(ClaimError::AlreadyServing { .. })),
        "the second claim was taken"
    );
    assert!(!api::socket_path(&dir, REPO).exists());
    let claimed_again = api::claim(&dir, REPO);
    assert!(claimed_again.is_ok(), "{:?}", claimed_again.err());
}

/// The socket directory under `runtime_dir`, made as a `serve` makes it:
/// open to its user only.
fn private_socket_dir(runtime_dir: &Path) -> std::path::PathBuf {
    let dir = socket_dir_in(runtime_dir);
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

/// The private directory a `serve` that was killed claimed, with the socket
/// and the lock it left behind.
fn left_by_a_killed_serve(runtime_dir: &Path) -> std::path::PathBuf {
    let dir = private_socket_dir(runtime_dir);
    let socket = api::socket_path(&dir, REPO);
    drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
    std::fs::write(socket.with_extension("lock"), "").unwrap();
    dir
}

#[test_log::test]
fn a_socket_a_killed_serve_left_behind_is_not_claimed() {
    let runtime_dir = tempfile::tempdir().unwrap();
    let dir = left_by_a_killed_serve(runtime_dir.path());

    assert!(api::socket_path(&dir, REPO).exists());
    assert!(!api::is_claimed(&dir, REPO).unwrap());
}

#[test_log::test]
fn nothing_is_claimed_where_no_serve_has_run() {
    let runtime_dir = tempfile::tempdir().unwrap();

    assert!(!api::is_claimed(&socket_dir_in(runtime_dir.path()), REPO).unwrap());
}

#[test_log::test(tokio::test)]
async fn a_socket_a_dead_serve_left_behind_does_not_block_a_new_one() {
    let runtime_dir = tempfile::tempdir().unwrap();
    let dir = left_by_a_killed_serve(runtime_dir.path());

    let claimed = api::claim(&dir, REPO);

    assert!(claimed.is_ok(), "{:?}", claimed.err());
}

#[test_log::test(tokio::test)]
async fn a_serve_starting_while_drain_looks_at_the_claim_takes_it_once_the_look_ends() {
    let runtime_dir = tempfile::tempdir().unwrap();
    let dir = private_socket_dir(runtime_dir.path());
    let held_as_drain_looks =
        std::fs::File::create(api::socket_path(&dir, REPO).with_extension("lock")).unwrap();
    held_as_drain_looks.lock_shared().unwrap();
    let mut looking = Some(held_as_drain_looks);
    let mut tries_again = 0;

    let claimed = api::claim_looking_again(&dir, REPO, || {
        tries_again += 1;
        looking.take();
        true
    });

    assert!(claimed.is_ok(), "{:?}", claimed.err());
    assert_eq!(tries_again, 1);
}

#[test_log::test(tokio::test)]
async fn a_claim_whose_lock_a_look_holds_for_longer_than_it_waits_fails_saying_so() {
    let runtime_dir = tempfile::tempdir().unwrap();
    let dir = private_socket_dir(runtime_dir.path());
    let lock_path = api::socket_path(&dir, REPO).with_extension("lock");
    let held_as_drain_looks = std::fs::File::create(&lock_path).unwrap();
    held_as_drain_looks.lock_shared().unwrap();

    let claimed = api::claim_looking_again(&dir, REPO, || false);

    let error = claimed.err().map(|e| e.to_string());
    assert_eq!(
        error.as_deref(),
        Some(
            format!(
                "{} stays locked, though not by a `serve`",
                lock_path.display()
            )
            .as_str()
        )
    );
}

#[test_log::test]
fn an_answer_naming_what_is_missing_is_missing_a_conflict_is_a_refusal_and_any_other_error_is_neither()
 {
    let missing = api::check(
        StatusCode::NOT_FOUND,
        &Bytes::from(r#"{"error":"there is no issue or pull request #7","missing":"item"}"#),
    );
    let no_resource = api::check(
        StatusCode::NOT_FOUND,
        &Bytes::from(r#"{"error":"no such resource"}"#),
    );
    let not_json = api::check(StatusCode::BAD_GATEWAY, &Bytes::from("Bad Gateway"));
    let refused = api::check(
        StatusCode::CONFLICT,
        &Bytes::from(r#"{"error":"A benchmark named board already exists."}"#),
    );

    assert!(
        matches!(&missing, Err(RequestError::NotFound(error)) if error == "there is no issue or pull request #7"),
        "{missing:?}"
    );
    assert!(
        matches!(&no_resource, Err(RequestError::Other(e))
            if e.to_string() == "`serve` answered 404 Not Found: no such resource"),
        "{no_resource:?}"
    );
    assert!(
        matches!(&not_json, Err(RequestError::Other(e))
            if e.to_string() == "`serve` answered 502 Bad Gateway: Bad Gateway"),
        "{not_json:?}"
    );
    assert!(
        matches!(&refused, Err(RequestError::Refused(error)) if error == "A benchmark named board already exists."),
        "{refused:?}"
    );
    assert!(api::check(StatusCode::OK, &Bytes::from("{}")).is_ok());
}

/// 3 with no `serve` running, 4 for no such item or run, and 1 for any other
/// error.
#[test_log::test]
fn each_refusal_exits_with_its_own_status() {
    let refusals = [
        (
            RequestError::NotServing {
                repo: REPO.into(),
                path: "/run/user/1000/linewright/x.sock".into(),
            },
            3,
        ),
        (RequestError::NotFound("there is no run 7".into()), 4),
        (
            RequestError::Refused("A benchmark named board already exists.".into()),
            1,
        ),
        (RequestError::HungUp(anyhow::anyhow!("hung up")), 1),
        (RequestError::Other(anyhow::anyhow!("failed")), 1),
    ];

    for (refusal, code) in refusals {
        assert_eq!(refusal.exit_code(), code, "{refusal:?}");
    }
}

/// A rebuild asked of a `serve` that is exiting is refused, saying so, as a
/// refusal that `lw` prints as it is.
#[test_log::test(tokio::test)]
async fn a_rebuild_asked_while_serve_exits_is_refused_saying_so() {
    let routed = Routed::over(&[]).await;

    let response = routed
        .response(
            hyper::Method::POST,
            Some("localhost"),
            "/api/environment/rebuild",
        )
        .await;
    let status = response.status();
    let (_, body) = status_and_body(response).await;

    assert_eq!(
        api::check(status, &Bytes::from(body.clone()))
            .map_err(|e| e.to_string())
            .unwrap_err(),
        "`serve` cannot rebuild: it is exiting",
        "{body}"
    );
}

/// A local API answering on a socket in a directory of its own, whose
/// `serve` ends as its `ends` have it.
struct OnSocket {
    api: Api,
    ends: Ends,
    since: linewright_core::domain::Timestamp,
    dir: std::path::PathBuf,
    _runtime_dir: tempfile::TempDir,
    _work_dir: tempfile::TempDir,
}

impl OnSocket {
    async fn serve() -> OnSocket {
        let runtime_dir = tempfile::tempdir().unwrap();
        let dir = socket_dir_in(runtime_dir.path());
        let (work_dir, repo_work_dir) = work_dir_holding(&[]);
        let sources = sources_before_polling(repo_work_dir).await;
        let (ends, since) = (sources.ends.clone(), sources.serving.since);
        OnSocket {
            api: Api::serve(api::claim(&dir, REPO).unwrap(), sources),
            ends,
            since,
            dir,
            _runtime_dir: runtime_dir,
            _work_dir: work_dir,
        }
    }

    async fn drain_events(&self, asked: &Asked) -> api::Events {
        api::Events::open(
            &self.dir,
            REPO,
            hyper::Method::POST,
            &format!("/api/drain?{}", api::query_string(asked)),
            None,
        )
        .await
        .unwrap()
    }
}

#[test_log::test(tokio::test)]
async fn a_drain_is_answered_first_with_the_drain_taken() {
    let serve = OnSocket::serve().await;

    let mut events = serve.drain_events(&Asked::default()).await;
    let first = events.next().await.unwrap().unwrap();

    assert_eq!(first.event, "taken");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&first.data).unwrap(),
        serde_json::json!({
            "was": "serving",
            "serving_since": serve.since,
            "runs": [],
        })
    );
    drop(events);
    serve.api.stop().await;
}

#[test_log::test(tokio::test)]
async fn a_drain_that_becomes_a_stop_at_its_deadline_says_so_and_ends() {
    use linewright_core::ending::Event;
    let serve = OnSocket::serve().await;
    let mut events = serve
        .drain_events(&Asked {
            timeout: Some(Timeout::parse("1m").unwrap()),
        })
        .await;
    let taken = events.next().await.unwrap().unwrap();

    let deadline = serve.ends.deadline().unwrap();
    serve.ends.on(Event::Deadline(deadline));
    let stop = events.next().await.unwrap().unwrap();
    let after = events.next().await.unwrap();

    assert_eq!(taken.event, "taken");
    assert_eq!(
        (stop.event.as_str(), stop.data.as_str()),
        ("stop", r#""deadline""#)
    );
    assert_eq!(after, None);
    serve.api.stop().await;
}

#[test_log::test(tokio::test)]
async fn a_drain_taken_while_stopping_says_no_stop_and_ends_once_serve_stops_answering() {
    use linewright_core::ending::{Event, Signal};
    let serve = OnSocket::serve().await;
    serve.ends.on(Event::Signal(Signal::Quit));
    let mut events = serve.drain_events(&Asked::default()).await;
    let taken = events.next().await.unwrap().unwrap();

    let stopped = tokio::spawn(serve.api.stop());
    let after = events.next().await.unwrap();

    assert_eq!(taken.event, "taken");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&taken.data).unwrap()["was"],
        "stopping"
    );
    assert_eq!(after, None);
    stopped.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_drain_whose_serve_stops_answering_without_a_stop_says_no_stop() {
    let serve = OnSocket::serve().await;
    let mut events = serve.drain_events(&Asked::default()).await;
    let taken = events.next().await.unwrap().unwrap();

    let stopped = tokio::spawn(serve.api.stop());
    let after = events.next().await.unwrap();

    assert_eq!(taken.event, "taken");
    assert_eq!(after, None);
    stopped.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn a_drain_taken_reads_as_the_drain_taken_and_its_stop_as_what_began_it() {
    use linewright_core::drain::Was;
    use linewright_core::ending::{Event, StopBy};
    let serve = OnSocket::serve().await;
    let asked = Asked {
        timeout: Some(Timeout::parse("1m").unwrap()),
    };

    let drain = api::take_drain(&serve.dir, REPO, &asked).await.unwrap();
    serve
        .ends
        .on(Event::Deadline(serve.ends.deadline().unwrap()));
    let stop = drain.stop.begun().await;

    assert_eq!(drain.taken.was, Was::Serving);
    assert_eq!(drain.taken.serving_since, serve.since);
    assert_eq!(stop, Some(StopBy::Deadline));
    serve.api.stop().await;
}
