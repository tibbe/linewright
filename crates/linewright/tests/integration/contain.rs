//! `lw contain` with [`Lifetime::UntilEnded`](linewright_core::contain::Lifetime),
//! through `serve`'s handle on it, [`linewright_core::child::UntilEnded`].

use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use linewright_core::child::{Located, UntilEnded, contained_until_ended};
use linewright_shell::testing::InOwnSession;
use rustix::process::Pid;

/// The helper the tests' scripts leave a process in a session of its own
/// with.
const IN_OWN_SESSION: InOwnSession =
    InOwnSession(env!("CARGO_BIN_EXE_in-own-session-for-lw-tests"));

/// A wrapper with [`Lifetime::UntilEnded`] around `bash -c script`, run in
/// `dir`, its output and error piped.
async fn until_ended(dir: &Path, script: &str) -> UntilEnded {
    until_ended_with(dir, script, &[]).await
}

/// As [`until_ended`], `script` given `args` as its positional parameters.
async fn until_ended_with(dir: &Path, script: &str, args: &[&str]) -> UntilEnded {
    let bash = Located::on_path("bash").unwrap();
    let mut command = contained_until_ended(Path::new(env!("CARGO_BIN_EXE_lw")), &bash);
    command
        .args(["-c", script, "bash"])
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.spawn().await.unwrap()
}

/// A script that leaves `sleep` running in the background and writes its
/// PID to `name.pid`.
fn leaving_a_sleep(name: &str) -> String {
    format!("sleep 1000 & echo $! > {name}.pid\n")
}

/// A script that leaves `sleep` in a session of its own, whose parent
/// has exited, with its PID in `name.pid`, running the helper that leaves
/// it under `under`.
fn leaving_an_orphan(name: &str, under: &str) -> String {
    format!(
        "{under} {} sleep 1000\n",
        IN_OWN_SESSION.command(Path::new(&format!("{name}.pid")))
    )
}

fn left(dir: &Path, name: &str) -> Pid {
    let pid = std::fs::read_to_string(dir.join(format!("{name}.pid"))).unwrap();
    Pid::from_raw(pid.trim().parse().unwrap()).unwrap()
}

fn is_running(pid: Pid) -> bool {
    rustix::process::test_kill_process(pid).is_ok()
}

