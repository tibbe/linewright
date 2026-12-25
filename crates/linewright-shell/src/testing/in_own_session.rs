//! A helper for tests that starts a program in a session of its own, as
//! util-linux `setsid(1)` would, on every platform the tests run on.

use std::ffi::{OsStr, OsString};
use std::io::{Read as _, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, ExitCode};
use std::time::Duration;

/// The first argument the helper re-executes itself with, to be the child
/// that moves into a session of its own.
const CHILD: &str = "__in-own-session-child";

/// The socket the child calls back on, in the directory both run in
/// until it has.
const BACK: &str = "back";

/// How often the helper looks for the child to have called back.
const POLL: Duration = Duration::from_millis(1);

/// The `main` of a helper binary called as `PROGRAM PID_FILE COMMAND
/// [ARG…]`.
///
/// It starts `COMMAND ARG…` as a child, which moves into a session of its
/// own and then execs `COMMAND`. It writes the child's PID to `PID_FILE`,
/// which appears whole. It exits with status 0 only once `COMMAND` runs
/// in a session of its own with its PID in `PID_FILE`; else it says why
/// on its error stream and exits non-zero.
///
/// The child inherits the helper's environment, standard streams and
/// working directory.
pub fn in_own_session() -> ExitCode {
    let mut args = std::env::args_os();
    let helper = args.next().unwrap_or_default();
    let args: Vec<OsString> = args.collect();
    let started = match args.as_slice() {
        [mode, dir, program, args @ ..] if mode == CHILD => {
            return be_the_child(Path::new(dir), program, args);
        }
        [mode, ..] if mode == CHILD => {
            eprintln!("{CHILD} needs a directory and a command");
            return ExitCode::from(2);
        }
        [pid, program, args @ ..] => start(Path::new(pid), program, args),
        _ => {
            eprintln!(
                "usage: {} PID_FILE COMMAND [ARG…]",
                helper.to_string_lossy()
            );
            return ExitCode::from(2);
        }
    };
    match started {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}: {e:#}", helper.to_string_lossy());
            ExitCode::FAILURE
        }
    }
}

/// Starts the child that runs `program` with `args` in a session of its
/// own, waits until it has, and writes its PID to `pid`.
///
/// The child calls back on a socket whose path is relative to the
/// socket's directory, which both run in until the child is connected,
/// because a socket's path has a limit a temporary directory's path can
/// pass: see `sun_path` in
/// [unix(7)](https://man7.org/linux/man-pages/man7/unix.7.html).
fn start(pid: &Path, program: &OsStr, args: &[OsString]) -> anyhow::Result<()> {
    let helper = std::env::current_exe()?;
    let dir = std::env::current_dir()?;
    let pid = dir.join(pid);
    let socket_dir = tempfile::tempdir()?;
    std::env::set_current_dir(socket_dir.path())?;
    let listener = UnixListener::bind(BACK)?;
    listener.set_nonblocking(true)?;
    let mut child = Command::new(helper)
        .arg(CHILD)
        .arg(&dir)
        .arg(program)
        .args(args)
        .spawn()?;
    let mut stream = called_back(&listener, &mut child)?;
    stream.set_nonblocking(false)?;
    let mut said = String::new();
    stream.read_to_string(&mut said)?;
    if !said.is_empty() {
        anyhow::bail!("{said}");
    }
    if let Some(status) = child.try_wait()? {
        anyhow::bail!("the program exited before it could be left, {status}");
    }
    noted(&pid, child.id()).inspect_err(|_| {
        let _ = child.kill();
    })
}

/// Writes `id` to `pid`, which appears whole.
fn noted(pid: &Path, id: u32) -> anyhow::Result<()> {
    let mut writing = pid.as_os_str().to_owned();
    writing.push(".writing");
    std::fs::write(&writing, format!("{id}\n"))?;
    std::fs::rename(&writing, pid)?;
    Ok(())
}

/// The child's call back on `listener`, or an error once `child` has
/// exited without calling.
#[expect(
    clippy::disallowed_methods,
    reason = "a test helper waiting for its child to connect or exit, which no event announces"
)]
fn called_back(listener: &UnixListener, child: &mut Child) -> anyhow::Result<UnixStream> {
    loop {
        let exited = child.try_wait()?;
        match listener.accept() {
            Ok((stream, _)) => return Ok(stream),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e.into()),
        }
        if let Some(status) = exited {
            anyhow::bail!("the child exited before it called back, {status}");
        }
        std::thread::sleep(POLL);
    }
}

/// Calls back on [`BACK`], moves to `dir`, then into a session of its own,
/// and execs `program` with `args`. On failure it says why on [`BACK`],
/// or on its error stream when it could not call back, and exits with
/// status 1.
fn be_the_child(dir: &Path, program: &OsStr, args: &[OsString]) -> ExitCode {
    let mut stream = match UnixStream::connect(BACK) {
        Ok(stream) => stream,
        Err(e) => {
            eprintln!("calling back on {BACK}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let failure = if let Err(e) = std::env::set_current_dir(dir) {
        format!("moving to {}: {e}", dir.display())
    } else if let Err(e) = rustix::process::setsid() {
        format!("moving into a session of its own: {e}")
    } else {
        let e = Command::new(program).args(args).exec();
        format!("running {}: {e}", program.to_string_lossy())
    };
    if let Err(e) = stream.write_all(failure.as_bytes()) {
        eprintln!("{failure}; saying so on {BACK}: {e}");
    }
    ExitCode::FAILURE
}

/// A helper binary whose `main` is [`in_own_session`], which the test
/// crate builds: a binary of its own, at the path
/// `env!("CARGO_BIN_EXE_…")` gives.
#[derive(Clone, Copy, Debug)]
pub struct InOwnSession(pub &'static str);

impl InOwnSession {
    /// The shell words that run the helper with `pid` as its PID file; a
    /// caller appends the command and its arguments.
    pub fn command(&self, pid: &Path) -> String {
        format!("'{}' '{}'", self.0, pid.display())
    }
}
