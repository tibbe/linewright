//! Running a command with `bash` inside Linewright's wrapper (see
//! [`linewright_core::contain`]), until a deadline or a cancel, its output
//! on one pipe, redacted line by line into a log. What the command leaves
//! running runs on until its [`Leftovers`] are ended.

use std::ffi::OsString;
use std::io::Write as _;
use std::os::fd::OwnedFd;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::io::AsyncReadExt as _;
use tokio::net::unix::pipe;
use tokio_util::sync::CancellationToken;

use linewright_core::child::{self, Located, UntilEnded};
use linewright_core::clock::Clock;
use linewright_core::redaction::Redaction;

pub use linewright_core::transcript::MaintenanceStatus as Status;

/// The `bash` that runs commands, and the `lw` whose wrapper they run in.
#[derive(Clone, Debug)]
pub struct Bash {
    bash: Located,
    container: PathBuf,
}

impl Bash {
    /// Commands run by `bash`, inside `container contain`.
    pub fn new(bash: Located, container: PathBuf) -> Bash {
        Bash { bash, container }
    }

    /// The `bash` that runs commands.
    pub fn bash(&self) -> &Path {
        self.bash.path()
    }

    /// The `lw` whose wrapper they run in.
    pub fn container(&self) -> &Path {
        &self.container
    }
}

pub struct Request<'a> {
    pub command: &'a str,
    /// The directory it runs in.
    pub dir: &'a Path,
    /// The whole environment the command runs in, besides the wrapper's
    /// mark.
    pub environment: Vec<(OsString, OsString)>,
    /// Once this ends, the command, if still running, is ended, as
    /// [`Status::TimedOut`].
    pub deadline: std::pin::Pin<Box<dyn Future<Output = ()> + Send + 'a>>,
    /// The clock that times it.
    pub clock: &'a dyn Clock,
    /// The file its output is appended to, created if missing.
    pub log: &'a Path,
}

/// How the command ran.
#[derive(Debug)]
pub struct Ran {
    pub status: Status,
    /// What the command wrote until it ended, redacted.
    pub output: String,
    /// How long it ran, until its status was known.
    pub duration: Duration,
}

/// Runs `bash -c command` inside `bash`'s wrapper, with stdin from
/// `/dev/null` and stdout and stderr on one pipe. Once the command exits,
/// what it left running, whatever process group or session it is in, runs
/// on until the [`Leftovers`] returned are ended. The deadline passing, or
/// `cancelled` ending first, ends the command and what it left. Its output,
/// every byte it wrote before it exited or was ended and nothing written
/// after, is appended to the request's log as it arrives, all of it before
/// this returns. `Err` is a failure to start the command or to keep its log.
pub async fn run(
    bash: &Bash,
    request: Request<'_>,
    redaction: &Redaction,
    cancelled: impl Future<Output = ()>,
) -> Result<(Ran, Leftovers)> {
    let started = request.clock.instant();
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(request.log)
        .context("creating the command's log")?;
    let (sender, receiver) = pipe::pipe().context("making the command's pipe")?;
    let writer: OwnedFd = sender
        .into_blocking_fd()
        .context("making the command's pipe")?;
    let mut command = child::contained_until_ended(&bash.container, &bash.bash);
    command
        .arg("-c")
        .arg(request.command)
        .current_dir(request.dir)
        .env_clear()
        .envs(request.environment)
        .stdin(Stdio::null())
        .stdout(Stdio::from(
            writer.try_clone().context("making the command's pipe")?,
        ))
        .stderr(Stdio::from(writer));
    let mut contained = command
        .spawn()
        .await
        .with_context(|| format!("starting {}", bash.bash.path().display()))?;
    let mut output = Output {
        redaction,
        pending: Vec::new(),
        text: String::new(),
        log: &mut log,
    };
    let mut pipe = Pipe {
        receiver,
        buffer: vec![0; 8192],
        open: true,
    };
    let deadline = request.deadline;
    let ended = pipe
        .read_until(&mut output, async {
            tokio::select! {
                biased;
                () = cancelled => Ended::Cancelled,
                () = deadline => Ended::TimedOut,
                exited = contained.exited() => Ended::Exited(exited),
            }
        })
        .await?;
    let duration = request.clock.instant() - started;
    let (status, wrapper) = match ended {
        Ended::Exited(exited) => (
            exited_as(exited.context("waiting for the command")?),
            Some(contained),
        ),
        Ended::TimedOut => {
            pipe.read_until(&mut output, contained.end()).await?;
            (Status::TimedOut, None)
        }
        Ended::Cancelled => {
            pipe.read_until(&mut output, contained.end()).await?;
            (Status::Cancelled, None)
        }
    };
    let Pipe {
        receiver: mut reader,
        mut buffer,
        ..
    } = pipe;
    output.take_buffered(&reader, &mut buffer)?;
    output.finish()?;
    let text = output.text;
    let leftovers = Leftovers {
        wrapper,
        drained: CancellationToken::new(),
    };
    // A write to a pipe with no reader fails with `EPIPE`:
    // https://man7.org/linux/man-pages/man7/pipe.7.html
    let drained = leftovers.drained.clone();
    tokio::spawn(async move {
        tokio::select! {
            () = drained.cancelled() => {}
            () = async { while let Ok(1..) = reader.read(&mut buffer).await {} } => {}
        }
    });
    Ok((
        Ran {
            status,
            output: text,
            duration,
        },
        leftovers,
    ))
}

