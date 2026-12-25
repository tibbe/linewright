//! A setup or maintenance command, run with `bash` inside the wrapper.

use linewright_core::contain::MARK_VARIABLE;
use linewright_core::redaction::Redaction;
use linewright_core::secrets::Secrets;
use linewright_core::testing::*;
use linewright_core::variable_names::VariableNames;
use linewright_shell::bash_command::{self, Leftovers, Ran, Request, Status};
use linewright_shell::testing::*;
use rstest::rstest;

/// Runs `command` in a directory of its own with an empty environment and
/// its output logged to `log`, until `deadline` or `cancelled`.
async fn run_until(
    command: &str,
    log: &std::path::Path,
    deadline: impl Future<Output = ()> + Send + 'static,
    cancelled: impl Future<Output = ()>,
) -> (Ran, Leftovers) {
    let dir = tempfile::tempdir().unwrap();
    let request = Request {
        command,
        dir: dir.path(),
        environment: vec![],
        deadline: Box::pin(deadline),
        clock: &FakeClock::new(),
        log,
    };
    bash_command::run(
        &bash(crate::WRAPPER),
        request,
        &Redaction::default(),
        cancelled,
    )
    .await
    .unwrap_or_else(|e| panic!("running {command:?}: {e:#}"))
}

/// Runs `command` to its exit, its output logged in `marks`.
async fn run(command: &str, marks: &Marks) -> (Ran, Leftovers) {
    run_until(
        command,
        &marks.path("output.log"),
        std::future::pending(),
        std::future::pending(),
    )
    .await
}

/// Ends `leftovers`, off the runtime's threads as `serve` does.
async fn end(leftovers: Leftovers) {
    tokio::task::spawn_blocking(move || leftovers.end())
        .await
        .unwrap();
}

#[test_log::test(tokio::test)]
async fn a_secret_in_the_output_is_redacted_where_it_is_kept() {
    let secret = "sk-output-0123456789";
    let secrets = Secrets::of(
        &VariableNames::new("secrets", ["API_KEY".to_string()]).unwrap(),
        [("API_KEY".into(), secret.into())],
        &programs(),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let marks = Marks::new();
    let log = marks.path("output.log");
    let request = Request {
        command: &format!("echo 'token {secret}'; exit 1"),
        dir: dir.path(),
        environment: vec![],
        deadline: Box::pin(std::future::pending()),
        clock: &FakeClock::new(),
        log: &log,
    };

    let (ran, _leftovers) = bash_command::run(
        &bash(crate::WRAPPER),
        request,
        secrets.redaction(),
        std::future::pending(),
    )
    .await
    .unwrap();

    assert_eq!(ran.status, Status::Exited(1));
    assert_eq!(ran.output, "token [redacted]\n");
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "token [redacted]\n");
}

#[test_log::test(tokio::test)]
async fn what_a_command_left_in_a_session_of_its_own_runs_until_its_leftovers_are_ended() {
    let marks = Marks::new();
    let (ran, leftovers) = run(
        &marks.leaving_a_process("left", crate::IN_OWN_SESSION),
        &marks,
    )
    .await;
    assert_eq!(ran.status, Status::Exited(0));
    assert!(marks.was_running("left"), "running once it was left");
    assert!(marks.is_running("left"), "running once the command exited");

    end(leftovers).await;

    assert!(!marks.is_running("left"));
}

#[test_log::test(tokio::test)]
async fn a_command_that_signals_its_own_process_group_is_signalled_and_what_it_left_ends() {
    let marks = Marks::new();
    let command = format!(
        "{}; kill -TERM 0",
        marks.leaving_a_process("left", crate::IN_OWN_SESSION)
    );

    let (ran, leftovers) = run(&command, &marks).await;
    assert!(marks.was_running("left"), "running once it was left");
    assert!(
        marks.is_running("left"),
        "running once the command was signalled"
    );
    end(leftovers).await;

    assert_eq!(ran.status, Status::Signalled(15));
    assert!(!marks.is_running("left"));
}

#[test_log::test(tokio::test)]
async fn each_command_is_given_a_mark_of_its_own() {
    let marks = Marks::new();
    let echo = format!("printf '%s\\n' \"${MARK_VARIABLE}\"");

    let (first, _) = run(&echo, &marks).await;
    let (second, _) = run(&echo, &marks).await;

    assert_ne!(first.output.trim(), "", "{first:?}");
    assert_ne!(second.output.trim(), "", "{second:?}");
    assert_ne!(first.output, second.output);
}

#[test_log::test(tokio::test)]
async fn the_output_kept_is_what_the_command_wrote_and_nothing_its_leftovers_wrote_after() {
    let marks = Marks::new();
    let go = Turnstile::new(marks.path("go"));
    let mut wrote = Bell::new(marks.path("wrote"));
    let command = format!(
        "{} sh -c \"{}; echo late; {}\" && printf 'early\\n'; printf 'unended'",
        crate::IN_OWN_SESSION.command(&marks.path("late.pid")),
        go.shell_wait(),
        wrote.shell_ring()
    );
    let (ran, leftovers) = run(&command, &marks).await;
    assert_eq!(ran.status, Status::Exited(0), "{ran:?}");

    go.turn();
    wrote.rung().await;
    end(leftovers).await;

    assert_eq!(ran.output, "early\nunended\n");
    assert_eq!(
        std::fs::read_to_string(marks.path("output.log")).unwrap(),
        "early\nunended\n"
    );
}

#[rstest]
#[case::timed_out(Status::TimedOut)]
#[case::cancelled(Status::Cancelled)]
#[test_log::test(tokio::test)]
async fn a_command_ended_before_it_exits_keeps_its_output_and_has_what_it_left_ended(
    #[case] status: Status,
) {
    let marks = Marks::new();
    let mut started = Bell::new(marks.path("started"));
    let command = format!(
        "{}; echo before; {}; sleep 1000",
        marks.leaving_a_process("left", crate::IN_OWN_SESSION),
        started.shell_ring()
    );
    let (time_out, timed_out) = tokio::sync::oneshot::channel::<()>();
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    let log = marks.path("output.log");
    let running = run_until(
        &command,
        &log,
        async move {
            if timed_out.await.is_err() {
                std::future::pending::<()>().await;
            }
        },
        async move {
            if cancelled.await.is_err() {
                std::future::pending::<()>().await;
            }
        },
    );
    let ending = async {
        started.rung().await;
        assert!(marks.is_running("left"), "running once the command started");
        if status == Status::TimedOut {
            time_out.send(()).unwrap();
        } else {
            cancel.send(()).unwrap();
        }
    };

    let ((ran, _leftovers), ()) = tokio::join!(running, ending);

    assert_eq!(ran.status, status);
    assert_eq!(ran.output, "before\n");
    assert!(marks.was_running("left"), "running once it was left");
    assert!(!marks.is_running("left"));
}
