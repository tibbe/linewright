//! The child processes `serve` spawns.

use std::ffi::OsStr;
use std::io;
use std::ops::{Deref, DerefMut};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use crate::contain::{self, CONTROL_VARIABLE, Exit, GO_AHEAD, Lifetime, Report};

/// A command for `program` run as a child of `serve`. It runs in a process
/// group of its own, out of the reach of the SIGINT a terminal sends
/// `serve`'s process group on Ctrl-C. It is killed if dropped before it ends.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.process_group(0).kill_on_drop(true);
    command
}

/// The absolute path of a program, as a lookup found it: a regular file,
/// following symlinks, with an execute bit. Only [`Located::on_path`] and
/// [`Located::on_search_path`] make one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Located(PathBuf);

/// A program that a lookup did not find.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("`{program}` is not on the path")]
pub struct NotOnPath {
    pub program: String,
}

impl Located {
    /// `name` as [`Located::on_search_path`] finds it on this process's own
    /// `PATH`, read anew on every call. An unset `PATH` holds no directory.
    ///
    /// # Errors
    ///
    /// [`NotOnPath`] when the lookup finds nothing.
    pub fn on_path(name: &str) -> Result<Located, NotOnPath> {
        Located::on_search_path(name, &std::env::var_os("PATH").unwrap_or_default())
    }

    /// `name` looked up on the search path `search_path`. A `name` holding
    /// `/` is taken as a path, made absolute against this process's current
    /// directory. Any other `name` is looked for in each absolute directory
    /// of `search_path` in turn, relative and empty entries skipped. The
    /// first regular file, following symlinks, with an execute bit is found,
    /// and kept as the path it was found at, its symlinks unresolved.
    /// Nothing is cached.
    ///
    /// # Errors
    ///
    /// [`NotOnPath`] when no such file is found.
    pub fn on_search_path(name: &str, search_path: &OsStr) -> Result<Located, NotOnPath> {
        let found = if name.contains('/') {
            std::path::absolute(name)
                .ok()
                .filter(|path| is_executable(path))
        } else if name.is_empty() {
            None
        } else {
            std::env::split_paths(search_path)
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(name))
                .find(|candidate| is_executable(candidate))
        };
        found.map(Located).ok_or_else(|| NotOnPath {
            program: name.to_string(),
        })
    }

    /// The absolute path found.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// A command for `program` run inside a wrapper, `container contain`, that
/// ends everything `program` starts once `program` ends or is ended (see
/// [`crate::contain`]). The wrapper runs `program`'s absolute path, so the
/// `PATH` given to the command does not decide which program runs. It takes
/// `program`'s arguments, environment, an `env_clear` included, working
/// directory and standard streams as `program`'s own command would, the
/// program's output and error relayed as [`Contained`] says, and starts with
/// [`ContainedCommand::spawn`].
///
/// The wrapper runs in a process group of its own, as [`command`]'s
/// programs do, but is not killed on drop: [`Contained`] ends it.
pub fn contained(container: &Path, program: &Located) -> ContainedCommand {
    ContainedCommand(wrapper(container, Lifetime::WithProgram, program))
}

/// A command for `program` run inside a wrapper, as [`contained`]'s, that
/// keeps everything `program` leaves running once `program` exits, until
/// [`UntilEnded`] ends it, and starts with [`UntilEndedCommand::spawn`].
pub fn contained_until_ended(container: &Path, program: &Located) -> UntilEndedCommand {
    UntilEndedCommand(wrapper(container, Lifetime::UntilEnded, program))
}

/// The wrapper's command, running `program` with `lifetime`.
fn wrapper(container: &Path, lifetime: Lifetime, program: &Located) -> Command {
    let mut command = Command::new(container);
    command
        .arg(contain::SUBCOMMAND)
        .args(lifetime.command_line(program.path().as_os_str()))
        .process_group(0);
    command
}

/// A command made by [`contained`].
pub struct ContainedCommand(Command);

impl Deref for ContainedCommand {
    type Target = Command;

    fn deref(&self) -> &Command {
        &self.0
    }
}

