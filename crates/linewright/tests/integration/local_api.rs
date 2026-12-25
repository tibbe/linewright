use std::path::Path;
use std::time::Duration;

use linewright_core::clock::Clock;
use linewright_core::ending::{Ends, Event, Signal};
use linewright_core::testing::*;
use linewright_core::winding_up::{Remaining, WindingUp};
use linewright_db::testing::*;
use linewright_shell::api::{self, Api, ClaimError, Sources};
use linewright_shell::factory::ServeEnd;
use linewright_shell::serving::{Listeners, UiListener};
use linewright_shell::testing;
use linewright_shell::testing::*;
use linewright_shell::webhook::Pending;
use tokio_util::sync::CancellationToken;

use crate::programs::*;

struct Answering {
    serving: Serving,
    api: Api,
    ends: Ends,
    clock: std::sync::Arc<FakeClock>,
    /// The web UI, on a port the system chose.
    ui: UiListener,
    winding_up: WindingUp,
    runtime_dir: tempfile::TempDir,
    _dir: tempfile::TempDir,
}

impl Answering {
    /// Serves `world`'s factory, polling hourly so its view holds still,
    /// with webhooks off, and waits for its first poll.
    async fn start(world: World) -> Answering {
        let runtime_dir = tempfile::tempdir().unwrap();
        let claimed = api::claim(&socket_dir_in(runtime_dir.path()), REPO).unwrap();
        Answering::start_claimed(world, runtime_dir, claimed).await
    }

    /// As [`Answering::start`], on the socket claimed in `runtime_dir`.
    async fn start_claimed(
        world: World,
        runtime_dir: tempfile::TempDir,
        claimed: api::Claimed,
    ) -> Answering {
        let answering =
            Answering::serve(world, runtime_dir, claimed, Duration::from_hours(1)).await;
        let mut served = answering.serving.served.clone();
        served.wait_for(Option::is_some).await.unwrap();
        answering
    }

    /// Serves `world`'s factory, polling every `poll_interval`, with webhooks
    /// off, without waiting for its first poll.
    async fn start_polling(world: World, poll_interval: Duration) -> Answering {
        let runtime_dir = tempfile::tempdir().unwrap();
        let claimed = api::claim(&socket_dir_in(runtime_dir.path()), REPO).unwrap();
        Answering::serve(world, runtime_dir, claimed, poll_interval).await
    }

    async fn serve(
        world: World,
        runtime_dir: tempfile::TempDir,
        claimed: api::Claimed,
        poll_interval: Duration,
    ) -> Answering {
        let pending = Pending::default();
        let World {
            clock,
            factory,
            dir,
            ..
        } = world;
        let ends = factory.ends();
        let winding_up = factory.winding_up();
        let since = clock.now();
        let work_dir = dir.path().join("work");
        let serving = Serving::start(factory, poll_interval, pending);
        let work_dir = linewright_core::runs::RepoWorkDir {
            base: work_dir,
            repo: REPO.parse().unwrap(),
        };
        let sources = Box::pin(sources_of(
            &serving,
            clock.clone(),
            since,
            work_dir,
            &ends,
            &winding_up,
        ))
        .await;
        let ui = ui_on("127.0.0.1:0");
        let ui = UiListener::bind(&ui, sources.clone(), linewright_web::router)
            .await
            .unwrap();
        let api = Api::serve(claimed, sources);
        Answering {
            serving,
            api,
            ends,
            clock,
            ui,
            winding_up,
            runtime_dir,
            _dir: dir,
        }
    }

    async fn lw(&self, args: &[&str]) -> Output {
        lw(self.runtime_dir.path(), args).await
    }

    /// Stops the listeners once serving ends of its own accord, as `serve`
    /// exits then and in its order, and gives what serving ended with.
    fn exits_once_served(self) -> tokio::task::JoinHandle<ServeEnd> {
        let Answering {
            serving,
            api,
            ui,
            winding_up,
            runtime_dir,
            _dir,
            ..
        } = self;
        tokio::spawn(async move {
            let end = serving.finished().await;
            let listeners = Listeners {
                webhooks: None,
                ui: Some(ui),
                api,
            };
            listeners.let_go_after(&winding_up).await;
            drop((runtime_dir, _dir));
            end
        })
    }

    async fn stop(self) {
        self.ui.stop().await;
        self.api.stop().await;
        self.serving.stop().await;
    }
}

/// What `serve` answers from while `serving` serves the work directory
/// `work_dir` since `since`, with webhooks off.
pub(crate) async fn sources_of(
    serving: &Serving,
    clock: std::sync::Arc<FakeClock>,
    since: linewright_core::domain::Timestamp,
    work_dir: linewright_core::runs::RepoWorkDir,
    ends: &Ends,
    winding_up: &WindingUp,
) -> Sources {
    Sources {
        serving: linewright_core::status::Serving {
            since,
            max_runs: 4,
            max_daily_cost: None,
        },
        served: serving.served.clone(),
        polling: serving.polling.clone(),
        deliveries: None,
        clock,
        runs: runs_in(&work_dir.resolve()).await,
        work_dir,
        ends: ends.clone(),
        environment: serving.environment.clone(),
        benchmark_runs: serving.benchmark_runs.clone(),
        failed_runs: serving.failed_runs.clone(),
        exiting: winding_up.exiting(),
    }
}

async fn lw(runtime_dir: &Path, args: &[&str]) -> Output {
    let args: Vec<&str> = ["--repo", REPO].iter().chain(args).copied().collect();
    lw_with(runtime_dir, &args, &[]).await
}