#[expect(
    clippy::disallowed_methods,
    reason = "the end of processes not ours, which no event announces"
)]
async fn polled_until(done: impl Fn() -> bool) {
    while !done() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A wrapper that left a `sleep` in the background and an orphan in a
/// session of its own, and their PIDs, once its program has exited and
/// both are known to be running.
async fn left_running(dir: &Path) -> (UntilEnded, [Pid; 2]) {
    let script = leaving_a_sleep("sleep") + &leaving_an_orphan("orphan", "");
    let mut wrapper = until_ended(dir, &script).await;
    let status = wrapper.exited().await.unwrap();
    assert!(status.success(), "{status}");
    let pids = [left(dir, "sleep"), left(dir, "orphan")];
    assert!(
        pids.into_iter().all(is_running),
        "both running once left: {pids:?}"
    );
    (wrapper, pids)
}

/// Bytes `fd` holds unread.
fn unread(fd: impl std::os::fd::AsFd) -> u64 {
    rustix::io::ioctl_fionread(fd).unwrap()
}

#[test_log::test(tokio::test)]
async fn what_the_program_left_runs_on_once_its_exit_is_known() {
    let dir = tempfile::tempdir().unwrap();

    let (wrapper, left) = left_running(dir.path()).await;

    assert!(left.into_iter().all(is_running));
    wrapper.end().await;
}

#[test_log::test(tokio::test)]
async fn the_exit_is_known_with_every_byte_the_program_wrote_ready_to_read() {
    let dir = tempfile::tempdir().unwrap();
    let out = "out\n".repeat(2_000);
    let script = format!(
        "{}printf '%s' \"$1\"; printf 'err\\n' >&2; exit 3",
        leaving_a_sleep("sleep")
    );
    let mut wrapper = until_ended_with(dir.path(), &script, &[&out]).await;

    let status = wrapper.exited().await.unwrap();

    assert_eq!(status.code(), Some(3));
    let stdout = wrapper.stdout.take().unwrap().into_owned_fd().unwrap();
    let stderr = wrapper.stderr.take().unwrap().into_owned_fd().unwrap();
    assert_eq!(unread(&stdout), out.len() as u64);
    assert_eq!(unread(&stderr), "err\n".len() as u64);
    assert!(is_running(left(dir.path(), "sleep")));
    wrapper.end().await;
}

#[test_log::test(tokio::test)]
async fn a_program_ended_by_a_signal_is_known_to_have_been() {
    let dir = tempfile::tempdir().unwrap();
    let mut wrapper = until_ended(dir.path(), "kill -TERM $$").await;

    let status = wrapper.exited().await.unwrap();

    assert_eq!(status.signal(), Some(15));
    wrapper.end().await;
}

#[test_log::test(tokio::test)]
async fn what_the_program_left_has_ended_once_it_is_ended() {
    let dir = tempfile::tempdir().unwrap();
    let (wrapper, left) = left_running(dir.path()).await;

    wrapper.end().await;

    assert!(!left.into_iter().any(is_running));
}

#[test_log::test(tokio::test)]
async fn what_the_program_left_ends_once_its_handle_is_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let (wrapper, left) = left_running(dir.path()).await;

    drop(wrapper);

    polled_until(|| !left.into_iter().any(is_running)).await;
}

#[test_log::test(tokio::test)]
async fn ending_one_wrapper_leaves_another_wrappers_processes_running() {
    let (dir, other_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (wrapper, _) = left_running(dir.path()).await;
    let (other, others) = left_running(other_dir.path()).await;

    wrapper.end().await;

    assert!(others.into_iter().all(is_running));
    other.end().await;
}

#[cfg(target_os = "linux")]
#[test_log::test(tokio::test)]
async fn an_orphan_started_without_the_mark_has_ended_once_it_is_ended() {
    let dir = tempfile::tempdir().unwrap();
    let unmarked = format!("env -u {}", linewright_core::contain::MARK_VARIABLE);
    let mut wrapper = until_ended(dir.path(), &leaving_an_orphan("orphan", &unmarked)).await;
    let status = wrapper.exited().await.unwrap();
    assert!(status.success(), "{status}");
    let orphan = left(dir.path(), "orphan");
    assert!(is_running(orphan), "running once left");

    wrapper.end().await;

    assert!(!is_running(orphan));
}

#[test_log::test(tokio::test)]
async fn a_program_still_running_has_ended_once_it_is_ended() {
    let dir = tempfile::tempdir().unwrap();
    let wrapper = until_ended(
        dir.path(),
        "echo $$ > program.pid.writing && mv program.pid.writing program.pid && exec sleep 1000",
    )
    .await;
    polled_until(|| dir.path().join("program.pid").exists()).await;
    let program = left(dir.path(), "program");
    assert!(is_running(program), "running once it wrote its PID");

    wrapper.end().await;

    assert!(!is_running(program));
}

#[test_log::test(tokio::test)]
async fn a_program_that_cannot_start_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let missing: PathBuf = dir.path().join("missing");
    std::fs::write(&missing, "").unwrap();
    std::fs::set_permissions(
        &missing,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let program = Located::on_path(missing.to_str().unwrap()).unwrap();
    std::fs::remove_file(&missing).unwrap();

    let started = contained_until_ended(Path::new(env!("CARGO_BIN_EXE_lw")), &program)
        .spawn()
        .await;

    assert_eq!(
        started.err().map(|e| e.kind()),
        Some(std::io::ErrorKind::NotFound)
    );
}