impl DerefMut for ContainedCommand {
    fn deref_mut(&mut self) -> &mut Command {
        &mut self.0
    }
}

/// A command made by [`contained_until_ended`].
pub struct UntilEndedCommand(Command);

impl Deref for UntilEndedCommand {
    type Target = Command;

    fn deref(&self) -> &Command {
        &self.0
    }
}

impl DerefMut for UntilEndedCommand {
    fn deref_mut(&mut self) -> &mut Command {
        &mut self.0
    }
}

/// A program running inside its wrapper, and the control socket that holds
/// the wrapper back from ending it. The socket closes when this is dropped,
/// or `serve` ends however it ends, and the wrapper then ends the program
/// and everything it started.
///
/// Piped, `stdout` and `stderr` carry every byte the program wrote to its
/// standard output and error, and end once the program and everything the
/// wrapper reaches have ended, even while a process beyond the wrapper's
/// reach holds the program's streams. `stdin` is the program's own. The
/// wrapper ends only once each of `stdout` and `stderr` is read to its end
/// or dropped.
pub struct Contained {
    wrapper: Child,
    control: UnixStream,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}

/// A program running inside its wrapper, which keeps what the program
/// leaves running once it exits, and the control socket that holds the
/// wrapper back from ending them. The socket closes when this is dropped,
/// or `serve` ends however it ends, and the wrapper then ends the program,
/// if still running, and everything it left.
///
/// `stdin`, `stdout` and `stderr` are as [`Contained`]'s, and carry on
/// relaying what the program left writes, until it is ended. The wrapper
/// relays the program's output before it tells the program's exit, and
/// ends only once each of `stdout` and `stderr` is read to its end or
/// dropped: a caller reads each piped one while it awaits either.
pub struct UntilEnded {
    wrapper: Child,
    control: UnixStream,
    exit: ExitLine,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    pub stderr: Option<ChildStderr>,
}

impl ContainedCommand {
    /// Starts the wrapper and its program. `Err` when the wrapper or the
    /// program could not be started, with the program's error as
    /// `Command::spawn` gives it.
    pub async fn spawn(self) -> io::Result<Contained> {
        let ContainedCommand(command) = self;
        let Started {
            wrapper,
            control,
            stdin,
            stdout,
            stderr,
        } = start(command).await?;
        Ok(Contained {
            wrapper,
            control,
            stdin,
            stdout,
            stderr,
        })
    }
}

impl UntilEndedCommand {
    /// Starts the wrapper and its program, as [`ContainedCommand::spawn`].
    pub async fn spawn(self) -> io::Result<UntilEnded> {
        let UntilEndedCommand(command) = self;
        let Started {
            wrapper,
            control,
            stdin,
            stdout,
            stderr,
        } = start(command).await?;
        Ok(UntilEnded {
            wrapper,
            control,
            exit: ExitLine::Reading(Vec::new()),
            stdin,
            stdout,
            stderr,
        })
    }
}

/// The line of the control socket that tells the program's exit.
enum ExitLine {
    /// What has been read of it.
    Reading(Vec<u8>),
    Read(ExitStatus),
}

/// A wrapper that has started its program, and its control socket.
struct Started {
    wrapper: Child,
    control: UnixStream,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
}