async fn lw_with(runtime_dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let cwd = tempfile::tempdir().unwrap();
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_lw"))
        .args(args)
        .current_dir(cwd.path())
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .env_remove("LINEWRIGHT_UI_ADDRESS")
        .env_remove("LINEWRIGHT_PUBLIC_URL")
        .env_remove("LINEWRIGHT_GOOGLE_CLIENT_ID")
        .env_remove("LINEWRIGHT_GOOGLE_SIGNUP_DOMAINS")
        .env_remove("LINEWRIGHT_GOOGLE_CLIENT_SECRET")
        .env_remove("LINEWRIGHT_GITHUB_CLIENT_ID")
        .env_remove("LINEWRIGHT_GITHUB_SIGNUP_ORGS")
        .env_remove("LINEWRIGHT_GITHUB_CLIENT_SECRET")
        .env_remove("LINEWRIGHT_MANAGER")
        .env_remove("LINEWRIGHT_WEBHOOK_SECRET")
        .envs(env.iter().copied())
        .kill_on_drop(true)
        .output();
    let output = output.await.unwrap();
    Output {
        code: output.status.code(),
        stdout: String::from_utf8(output.stdout).unwrap(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

async fn get(runtime_dir: &Path, host: &str, resource: &str) -> (u16, String) {
    request(runtime_dir, hyper::Method::GET, host, resource).await
}

async fn request(
    runtime_dir: &Path,
    method: hyper::Method,
    host: &str,
    resource: &str,
) -> (u16, String) {
    use http_body_util::BodyExt;
    let response = send(runtime_dir, method, host, resource).await;
    let status = response.status().as_u16();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

async fn send(
    runtime_dir: &Path,
    method: hyper::Method,
    host: &str,
    resource: &str,
) -> hyper::Response<hyper::body::Incoming> {
    let path = api::socket_path(&socket_dir_in(runtime_dir), REPO);
    let stream = tokio::net::UnixStream::connect(path).await.unwrap();
    send_over(stream, method, Some(host), resource, &[]).await
}

/// A world whose work dir is `REPO`'s, holding the issue #1.
async fn with_an_issue() -> World {
    let world = World::with(crate::WRAPPER, |config| {
        config.work_dir = config.work_dir.join(REPO);
    })
    .await;
    world.store.open_issue(
        "maintainer",
        "Do the thing",
        "Please.",
        &["ready-for-human"],
    );
    world
}

/// The session of #1's triage run under way, by its directory under the work
/// directory.
const SESSION: &str = "sessions/issue-1/20261013T100907Z-triage";

/// #1's triage run under way in another process: its record working, and
/// its session's transcript written as the agent produces it.
struct RunUnderWay {
    work_dir: std::path::PathBuf,
}

impl RunUnderWay {
    /// The run, in `world`'s work directory, its session's clone made.
    async fn start(world: &World) -> RunUnderWay {
        let work_dir = world.work_dir.clone();
        keep_record(
            &work_dir,
            &serde_json::json!({
                "item": 1,
                "stage": "triage",
                "id": 1,
                "started_at": "2026-10-13T10:09:07Z",
                "outcome": "working",
                "sessions": [SESSION],
            }),
        )
        .await;
        let session = work_dir.join(SESSION);
        std::fs::create_dir_all(&session).unwrap();
        std::fs::write(
            session.join(linewright_core::transcript::BRIEF),
            "Triage #1.\n",
        )
        .unwrap();
        let started = at("2026-10-13T10:09:07Z");
        std::fs::write(
            session.join(linewright_core::transcript::OUTPUT),
            format!(
                "{}\n{}\n",
                linewright_core::transcript::clone_started(started),
                linewright_core::transcript::clone_ended(started, 0.0, None)
            ),
        )
        .unwrap();
        RunUnderWay { work_dir }
    }

    /// The agent writes `output` to the session's transcript.
    fn writes(&self, output: &str) {
        use std::io::Write as _;
        let mut transcript = std::fs::OpenOptions::new()
            .append(true)
            .open(
                self.work_dir
                    .join(SESSION)
                    .join(linewright_core::transcript::OUTPUT),
            )
            .unwrap();
        transcript.write_all(output.as_bytes()).unwrap();
    }

    /// The session and the run end, done.
    async fn ends(self) {
        self.writes(&format!(
            "{}\n",
            linewright_core::transcript::session_ended(at("2026-10-13T10:12:07Z"))
        ));
        let db = linewright_db::testing::BackDoor::open(&self.work_dir)
            .await
            .unwrap();
        db.execute(
            "UPDATE runs SET ended_at = '2026-10-13T10:12:08Z', outcome = 'done' WHERE id = 1",
        )
        .await
        .unwrap();
        db.close().await;
    }
}

#[test_log::test(tokio::test)]
async fn status_shows_serves_answer_uncoloured_off_a_terminal() {
    let answering = Answering::start(with_an_issue().await).await;

    let output = answering.lw(&["status"]).await;

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    assert!(
        output.stdout.starts_with("serving since: "),
        "{}",
        output.stdout
    );
    assert!(!output.stdout.contains('\x1b'), "{:?}", output.stdout);
    answering.stop().await;
}

/// Waits until `count` polls have failed since the last that succeeded.
async fn polls_failed(answering: &Answering, count: u64) {
    let mut polling = answering.serving.polling.clone();
    let failed = polling.wait_for(|polling| {
        polling
            .as_ref()
            .and_then(|polling| polling.failed.as_ref())
            .is_some_and(|failed| failed.count.get() == count)
    });
    failed.await.unwrap();
}

#[test_log::test(tokio::test)]
async fn status_shows_the_polls_failed_since_the_last_that_succeeded_with_the_last_error_redacted()
{
    let world = World::with(crate::WRAPPER, |config| {
        config.work_dir = config.work_dir.join(REPO);
        config.secrets = secrets_of(&[("GITHUB_TOKEN", "ghp_sekrit")]);
    })
    .await;
    let store = world.store.clone();
    store.fail_listing(".linewright", "GitHub is down");
    let answering = Answering::start_polling(world, Duration::from_millis(500)).await;
    polls_failed(&answering, 1).await;
    answering.clock.advance(chrono::TimeDelta::minutes(5));
    store.fail_listing(".linewright", "GitHub refused ghp_sekrit");
    polls_failed(&answering, 2).await;
    answering.serving.drain();

    let text = answering.lw(&["status"]).await;

    assert_eq!(text.code, Some(0), "{}", text.stderr);
    let line = text.stdout.lines().nth(3).unwrap_or_default();
    let (since, last) = line
        .strip_prefix("polls failed: 2 since 2026-10-01 12:00:")
        .and_then(|line| line.split_once(" UTC, the last at 2026-10-01 12:05:"))
        .unwrap_or_else(|| panic!("{}", text.stdout));
    assert_eq!(since.len(), 2, "{line}");
    assert!(
        last[2..].starts_with(" UTC: ") && last.ends_with("GitHub refused [redacted]"),
        "{line}"
    );
    answering.stop().await;
}

#[test_log::test(tokio::test)]
async fn status_json_prints_the_api_answer_as_it_is() {
    let answering = Answering::start(with_an_issue().await).await;
    let (status, answer) = get(answering.runtime_dir.path(), "localhost", "/api/status").await;

    let output = answering.lw(&["status", "--json"]).await;

    assert_eq!(status, 200);
    assert_eq!(output.code, Some(0), "{}", output.stderr);
    assert_eq!(output.stdout, format!("{answer}\n"));
    answering.stop().await;
}

#[test_log::test(tokio::test)]
async fn a_second_serve_for_the_repository_exits_saying_one_already_runs() {
    let answering = Answering::start(World::new(crate::WRAPPER).await).await;

    let in_process = api::claim(&socket_dir_in(answering.runtime_dir.path()), REPO);
    let output = answering.lw(&["serve"]).await;

    assert!(
        matches!(in_process, Err(ClaimError::AlreadyServing { .. })),
        "the second claim was taken"
    );
    assert_eq!(output.code, Some(1));
    assert!(output.stderr.contains("already runs"), "{}", output.stderr);
    let (status, _) = get(answering.runtime_dir.path(), "localhost", "/api/status").await;
    assert_eq!(status, 200, "the first still answers");
    answering.stop().await;
}

/// "A command that keeps no log … says why in one line, `lw: <why>`", whatever
/// the log format.
#[test_log::test(tokio::test)]
async fn status_without_serve_running_exits_3_saying_so_in_one_line() {
    let runtime_dir = tempfile::tempdir().unwrap();

    for format in ["text", "json"] {
        let args = ["--repo", REPO, "status"];
        let env = [("LINEWRIGHT_LOG_FORMAT", format)];
        let output = lw_with(runtime_dir.path(), &args, &env).await;

        assert_eq!(output.code, Some(3));
        assert_eq!(output.stdout, "");
        assert_eq!(output.stderr.lines().count(), 1, "{}", output.stderr);
        assert!(output.stderr.starts_with("lw: "), "{}", output.stderr);
        assert!(output.stderr.contains("not running"), "{}", output.stderr);
        assert!(output.stderr.contains(REPO), "{}", output.stderr);
    }
}

/// "a command that answers a question, or asks `serve` to act, logs nothing".
#[test_log::test(tokio::test)]
async fn a_command_that_answers_or_asks_serve_to_act_writes_nothing_to_stderr() {
    let answering = Answering::start(with_an_issue().await).await;
    let runtime_dir = answering.runtime_dir.path();

    for format in ["text", "json"] {
        let env = [("LINEWRIGHT_LOG_FORMAT", format)];
        for args in [
            &["status"][..],
            &["runs"],
            &["explain", "1"],
            &["drain", "--no-wait"],
        ] {
            let args: Vec<&str> = ["--repo", REPO].iter().chain(args).copied().collect();
            let output = lw_with(runtime_dir, &args, &env).await;

            assert_eq!(output.code, Some(0), "{args:?}: {}", output.stderr);
            assert_eq!(output.stderr, "", "{args:?} under {format}");
        }
    }
    answering.stop().await;
}

#[test_log::test(tokio::test)]
async fn a_wrong_command_line_exits_2() {
    let runtime_dir = tempfile::tempdir().unwrap();
    let wrong = [
        &["status", "--no-such-flag"][..],
        &["status", "--poll-interval", "often"][..],
        &["drain", "--no-such-flag"][..],
        &["automation", "run", "weekly.md"][..],
    ];

    for args in wrong {
        let output = lw(runtime_dir.path(), args).await;

        assert_eq!(output.code, Some(2), "{args:?}: {}", output.stderr);
        assert_eq!(output.stdout, "");
        assert_ne!(output.stderr, "");
    }
}

#[test_log::test(tokio::test)]
async fn a_wrong_setting_outside_the_command_line_exits_1() {
    let runtime_dir = tempfile::tempdir().unwrap();

    let output = lw_with(
        runtime_dir.path(),
        &["--repo", REPO, "status"],
        &[("LINEWRIGHT_POLL_INTERVAL", "often")],
    )
    .await;

    assert_eq!(output.code, Some(1), "{}", output.stderr);
    assert!(output.stderr.contains("poll-interval"), "{}", output.stderr);
}

#[test_log::test(tokio::test)]
async fn runs_gives_the_same_answer_with_serve_running_and_without() {
    let world = with_an_issue().await;
    world
        .run_recorded(
            1,
            linewright_core::domain::Number(1),
            "triage",
            &[linewright_core::domain::Number(1)],
            &["main"],
        )
        .await;
    let answering = Answering::start(world).await;
    let work_dir = answering._dir.path().join("work");
    let work_dir = work_dir.to_str().unwrap();
    let args = ["--work-dir", work_dir, "runs", "1"];

    let served = [
        answering.lw(&args).await,
        answering.lw(&[&args[..], &["--json"]].concat()).await,
    ];
    let Answering {
        serving,
        api,
        runtime_dir,
        _dir,
        ..
    } = answering;
    api.stop().await;
    serving.stop().await;
    let read = [
        lw(runtime_dir.path(), &args).await,
        lw(runtime_dir.path(), &[&args[..], &["--json"]].concat()).await,
    ];

    for (from_serve, from_records) in served.iter().zip(&read) {
        assert_eq!(from_serve.code, Some(0), "{}", from_serve.stderr);
        assert_eq!(from_records.code, Some(0), "{}", from_records.stderr);
        assert_eq!(from_serve.stdout, from_records.stdout);
    }
    assert!(
        read[0].stdout.starts_with("1: done — #1 triage, started "),
        "{}",
        read[0].stdout
    );
}

#[test_log::test(tokio::test)]
async fn a_run_whose_serve_died_is_listed_as_working_still() {
    let world = with_an_issue().await;
    keep_record(
        &world.work_dir,
        &serde_json::json!({
            "item": 1,
            "stage": "triage",
            "id": 1,
            "started_at": "2026-10-01T12:00:00Z",
            "outcome": "working",
            "sessions": [],
        }),
    )
    .await;
    let answering = Answering::start(world).await;
    let work_dir = answering._dir.path().join("work");
    let work_dir = work_dir.to_str().unwrap();
    let args = ["--work-dir", work_dir, "runs"];
    let Answering {
        serving,
        api,
        runtime_dir,
        _dir,
        ..
    } = answering;

    serving.kill().await;
    api.stop().await;

    let output = lw(runtime_dir.path(), &args).await;
    let line = output.stdout.lines().next().unwrap_or_default();
    assert!(
        line.starts_with("1: working — #1 triage, started 2026-10-01 12:00:00 UTC, ran "),
        "{}",
        output.stdout
    );
}

#[test_log::test(tokio::test)]
async fn explain_shows_serves_answer_for_the_item() {
    let answering = Answering::start(with_an_issue().await).await;

    let output = answering.lw(&["explain", "1"]).await;

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    assert_eq!(
        output.stdout.lines().next(),
        Some("#1: Do the thing"),
        "{}",
        output.stdout
    );
    answering.stop().await;
}

#[test_log::test(tokio::test)]
async fn explain_of_a_number_with_no_item_exits_4_saying_so() {
    let answering = Answering::start(World::new(crate::WRAPPER).await).await;

    let output = answering.lw(&["explain", "7"]).await;

    assert_eq!(output.code, Some(4), "{}", output.stderr);
    assert_eq!(output.stdout, "");
    assert!(output.stderr.contains("#7"), "{}", output.stderr);
    answering.stop().await;
}

#[test_log::test(tokio::test)]
async fn logs_gives_the_same_answer_with_serve_running_and_without() {
    let world = with_an_issue().await;
    let run = RunUnderWay::start(&world).await;
    run.writes(TURN_1);
    run.ends().await;
    let answering = Answering::start(world).await;
    let work_dir = answering._dir.path().join("work");
    let work_dir = work_dir.to_str().unwrap();
    let ways: [&[&str]; 4] = [
        &["logs", "1"],
        &["logs", "1", "--verbose"],
        &["logs", "--run", "1", "--json"],
        &["logs", "1", "--run", "2"],
    ];
    let commands: Vec<Vec<&str>> = ways
        .iter()
        .map(|way| [&["--work-dir", work_dir][..], way].concat())
        .collect();

    let mut served = vec![];
    for command in &commands {
        served.push(answering.lw(command).await);
    }
    let Answering {
        serving,
        api,
        runtime_dir,
        _dir,
        ..
    } = answering;
    api.stop().await;
    serving.stop().await;
    let mut read = vec![];
    for command in &commands {
        read.push(lw(runtime_dir.path(), command).await);
    }

    for (from_serve, from_records) in served.iter().zip(&read) {
        assert_eq!(from_serve.code, from_records.code, "{}", from_serve.stderr);
        assert_eq!(from_serve.stdout, from_records.stdout);
    }
    assert_eq!(served[0].code, Some(0), "{}", served[0].stderr);
    assert!(
        served[0]
            .stdout
            .starts_with("Run 1\nSession 1, started 2026-10-13 10:09:07 UTC\n 0:00  Clone → 0s\n"),
        "{}",
        served[0].stdout
    );
    assert_eq!(served[3].code, Some(4), "{}", served[3].stderr);
    assert!(
        served[3].stderr.contains("there is no run 2"),
        "{}",
        served[3].stderr
    );
}

struct Watching {
    child: tokio::process::Child,
    stdout: Gathered,
    stderr: Gathered,
}

impl Watching {
    fn start(runtime_dir: &Path, args: &[&str]) -> Watching {
        let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_lw"))
            .args(["--repo", REPO])
            .args(args)
            .env("XDG_RUNTIME_DIR", runtime_dir)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let stdout = gathered(child.stdout.take().unwrap());
        let stderr = gathered(child.stderr.take().unwrap());
        Watching {
            child,
            stdout,
            stderr,
        }
    }

    fn shown(&self) -> String {
        self.stdout.borrow().clone()
    }

    /// Returns once what it printed holds `text`.
    async fn shows(&self, text: &str) {
        let shown = self
            .stdout
            .clone()
            .wait_for(|shown| shown.contains(text))
            .await
            .is_ok();
        assert!(shown, "{text:?} not in\n{}", self.shown());
    }

    /// Its exit status and all it printed, once it has exited and its
    /// output is read to its end.
    async fn exits(mut self) -> (Option<i32>, String, String) {
        let status = self.child.wait().await.unwrap();
        for gathered in [&self.stdout, &self.stderr] {
            let mut gathered = gathered.clone();
            while gathered.changed().await.is_ok() {}
        }
        let stderr = self.stderr.borrow().clone();
        (status.code(), self.shown(), stderr)
    }
}

/// What has been read of a stream, as it is read; its sender goes once the
/// stream ends.
type Gathered = tokio::sync::watch::Receiver<String>;

/// What is read of `from`, gathered as it comes.
fn gathered(mut from: impl tokio::io::AsyncRead + Unpin + Send + 'static) -> Gathered {
    use tokio::io::AsyncReadExt;
    let (gathering, gathered) = tokio::sync::watch::channel(String::new());
    tokio::spawn(async move {
        let mut buffer = [0; 4096];
        while let Ok(n @ 1..) = from.read(&mut buffer).await {
            let read = String::from_utf8_lossy(&buffer[..n]).into_owned();
            gathering.send_modify(|so_far| so_far.push_str(&read));
        }
    });
    gathered
}

#[test_log::test(tokio::test)]
async fn logs_follow_shows_the_transcript_so_far_then_each_entry_as_the_agent_produces_it() {
    let world = with_an_issue().await;
    let agent = RunUnderWay::start(&world).await;
    let answering = Answering::start(world).await;
    let turn = turn_1();
    agent.writes(&turn.through_the_first_bash_result);
    let logged = answering.lw(&["logs", "1"]).await.stdout;
    assert!(logged.contains("Bash(ls;"), "{logged}");

    let follow = Watching::start(answering.runtime_dir.path(), &["logs", "1", "--follow"]);
    let json = Watching::start(
        answering.runtime_dir.path(),
        &["logs", "1", "--follow", "--json", "--verbose"],
    );
    follow.shows("→ exit 0, 19 lines\n").await;
    json.shows("\"exit 0, 19 lines\"").await;
    let so_far = follow.shown();
    agent.writes(&turn.the_second_bash_call);
    follow.shows("2>&1) → running\n").await;
    json.shows("\"running\"").await;
    let before_its_result = follow.shown();
    let running = answering
        .lw(&["logs", "1", "--json", "--verbose"])
        .await
        .stdout;
    agent.writes(&turn.its_result);
    follow.shows("2>&1) → exit 2\n").await;
    json.shows("\"exit 2\"").await;
    let ended = answering
        .lw(&["logs", "1", "--json", "--verbose"])
        .await
        .stdout;
    agent.writes(&turn.the_rest);
    follow.shows("3:00  {\"outcome\"").await;
    agent.ends().await;
    let (code, shown, _) = follow.exits().await;
    let (_, json, _) = json.exits().await;

    assert_eq!(
        so_far,
        "Run 1\n\
         Session 1, started 2026-10-13 10:09:07 UTC\n \
         0:00  Clone → 0s\n \
         0:04  Bash(ls; cat Dockerfile; ls deploy; cat deploy/Dockerfile 2>/dev/null; grep -n -i \"im…) → exit 0, 19 lines\n"
    );
    assert_eq!(
        before_its_result,
        format!(
            "{so_far} 0:05  Thought for 1s\n 0:15  Bash(which podman buildah nerdctl hadolint; ls /var/run/docker.sock 2>&1) → running\n"
        )
    );
    assert_eq!(code, Some(0));
    assert_eq!(shown.lines().count(), 21, "{shown}");
    assert!(
        shown.contains("\n 2:17  Agent(Standards review) → done, 2 tool uses, 16s\n"),
        "{shown}"
    );
    assert!(shown.ends_with("\n 3:00  Worked for 2m 59s\n"), "{shown}");
    let kinds: Vec<serde_json::Value> = json_objects(&json)
        .into_iter()
        .map(|line| line["type"].clone())
        .filter(|kind| !["tool", "event", "context"].contains(&kind.as_str().unwrap()))
        .collect();
    assert_eq!(
        kinds,
        [
            "run", "session", "clone", "prompt", "thinking", "message", "message", "message"
        ]
    );
    let second_call = |lines: &str| -> Vec<serde_json::Value> {
        json_objects(lines)
            .into_iter()
            .filter(|line| line["tool_use_id"] == "toolu_01WZp27kcvbZoQtwuKJUvLUt")
            .map(|mut line| {
                line.as_object_mut().unwrap().remove("at");
                line.as_object_mut().unwrap().remove("elapsed_seconds");
                line
            })
            .collect()
    };
    let followed = second_call(&json);
    assert_eq!(followed.len(), 2, "{json}");
    assert_eq!(
        followed[0]["error"],
        serde_json::Value::Null,
        "{followed:#?}"
    );
    assert_eq!(
        followed[0]["result"],
        serde_json::Value::Null,
        "{followed:#?}"
    );
    assert_eq!(followed[..1], second_call(&running));
    assert_eq!(followed[1..], second_call(&ended));
    answering.stop().await;
}

/// Asks the `serve` in `runtime_dir` for `resource` as server-sent events,
/// after the event `last_id` if one is given, and reads the first `wanted`
/// events, or all of them when `None`, until the stream ends.
async fn events(
    runtime_dir: &Path,
    resource: &str,
    last_id: Option<&str>,
    wanted: Option<usize>,
) -> Vec<api::ServerEvent> {
    let (sent, mut received) = tokio::sync::mpsc::unbounded_channel();
    let reading = tokio::spawn({
        let dir = socket_dir_in(runtime_dir);
        let resource = resource.to_string();
        let last_id = last_id.map(str::to_string);
        async move {
            api::get_events(&dir, REPO, &resource, last_id.as_deref(), |event| {
                let _ = sent.send(event);
            })
            .await
            .unwrap();
        }
    });
    let mut read = vec![];
    while wanted.is_none_or(|wanted| read.len() < wanted)
        && let Some(event) = received.recv().await
    {
        read.push(event);
    }
    reading.abort();
    read
}

fn event(id: Option<&str>, event: &str, data: &str) -> api::ServerEvent {
    api::ServerEvent {
        id: id.map(str::to_string),
        event: event.to_string(),
        data: data.to_string(),
    }
}

#[test_log::test(tokio::test)]
async fn the_api_streams_a_transcript_as_events_that_a_reader_resumes_by_event_id() {
    let world = with_an_issue().await;
    let agent = RunUnderWay::start(&world).await;
    let answering = Answering::start(world).await;
    let runtime_dir = answering.runtime_dir.path();
    let turn = turn_1();
    agent.writes(&turn.through_the_first_bash_result);
    let logged = answering.lw(&["logs", "1"]).await.stdout;
    assert!(logged.contains("Bash(ls;"), "{logged}");

    let first = events(runtime_dir, "/api/logs/follow?item=1", None, Some(2)).await;
    agent.writes(&turn.after_the_first_bash_result());
    agent.ends().await;
    let resumed = events(
        runtime_dir,
        "/api/logs/follow?item=1",
        first[1].id.as_deref(),
        None,
    )
    .await;
    let whole = events(runtime_dir, "/api/logs/follow?item=1", None, None).await;

    assert_eq!(
        first,
        [
            event(
                Some("1:1.0.1"),
                "line",
                r#"{"type":"run","run":1,"sessions":1}"#
            ),
            event(
                Some("1:1.0.2"),
                "line",
                r#"{"type":"session","session":1,"started_at":"2026-10-13T10:09:07Z"}"#
            ),
        ]
    );
    assert_eq!(resumed[0].id.as_deref(), Some("1:1.1.1"));
    assert_eq!([&first[..], &resumed[..]].concat(), whole);
    let (end, lines) = whole.split_last().unwrap();
    assert_eq!(lines.len(), 23);
    assert_eq!(*end, event(None, "end", r#"{"run":1}"#));
    answering.stop().await;
}

#[test_log::test(tokio::test)]
async fn logs_reads_the_records_when_serve_hangs_up_unanswered_as_it_stops() {
    let (agent, answering, runtime_dir) = Box::pin(triage_under_way()).await;
    let served = answering.lw(&["logs", "1"]).await.stdout;
    let stopped = stops_as_asked(
        runtime_dir.path(),
        answering.runtime_dir.path(),
        Stops::AtRequest(1),
    );

    let work_dir = answering._dir.path().join("work");
    let output = lw(
        runtime_dir.path(),
        &["--work-dir", work_dir.to_str().unwrap(), "logs", "1"],
    )
    .await;

    stopped.await.unwrap();
    assert_eq!(output.code, Some(0), "{}", output.stderr);
    assert_eq!(output.stdout, served);
    agent.ends().await;
    answering.stop().await;
}

#[test_log::test(tokio::test)]
async fn logs_follow_carries_on_from_the_records_when_serve_hangs_up_unanswered_as_it_stops() {
    let (agent, answering, runtime_dir) = Box::pin(triage_under_way()).await;
    let the_request_to_follow = 2;
    let stopped = stops_as_asked(
        runtime_dir.path(),
        answering.runtime_dir.path(),
        Stops::AtRequest(the_request_to_follow),
    );

    let follow = follow_through(&answering, runtime_dir.path());
    stopped.await.unwrap();
    agent.writes(&turn_1().after_the_first_bash_result());
    agent.ends().await;

    shows_the_rest_once_serve_stops(&answering, follow).await;
    answering.stop().await;
}

#[test_log::test(tokio::test)]
async fn logs_follow_carries_on_from_the_records_when_serve_hangs_up_part_way_as_it_stops() {
    let (agent, answering, runtime_dir) = Box::pin(triage_under_way()).await;
    let stopping = CancellationToken::new();
    let stopped = stops_as_asked(
        runtime_dir.path(),
        answering.runtime_dir.path(),
        Stops::OnceCancelled(stopping.clone()),
    );

    let follow = follow_through(&answering, runtime_dir.path());
    follow.shows("→ exit 0, 19 lines\n").await;
    let turn = turn_1();
    agent.writes(&turn.the_second_bash_call);
    follow.shows("→ running\n").await;
    stopping.cancel();
    stopped.await.unwrap();
    agent.writes(&format!("{}{}", turn.its_result, turn.the_rest));
    agent.ends().await;

    shows_the_rest_once_serve_stops(&answering, follow).await;
    answering.stop().await;
}

async fn triage_under_way() -> (RunUnderWay, Answering, tempfile::TempDir) {
    let world = with_an_issue().await;
    let agent = RunUnderWay::start(&world).await;
    let answering = Answering::start(world).await;
    agent.writes(&turn_1().through_the_first_bash_result);
    let logged = answering.lw(&["logs", "1"]).await.stdout;
    assert!(logged.contains("Bash(ls;"), "{logged}");
    (agent, answering, tempfile::tempdir().unwrap())
}

fn follow_through(answering: &Answering, runtime_dir: &Path) -> Watching {
    let work_dir = answering._dir.path().join("work");
    Watching::start(
        runtime_dir,
        &[
            "--work-dir",
            work_dir.to_str().unwrap(),
            "logs",
            "1",
            "--follow",
        ],
    )
}

async fn shows_the_rest_once_serve_stops(answering: &Answering, follow: Watching) {
    let (code, shown, stderr) = follow.exits().await;

    assert_eq!(code, Some(0), "{stderr}");
    assert!(shown.contains(") → exit 2\n"), "{shown}");
    let logs = answering.lw(&["logs", "1"]).await.stdout;
    assert_eq!(shown.lines().last(), logs.lines().last(), "{shown}");
}

fn stand_in_socket(runtime_dir: &Path) -> (std::path::PathBuf, tokio::net::UnixListener) {
    let path = api::socket_path(&socket_dir_in(runtime_dir), REPO);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = tokio::net::UnixListener::bind(&path).unwrap();
    (path, listener)
}

enum Stops {
    /// From 1.
    AtRequest(usize),
    OnceCancelled(CancellationToken),
}

/// Passes requests on to the `serve` in `serving_dir` until it stops, then,
/// as a stopping `serve` does, removes its socket and hangs up on the
/// requests still being answered.
fn stops_as_asked(
    runtime_dir: &Path,
    serving_dir: &Path,
    stops: Stops,
) -> tokio::task::JoinHandle<()> {
    let (path, listener) = stand_in_socket(runtime_dir);
    let serving = api::socket_path(&socket_dir_in(serving_dir), REPO);
    tokio::spawn(async move {
        let mut passing = tokio::task::JoinSet::new();
        let mut asked = 0;
        let cancelled = async {
            match &stops {
                Stops::OnceCancelled(stopping) => stopping.cancelled().await,
                Stops::AtRequest(_) => std::future::pending().await,
            }
        };
        tokio::pin!(cancelled);
        let unanswered = loop {
            let (mut request, _) = tokio::select! {
                accepted = listener.accept() => accepted.unwrap(),
                () = &mut cancelled => break None,
            };
            asked += 1;
            if matches!(stops, Stops::AtRequest(nth) if nth == asked) {
                break Some(request);
            }
            let mut answering = tokio::net::UnixStream::connect(&serving).await.unwrap();
            passing.spawn(async move {
                let _ = tokio::io::copy_bidirectional(&mut request, &mut answering).await;
            });
        };
        std::fs::remove_file(&path).unwrap();
        drop(listener);
        passing.shutdown().await;
        drop(unanswered);
    })
}

#[test_log::test(tokio::test)]
async fn logs_follow_says_why_and_exits_1_when_serve_cannot_follow_the_run() {
    let world = with_an_issue().await;
    let agent = RunUnderWay::start(&world).await;
    let answering = Answering::start(world).await;
    let turn = turn_1();
    agent.writes(&turn.through_the_first_bash_result);
    let logged = answering.lw(&["logs", "1"]).await.stdout;
    assert!(logged.contains("Bash(ls;"), "{logged}");
    let follow = Watching::start(answering.runtime_dir.path(), &["logs", "1", "--follow"]);
    follow.shows("→ exit 0, 19 lines\n").await;

    let [database] = &files_named(answering._dir.path(), &format!("{REPO}/linewright.db"))[..]
    else {
        panic!("one database");
    };
    let db = linewright_db::testing::BackDoor::open(database.parent().unwrap())
        .await
        .unwrap();
    db.execute("UPDATE sessions SET ran = 'not a record'")
        .await
        .unwrap();
    db.close().await;
    let (code, _, stderr) = follow.exits().await;

    assert_eq!(code, Some(1), "{stderr}");
    assert!(stderr.contains("reading the record of 1"), "{stderr}");
    agent.ends().await;
    answering.stop().await;
}

/// The removal of a clone held pending, so that `serve` waits for it as it
/// exits until the sender returned sends or is dropped, and `serve`
/// answering.
async fn removal_held() -> (std::sync::mpsc::Sender<()>, Answering) {
    let answering = Answering::start(World::new(crate::WRAPPER).await).await;
    let (release, held) = std::sync::mpsc::channel::<()>();
    answering.winding_up.spawn_blocking(
        Remaining::Clone {
            name: "issue-1-held".into(),
        },
        move || {
            let _released = held.recv();
        },
    );
    (release, answering)
}

/// What `drain` shows of the held removal while `serve` waits for it.
const WAITING_FOR_THE_REMOVAL: &str = "waiting for: the removal of clone issue-1-held\n";

fn drain_line(status: &str) -> Option<&str> {
    status.lines().find(|line| line.starts_with("drain: "))
}

#[test_log::test(tokio::test)]
async fn drain_names_what_serve_waits_for_and_again_as_it_ends_and_returns_once_serve_has_exited() {
    let (agent, answering) = removal_held().await;
    let runtime_dir = answering.runtime_dir.path().to_path_buf();
    let exited = answering.exits_once_served();

    let drain = Watching::start(&runtime_dir, &["drain"]);
    drain.shows(WAITING_FOR_THE_REMOVAL).await;
    let before_it_ends = drain.shown();
    drop(agent);
    let (code, shown, stderr) = drain.exits().await;

    assert_eq!(
        before_it_ends,
        format!("drain: begun\n{WAITING_FOR_THE_REMOVAL}")
    );
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        shown,
        format!(
            "drain: begun\n{WAITING_FOR_THE_REMOVAL}\
             ended: the removal of clone issue-1-held\nserve: exited\n"
        )
    );
    assert_eq!(exited.await.unwrap(), ServeEnd::Drained);
}

#[test_log::test(tokio::test)]
async fn drain_no_wait_returns_once_serve_has_taken_it_and_serve_goes_on_draining() {
    let (agent, answering) = removal_held().await;

    let output = answering.lw(&["drain", "--no-wait"]).await;
    let status = answering.lw(&["status"]).await;

    assert_eq!(output.code, Some(0), "{}", output.stderr);
    assert_eq!(output.stdout, "drain: begun\n");
    assert!(
        drain_line(&status.stdout).is_some_and(|line| line.starts_with("drain: under way since ")),
        "{}",
        status.stdout
    );
    let exited = answering.exits_once_served();
    drop(agent);
    assert_eq!(exited.await.unwrap(), ServeEnd::Drained);
}

/// Each line logged, with whether the repository was claimed as it was.
#[derive(Clone)]
struct ClaimedAsLogged {
    socket_dir: std::path::PathBuf,
    lines: std::sync::Arc<std::sync::Mutex<Vec<(String, bool)>>>,
}

impl ClaimedAsLogged {
    /// Captures what this thread logs until the guard is dropped, as
    /// `Log::capture` does.
    fn capture(runtime_dir: &Path) -> (ClaimedAsLogged, tracing::subscriber::DefaultGuard) {
        let logged = ClaimedAsLogged {
            socket_dir: socket_dir_in(runtime_dir),
            lines: std::sync::Arc::default(),
        };
        let writer = logged.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();
        (logged, tracing::subscriber::set_default(subscriber))
    }

    /// Whether the repository was claimed as each line holding `text` was
    /// logged.
    fn claimed_as(&self, text: &str) -> Vec<bool> {
        self.lines
            .lock()
            .unwrap()
            .iter()
            .filter(|(line, _)| line.contains(text))
            .map(|(_, claimed)| *claimed)
            .collect()
    }
}

impl std::io::Write for ClaimedAsLogged {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let claimed = api::is_claimed(&self.socket_dir, REPO).unwrap();
        let line = String::from_utf8_lossy(bytes).into_owned();
        self.lines.lock().unwrap().push((line, claimed));
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test_log::test(tokio::test)]
async fn serve_waits_for_a_removal_pending_at_exit_logging_it_and_lets_go_of_the_repository_once_it_ended()
 {
    let answering = Answering::start(World::new(crate::WRAPPER).await).await;
    let runtime_dir = answering.runtime_dir.path().to_path_buf();
    let (logged, _guard) = ClaimedAsLogged::capture(&runtime_dir);
    let winding_up = answering.winding_up.clone();
    let (release, held) = std::sync::mpsc::channel::<()>();
    winding_up.spawn_blocking(
        Remaining::Clone {
            name: "issue-1-held".into(),
        },
        move || {
            let _released = held.recv();
        },
    );
    let exited = answering.exits_once_served();
    let drain = Watching::start(&runtime_dir, &["drain"]);
    drain.shows(WAITING_FOR_THE_REMOVAL).await;
    let claimed_while_pending = api::is_claimed(&socket_dir_in(&runtime_dir), REPO).unwrap();
    let shown_while_pending = drain.shown();
    release.send(()).unwrap();
    let (code, shown, stderr) = drain.exits().await;

    assert!(claimed_while_pending);
    assert!(
        !shown_while_pending.contains("serve: exited"),
        "{shown_while_pending}"
    );
    assert_eq!(code, Some(0), "{stderr}");
    let shown_held: Vec<&str> = shown
        .lines()
        .filter(|line| line.ends_with("the removal of clone issue-1-held"))
        .collect();
    assert_eq!(
        shown_held,
        [
            "waiting for: the removal of clone issue-1-held",
            "ended: the removal of clone issue-1-held"
        ],
        "{shown}"
    );
    assert!(shown.ends_with("\nserve: exited\n"), "{shown}");
    assert_eq!(exited.await.unwrap(), ServeEnd::Drained);
    assert_eq!(
        (
            logged.claimed_as("waiting_for=the removal of clone issue-1-held"),
            logged.claimed_as("waited_for=the removal of clone issue-1-held"),
        ),
        (vec![true], vec![true])
    );
}

#[test_log::test(tokio::test)]
async fn killing_a_waiting_drain_leaves_serve_draining() {
    let (agent, answering) = removal_held().await;
    let runtime_dir = answering.runtime_dir.path().to_path_buf();
    let exited = answering.exits_once_served();
    let mut drain = Watching::start(&runtime_dir, &["drain"]);
    drain.shows(WAITING_FOR_THE_REMOVAL).await;

    drain.child.kill().await.unwrap();
    let status = lw(&runtime_dir, &["status"]).await;

    assert!(drain_line(&status.stdout).is_some(), "{}", status.stdout);
    drop(agent);
    assert_eq!(exited.await.unwrap(), ServeEnd::Drained);
}

#[test_log::test(tokio::test)]
async fn drain_of_serve_stopping_says_so_and_waits_for_it_to_exit() {
    let (agent, answering) = removal_held().await;
    let Answering {
        serving,
        api,
        ends,
        runtime_dir,
        ..
    } = answering;
    ends.on(Event::Signal(Signal::Quit));
    serving.finished().await;
    drop(agent);

    let drain = Watching::start(runtime_dir.path(), &["drain"]);
    drain.shows("stop: already under way\n").await;
    api.stop().await;
    let (code, shown, stderr) = drain.exits().await;

    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(
        shown.lines().next(),
        Some("stop: already under way"),
        "{shown}"
    );
    assert!(!shown.contains("became a stop"), "{shown}");
}

#[test_log::test(tokio::test)]
async fn drain_returns_once_serve_has_exited_though_another_has_started_since() {
    let (agent, answering) = removal_held().await;
    let restarted = World::new(crate::WRAPPER).await;
    restarted.clock.advance(chrono::TimeDelta::hours(1));
    let drain = Watching::start(answering.runtime_dir.path(), &["drain"]);
    drain.shows("drain: begun\n").await;
    let Answering {
        serving,
        api,
        runtime_dir,
        _dir,
        ..
    } = answering;

    drop(agent);
    serving.finished().await;
    api.stop().await;
    let claimed = api::claim(&socket_dir_in(runtime_dir.path()), REPO).unwrap();
    let restarted = Answering::start_claimed(restarted, runtime_dir, claimed).await;
    let (code, shown, stderr) = drain.exits().await;

    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        shown.starts_with("drain: begun\n") && shown.ends_with("serve: exited\n"),
        "{shown}"
    );
    restarted.stop().await;
}

#[test_log::test(tokio::test)]
async fn drain_waits_while_serve_still_holds_its_claim_with_its_socket_refusing() {
    use tokio::io::AsyncWriteExt;
    let answering = Answering::start(World::new(crate::WRAPPER).await).await;
    let dir = socket_dir_in(answering.runtime_dir.path());
    let socket = api::socket_path(&dir, REPO);
    let mut half_a_request = tokio::net::UnixStream::connect(&socket).await.unwrap();
    half_a_request
        .write_all(b"GET /api/status HTTP/1.1\r\nHost: localhost\r\n")
        .await
        .unwrap();
    let taken = api::take_drain(&dir, REPO, &linewright_core::drain::Asked::default())
        .await
        .unwrap();
    let clock = std::sync::Arc::new(FakeClock::new());
    let said = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let mut draining = tokio::spawn({
        let (clock, dir, said) = (clock.clone(), dir.clone(), said.clone());
        async move {
            linewright::cli::drained(
                clock.as_ref(),
                &dir,
                REPO,
                taken,
                linewright_core::drain::Waiting::default(),
                |lines| said.lock().unwrap().extend_from_slice(lines),
            )
            .await
        }
    });
    let Answering {
        serving,
        api,
        runtime_dir: _runtime_dir,
        _dir,
        ..
    } = answering;
    serving.finished().await;
    let refusing = api.refusing();
    let stopped = tokio::spawn(api.stop());
    refusing.await;
    let connected = std::os::unix::net::UnixStream::connect(&socket);

    let mut asks = chrono::TimeDelta::zero();
    for _ in 0..5 {
        clock.advance(asks);
        asks = tokio::select! {
            next = next_ask(&clock) => next,
            ended = &mut draining => panic!(
                "drain ended, {ended:?}, saying {:?}, while serve held its claim",
                said.lock().unwrap()
            ),
        };
    }
    let said_while_stopping = said.lock().unwrap().clone();
    let claimed_while_stopping = api::claim(&dir, REPO);
    assert!(socket.exists());
    drop(half_a_request);
    stopped.await.unwrap();
    clock.advance(asks);
    let drained = draining.await.unwrap();
    let claimed = api::claim(&dir, REPO);

    assert!(
        matches!(
            claimed_while_stopping,
            Err(ClaimError::AlreadyServing { .. })
        ),
        "the claim was released while stopping"
    );
    assert_eq!(
        connected.err().map(|e| e.kind()),
        Some(std::io::ErrorKind::ConnectionRefused)
    );
    assert_eq!(said_while_stopping, []);
    assert_eq!(drained, Ok(()));
    assert_eq!(
        *said.lock().unwrap(),
        [linewright_core::drain::Said::Exited]
    );
    assert!(claimed.is_ok(), "{:?}", claimed.err());
}

/// What `drained` says of the drain `drain`, taken of `answering`, which
/// another `serve`, `restarted`, replaces before `drained` first asks
/// after it, as `before_restarting` and then `once_restarted` have them end.
/// `restarted` begins serving an hour later, as a `serve` started after
/// another exited does.
async fn said_of_a_drain_across_a_restart(
    answering: Answering,
    drain: api::TakenDrain,
    restarted: World,
    before_restarting: impl FnOnce(&Ends),
    once_restarted: impl FnOnce(&Ends),
) -> Vec<linewright_core::drain::Said> {
    restarted.clock.advance(chrono::TimeDelta::hours(1));
    let dir = socket_dir_in(answering.runtime_dir.path());
    let clock = std::sync::Arc::new(FakeClock::new());
    let said = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let mut draining = tokio::spawn({
        let (clock, dir, said) = (clock.clone(), dir.clone(), said.clone());
        async move {
            linewright::cli::drained(
                clock.as_ref(),
                &dir,
                REPO,
                drain,
                linewright_core::drain::Waiting::default(),
                |lines| said.lock().unwrap().extend_from_slice(lines),
            )
            .await
        }
    });
    let mut asks = next_ask(&clock).await;
    let Answering {
        serving,
        api,
        ends,
        runtime_dir,
        _dir,
        ..
    } = answering;
    before_restarting(&ends);
    serving.finished().await;
    api.stop().await;
    let claimed = api::claim(&dir, REPO).unwrap();
    let restarted = Answering::start_claimed(restarted, runtime_dir, claimed).await;
    once_restarted(&restarted.ends);
    let drained = loop {
        clock.advance(asks);
        asks = tokio::select! {
            next = next_ask(&clock) => next,
            drained = &mut draining => break drained.unwrap(),
        };
    };
    restarted.stop().await;
    assert_eq!(drained, Ok(()));

    said.lock().unwrap().clone()
}

#[test_log::test(tokio::test)]
async fn drain_says_its_serve_became_a_stop_though_another_started_before_it_asked_again() {
    let answering = Answering::start(World::new(crate::WRAPPER).await).await;
    let dir = socket_dir_in(answering.runtime_dir.path());
    let asked = linewright_core::drain::Asked {
        timeout: Some(linewright_core::drain::Timeout::parse("1h").unwrap()),
    };
    let drain = api::take_drain(&dir, REPO, &asked).await.unwrap();

    let said = said_of_a_drain_across_a_restart(
        answering,
        drain,
        World::new(crate::WRAPPER).await,
        |ends| {
            ends.on(Event::Deadline(ends.deadline().unwrap()));
        },
        |_| {},
    )
    .await;

    assert_eq!(
        said,
        [
            linewright_core::drain::Said::BecameAStop,
            linewright_core::drain::Said::Exited
        ]
    );
}

#[test_log::test(tokio::test)]
async fn drain_never_says_a_stop_that_another_serve_began() {
    let answering = Answering::start(World::new(crate::WRAPPER).await).await;
    let dir = socket_dir_in(answering.runtime_dir.path());
    let drain = api::take_drain(&dir, REPO, &linewright_core::drain::Asked::default())
        .await
        .unwrap();

    let said = said_of_a_drain_across_a_restart(
        answering,
        drain,
        World::new(crate::WRAPPER).await,
        |_| {},
        |ends| {
            ends.on(Event::Drain {
                deadline: Some(chrono::DateTime::UNIX_EPOCH),
            });
            ends.on(Event::Deadline(chrono::DateTime::UNIX_EPOCH));
        },
    )
    .await;

    assert_eq!(said, [linewright_core::drain::Said::Exited]);
}

/// How far `clock` is to be moved for the next wait on it still to end to
/// end, once one begins, as `drain` waits before it asks again.
async fn next_ask(clock: &FakeClock) -> chrono::TimeDelta {
    loop {
        let ends = clock.next_wait().await;
        if let Some(by) = ends
            .checked_sub(clock.advanced())
            .filter(|by| !by.is_zero())
        {
            return chrono::TimeDelta::from_std(by).unwrap();
        }
    }
}

/// A world whose work dir is `REPO`'s, with `command` as its setup command.
async fn setting_up_with(command: &str) -> World {
    let world = World::with(crate::WRAPPER, |config| {
        config.work_dir = config.work_dir.join(REPO);
    })
    .await;
    let config = testing::setup_config(command);
    if let Err(e) = world
        .store
        .commit(
            "maintainer",
            "main",
            &[(".linewright/config.yaml", config.as_str())],
            "Set up",
        )
        .await
    {
        panic!("setting up failed: {e:#}");
    }
    world
}

impl Answering {
    /// Waits for `GET /api/environment` to answer what `done` accepts,
    /// asking again each time serve has turned its loop.
    async fn environment_until(&self, done: impl Fn(&serde_json::Value) -> bool) {
        let mut served = self.serving.served.clone();
        loop {
            served.mark_unchanged();
            if done(&self.environment().await) {
                return;
            }
            served.changed().await.unwrap();
        }
    }

    /// The answer to `GET /api/environment`.
    async fn environment(&self) -> serde_json::Value {
        let (_, body) = get(self.runtime_dir.path(), "localhost", "/api/environment").await;
        serde_json::from_str(&body).unwrap()
    }
}

/// Whether an environment's answer says it is built and no build is in
/// progress.
fn built_and_idle(answer: &serde_json::Value) -> bool {
    let environment = &answer["environment"];
    !environment["built"].is_null() && environment["building_since"].is_null()
}

#[test_log::test(tokio::test)]
async fn environment_follow_prints_a_build_in_progress_as_it_comes_and_ends_when_it_ends() {
    use tokio::io::AsyncBufReadExt as _;
    let marks = testing::Marks::new();
    let go = Turnstile::new(marks.path("go"));
    let mut waiting = Bell::new(marks.path("waiting"));
    let world = setting_up_with(&format!(
        "echo started; {}; {}; echo done",
        waiting.shell_ring(),
        go.shell_wait()
    ))
    .await;
    let answering = Answering::start(world).await;
    waiting.rung().await;
    let answer = answering.environment().await;
    assert!(
        !answer["environment"]["building_since"].is_null(),
        "{answer}"
    );

    let cwd = tempfile::tempdir().unwrap();
    let mut following = tokio::process::Command::new(env!("CARGO_BIN_EXE_lw"))
        .args(["--repo", REPO, "environment", "--follow"])
        .current_dir(cwd.path())
        .env("XDG_RUNTIME_DIR", answering.runtime_dir.path())
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut lines = tokio::io::BufReader::new(following.stdout.take().unwrap()).lines();
    let mut printed = vec![];
    while let Some(line) = lines.next_line().await.unwrap() {
        let running = line.ends_with("→ running");
        printed.push(line);
        if running {
            break;
        }
    }
    assert!(
        printed
            .last()
            .is_some_and(|line| line.ends_with("→ running")),
        "{printed:?}"
    );
    let before_its_end = printed.len();
    go.turn();
    while let Some(line) = lines.next_line().await.unwrap() {
        printed.push(line);
    }
    let status = following.wait().await.unwrap();

    assert_eq!(status.code(), Some(0));
    let command = "setup: echo started; echo > ";
    assert!(
        printed[before_its_end - 2].starts_with("build 1: started ")
            && printed[before_its_end - 1].starts_with(command),
        "{printed:?}"
    );
    assert_eq!(
        printed[before_its_end..before_its_end + 2],
        ["  started", "  done"]
    );
    assert!(
        printed[before_its_end + 2].starts_with(command)
            && printed[before_its_end + 2].contains("→ exit 0, "),
        "{printed:?}"
    );
    assert_eq!(printed.len(), before_its_end + 3, "{printed:?}");
    answering.stop().await;
}

#[test_log::test(tokio::test)]
async fn environment_rebuild_returns_once_the_build_ends_with_a_status_saying_how() {
    let marks = testing::Marks::new();
    let (hold, fail) = (marks.path("hold"), marks.path("fail"));
    let go = Turnstile::new(marks.path("go"));
    let mut built = Bell::new(marks.path("built"));
    let world = setting_up_with(&format!(
        "echo built; if [ -e '{}' ]; then {}; {}; fi; test ! -e '{}'",
        hold.display(),
        built.shell_ring(),
        go.shell_wait(),
        fail.display()
    ))
    .await;
    let answering = Answering::start(world).await;
    answering.environment_until(built_and_idle).await;

    let succeeded = answering.lw(&["environment", "rebuild"]).await;
    std::fs::write(&fail, "").unwrap();
    let failed = answering.lw(&["environment", "rebuild"]).await;
    std::fs::write(&hold, "").unwrap();
    let started = answering.lw(&["environment", "rebuild", "--no-wait"]).await;
    let queued = answering.lw(&["environment", "rebuild", "--no-wait"]).await;
    built.rung().await;
    let in_progress = answering.lw(&["environment"]).await;
    std::fs::remove_file(&hold).unwrap();
    go.turn();

    assert_eq!(succeeded.code, Some(0), "{}", succeeded.stderr);
    let lines: Vec<&str> = succeeded.stdout.lines().collect();
    assert_eq!(lines[0], "rebuild: the build starts now");
    assert!(
        lines[1].starts_with("rebuild: the build succeeded: the environment is built from `"),
        "{lines:?}"
    );
    assert_eq!(failed.code, Some(1), "{}", failed.stderr);
    assert!(
        failed.stdout.lines().nth(1).is_some_and(|line| line
            .starts_with("rebuild: the build failed: the setup command exited with status 1;")),
        "{}",
        failed.stdout
    );
    assert_eq!(
        [
            (started.code, started.stdout.as_str()),
            (queued.code, queued.stdout.as_str())
        ],
        [
            (Some(0), "rebuild: the build starts now\n"),
            (
                Some(0),
                "rebuild: the build starts once the one in progress ends\n"
            )
        ]
    );
    assert!(
        in_progress.stdout.contains("→ running\n  built\n"),
        "{}",
        in_progress.stdout
    );
    answering.stop().await;
}

#[test_log::test(tokio::test)]
async fn with_no_setup_command_environment_and_its_rebuild_say_there_is_none() {
    let world = World::with(crate::WRAPPER, |config| {
        config.work_dir = config.work_dir.join(REPO);
    })
    .await;
    let answering = Answering::start(world).await;

    let shown = answering.lw(&["environment"]).await;
    let rebuilt = answering.lw(&["environment", "rebuild"]).await;

    assert_eq!(
        (shown.code, shown.stdout.as_str()),
        (Some(0), "environment: there is no setup command\n")
    );
    assert_eq!(
        (rebuilt.code, rebuilt.stderr.lines().next()),
        (
            Some(1),
            Some("lw: there is no setup command: set `setup.command` to build the environment")
        ),
        "{}",
        rebuilt.stderr
    );
    answering.stop().await;
}

/// A pipeline whose one stage, `design`, an issue labeled `ready-for-agent`
/// starts.
const DESIGNING: &str = "\
workers:
  designer: {}
on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: design
stages:
  design:
    worker: designer
    prompt: prompts/design.md
    result: results/design.schema.json
    can:
      add_comment: {}
    next:
      designed: {}
";

const DESIGNED: &str = r#"{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "type": "object",
  "properties": { "outcome": { "const": "designed" } },
  "required": ["outcome"]
}
"#;

#[test_log::test(tokio::test(flavor = "multi_thread"))]
async fn resume_and_discard_print_what_serve_did_or_why_it_refused() {
    let mut world = World::with_repository(
        crate::WRAPPER,
        Repository {
            pipeline: Some(DESIGNING),
            ..Repository::default()
        },
        |config| config.work_dir = config.work_dir.join(REPO),
    )
    .await;
    world
        .store
        .commit(
            "maintainer",
            "main",
            &[
                (".linewright/prompts/design.md", "Design it.\n\n{{item}}\n"),
                (".linewright/results/design.schema.json", DESIGNED),
            ],
            "Add the pipeline's files",
        )
        .await
        .unwrap();
    let held = std::sync::Arc::new(std::sync::Mutex::new(None));
    let turns = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    world.harness.on_stage("design", {
        let harness = world.harness.clone();
        let held = held.clone();
        move |_| {
            if turns.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                *held.lock().unwrap() = Some(harness.hold());
                return Err(linewright_core::harness::SessionError::TimedOut {
                    log_tail: String::new(),
                });
            }
            Ok(serde_json::json!({
                "outcome": "designed",
                "outputs": [{ "type": "add_comment", "body": "Done." }]
            })
            .into())
        }
    });
    world.poll().await;
    world.clock.advance(chrono::TimeDelta::minutes(1));
    let issue = world
        .store
        .open_issue("alice", "Export", "It fails.", &["ready-for-agent"]);
    world.poll().await;
    world.clock.advance(chrono::TimeDelta::minutes(1));
    world.store.unlabel_as(issue, "ready-for-agent").unwrap();
    world
        .store
        .label_as("alice", issue, "ready-for-agent")
        .unwrap();
    let runs = runs_in(&world.work_dir).await;
    let answering = Answering::start(world).await;
    let second = runs
        .get(linewright_core::runs::RunId::new(2).unwrap())
        .await;
    assert!(second.unwrap().is_some(), "the first poll started run 2");

    let held_by_another = answering.lw(&["resume", "1"]).await;
    let working = answering.lw(&["resume", "2"]).await;
    let missing = answering.lw(&["discard", "9"]).await;
    let discarded = answering.lw(&["discard", "1"]).await;
    let resumed_discarded = answering.lw(&["resume", "1"]).await;
    let as_json = answering.lw(&["discard", "1", "--json"]).await;
    let help = answering.lw(&["resume", "--help"]).await;

    let printed = |output: &Output| (output.code, output.stdout.clone() + &output.stderr);
    assert_eq!(
        printed(&held_by_another),
        (Some(1), format!("lw: Run 2 holds {issue}.\n"))
    );
    assert_eq!(
        printed(&working),
        (Some(1), "lw: Run 2 is not failed.\n".into())
    );
    assert_eq!(printed(&missing), (Some(4), "lw: No such run 9.\n".into()));
    assert_eq!(printed(&discarded), (Some(0), "Discarded run 1.\n".into()));
    assert_eq!(
        printed(&resumed_discarded),
        (Some(1), "lw: Run 1 was discarded.\n".into())
    );
    assert_eq!(as_json.code, Some(1));
    assert_eq!(as_json.stderr, "lw: Run 1 was discarded.\n");
    assert!(
        help.stdout
            .contains("Resume the failed run ID: it goes on from where it failed."),
        "{}",
        help.stdout
    );
    assert!(
        help.stdout
            .contains("Print serve's answer as JSON, as it sent it."),
        "{}",
        help.stdout
    );
    answering.stop().await;
}