/// How the command's run came to its end.
enum Ended {
    /// The command exited, with the status its wrapper told, if it told one.
    Exited(std::io::Result<ExitStatus>),
    /// Its deadline passed first.
    TimedOut,
    Cancelled,
}

fn exited_as(status: ExitStatus) -> Status {
    match (status.code(), status.signal()) {
        (Some(code), _) => Status::Exited(code),
        (None, Some(signal)) => Status::Signalled(signal),
        (None, None) => unreachable!("a process that ended exited or was signalled"),
    }
}

/// The command's pipe, until it ends.
struct Pipe {
    receiver: pipe::Receiver,
    buffer: Vec<u8>,
    /// Until it reads its end.
    open: bool,
}

impl Pipe {
    /// Takes what the pipe carries into `output` until `until` ends, and
    /// gives what `until` gave.
    async fn read_until<T>(
        &mut self,
        output: &mut Output<'_>,
        until: impl Future<Output = T>,
    ) -> Result<T> {
        let mut until = std::pin::pin!(until);
        loop {
            tokio::select! {
                biased;
                ended = &mut until => return Ok(ended),
                read = self.receiver.read(&mut self.buffer), if self.open => match read {
                    Ok(0) => self.open = false,
                    Ok(n) => output.take(&self.buffer[..n])?,
                    Err(e) => return Err(e).context("reading the command's output"),
                },
            }
        }
    }
}

/// The command's output as it arrives, kept redacted line by line.
struct Output<'a> {
    redaction: &'a Redaction,
    /// The start of a line not yet ended.
    pending: Vec<u8>,
    text: String,
    log: &'a mut std::fs::File,
}

impl Output<'_> {
    fn take(&mut self, bytes: &[u8]) -> Result<()> {
        self.pending.extend_from_slice(bytes);
        while let Some(end) = self.pending.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = self.pending.drain(..=end).collect();
            self.keep(&line)?;
        }
        Ok(())
    }

    /// Takes what `receiver` holds now, but nothing written after.
    fn take_buffered(&mut self, receiver: &pipe::Receiver, buffer: &mut [u8]) -> Result<()> {
        let reading = "reading the command's output";
        let held = rustix::io::ioctl_fionread(receiver).context(reading)?;
        let mut left = usize::try_from(held).unwrap_or(usize::MAX);
        while left > 0 {
            let room = left.min(buffer.len());
            match rustix::io::read(receiver, &mut buffer[..room]) {
                Ok(0) | Err(rustix::io::Errno::AGAIN) => break,
                Ok(n) => {
                    self.take(&buffer[..n])?;
                    left -= n;
                }
                Err(e) => return Err(e).context(reading),
            }
        }
        Ok(())
    }

    /// Keeps the last line, which no newline ended.
    fn finish(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut line = std::mem::take(&mut self.pending);
        line.push(b'\n');
        self.keep(&line)
    }

    fn keep(&mut self, line: &[u8]) -> Result<()> {
        let line = self.redaction.apply(&String::from_utf8_lossy(line));
        self.log
            .write_all(line.as_bytes())
            .context("writing the command's log")?;
        self.text.push_str(&line);
        Ok(())
    }
}

/// What the command left running, whatever process group or session it
/// is in, kept running by its wrapper.
pub struct Leftovers {
    /// `None` once ended.
    wrapper: Option<UntilEnded>,
    /// Ends the reading of what they write.
    drained: CancellationToken,
}

impl Leftovers {
    /// Ends them: SIGTERM, then SIGKILL after a short grace, and returns
    /// once they have all ended. It blocks meanwhile, and needs no runtime.
    pub fn end(mut self) {
        if let Some(wrapper) = self.wrapper.take() {
            wrapper.end_blocking();
        }
    }
}

/// Dropped without [`Leftovers::end`], it has them ended without waiting
/// for their end.
impl Drop for Leftovers {
    fn drop(&mut self) {
        drop(self.wrapper.take());
        self.drained.cancel();
    }
}
