//! The child processes `serve` spawns.

use std::ffi::OsStr;
use std::io;
use std::ops::{Deref, DerefMut};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use crate::contain::{CONTROL_VARIABLE, GO_AHEAD, Report};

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
    let mut command = Command::new(container);
    command
        .args(["contain", "--"])
        .arg(program.path())
        .process_group(0);
    ContainedCommand(command)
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

impl ContainedCommand {
    /// Starts the wrapper and its program. `Err` when the wrapper or the
    /// program could not be started, with the program's error as
    /// `Command::spawn` gives it.
    pub async fn spawn(self) -> io::Result<Contained> {
        let ContainedCommand(mut command) = self;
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
                let mut report = String::new();
                BufReader::new(&mut control).read_line(&mut report).await?;
                Report::parse(&report)
            }
            Err(_) => None,
        };
        if report == Some(Report::Started) {
            return Ok(Contained {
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
            Some(Report::Failed(None)) => {
                io::Error::other("the wrapper could not start the program")
            }
            Some(Report::Started) | None => {
                io::Error::other("the wrapper ended before it started the program")
            }
        })
    }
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