/// Starts the wrapper `command` and its program, as
/// [`ContainedCommand::spawn`] says.
async fn start(mut command: Command) -> io::Result<Started> {
    let private_dir = tempfile::Builder::new().prefix("lw-contain-").tempdir()?;
    let path = private_dir.path().join("control");
    let listener = UnixListener::bind(&path).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("listening for the wrapper on {}: {e}", path.display()),
        )
    })?;
    command.env(CONTROL_VARIABLE, &path);
    let mut wrapper = command.spawn()?;
    // Taken before `wait`, which closes stdin:
    // https://docs.rs/tokio/latest/tokio/process/struct.Child.html#method.wait
    let (stdin, stdout, stderr) = (
        wrapper.stdin.take(),
        wrapper.stdout.take(),
        wrapper.stderr.take(),
    );
    let wrapper_pid = wrapper.id().and_then(|id| i32::try_from(id).ok());
    let mut control = loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (control, _) = accepted?;
                let from_the_wrapper = control
                    .peer_cred()
                    .is_ok_and(|cred| cred.pid() == wrapper_pid);
                if from_the_wrapper {
                    break control;
                }
            }
            exited = wrapper.wait() => {
                return Err(io::Error::other(format!(
                    "the wrapper exited ({}) before it started the program",
                    exited?
                )));
            }
        }
    };
    drop(listener);
    drop(private_dir);
    let report = match control.write_all(GO_AHEAD.as_bytes()).await {
        Ok(()) => {
            let mut line = Vec::new();
            read_line(&mut control, &mut line).await?;
            Report::parse(&String::from_utf8_lossy(&line))
        }
        Err(_) => None,
    };
    if report == Some(Report::Started) {
        return Ok(Started {
            wrapper,
            control,
            stdin,
            stdout,
            stderr,
        });
    }
    let _ = wrapper.wait().await;
    Err(match report {
        Some(Report::Failed(Some(errno))) => io::Error::from_raw_os_error(errno),
        Some(Report::Failed(None)) => io::Error::other("the wrapper could not start the program"),
        Some(Report::Started) | None => {
            io::Error::other("the wrapper ended before it started the program")
        }
    })
}

/// Reads from `control` onto `line` up to its end or the end of the line,
/// a byte at a time, so that what the wrapper says next stays unread.
/// Cancelled, `line` holds what it has read.
async fn read_line(control: &mut UnixStream, line: &mut Vec<u8>) -> io::Result<()> {
    while line.last() != Some(&b'\n') {
        let mut byte = [0];
        if control.read(&mut byte).await? == 0 {
            break;
        }
        line.push(byte[0]);
    }
    Ok(())
}

impl Contained {
    /// The program's status, once the program and everything it started
    /// have ended.
    pub async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.wrapper.wait().await
    }

    /// Ends the program and everything it started, and returns once they
    /// have ended.
    pub async fn end(self) {
        let Contained {
            mut wrapper,
            control,
            ..
        } = self;
        drop(control);
        let _ = wrapper.wait().await;
    }
}

impl UntilEnded {
    /// The program's status, once it has exited, with every byte it wrote
    /// to its standard output and error ready to read from `stdout` and
    /// `stderr`. What it left runs on. Cancel-safe. `Err` when the wrapper
    /// ends without telling it.
    pub async fn exited(&mut self) -> io::Result<ExitStatus> {
        let line = match &mut self.exit {
            ExitLine::Read(status) => return Ok(*status),
            ExitLine::Reading(line) => line,
        };
        read_line(&mut self.control, line).await?;
        let Some(exit) = Exit::parse(&String::from_utf8_lossy(line)) else {
            return Err(io::Error::other(format!(
                "the wrapper exited ({}) without telling the program's exit",
                self.wrapper.wait().await?
            )));
        };
        let status = exit.status();
        self.exit = ExitLine::Read(status);
        Ok(status)
    }

    /// Ends the program, if still running, and everything it left, and
    /// returns once they have ended. Its `stdin`, `stdout` and `stderr`, if
    /// not taken, close first.
    pub async fn end(self) {
        let _ = self.let_go().wait().await;
    }

    /// As [`UntilEnded::end`], blocking the thread meanwhile, which needs
    /// no runtime.
    #[expect(
        clippy::disallowed_methods,
        reason = "waits for the wrapper, another process, to exit, which only real time measures"
    )]
    pub fn end_blocking(self) {
        let mut wrapper = self.let_go();
        while let Ok(None) = wrapper.try_wait() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Closes the control socket and the streams not taken, which tells
    /// the wrapper to end everything, and gives the wrapper to await.
    fn let_go(self) -> Child {
        let UntilEnded {
            wrapper,
            control,
            stdin,
            stdout,
            stderr,
            ..
        } = self;
        drop((control, stdin, stdout, stderr));
        wrapper
    }
}
